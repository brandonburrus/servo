import Foundation
import ServoProtocol

/// Something that waits for the owner, as its card shows it.
public struct Ask: Identifiable, Hashable, Sendable {
    public struct Choice: Identifiable, Hashable, Sendable {
        public enum Kind: Sendable { case no, always, session, once }

        public var kind: Kind
        public var name: String
        /// What it lets happen, when its name alone does not say that.
        public var detail: String?
        public var id: Kind { kind }
        var answer: Servo.Answer
    }

    /// What `This session` and `Always` allow from now on.
    public struct Rule: Hashable, Sendable {
        public var pattern: Servo.PermissionPattern
        var permission: Servo.PermissionId
        /// Which parts of the question it is for, counted from 0.
        var items: [Int]

        public var glob: String { pattern.pattern }

        static func trimmed(_ glob: String) -> String {
            glob.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        public var lead: String {
            guard pattern.kind == .file else { return "From now on, allow" }
            return "From now on, allow \(pattern.access == .write ? "writing" : "reading")"
        }
        /// What it covers, in words.
        public var covers: String { covers(glob) }
        public func covers(_ glob: String) -> String {
            if glob.contains(where: "*?[{".contains) {
                return "This covers everything that it matches."
            }
            // Anything may follow the glob of a command.
            return pattern.kind == .file
                ? "This covers only this file."
                : "This covers every command that starts with it."
        }
    }

    /// A question of the model.
    public struct Question: Hashable, Sendable {
        public var id: Servo.QuestionId
        public var choices: [String]
        public var takesSeveral: Bool
        /// Whether what the owner writes in the field is an answer.
        public var takesWords: Bool
        public var allowsBlank: Bool
    }

    /// Where the block that asks stands.
    public var id: UInt64
    /// What the command does, in the words of the model, or the model's question.
    public var title: String
    /// The folder, who asks, and which rule, mode, or reviewer.
    public var reasons: [String]
    /// The whole command, with everything in it visible.
    public var command: String?
    /// What has to be read before anything but the last choice of ``question`` can be taken.
    public var page: String?
    /// What is not as usual about it.
    public var warning: String?
    /// The parts of ``command``, or of ``page``, that deserve a second look, in UTF-8 bytes.
    public var marks: [Range<Int>]
    /// From left to right. `No` is first.
    public var choices: [Choice]
    public var question: Question?
    /// One for each part of ``command`` that raised the question, or none when no answer outlasts it.
    public var rules: [Rule] = []

    init(id: UInt64, title: String) {
        self.id = id
        self.title = title
        reasons = []
        marks = []
        choices = []
    }

    /// The card for `block`. `ran` finds the command that a sandbox question is about.
    init?(_ block: Servo.Block, ran: (Servo.CallId) -> Servo.CommandBlock?) {
        guard block.waits else { return nil }
        switch block.content {
        case .question(let it): self.init(it, id: block.order)
        case .permission(let it):
            self.init(it, id: block.order, call: it.callId.flatMap(ran))
        case .sandbox(let it): self.init(it, id: block.order, call: ran(it.callId))
        case .grant(let it): self.init(it, id: block.order, call: it.callId.flatMap(ran))
        default: return nil
        }
    }

    // MARK: A question

    private init(_ asked: Servo.QuestionBlock, id: UInt64) {
        self.init(id: id, title: Seen.spelled(asked.question))
        if let title = asked.title { reasons = [Seen.spelled(title)] }
        warning = asked.warning.map(Seen.spelled)
        question = Question(
            id: asked.questionId, choices: asked.choices,
            takesSeveral: asked.multiple && asked.page == nil,
            takesWords: asked.page == nil && !asked.onlyChoices
                && (asked.choices.isEmpty || asked.ownWords),
            allowsBlank: asked.allowBlank)
        guard let page = asked.page else { return }
        if let shown = Ask.written(page) {
            self.page = shown.text
            marks = shown.marks
        } else {
            // What it asks for is not all known, so only the choice that changes nothing is left.
            question?.choices = asked.choices.suffix(1)
            reasons.append("This app is too old to show all of it. Answer it in a terminal")
        }
    }

