import Foundation
import Observation
import ServoProtocol

/// All that the app knows: the sessions there are, and those it has open.
@MainActor @Observable public final class Desk {
    public let server: Server
    @ObservationIgnored let drafts: Drafts
    @ObservationIgnored private let folder: URL
    /// What of all that Servo stores belongs to the app.
    private var own: Own {
        didSet { if own != oldValue { own.write(in: folder) } }
    }

    /// Every stored session, by its ID.
    @ObservationIgnored private var rows: [Servo.SessionId: Servo.SessionRow] = [:]
    public private(set) var workspaces: [Servo.Workspace] = []
    /// What the sidebar shows.
    public private(set) var lists = Sidebar.Lists()
    public var groups: [Sidebar.Group] { lists.groups }
    /// Whether the sessions were listed once.
    public private(set) var isListed = false
    /// Why the sessions could not be listed.
    public private(set) var problem: Problem?
    /// Whether there is nothing to show yet, and nothing went wrong.
    public var isLoading: Bool {
        if case .failed = server.state { return false }
        return !isListed && problem == nil
    }
    /// Whether the login shell gave its environment. What it could not give is said once.
    public private(set) var hasShellEnvironment = true

    /// Whether the pointer is over the sidebar, so that nothing in it moves.
    public var holdsOrder = false {
        didSet { if oldValue, !holdsOrder { regroup() } }
    }
    /// How much of each conversation shows.
    @ObservationIgnored private var detail = Detail() {
        didSet {
            guard detail != oldValue else { return }
            for conversation in recent { conversation.transcript.detail = detail }
        }
    }
    @ObservationIgnored private var whole: Set<String> = []
    @ObservationIgnored private var seen: [Servo.SessionId: Date] = [:]
    @ObservationIgnored private var regrouping: Task<Void, Never>?
    @ObservationIgnored private var listing: Task<Void, Never>?
    @ObservationIgnored private var conversations: [Servo.SessionId: Conversation] = [:]
    @ObservationIgnored private var fresh: [String: Conversation] = [:]
    /// The conversations, the one that was shown last at the end.
    @ObservationIgnored private var recent: [Conversation] = []

    /// How many conversations stay in memory when no window shows them.
    static let mostKept = 6

    public init(folder: URL) {
        server = Server()
        drafts = Drafts(in: folder)
        self.folder = folder
        own = Own.read(in: folder)
        server.listener = self
    }

    public func start(_ launch: Server.Launch, hasShellEnvironment: Bool = true) {
        self.hasShellEnvironment = hasShellEnvironment
        server.start(launch)
    }

    /// Say why nothing could be started.
    public func fail(_ problem: Problem) { server.fail(problem) }

    /// Find it and start it once more, which the app sets.
    @ObservationIgnored public var again: (() -> Void)?

    public func tryAgain() {
        if let again { again() } else { server.tryAgain() }
    }

    /// Leave on purpose. Sessions that work go on.
    public func leave() {
        drafts.save()
        server.leave()
    }

    /// Read what the owner set for apps, which they may have changed since.
    public func readSettings() {
        server.call(Servo.ReadAppSettings()) { [weak self] answer in
            // An older Servo has none.
            guard let self, let settings = try? answer.get() else { return }
            detail = Detail(settings)
        }
    }

    // MARK: Listing

    private func list() {
        listing?.cancel()
        listing = Task {
            do {
                async let spaces = server.call(Servo.ListWorkspaces())
                let running = try await server.call(Servo.WatchSessions()).sessions
                var all: [Servo.SessionId: Servo.SessionRow] = [:]
                var after: Servo.SessionId?
                repeat {
                    let page = try await server.call(Servo.ListSessions(after: after))
                    for row in page.sessions { all[row.id] = row }
                    after = page.more ? page.sessions.last?.id : nil
                    // The first page is what the owner looks at, so it doesn't wait.
                    if !isListed { rows.merge(all) { _, new in new } }
                    if !isListed, after != nil { regroup() }
                } while after != nil
                try Task.checkCancellation()
                rows = all
                for row in running { put(row) }
                workspaces = try await spaces.workspaces
                problem = nil
                isListed = true
                regroup()
            } catch let problem as Problem {
                if problem.code != Problem.gone.code { self.problem = problem }
            } catch {}
        }
    }

