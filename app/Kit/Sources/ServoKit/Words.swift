import Foundation
import ServoProtocol

/// What the app says, in the words of the terminal.
public enum Words {
    /// A time that something took: `320ms`, `4.2s`, or `3m 05s`.
    public static func took(_ milliseconds: UInt64) -> String {
        switch milliseconds {
        case ..<1000: "\(milliseconds)ms"
        case ..<60_000:
            "\(milliseconds / 1000).\(milliseconds % 1000 / 100)s"
        default: "\(milliseconds / 60_000)m \(twoDigits(milliseconds % 60_000 / 1000))s"
        }
    }

    /// A time in whole seconds, for what still counts: `9s`, `3m 05s`, or `1h 04m`.
    public static func clock(_ seconds: Int) -> String {
        let seconds = max(seconds, 0)
        return switch seconds {
        case ..<60: "\(seconds)s"
        case ..<3600: "\(seconds / 60)m \(twoDigits(UInt64(seconds % 60)))s"
        default: "\(seconds / 3600)h \(twoDigits(UInt64(seconds % 3600 / 60)))m"
        }
    }

    private static func twoDigits(_ number: UInt64) -> String {
        number < 10 ? "0\(number)" : "\(number)"
    }

    /// How long ago, for a row of the sidebar.
    public static func ago(_ date: Date, now: Date = .now) -> String {
        let seconds = Int(now.timeIntervalSince(date))
        return switch seconds {
        case ..<60: "now"
        case ..<3600: "\(seconds / 60)m"
        case ..<86_400: "\(seconds / 3600)h"
        case ..<(86_400 * 7): "\(seconds / 86_400)d"
        case ..<(86_400 * 365): "\(seconds / 86_400 / 7)w"
        default: "\(seconds / 86_400 / 365)y"
        }
    }

    /// A cost in trillionths of a dollar, as Servo counts it: `$1.84`, or `<$0.01`.
    public static func cost(_ units: UInt64) -> String {
        let cent: UInt64 = 10_000_000_000
        if units > 0, units < cent { return "<$0.01" }
        let cents = units / cent + (units % cent >= cent / 2 ? 1 : 0)
        var dollars = String(cents / 100)
        for at in stride(from: dollars.count - 3, to: 0, by: -3) {
            dollars.insert(",", at: dollars.index(dollars.startIndex, offsetBy: at))
        }
        return "$\(dollars).\(twoDigits(cents % 100))"
    }

    /// What a person calls the language that a fence names.
    public static func language(_ name: String) -> String {
        let known = [
            "bash": "Shell", "sh": "Shell", "shell": "Shell", "zsh": "Shell", "console": "Shell",
            "js": "JavaScript", "javascript": "JavaScript", "jsx": "JSX", "ts": "TypeScript",
            "typescript": "TypeScript", "tsx": "TSX", "py": "Python", "rs": "Rust", "rb": "Ruby",
            "cpp": "C++", "c++": "C++", "cs": "C#", "csharp": "C#", "objc": "Objective-C",
            "objectivec": "Objective-C", "html": "HTML", "css": "CSS", "scss": "SCSS",
            "json": "JSON", "jsonc": "JSON", "xml": "XML", "yaml": "YAML", "yml": "YAML",
            "toml": "TOML", "sql": "SQL", "md": "Markdown", "graphql": "GraphQL", "php": "PHP",
            "txt": "Text", "ini": "INI", "llvm": "LLVM", "wasm": "WebAssembly",
        ]
        return known[name.lowercased()] ?? name.prefix(1).uppercased() + name.dropFirst()
    }

    /// `1 command`, or `3 commands`.
    static func count(_ number: UInt64, _ one: String, _ many: String) -> String? {
        switch number {
        case 0: nil
        case 1: "1 \(one)"
        default: "\(number) \(many)"
        }
    }

    /// What finished work was, which has an icon.
    public enum Kind: CaseIterable, Sendable {
        case thought, command, job, question, skill, memory, mcp, agent, hook
    }

    /// One part of the line that stands for folded blocks, such as `ran 3 commands`.
    public struct Part: Equatable, Sendable {
        public var kind: Kind
        public var text: String
    }

