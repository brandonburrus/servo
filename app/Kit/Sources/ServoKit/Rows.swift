import ServoProtocol

/// One row of the conversation's list.
public struct Row: Identifiable, Equatable, Sendable {
    public struct ID: Hashable, Sendable {
        /// Where the block stands, or the first block of a fold.
        public var order: UInt64
        /// Whether it stands for finished work, which can be a single block.
        public var isFold: Bool
    }

    public enum Content: Sendable {
        case block(Servo.Block, isOpen: Bool, isInside: Bool)
        case fold(Fold)
    }

    public var id: ID
    /// Changes with everything that is drawn.
    public var revision: Int
    public var content: Content
    /// What a thought that goes on is at.
    public var line: String?

    public static func == (one: Self, other: Self) -> Bool {
        one.id == other.id && one.revision == other.revision
    }
}

/// Finished work next to each other, on one line until it is opened.
public struct Fold: Equatable, Sendable {
    public var line: String
    /// The same, one by one.
    public var parts: [Words.Part] = []
    /// How long all of it took, when that is known.
    public var tookMs: UInt64?
    public var isOpen: Bool
}

/// How much of a conversation shows, which the owner sets under `app` in the config.
public struct Detail: Equatable, Sendable {
    /// How much of a command shows by itself.
    public var commands = Servo.CommandLevel.command
    /// Whether finished work next to each other is one line.
    public var folds = true

    public init() {}

    init(_ settings: Servo.AppSettings) {
        commands = settings.bashVerbosity
        folds = settings.transcriptVerbosity != .full
    }
}

/// A block as the app holds it.
struct Held {
    var block: Servo.Block
    var revision: Int
    /// How many characters at its end are not shown yet.
    var behind = 0
    /// What a thought that goes on is at.
    var line: String?

    /// The block as it is shown.
    var shown: Servo.Block {
        guard behind > 0, case .reply(var it) = block.content else { return block }
        it.markdown.removeLast(min(behind, it.markdown.count))
        var shown = block
        shown.content = .reply(it)
        return shown
    }
}

extension Servo.BlockId {
    /// `<seq>.<place>` as the number that ``Servo/Block/order`` has.
    var order: UInt64? {
        let parts = rawValue.split(separator: ".")
        guard parts.count == 2, let seq = UInt64(parts[0]), let place = UInt64(parts[1]) else {
            return nil
        }
        return seq * 4096 + place
    }
}

extension Servo.Block {
    /// Whether it waits for the owner, who answers it on a card.
    var waits: Bool {
        guard state == .live else { return false }
        return switch content {
        case .question(let it): it.outcome == nil
        case .permission(let it): it.answer == nil
        case .sandbox(let it): it.answer == nil
        case .grant(let it): it.answer == nil
        default: false
        }
    }

    /// Whether the conversation has a row for it.
    var isShown: Bool {
        if waits { return false }
        return switch content {
        // A reply that only calls commands has no words.
        case .reply(let it): !it.markdown.allSatisfy(\.isWhitespace) || it.cut != nil
        case .thought(let it):
            state == .live || it.tookMs != nil || !it.markdown.allSatisfy(\.isWhitespace)
        default: true
        }
    }

    /// Whether it goes into the line of the work around it.
    var isFolded: Bool {
        if state == .live { return false }
        // The command that was allowed is there itself.
        return switch content {
        case .permission(let it): it.answer != nil && it.answer != .deny
        case .sandbox(let it): it.answer != nil && it.answer != .deny
        case .grant(let it): it.answer != nil && it.answer != .deny
        default: folds
        }
    }

    var tookMs: UInt64? {
        switch content {
        case .thought(let it): it.tookMs
        case .command(let it), .shell(let it): it.tookMs
        case .agent(let it): it.tookMs
        default: nil
        }
    }

    /// What it is, when it is work.
    public var kind: Words.Kind? {
        if let counts, let first = Words.parts(counts).first { return first.kind }
        return switch content {
        case .thought: .thought
        case .command(let it): it.ran == .job ? .job : .command
        case .shell: .command
        case .agent: .agent
        case .skill: .skill
        case .question: .question
        case .hook: .hook
        default: nil
        }
    }

    /// Whether a click has anything more to show of it.
    public var opens: Bool {
        switch content {
        case .command, .shell: true
        case .thought(let it): !it.markdown.allSatisfy(\.isWhitespace)
        case .agent(let it): !it.markdown.allSatisfy(\.isWhitespace)
        case .hook: true
        case .outside: true
        default: false
        }
    }
}

