import Foundation
import Observation
import ServoProtocol

/// One session as the app shows it, or one that has not begun.
@MainActor @Observable public final class Conversation: Identifiable {
    public enum Stage: Equatable {
        /// Nothing of it is stored yet. The first message starts it.
        case new
        /// Read from its log. Nothing runs for it.
        case stored
        case opening
        case open
        /// Servo asks for something first, and the app has shown what.
        case needs(Servo.Need)
        /// Its host is gone without a word.
        case crashed(Problem?)
    }

    /// What a message sent during a turn does.
    public enum Way: Sendable {
        case steer, queue

        public var other: Way { self == .steer ? .queue : .steer }
    }

    struct Letter {
        var id: Servo.QueueId
        var text: String
        var way: Way
    }

    public nonisolated let id = UUID()
    @ObservationIgnored unowned let desk: Desk

    // What it is.
    public internal(set) var session: Servo.SessionId?
    public internal(set) var cwd: String
    /// The project it belongs to.
    public internal(set) var root: String
    public internal(set) var title: String?
    public internal(set) var branch: String?
    public internal(set) var stage: Stage
    /// Something the owner should know, above the field until they close it.
    public var notice: Problem?

    // What it says.
    @ObservationIgnored public let transcript = Transcript()
    /// Whether the blocks are there. It is empty until then.
    public private(set) var isLoaded = false
    public private(set) var isLoadingOlder = false
    public private(set) var hasBlocks = false
    /// What waits for the owner, the oldest first.
    public private(set) var asks: [Ask] = []
    public private(set) var queue: [Servo.QueuedInput] = []
    public private(set) var unsent: [Servo.UnsentInput] = []

    /// The newest turn, when it failed and nothing has happened since.
    public private(set) var failed: Failed?

    // How it stands.
    public private(set) var activity: Servo.ActivityState?
    public private(set) var model: Servo.ModelState?
    /// `provider/model` of a stored session, until it is open and says so itself.
    @ObservationIgnored private var storedModel: String?
    public var modelName: String? { model?.name ?? storedModel }
    public private(set) var mode: Servo.PermissionMode?
    public private(set) var context: Servo.ContextUse?
    public private(set) var spending: Servo.SpendingTotals?
    /// What a message does during a turn when nothing else is said.
    public private(set) var usualWay = Way.steer
    /// What the first message starts it with, as far as the owner chose.
    public private(set) var chosen: (model: String?, effort: String?, mode: Servo.PermissionMode?) =
        (nil, nil, nil)

    /// What stands in its field.
    public var draft: String {
        didSet { if draft != oldValue { desk.drafts.keep(draft, for: draftKey) } }
    }

    @ObservationIgnored var handle: String?
    @ObservationIgnored private var opening: Task<String, any Error>?
    @ObservationIgnored private var outbox: [Letter] = []
    @ObservationIgnored private var sending: Task<Void, Never>?
    @ObservationIgnored private var hasView = false
    /// A turn that failed is being tried again.
    @ObservationIgnored private var isTrying = false
    @ObservationIgnored private var movedFrom: Servo.SessionId?
    @ObservationIgnored private var lastAsked = ContinuousClock.now - .seconds(60)
    @ObservationIgnored private var asksLater: Task<Void, Never>?
    /// How many windows show it.
    @ObservationIgnored var viewers = 0

    private var server: Server { desk.server }

    init(_ row: Servo.SessionRow, on desk: Desk) {
        self.desk = desk
        session = row.id
        cwd = row.cwd
        root = row.root ?? row.cwd
        title = row.title
        branch = row.branch
        storedModel = "\(row.provider)/\(row.model)"
        stage = .stored
        draft = desk.drafts.of(row.id.rawValue)
    }

    init(newIn root: String, on desk: Desk) {
        self.desk = desk
        cwd = root
        self.root = root
        stage = .new
        draft = desk.drafts.of(Drafts.new(in: root))
    }