    /// What folded blocks did, each part with a capital.
    public static func parts(_ counts: Servo.Counts) -> [Part] {
        var parts: [Part] = []
        func add(
            _ kind: Kind, _ number: UInt64, _ one: String, _ many: String,
            _ said: (String) -> String
        ) {
            guard let text = count(number, one, many).map(said) else { return }
            parts.append(Part(kind: kind, text: text.prefix(1).uppercased() + text.dropFirst()))
        }
        if counts.thoughtMs > 0 {
            parts.append(Part(kind: .thought, text: "Thought for \(took(counts.thoughtMs))"))
        }
        let kept = counts.memories ?? Servo.MemoryCounts()
        add(.command, counts.commands, "command", "commands") { "ran \($0)" }
        add(.job, counts.jobs, "background job", "background jobs") { "started \($0)" }
        add(.question, counts.questions, "question", "questions") { "asked \($0)" }
        add(.skill, counts.skills, "skill", "skills") { "loaded \($0)" }
        for (number, did) in [
            (kept.loaded, "loaded"), (kept.saved, "saved"), (kept.changed, "changed"),
            (kept.removed, "removed"), (kept.askedToSave, "asked to save"),
            (kept.askedToChange, "asked to change"), (kept.askedToRemove, "asked to remove"),
        ] {
            add(.memory, number, "memory", "memories") { "\(did) \($0)" }
        }
        add(.mcp, counts.mcpCalls, "MCP tool", "MCP tools") { "called \($0)" }
        add(.agent, counts.agentsStarted, "agent", "agents") { "started \($0)" }
        add(.agent, counts.agentsFinished, "agent", "agents") { "\($0) completed" }
        return parts
    }

    /// The line that stands for folded blocks: `Thought for 4.2s and ran 3 commands`.
    public static func folded(_ counts: Servo.Counts) -> String {
        let parts = parts(counts).enumerated().map { at, part in
            at == 0 ? part.text : part.text.prefix(1).lowercased() + part.text.dropFirst()
        }
        return parts.joined(separator: parts.count == 2 ? " and " : ", ")
    }

    /// How a turn ended: `Completed in 21.0s`.
    public static func ended(_ turn: Servo.TurnEndBlock) -> String {
        let did =
            switch turn.reason {
            case .completed: "Completed in"
            case .interrupted, .stopped: "Stopped after"
            case .error, .newer: "Failed after"
            }
        guard let time = turn.tookMs else { return String(did.prefix { $0 != " " }) }
        return "\(did) \(time < 60_000 ? took(time) : clock(Int(time / 1000)))"
    }

    // MARK: What the empty field asks

    static let night = [
        "Ready to start a midnight project?", "Up late. What are we building?",
        "Can't sleep? Let's fix something.", "One more commit before bed?",
    ]
    static let morning = [
        "Good morning. What are we building?", "What should today's first commit be?",
        "Fresh start. What's first?", "Coffee's ready. What's the plan?",
    ]
    static let afternoon = [
        "Good afternoon. What are we working on?", "What do you want to finish today?",
        "Time for one more feature?",
    ]
    static let evening = [
        "Good evening. What are we working on?", "Got an evening project in mind?",
        "One more thing before you call it a day?",
    ]
    static let weekend = [
        "Got a weekend project in mind?", "What are we building this weekend?",
        "No meetings today. What do you want to make?",
    ]
    static let anyTime = [
        "What do you want to build today?", "What are we working on?",
        "Ready to start your next project?", "What should we make?", "What's on your list?",
        "Where do we start?",
    ]
    static let between = [
        "What's next?", "Anything to change?", "Where to from here?",
        "What should we look at next?",
    ]
    static let meanwhile = ["Anything to add?", "Thought of something else?"]

    /// What a new conversation asks at `hour` of the day.
    public static func opener(hour: Int, isWeekend: Bool, pick: Int) -> String {
        let time =
            switch hour {
            case 5..<12: morning
            case 12..<17: afternoon
            case 17..<22: evening
            default: night
            }
        // Late at night is itself on a weekend too.
        let first = isWeekend && time != night ? weekend : time
        return any(first + anyTime, pick)
    }

    /// What the field of a conversation asks.
    public static func nudge(isWorking: Bool, pick: Int) -> String {
        any(isWorking ? meanwhile : between, pick)
    }

    private static func any(_ words: [String], _ pick: Int) -> String {
        words[Int(pick.magnitude) % words.count]
    }
}