extension Servo.Counts {
    static func + (one: Self, other: Self) -> Self {
        var sum = one
        sum.thoughtMs += other.thoughtMs
        sum.commands += other.commands
        sum.jobs += other.jobs
        sum.questions += other.questions
        sum.skills += other.skills
        sum.mcpCalls += other.mcpCalls
        sum.agentsStarted += other.agentsStarted
        sum.agentsFinished += other.agentsFinished
        if let more = other.memories { sum.memories = (sum.memories ?? .init()) + more }
        return sum
    }
}

extension Servo.MemoryCounts {
    static func + (one: Self, other: Self) -> Self {
        Self(
            askedToChange: one.askedToChange + other.askedToChange,
            askedToRemove: one.askedToRemove + other.askedToRemove,
            askedToSave: one.askedToSave + other.askedToSave,
            changed: one.changed + other.changed, loaded: one.loaded + other.loaded,
            removed: one.removed + other.removed, saved: one.saved + other.saved)
    }
}

enum Rows {
    /// The rows for `blocks`, oldest first. `open` has what the owner opened.
    static func of(
        _ blocks: [Held], open: Set<Row.ID>, _ commands: Pace.Commands = .init(),
        _ detail: Detail = .init()
    ) -> [Row] {
        var rows: [Row] = []
        rows.reserveCapacity(blocks.count)
        var run: [Held] = []
        for held in blocks where held.block.isShown {
            if commands.waiting.contains(held.block.order) { continue }
            if held.block.isFolded, !detail.folds {
                // The command that was allowed is there itself.
                if held.block.folds { rows.append(row(held, open, detail, isInside: false)) }
                continue
            }
            if held.block.isFolded, held.block.order != commands.shown {
                run.append(held)
                continue
            }
            close(&run, into: &rows, open, detail)
            rows.append(row(held, open, detail, isInside: false))
        }
        close(&run, into: &rows, open, detail)
        return rows
    }

    static func row(_ held: Held, _ open: Set<Row.ID>, _ detail: Detail, isInside: Bool)
        -> Row
    {
        let id = Row.ID(order: held.block.order, isFold: false)
        var isOpen = open.contains(id)
        switch held.block.content {
        // Its output is there until it is closed.
        case .command, .shell: if detail.commands == .output { isOpen.toggle() }
        default: break
        }
        return row(held, isOpen: isOpen, isInside: isInside)
    }

    private static func row(_ held: Held, isOpen: Bool, isInside: Bool) -> Row {
        Row(
            id: Row.ID(order: held.block.order, isFold: false),
            revision: held.revision * 4 + (isOpen ? 1 : 0) + (isInside ? 2 : 0),
            content: .block(held.shown, isOpen: isOpen, isInside: isInside), line: held.line)
    }

    private static func close(
        _ run: inout [Held], into rows: inout [Row], _ open: Set<Row.ID>, _ detail: Detail
    ) {
        defer { run.removeAll(keepingCapacity: true) }
        guard let first = run.first else { return }
        // It grows at both ends, so it is open when any of it was opened.
        let isOpen =
            !open.isEmpty
            && run.contains { open.contains(Row.ID(order: $0.block.order, isFold: true)) }
        if run.count == 1 {
            // It is its own line. A line about it that opens to the same line says nothing more.
            var alone = row(first, isOpen: isOpen, isInside: false)
            alone.id = Row.ID(order: first.block.order, isFold: true)
            rows.append(alone)
            return
        }
        let counts = run.reduce(Servo.Counts()) { $0 + ($1.block.counts ?? Servo.Counts()) }
        let told = Words.folded(counts)
        let line = told.isEmpty ? first.block.text : told
        let times = run.compactMap(\.block.tookMs)
        let fold = Fold(
            line: line, parts: Words.parts(counts),
            tookMs: times.isEmpty ? nil : times.reduce(0, +), isOpen: isOpen)
        var revision = Hasher()
        revision.combine(isOpen)
        for held in run { revision.combine(held.revision) }
        rows.append(
            Row(
                id: Row.ID(order: first.block.order, isFold: true), revision: revision.finalize(),
                content: .fold(fold)))
        guard isOpen else { return }
        rows += run.map { row($0, open, detail, isInside: true) }
    }
}