    var draftKey: String { session?.rawValue ?? Drafts.new(in: root) }

    public var isWorking: Bool { activity?.phase == .working }
    /// When the turn that runs began.
    public var turnBegan: Date? {
        guard isWorking, let at = activity?.turnStartedAtMs else { return nil }
        return Date(timeIntervalSince1970: Double(at) / 1000)
    }
    public var isNew: Bool { stage == .new }

    /// What a turn cost, when a price is known.
    public func cost(of turn: Servo.TurnEndBlock) -> UInt64? {
        guard let costs = spending?.messages else { return nil }
        let known = turn.messages.compactMap { costs[$0.rawValue] }
        return known.isEmpty ? nil : known.reduce(0, +)
    }

    // MARK: Looking

    /// Bring what is shown up to date. It starts no host.
    func look() {
        switch stage {
        case .new, .opening, .open, .needs, .crashed: return
        case .stored: break
        }
        guard let session else { return }
        if desk.isRunning(session) {
            Task { _ = try? await open() }
            return
        }
        server.call(Servo.ReadSession(id: session)) { [weak self] answer in
            guard let self, stage == .stored else { return }
            switch answer {
            case .success(let page): show(page.blocks, older: page.older)
            case .failure(let problem): fail(problem)
            }
        }
    }

    private func show(_ blocks: [Servo.Block], older: Bool) {
        transcript.show(blocks, older: older)
        isLoaded = true
        changed()
    }

    private func changed() {
        findFailure()
        if hasBlocks == transcript.isEmpty { hasBlocks = !transcript.isEmpty }
        let asks = transcript.waiting.compactMap { Ask($0, ran: transcript.command) }
        if asks != self.asks { self.asks = asks }
    }

    /// Find out whether the newest turn failed.
    private func findFailure() {
        var failed: Failed?
        if !isWorking, !isTrying {
            failed =
                transcript.lastBlock { block -> Failed?? in
                    switch block.content {
                    case .turnEnd, .note, .warning, .hook: nil
                    case .failure(let it): .some(Failed(it, block))
                    default: .some(nil)
                    }
                } ?? nil
        }
        if failed != self.failed { self.failed = failed }
    }

    /// Load the blocks before the first one.
    public func loadOlder() {
        guard transcript.hasOlder, !isLoadingOlder, let first = transcript.oldest else { return }
        isLoadingOlder = true
        let got: @MainActor (Result<Servo.BlockPage, Problem>) -> Void = { [weak self] answer in
            guard let self else { return }
            isLoadingOlder = false
            // Another page may have come instead, after the session was opened.
            guard case .success(let page) = answer, transcript.oldest == first else { return }
            transcript.put(older: page.blocks, hasMore: page.older)
        }
        if let handle, hasView {
            server.call(Servo.ReadBlocks(before: first), in: handle, then: got)
        } else if let session {
            server.call(Servo.ReadSession(before: first, id: session), then: got)
        } else {
            isLoadingOlder = false
        }
    }

    private func fail(_ problem: Problem) {
        // It is opened again by itself.
        if problem.code != Problem.gone.code { notice = problem }
    }

    // MARK: Opening

    /// The handle of the session, which is opened when it is not.
    @discardableResult
    func open(answers: Servo.Answers? = nil) async throws -> String {
        if let handle, hasView { return handle }
        if let opening { return try await opening.value }
        let task = Task { try await reallyOpen(answers) }
        opening = task
        defer { opening = nil }
        return try await task.value
    }