    /// Whether the row is known. One that is not has to be listed.
    @discardableResult
    private func put(_ running: Servo.RunningRow) -> Bool {
        guard var row = rows[running.id] else { return false }
        row.running = running.running
        row.title = running.title ?? row.title
        row.cwd = running.cwd
        row.root = running.root ?? row.root
        rows[running.id] = row
        return true
    }

    private func changed(_ change: Servo.SessionsChanged) {
        let isAllKnown = change.changed.map { put($0) }.allSatisfy(\.self)
        for id in change.removed {
            // It was used until now.
            if let now = rows[id]?.running, let row = rows[id] {
                rows[id]?.updatedAt = max(row.updatedAt, now.since)
            }
            rows[id]?.running = nil
        }
        if isAllKnown { regroupSoon() } else { list() }
        for row in change.changed {
            guard let shown = conversations[row.id] else { continue }
            shown.title = row.title ?? shown.title
            // It was started elsewhere, such as in a terminal.
            if shown.viewers > 0, shown.isStale { shown.look() }
        }
    }

    private func regroupSoon() {
        guard regrouping == nil else { return }
        regrouping = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(100))
            self?.regrouping = nil
            self?.regroup()
        }
    }

    private func regroup() {
        let inView = Set(conversations.filter { $0.value.viewers > 0 }.keys)
        let held = holdsOrder ? Set(lists.waiting.map(\.id)) : nil
        let new = Sidebar.lists(
            rows.values.filter(own.lists), workspaces: own.spaces(workspaces), seen: seen,
            inView: inView, whole: whole,
            held: held)
        let next = holdsOrder ? Sidebar.held(new, as: lists) : new
        if next != lists { lists = next }
    }

    /// Show `lists` without a Servo, for a picture.
    func show(_ lists: Sidebar.Lists) {
        self.lists = lists
        isListed = true
    }

    /// Show every session of a workspace, or its latest.
    public func toggleWhole(_ root: String) {
        if whole.remove(root) == nil { whole.insert(root) }
        regroup()
    }

    public func isWhole(_ root: String) -> Bool { whole.contains(root) }

    func isRunning(_ id: Servo.SessionId) -> Bool { rows[id]?.running != nil }

    public func workspace(_ root: String) -> Servo.Workspace? {
        workspaces.first { $0.root == root }
    }

    public func name(ofWorkspace root: String) -> String {
        workspace(root)?.name ?? URL(filePath: root).lastPathComponent
    }

    /// Take a folder that the owner chose. It gives back the project it belongs to.
    public func add(folder: URL) async throws -> String {
        let root = try await server.call(Servo.OpenFolder(path: folder.path)).root
        if workspace(root) == nil {
            workspaces.append(
                Servo.Workspace(name: URL(filePath: root).lastPathComponent, root: root))
        }
        if !own.has(root: root) { own.roots.append(root) }
        regroup()
        return root
    }

    /// Take a workspace out of the sidebar. Nothing of it is deleted.
    public func remove(workspace root: String) {
        own.roots.removeAll { $0 == root }
        regroup()
    }

    /// Whether the sidebar also has the sessions that a terminal started.
    public var showsTerminal: Bool {
        get { own.showsTerminal }
        set {
            own.showsTerminal = newValue
            regroup()
        }
    }

    /// Whether the sidebar has the session, on its first page or not.
    public func lists(_ id: Servo.SessionId) -> Bool { rows[id].map(own.lists) ?? false }

    /// The session goes on here, so it is the app's from now on, wherever it was started.
    func takes(_ id: Servo.SessionId) {
        guard own.sessions.insert(id.rawValue).inserted else { return }
        regroupSoon()
    }

    // MARK: Conversations

    /// The conversation of a stored session, the same for every window.
    public func conversation(_ id: Servo.SessionId) -> Conversation? {
        if let known = conversations[id] { return known }
        guard let row = rows[id] else { return nil }
        let new = Conversation(row, on: self)
        conversations[id] = new
        return new
    }

    /// The session that is being written for the project at `root`.
    public func newConversation(in root: String) -> Conversation {
        if let known = fresh[root], known.isNew { return known }
        let new = Conversation(newIn: root, on: self)
        fresh[root] = new
        return new
    }

    /// A window shows `conversation` from now on.
    public func shows(_ conversation: Conversation) {
        conversation.viewers += 1
        conversation.transcript.detail = detail
        recent.removeAll { $0 === conversation }
        recent.append(conversation)
        conversation.look()
        sees(conversation)
    }

    public func leaves(_ conversation: Conversation) {
        conversation.viewers -= 1
        sees(conversation)
        conversation.closeIfIdle()
        let left = recent.filter { $0.viewers == 0 && $0.stage != .open && $0.stage != .opening }
        for old in left.dropLast(Desk.mostKept) {
            recent.removeAll { $0 === old }
            if let id = old.session { conversations[id] = nil }
        }
    }

    private func sees(_ conversation: Conversation) {
        guard let id = conversation.session else { return }
        seen[id] = .now
        regroupSoon()
    }

    func opened(_ conversation: Conversation, as opened: Servo.OpenedSession) {
        if conversation.session == nil {
            fresh = fresh.filter { $0.value !== conversation }
            takes(opened.id)
            conversation.moves(to: opened.id, cwd: nil)
            conversation.forgetMove()
        }
        conversations[opened.id] = conversation
    }

    func moved(_ conversation: Conversation, from: Servo.SessionId?, to: Servo.SessionId) {
        if let from, conversations[from] === conversation { conversations[from] = nil }
        conversations[to] = conversation
        if let from, own.sessions.contains(from.rawValue) { takes(to) }
    }

    /// Its turn is over.
    func isDone(_ conversation: Conversation) { conversation.closeIfIdle() }

    private func open(as handle: String) -> Conversation? {
        conversations.values.first { $0.handle == handle }
    }

    // MARK: Quitting

    /// The names of the sessions that work and that only this app shows.
    public var working: [(id: Servo.SessionId, name: String)] {
        rows.values.compactMap { row in
            guard let now = row.running, now.state != .idle else { return nil }
            let isOpenHere = conversations[row.id]?.handle != nil
            guard isOpenHere || own.lists(row) else { return nil }
            guard now.surfaces <= (isOpenHere ? 1 : 0) else { return nil }
            return (row.id, row.title ?? "New session")
        }
        .sorted { $0.name < $1.name }
    }

    /// Stop these sessions, and wait until Servo has.
    public func stop(_ ids: [Servo.SessionId]) async {
        await withTaskGroup { group in
            for id in ids {
                group.addTask { _ = try? await self.server.call(Servo.StopSession(id: id)) }
            }
        }
    }
}