    /// `page` as text, with the lines that deserve a second look marked, or `nil` when it has
    /// something that this version does not know.
    ///
    /// Only Servo's own titles start at the edge, so that no text on the page can pass for one.
    private static func written(_ page: Servo.QuestionPage) -> (
        text: String, marks: [Range<Int>]
    )? {
        var text = [page.path.joined(separator: " › "), page.about]
            .map { Seen.spelled($0).replacing("\n", with: " ") }.joined(separator: "\n")
        var marks: [Range<Int>] = []
        func add(_ line: String, after sign: String = "  ") {
            for part in Seen.spelled(line).split(separator: "\n", omittingEmptySubsequences: false)
            {
                text += "\n\(sign)\(part)"
            }
        }
        for section in page.sections {
            text += "\n\n" + Seen.spelled(section.title).replacing("\n", with: " ")
            for line in section.lines {
                switch line {
                case .field(let it):
                    let start = text.utf8.count + 3
                    add("\(it.name): \(it.value)")
                    if it.warns { marks.append(start..<text.utf8.count) }
                case .text(let it): add(it.text)
                case .note(let it): add(it.text)
                case .added(let it): add(it.text, after: "  + ")
                case .removed(let it): add(it.text, after: "  - ")
                case .unknown, .newer: return nil
                }
            }
        }
        return (text, marks)
    }

    // MARK: A permission

    private init(_ asked: Servo.PermissionBlock, id: UInt64, call: Servo.CommandBlock?) {
        let said = call?.description.map(Seen.spelled)
        self.init(id: id, title: said ?? (asked.rerun ? "Run the command again" : "Run a command"))
        let places = asked.items.compactMap { item -> Range<Int>? in
            guard let start = item.start, let end = item.end, start <= end else { return nil }
            return start..<end
        }
        let shown = Seen.spelled(asked.line, marks: places)
        command = shown.text
        marks = shown.marks
        reasons = Ask.place(asked, call: call)
        if let unreadable = asked.unreadable {
            reasons.append("Servo could not read all of it: \(Seen.spelled(unreadable))")
        }
        for item in asked.items {
            let because = Ask.because(item.cause)
            guard item.kind == .file, let path = item.path else {
                reasons.append(because)
                continue
            }
            let does = item.access == .write ? "writes" : "reads"
            reasons.append("It \(does) \(Seen.spelled(short(path))). \(because)")
        }
        reasons = reasons.uniqued()
        choices = Ask.choices(asked)
        if choices.count > 2 {
            // Each part has a glob, or there would be no more than two choices.
            let globs = Ask.globs(of: asked)
            rules = globs.uniqued().map { glob in
                Rule(
                    pattern: glob, permission: asked.permissionId,
                    items: globs.indices.filter { globs[$0] == glob })
            }
        }
    }

    private static func place(_ asked: Servo.PermissionBlock, call: Servo.CommandBlock?)
        -> [String]
    {
        var place: [String] = []
        if let agent = asked.agent {
            place.append("Agent \(agent.id) (\(Seen.spelled(agent.label)))")
        }
        if let dir = asked.shell?.dir ?? asked.agent?.dir ?? call?.dir {
            place.append("In \(Seen.spelled(short(dir)))")
        }
        if let shell = asked.shell { place.append("In the shell \(Seen.spelled(shell.name))") }
        return place
    }

    private static func choices(_ asked: Servo.PermissionBlock) -> [Choice] {
        func answer(_ answer: Servo.PermissionAnswer) -> Servo.Answer {
            .answer(.init(answer: answer, permissionId: asked.permissionId))
        }
        let no = Choice(kind: .no, name: "No", answer: answer(.deny(.init(reason: nil))))
        let once = Choice(kind: .once, name: "Once", answer: answer(.once))
        // An answer that outlasts the line needs a glob for every part of it, which the owner can
        // read.
        let globs = globs(of: asked)
        guard asked.unreadable == nil, !globs.isEmpty, globs.count == asked.items.count else {
            return [no, once]
        }
        let unique = globs.uniqued()
        let covers = unique.map(\.pattern).joined(separator: ", ")
        let session = Choice(
            kind: .session, name: "This session", detail: covers, answer: answer(.session(unique)))
        guard asked.items.allSatisfy(\.canBeAlways) else { return [no, session, once] }
        let always = Choice(
            kind: .always, name: "Always", detail: covers, answer: answer(.always(unique)))
        return [no, always, session, once]
    }

    private static func globs(of asked: Servo.PermissionBlock) -> [Servo.PermissionPattern] {
        asked.items.compactMap { item in
            guard let glob = item.suggested, !glob.unicodeScalars.contains(where: Seen.isHidden)
            else { return nil }
            return Servo.PermissionPattern(access: item.access, kind: item.kind, pattern: glob)
        }
    }