    private func reallyOpen(_ answers: Servo.Answers?) async throws -> String {
        let before = stage
        stage = .opening
        do {
            let what = Servo.OpenSession(answers: answers, content: opened())
            let opening = try await withCheckedThrowingContinuation {
                (next: CheckedContinuation<Servo.Opening, any Error>) in
                server.call(what) { [weak self] answer in
                    // What the session says right after this has to find its way here.
                    if let self, case .success(.opened(let opened)) = answer {
                        handle = opened.handle
                        desk.opened(self, as: opened)
                    }
                    next.resume(with: answer.mapError { $0 as any Error })
                }
            }
            switch opening {
            case .opened(let opened):
                for warning in opened.warnings.prefix(1) {
                    notice = Problem(warning.message, hint: warning.hint)
                }
                if before == .new || !hasBlocks { try await place(in: opened.handle) }
                try await view(in: opened.handle)
                stage = .open
                return opened.handle
            case .needs(let need):
                stage = .needs(need)
                throw Problem("Servo needs an answer first", code: "needs")
            case .newer:
                throw Problem("This Servo is newer than the app", hint: "Update the app.")
            }
        } catch {
            if case .needs = stage { throw error }
            handle = nil
            stage = session == nil ? .new : .stored
            throw error
        }
    }

    private func opened() -> Servo.OpenSession.Content {
        if let session { return .id(session) }
        return .new(
            Servo.StartSession(
                cwd: cwd, effort: chosen.effort.map(Servo.ReasoningEffort.init(rawValue:)),
                mode: chosen.mode, model: chosen.model))
    }

    /// Ask where a new session works, which can move it into a worktree.
    private func place(in handle: String) async throws {
        let settled = try await server.call(Servo.Place(), in: handle)
        if let moved = settled.moved {
            moves(to: moved.sessionId, cwd: moved.cwd)
            for warning in moved.warnings.prefix(1) {
                notice = Problem(warning.message, hint: warning.hint)
            }
        }
        if let movedFrom {
            // What the message names was typed in the folder it had before.
            _ = try? await server.call(Servo.Place(from: movedFrom), in: handle)
            self.movedFrom = nil
        }
    }

    private func view(in handle: String) async throws {
        try await withCheckedThrowingContinuation {
            (next: CheckedContinuation<Void, any Error>) in
            // What is told after the answer applies to it, so it is taken at once.
            server.call(Servo.ViewOpen(), in: handle) { [weak self] answer in
                if let self, case .success(let moment) = answer, self.handle == handle {
                    hasView = true
                    queue = moment.queue
                    unsent = moment.unsent
                    show(moment.blocks, older: moment.older)
                    refresh()
                }
                next.resume(with: answer.map { _ in }.mapError { $0 as any Error })
            }
        }
    }

    /// Answer what Servo asked before it opens the session.
    public func answer(trust digest: String, accept: Bool) {
        again(with: Servo.Answers(trust: Servo.TrustAnswer(accept: accept, digest: digest)))
    }

    public func stopOld() { again(with: Servo.Answers(stopOld: true)) }

    /// Open it once more, such as after its host crashed or a provider was added.
    public func openAgain() { again(with: nil) }

    /// Leave the question alone. What waited to be sent goes back to the field.
    public func dismissNeed() {
        stage = session == nil ? .new : .stored
        giveBack()
    }

    private func again(with answers: Servo.Answers?) {
        Task {
            do {
                try await open(answers: answers)
                pump()
            } catch {
                if case .needs = stage { return }
                giveBack()
                fail(Problem(of: error))
            }
        }
    }

    func moves(to id: Servo.SessionId, cwd: String?) {
        guard id != session else { return }
        movedFrom = session
        let key = draftKey
        desk.moved(self, from: session, to: id)
        session = id
        if let cwd { self.cwd = cwd }
        desk.drafts.move(key, to: draftKey)
    }

    /// It had no session before, so nothing was typed elsewhere.
    func forgetMove() { movedFrom = nil }

    /// Servo said that the session goes on elsewhere. Its view has to be opened there.
    func wasMoved(_ moved: Servo.SessionMoved) {
        let wasViewed = hasView
        moves(to: moved.id, cwd: moved.cwd)
        guard wasViewed, let handle else { return }
        Task { try? await view(in: handle) }
    }

