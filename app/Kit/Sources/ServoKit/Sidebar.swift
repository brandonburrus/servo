import Foundation
import ServoProtocol

/// What the sidebar shows: the sessions that wait for the owner, and the others of each workspace.
public enum Sidebar {
    /// What a session has to say for itself, at the right of its row.
    public enum Mark: Equatable, Sendable {
        case needsYou, working, finished, failed
    }

    public struct Item: Identifiable, Equatable, Sendable {
        public var id: Servo.SessionId
        public var name: String
        public var mark: Mark?
        /// What it asks, while it needs the owner.
        public var line: String?
        public var used: Date
        /// Since when it is as it is, while it runs.
        var since: Date?
        /// The project it belongs to.
        public var root = ""
    }

    public struct Group: Identifiable, Equatable, Sendable {
        /// The project's root.
        public var id: String
        public var name: String
        public var isMissing: Bool
        public var items: [Item]
        /// How many more there are than ``items`` has.
        public var more: Int
        /// How many of its sessions are not here, because they wait for the owner.
        public var waiting: Int
        /// How many a terminal has that are not shown.
        public var inTerminal = 0
    }

    public struct Lists: Equatable, Sendable {
        /// The sessions that wait for the owner, whichever workspace they are of, the one that
        /// waits longest first.
        public var waiting: [Item] = []
        public var groups: [Group] = []
    }

    /// How many sessions of a workspace are shown before the owner asks for the rest.
    static let shown = 10

    /// The groups, those used last first, and what waits.
    ///
    /// - Parameters:
    ///   - seen: When the owner last had each session in view.
    ///   - whole: The workspaces whose sessions are all shown.
    ///   - held: The sessions that waited when the pointer came. No other row goes there or leaves.
    static func lists(
        _ rows: some Collection<Servo.SessionRow>, workspaces: [Servo.Workspace],
        seen: [Servo.SessionId: Date], inView: Set<Servo.SessionId> = [], whole: Set<String> = [],
        held: Set<Servo.SessionId>? = nil
    ) -> Lists {
        // An agent's session is part of the one that started it.
        let own = rows.filter { $0.parentId == nil && $0.depth == 0 && !$0.archived }
        let byRoot = Dictionary(grouping: own) { $0.root ?? $0.cwd }
        let named = Dictionary(workspaces.map { ($0.root, $0) }) { first, _ in first }
        let roots = Set(byRoot.keys).union(named.keys)
        func waits(_ item: Item) -> Bool { held?.contains(item.id) ?? (item.mark == .needsYou) }
        var waiting: [Item] = []
        let groups = roots.map { root -> (Group, Date) in
            let all = (byRoot[root] ?? []).map { item($0, seen: seen, inView: inView, root: root) }
                .sorted { ($0.used, $0.id.rawValue) > ($1.used, $1.id.rawValue) }
            let items = all.filter { !waits($0) }
            waiting += all.filter(waits)
            let shown = whole.contains(root) ? items : first(of: items)
            let name = named[root]?.name ?? URL(filePath: root).lastPathComponent
            let group = Group(
                id: root, name: name, isMissing: named[root]?.missing ?? false, items: shown,
                more: items.count - shown.count,
                waiting: all.count - items.count)
            return (group, all.first?.used ?? .distantPast)
        }
        waiting.sort {
            ($0.since ?? $0.used, $0.id.rawValue) < ($1.since ?? $1.used, $1.id.rawValue)
        }
        return Lists(
            waiting: waiting,
            groups: groups.sorted { ($0.1, $1.0.id) > ($1.1, $0.0.id) }.map(\.0))
    }

    /// The latest ones, with those that work or need the owner always among them.
    private static func first(of items: [Item]) -> [Item] {
        guard items.count > shown else { return items }
        let busy = items.filter { $0.mark == .needsYou || $0.mark == .working }.map(\.id)
        var room = max(shown - busy.count, 0)
        return items.filter {
            if busy.contains($0.id) { return true }
            guard room > 0 else { return false }
            room -= 1
            return true
        }
    }

    private static func item(
        _ row: Servo.SessionRow, seen: [Servo.SessionId: Date], inView: Set<Servo.SessionId>,
        root: String
    ) -> Item {
        let used = date(row.updatedAt) ?? .distantPast
        var item = Item(id: row.id, name: row.title ?? "New session", used: used, root: root)
        guard let now = row.running else { return item }
        item.since = date(now.since)
        item.used = max(used, item.since ?? used)
        switch now.state {
        case .needsYou:
            item.mark = .needsYou
            item.line = now.line ?? now.event?.line
        case .working: item.mark = .working
        case .idle, .newer:
            // It is news until the owner has looked.
            guard let event = now.event, let at = date(event.at), !inView.contains(row.id),
                at > seen[row.id] ?? .distantPast
            else { break }
            switch event.kind {
            case .finished: item.mark = .finished
            case .error: item.mark = .failed
            case .needsYou, .newer: break
            }
        }
        return item
    }

    /// `new` in the order that `shown` has, with what is new at the end of its place.
    ///
    /// Nothing moves under the pointer.
    static func held(_ new: Lists, as shown: Lists) -> Lists {
        func ordered<Element: Identifiable>(_ new: [Element], as old: [Element]) -> [Element] {
            let byId = Dictionary(new.map { ($0.id, $0) }) { first, _ in first }
            let known = Set(old.map(\.id))
            return old.compactMap { byId[$0.id] } + new.filter { !known.contains($0.id) }
        }
        let before = Dictionary(shown.groups.map { ($0.id, $0.items) }) { first, _ in first }
        let groups = ordered(new.groups, as: shown.groups).map { group in
            var group = group
            group.items = ordered(group.items, as: before[group.id] ?? [])
            return group
        }
        return Lists(waiting: ordered(new.waiting, as: shown.waiting), groups: groups)
    }

    /// A time as Servo writes it.
    public static func date(_ text: String) -> Date? {
        if let date = try? Date(text, strategy: withFraction) { return date }
        return try? Date(text, strategy: .iso8601)
    }

    private static let withFraction = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
}