extension Desk: ServerListener {
    public func isReady(_ server: Server, _ welcome: Servo.Welcome) {
        list()
        readSettings()
        for conversation in recent where conversation.viewers > 0 { conversation.look() }
        // What was on its way is sent again, in the same words and once.
        for conversation in recent { conversation.pump() }
    }

    public func lost(_ server: Server) {
        listing?.cancel()
        for conversation in recent { conversation.wasLost() }
    }

    public func told(_ server: Server, _ notification: Servo.Notification) {
        switch notification {
        case .session(let handle, let said): open(as: handle)?.told(said)
        case .sessionsChanged(let change): changed(change)
        case .sessionsMoved(let moved): open(as: moved.handle)?.wasMoved(moved)
        case .sessionsEnded(let ended): open(as: ended.handle)?.hasEnded(ended)
        case .workspacesChanged:
            server.call(Servo.ListWorkspaces()) { [weak self] answer in
                guard let self, let spaces = try? answer.get() else { return }
                workspaces = spaces.workspaces
                regroup()
            }
        // The app asks for none of the others yet.
        default: break
        }
    }

    public func asked(
        _ server: Server, id: UInt64, handle: String, _ question: Servo.SessionQuestion
    ) {
        // Only a slash command asks these, and this app runs none yet.
        server.refuse("This app cannot show that yet", to: id)
    }
}