    func hasEnded(_ ended: Servo.SessionEnded) {
        close()
        let problem = ended.problem.map { Problem($0.message, hint: $0.hint) }
        if ended.how == .crashed {
            stage = .crashed(problem)
        } else {
            if let problem { notice = problem }
            stage = .stored
        }
    }

    /// `servo rpc` is gone, and the host goes on.
    func wasLost() {
        close()
        if stage == .open || stage == .opening { stage = session == nil ? .new : .stored }
    }

    private func close() {
        handle = nil
        hasView = false
        activity = nil
        asks = []
        queue = []
    }

    /// Close it when nobody looks and nothing goes on. What it said stays.
    func closeIfIdle() {
        guard viewers == 0, stage == .open, let handle, !isWorking, asks.isEmpty, outbox.isEmpty,
            queue.isEmpty
        else { return }
        close()
        stage = .stored
        server.call(Servo.CloseSession(handle: handle)) { _ in }
    }

    /// Whether a second look could find more than is shown.
    var isStale: Bool { stage == .stored }

    // MARK: Hearing

    func told(_ said: Servo.SessionNotification) {
        switch said {
        case .viewBlock(let block):
            transcript.put(block)
            changed()
            if block.state == .done { refresh(after: block) }
        case .viewText(let text): transcript.grow(text)
        case .viewRemoved(let gone):
            transcript.remove(gone.id)
            changed()
        case .viewQueue(let waiting):
            queue = waiting.queue
            unsent = waiting.unsent
        case .state(let state): stands(state)
        case .uiWarn(let warning):
            notice = Problem(warning.message, hint: warning.hint.isEmpty ? nil : warning.hint)
        default: break
        }
    }

    private func stands(_ state: Servo.State) {
        if let session = state.session {
            title = session.title ?? title
            branch = session.branch
            if let cwd = session.cwd { self.cwd = cwd }
        }
        if let activity = state.activity {
            let was = isWorking
            self.activity = activity
            if was != isWorking { findFailure() }
            if was, !isWorking {
                refresh()
                desk.isDone(self)
            }
        }
        if let model = state.model { self.model = model }
        if let permissions = state.permissions { mode = permissions.mode }
        if let display = state.display {
            usualWay = display.submitWhileRunning == .queue ? .queue : .steer
        }
    }

    /// Ask what it cost and how full the context is, at most every two seconds.
    private func refresh(after block: Servo.Block? = nil) {
        if let block {
            switch block.content {
            case .reply, .command, .turnEnd, .agent, .note: break
            default: return
            }
        }
        guard asksLater == nil else { return }
        let wait = max(.zero, .seconds(2) - (ContinuousClock.now - lastAsked))
        asksLater = Task { [weak self] in
            try? await Task.sleep(for: wait)
            guard let self else { return }
            asksLater = nil
            lastAsked = .now
            guard let handle else { return }
            server.call(Servo.ReadSpendingTotals(), in: handle) { [weak self] answer in
                if let self, let totals = try? answer.get().totals { spending = totals }
            }
            server.call(Servo.ReadContextUse(), in: handle) { [weak self] answer in
                if let self, let use = try? answer.get() { context = use }
            }
        }
    }

    // MARK: Saying

    /// Send what is in the field. During a turn, `way` says what becomes of it.
    public func send(_ way: Way? = nil) {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        if let problem = Self.refusal(of: text) {
            notice = problem
            return
        }
        draft = ""
        if let session { desk.takes(session) }
        // Servo takes a message with an ID it has seen as the same one, so a message that is sent
        // again after a crash is not there twice.
        let id = Servo.QueueId(rawValue: "mac-\(UUID().uuidString)")
        outbox.append(Letter(id: id, text: text, way: way ?? usualWay))
        pump()
    }