    /// The answer of `choice` when the owner wrote `globs` in place of those of ``rules``.
    func answer(of choice: Choice, globs: [String]) -> Servo.Answer {
        guard globs.count == rules.count, let permission = rules.first?.permission else {
            return choice.answer
        }
        let patterns = zip(rules, globs).map { rule, glob in
            var pattern = rule.pattern
            pattern.pattern = Rule.trimmed(glob)
            return pattern
        }.uniqued()
        return switch choice.kind {
        case .session: .answer(.init(answer: .session(patterns), permissionId: permission))
        case .always: .answer(.init(answer: .always(patterns), permissionId: permission))
        case .no, .once: choice.answer
        }
    }

    static func because(_ cause: Servo.PermissionCause) -> String {
        func from(_ source: String?) -> String {
            switch source {
            case nil: ""
            case "-c": " from -c"
            case let file?: " in \(Seen.spelled(short(file)))"
            }
        }
        switch cause {
        case .entry(let it):
            return "Asked by the entry “\(Seen.spelled(it.entry))”\(from(it.source))"
        case .mode(let it): return "Asked by the mode \(it.mode.name)\(from(it.source))"
        case .guard(let it): return Seen.spelled(it.reason).capitalizedFirst
        case .reviewer(let it):
            let reason = Seen.spelled(it.reason)
            if it.failed { return "The permission reviewer could not check it: \(reason)" }
            let before =
                switch it.flagged {
                case ...1: ""
                case 2: ", after 1 other command"
                default: ", after \(it.flagged - 1) other commands"
                }
            return "Flagged by the permission reviewer\(before): \(reason)"
        case .newer: return "Asked by a permission rule"
        }
    }

    // MARK: A job that listens

    private init(_ asked: Servo.GrantBlock, id: UInt64, call: Servo.CommandBlock?) {
        func choice(_ kind: Choice.Kind, _ name: String, _ decision: Servo.GrantDecision) -> Choice
        {
            let answer = Servo.Answer.Decision(decision: decision, grantId: asked.grantId)
            return Choice(kind: kind, name: name, answer: .decision(answer))
        }
        let no = choice(.no, "No", .deny)
        guard case .listen(let it) = asked.request else {
            // What it lets happen is not known, so nobody can allow it here.
            self.init(id: id, title: "Something that this app is too old to show")
            reasons = ["Answer it in a terminal, or update the app"]
            choices = [no]
            return
        }
        let ports = it.ports.map(String.init)
        let named =
            ports.count > 1
            ? "ports \(ports.dropLast().joined(separator: ", ")) and \(ports.last!)"
            : "port \(ports.first ?? "?")"
        self.init(id: id, title: "Let this job listen on \(named)?")
        command = Seen.spelled(it.command)
        if let agent = asked.agent {
            reasons.append("Agent \(agent.id) (\(Seen.spelled(agent.label)))")
        }
        if let dir = asked.agent?.dir ?? call?.dir {
            reasons.append("In \(Seen.spelled(short(dir)))")
        }
        reasons.append("Programs on this Mac can then connect to it")
        choices = [
            no, choice(.always, "Always in this project", .project),
            choice(.session, "This session", .session), choice(.once, "Once", .once),
        ]
    }

    // MARK: A rerun outside the sandbox

    /// The most parts of a grant that a card names. A longer one can't be taken unread.
    static let mostGrants = 8
    static let mostDenials = 4

    private init(_ asked: Servo.SandboxBlock, id: UInt64, call: Servo.CommandBlock?) {
        let detail = asked.detail
        let hasRun = !detail.denials.isEmpty || detail.exitCode != nil
        self.init(
            id: id, title: call?.description.map(Seen.spelled) ?? "Run a command")
        command = call.map { Seen.spelled($0.command) }
        if let dir = call?.dir { reasons.append("In \(Seen.spelled(short(dir)))") }
        if hasRun {
            var denied = detail.denials.prefix(Ask.mostDenials).map {
                "\(Seen.spelled($0.operation)) \(Seen.spelled(short($0.target)))"
            }
            let more = detail.denials.count - denied.count
            if more > 0 { denied.append("and \(more) more") }
            reasons.append("The sandbox refused: \(denied.joined(separator: ", "))")
            reasons.append("Running it again does twice what it already did")
        } else {
            reasons.append("It reads a secret, which the sandbox blocks")
        }
        func answer(_ decision: Servo.ApprovalDecision) -> Servo.Answer {
            .approvalId(.init(approvalId: asked.approvalId, decision: decision))
        }
        choices = [Choice(kind: .no, name: "No", answer: answer(.deny))]
        if let grant = detail.grant {
            if let allowed = Ask.named(grant) {
                choices.append(
                    Choice(
                        kind: .once, name: "Once, and allow this", detail: allowed,
                        answer: answer(.allowOnce)))
            } else {
                reasons.append("What it asks for is too long to show")
            }
        }
        // A run with no sandbox would get around the rule that denied the file.
        if detail.guarded {
            reasons.append("A deny rule covers part of it, so it stays in the sandbox")
        } else {
            let kind = choices.count == 1 ? Choice.Kind.once : .always
            let at = kind == .once ? choices.count : 1
            choices.insert(
                Choice(
                    kind: kind, name: "Once, without the sandbox",
                    answer: answer(.allowUnsandboxed)), at: at)
        }
    }

