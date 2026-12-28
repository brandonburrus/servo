/// What keeps things in view long enough to read them, and lets text come evenly. Times are in
/// seconds, on a clock that the caller has.
enum Pace {
    /// Quick commands take turns, so each that shows can be read before it goes into its fold.
    struct Commands: Equatable {
        static let time = 0.9
        /// The one that shows although it may be finished.
        private(set) var shown: UInt64?
        private(set) var until = 0.0
        /// Those that came meanwhile.
        private(set) var waiting: Set<UInt64> = []

        var due: Double? { shown == nil ? nil : until }

        mutating func come(_ order: UInt64, _ now: Double) {
            if shown == nil || now >= until {
                (shown, until) = (order, now + Commands.time)
                waiting = []
            } else {
                waiting.insert(order)
            }
        }

        /// Go on to the newest. Returns whether anything changed.
        mutating func pass(_ now: Double) -> Bool {
            guard shown != nil, now >= until else { return false }
            shown = waiting.max()
            waiting = []
            until = now + Commands.time
            return true
        }

        /// Something came that is read instead.
        mutating func end() -> Bool {
            defer { self = Commands() }
            return shown != nil
        }
    }

    /// The line of the thought that goes on now, which is its newest.
    struct Thought: Equatable {
        static let time = 1.0

        struct Line: Equatable {
            /// Where it starts in the thought.
            var start: Int
            var text: String
        }

        let order: UInt64
        private(set) var line: Line?
        private var until = 0.0
        private var next: Line?

        init(_ order: UInt64) { self.order = order }

        var due: Double? { next == nil ? nil : until }

        /// Returns whether another text shows.
        mutating func come(_ new: Line?, _ now: Double) -> Bool {
            guard let new, new != line else { return false }
            if new.start != line?.start {
                guard now >= until else {
                    next = new
                    return false
                }
                until = now + Thought.time
            }
            next = nil
            line = new
            return true
        }

        mutating func pass(_ now: Double) -> Bool {
            guard let next, now >= until else { return false }
            return come(next, now)
        }

        /// As the terminal has it: the newest line with words, and only so much of it as a row holds.
        static func newest(of thought: String) -> Line? {
            var end = thought.endIndex
            while true {
                let head = thought[..<end]
                let start =
                    head.lastIndex(of: "\n").map(thought.index(after:)) ?? thought.startIndex
                let said = thought[start..<end].prefix(300).replacing("**", with: "")
                let words = said.drop(while: \.isWhitespace)
                if !words.isEmpty {
                    return Line(
                        start: thought.utf8.distance(from: thought.startIndex, to: start),
                        text: String(words))
                }
                guard start > thought.startIndex else { return nil }
                end = thought.index(before: start)
            }
        }
    }

    /// The text of a reply comes in bursts and shows evenly, a little behind.
    struct Text: Equatable {
        static let step = 0.033
        /// Nothing waits longer than this.
        static let latest = 0.132

        let order: UInt64
        private var arrived = 0
        private var shown = 0
        private var arrivals: [Arrival] = []
        private var last = -Double.infinity

        private struct Arrival: Equatable {
            var at: Double
            var total: Int
        }

        init(_ order: UInt64) { self.order = order }

        /// How many characters are not shown yet.
        var behind: Int { arrived - shown }
        var due: Double? { behind == 0 ? nil : last + Text.step }

        mutating func come(_ count: Int, _ now: Double) {
            arrived += count
            arrivals.append(Arrival(at: now, total: arrived))
        }

        /// Returns whether more shows.
        mutating func pass(_ now: Double) -> Bool {
            guard behind > 0, now >= last + Text.step - 0.001 else { return false }
            let late = arrivals.last { $0.at <= now - Text.latest }?.total ?? 0
            shown += max((behind + 4) / 5, late - shown)
            arrivals.removeAll { $0.total <= shown }
            last = now
            return true
        }
    }
}