    /// Why a line that a terminal runs itself is not sent. The model would get it as a message.
    nonisolated static func refusal(of text: String) -> Problem? {
        let word = text.prefix { !$0.isWhitespace }
        if text.hasPrefix("!"), text.count > 1 {
            return Problem(
                "The app can't run `!` lines yet",
                hint: "Run it in a terminal, or begin with another word to send it as a message.")
        }
        // The path of a file has another slash or a dot.
        let name = word.dropFirst()
        guard word.hasPrefix("/"), name.first?.isLetter == true,
            name.allSatisfy({ $0.isLetter || $0.isNumber || "-_:".contains($0) })
        else { return nil }
        return Problem(
            "The app can't run \(word) yet",
            hint: "Use it in a terminal, or begin with another word to send it as a message.")
    }

    /// Do what the owner chose about the turn that failed.
    public func take(_ remedy: Failed.Remedy) {
        guard failed != nil, !isTrying else { return }
        isTrying = true
        findFailure()
        Task {
            defer {
                isTrying = false
                findFailure()
            }
            do {
                let handle = try await open()
                if remedy == .compact {
                    _ = try await server.call(Servo.RunSlash(name: "compact"), in: handle)
                }
                _ = try await server.call(Servo.RetryTurn(), in: handle)
            } catch {
                if case .needs = stage { return }
                fail(Problem(of: error))
            }
        }
    }

    /// Whether something the owner sent has not reached Servo.
    public var isSending: Bool { sending != nil }

    func pump() {
        guard sending == nil, !outbox.isEmpty else { return }
        sending = Task {
            defer { sending = nil }
            while let letter = outbox.first {
                do {
                    let handle = try await open()
                    if isWorking, letter.way == .steer {
                        let input = Servo.SteerInput(sendId: letter.id, text: letter.text)
                        _ = try await server.call(input, in: handle)
                    } else {
                        let input = Servo.SendInput(sendId: letter.id, text: letter.text)
                        _ = try await server.call(input, in: handle)
                    }
                    outbox.removeFirst()
                } catch let problem as Problem {
                    // It is sent once Servo is there again, or once the owner has answered.
                    if problem.code == Problem.gone.code || problem.code == "needs" { return }
                    giveBack()
                    fail(problem)
                } catch { return }
            }
        }
    }

    /// Put what was not sent back into the field.
    private func giveBack() {
        let texts = outbox.map(\.text) + (draft.isEmpty ? [] : [draft])
        outbox = []
        draft = texts.joined(separator: "\n\n")
    }

    /// Stop the turn.
    public func stop() {
        guard let handle, isWorking else { return }
        server.call(Servo.Interrupt(), in: handle) { [weak self] in self?.heard($0) }
    }

    private func heard<Reply>(_ answer: Result<Reply, Problem>) {
        if case .failure(let problem) = answer { fail(problem) }
    }

    /// Take a waiting message back into the field.
    public func take(_ id: Servo.QueueId) {
        guard let handle else { return }
        server.call(Servo.TakeQueued(queueId: id), in: handle) { [weak self] answer in
            guard let self else { return }
            switch answer {
            case .success(let taken):
                draft = draft.isEmpty ? taken.text : taken.text + "\n\n" + draft
            case .failure(let problem): fail(problem)
            }
        }
    }

    public func drop(_ id: Servo.QueueId) {
        guard let handle else { return }
        server.call(Servo.DropQueued(queueId: id), in: handle) { [weak self] in self?.heard($0) }
    }

    /// Send a message that an interrupted turn left behind.
    public func sendUnsent(_ id: Servo.QueueId) {
        guard let handle else { return }
        server.call(Servo.SendUnsent(queueId: id), in: handle) { [weak self] in self?.heard($0) }
    }

    // MARK: Answering

    /// Give the answer of a card. The card goes when Servo says that it is answered.
    ///
    /// - Parameter globs: What the owner wrote in place of the globs of its rules, in their order.
    public func answer(_ ask: Ask, with choice: Ask.Choice, globs: [String]? = nil) {
        give(globs.map { ask.answer(of: choice, globs: $0) } ?? choice.answer)
    }