    private static func named(_ grant: Servo.Capabilities) -> String? {
        var allowed: [String] = []
        var parts = grant.write.count
        if !grant.write.isEmpty {
            let paths = grant.write.map { Seen.spelled(short($0)) }
            allowed.append("write \(paths.joined(separator: ", "))")
        }
        switch grant.network {
        case nil: break
        case .open: allowed.append("network access")
        case .hosts(let hosts):
            parts += hosts.count
            allowed.append("connect to \(hosts.map(Seen.spelled).joined(separator: ", "))")
        case .newer: return nil
        }
        return parts > mostGrants || allowed.isEmpty ? nil : allowed.joined(separator: " and ")
    }
}

extension Servo.PermissionItem {
    /// Whether an entry in the owner's config can settle it.
    var canBeAlways: Bool {
        guard kind == .command, suggested != nil else { return false }
        return switch cause {
        case .mode, .reviewer: true
        default: false
        }
    }
}

extension Servo.PermissionMode {
    public var name: String {
        switch self {
        case .all: "All"
        case .auto: "Auto"
        case .manual: "Manual"
        case .newer(let word): word.capitalizedFirst
        }
    }

    public var about: String {
        switch self {
        case .all: "Every command runs without a question, unless a rule asks."
        case .auto:
            "A second model checks each command. Safe ones run, and it asks you about risky ones."
        case .manual: "You are asked before any command that does more than read."
        case .newer: ""
        }
    }
}

extension String {
    var capitalizedFirst: String { prefix(1).uppercased() + dropFirst() }
}

extension Array where Element: Equatable {
    /// Without those that came before.
    func uniqued() -> [Element] {
        reduce(into: []) { if !$0.contains($1) { $0.append($1) } }
    }
}

/// `path` with `~` for the home folder.
public func short(_ path: String, home: String = NSHomeDirectory()) -> String {
    if path == home { return "~" }
    return path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path
}

/// When the buttons of a card can be pressed.
///
/// A card can appear under a click that was meant for something else, so it waits before it takes
/// one. Whoever allows a command, or what a page proposes, has had all of it in view.
public struct Gate: Equatable, Sendable {
    public static let pause = Duration.milliseconds(500)

    private var shown: Ask?
    private var since: ContinuousClock.Instant?
    private var isRead = false

    public init() {}

    /// The card is `ask` now. It says whether that is another one than before.
    @discardableResult
    public mutating func show(_ ask: Ask?, at now: ContinuousClock.Instant = .now) -> Bool {
        guard ask != shown else { return false }
        shown = ask
        since = now
        isRead = ask?.command == nil && ask?.page == nil
        return true
    }

    /// The end of the command, or of the page, was in view.
    public mutating func read(_ ask: Ask.ID) {
        if shown?.id == ask { isRead = true }
    }

    public func isReady(at now: ContinuousClock.Instant = .now) -> Bool {
        since.map { now - $0 >= Gate.pause } ?? false
    }

    public func allows(_ kind: Ask.Choice.Kind, at now: ContinuousClock.Instant = .now) -> Bool {
        isReady(at: now) && (kind == .no || isRead)
    }

    /// Whether the choice at `index` of `question` can be taken. The last one of a page changes
    /// nothing.
    public func takes(
        _ index: Int, of question: Ask.Question, at now: ContinuousClock.Instant = .now
    ) -> Bool {
        isReady(at: now) && (isRead || index == question.choices.count - 1)
    }

    /// Whether all but `No` waits for the rest of the command to be read.
    public var isUnread: Bool { shown != nil && !isRead }
}