    /// Why `rule` can't be `glob`, or nothing when that covers what the card asks about.
    public func objection(to glob: String, for rule: Ask.Rule) async -> String? {
        let glob = Ask.Rule.trimmed(glob)
        if glob.isEmpty { return "Write what to allow" }
        if glob.unicodeScalars.contains(where: Seen.isHidden) {
            return "It has a character that can't be seen"
        }
        guard let handle else { return "Servo is starting again" }
        do {
            for item in rule.items {
                let question = Servo.CheckGlob(
                    glob: glob, item: item, permissionId: rule.permission)
                let check = try await server.call(question, in: handle)
                if let problem = check.problem { return Seen.spelled(problem).capitalizedFirst }
                if !check.covers { return "Doesn't cover this command" }
            }
            return nil
        } catch {
            return Problem(of: error).message
        }
    }

    /// Answer in the owner's own words, which come back to the field when Servo does not take them.
    public func reply(to question: Ask.Question, _ text: String) {
        guard let handle else { return }
        draft = ""
        let reply: Servo.QuestionReply =
            question.choices.isEmpty
            ? .answered(text) : .answeredChoices(.init(choices: [], context: text))
        let answer = Servo.Answer.questionId(.init(questionId: question.id, reply: reply))
        server.call(answer, in: handle) { [weak self] result in
            guard let self, case .failure(let problem) = result else { return }
            draft = draft.isEmpty ? text : text + "\n\n" + draft
            fail(problem)
        }
    }

    public func reply(to question: Ask.Question, choices: [String], context: String? = nil) {
        let reply = Servo.QuestionReply.answeredChoices(.init(choices: choices, context: context))
        give(.questionId(.init(questionId: question.id, reply: reply)))
    }

    public func decline(_ question: Ask.Question) {
        give(.questionId(.init(questionId: question.id, reply: .declined)))
    }

    private func give(_ answer: Servo.Answer) {
        guard let handle else { return }
        server.call(answer, in: handle) { [weak self] result in
            // Somebody else was first, and the card says so by going.
            guard case .failure(let problem) = result, problem.code != "invalid" else { return }
            self?.fail(problem)
        }
    }

    // MARK: Model, effort, and mode

    public func set(model: String, effort: String?) {
        if isNew {
            chosen.model = model
            chosen.effort = effort
            return
        }
        change(.model(model))
        if let effort { change(.effort(effort)) }
    }

    public func set(effort: String?) {
        if isNew { chosen.effort = effort } else { change(.effort(effort)) }
    }

    public func set(mode: Servo.PermissionMode) {
        if isNew { chosen.mode = mode } else { change(.mode(mode)) }
    }

    private func change(_ what: Servo.Set) {
        Task {
            do {
                let handle = try await open()
                _ = try await server.call(what, in: handle)
            } catch {
                fail(Problem(of: error))
            }
        }
    }

    /// The models that this session could ask.
    public func offers() async throws -> Servo.ModelOffers {
        if let handle, hasView {
            return try await server.call(Servo.ReadModels(), in: handle)
        }
        return try await server.call(Servo.ListModels(cwd: cwd))
    }

    /// Work in another project, before the first message.
    public func choose(root: String) {
        guard isNew, root != self.root else { return }
        let text = draft
        desk.drafts.keep("", for: draftKey)
        self.root = root
        cwd = root
        draft = text.isEmpty ? desk.drafts.of(draftKey) : text
        desk.drafts.keep(draft, for: draftKey)
        chosen = (nil, nil, nil)
    }
}

extension Transcript {
    /// The command that `call` ran.
    func command(_ call: Servo.CallId) -> Servo.CommandBlock? {
        lastBlock {
            if case .command(let it) = $0.content, it.callId == call { it } else { nil }
        }
    }
}
