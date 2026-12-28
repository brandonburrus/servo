import Foundation

/// The Markdown in a message while it is typed. Its marks stay, and it is sent as it is.
public struct Typed: Equatable, Sendable {
    public enum Kind: Sendable {
        /// What makes something else look different, such as `**`.
        case mark
        case strong, emphasized, struck, code, heading, quote
        /// What stands before an item of a list.
        case item
    }

    /// In UTF-16 units. They can overlap, as in `**a *b***`.
    public var range: NSRange
    public var kind: Kind

    /// A longer text stays plain, because every key reads it again.
    static let most = 20_000

    public static func parts(of text: String) -> [Typed] {
        let whole = text as NSString
        guard whole.length <= most else { return [] }
        var parts: [Typed] = []
        var fence: Substring?
        var at = 0
        while at < whole.length {
            let line = whole.lineRange(for: NSRange(location: at, length: 0))
            at = NSMaxRange(line)
            let words = whole.substring(with: line).drop { $0 == " " }
            if let open = fence {
                let closes = words.hasPrefix(open)
                parts.append(Typed(range: line, kind: closes ? .mark : .code))
                if closes { fence = nil }
                continue
            }
            if words.hasPrefix("```") || words.hasPrefix("~~~") {
                fence = words.prefix(3)
                parts.append(Typed(range: line, kind: .mark))
                continue
            }
            parts += Typed.starts(of: line, in: whole) + Typed.spans(of: line, in: whole)
        }
        return parts
    }

    /// What the line is.
    private static func starts(of line: NSRange, in text: NSString) -> [Typed] {
        if let found = heading.firstMatch(in: text as String, range: line) {
            return [
                Typed(range: found.range, kind: .heading),
                Typed(range: found.range(at: 1), kind: .mark),
            ]
        }
        if let found = quote.firstMatch(in: text as String, range: line) {
            return [
                Typed(range: found.range, kind: .quote),
                Typed(range: found.range(at: 1), kind: .mark),
            ]
        }
        if let found = item.firstMatch(in: text as String, range: line) {
            return [Typed(range: found.range(at: 1), kind: .item)]
        }
        return []
    }

    /// What is in the line.
    private static func spans(of line: NSRange, in text: NSString) -> [Typed] {
        var parts: [Typed] = []
        var codes: [NSRange] = []
        func add(_ pattern: NSRegularExpression, _ kind: Kind) {
            pattern.enumerateMatches(in: text as String, range: line) { found, _, _ in
                guard let found else { return }
                let (all, mark) = (found.range, found.range(at: 1).length)
                // In code nothing is a mark.
                guard !codes.contains(where: { NSIntersectionRange($0, all).length == all.length })
                else { return }
                if kind == .code { codes.append(all) }
                parts.append(Typed(range: all, kind: kind))
                for start in [all.location, NSMaxRange(all) - mark] {
                    parts.append(
                        Typed(range: NSRange(location: start, length: mark), kind: .mark))
                }
            }
        }
        add(code, .code)
        add(strong, .strong)
        add(emphasis, .emphasized)
        add(struck, .struck)
        return parts
    }

    private static func pattern(_ text: String) -> NSRegularExpression {
        // They are written here, so they are right or a test fails.
        // swift-format-ignore: NeverUseForceTry
        try! NSRegularExpression(pattern: text, options: .anchorsMatchLines)
    }

    private static let heading = pattern(#"^ {0,3}(#{1,6}) +\S.*$"#)
    private static let quote = pattern(#"^ {0,3}(>+).*$"#)
    private static let item = pattern(#"^ *([-*+]|\d{1,9}[.)]) +"#)
    private static let code = pattern(#"(?<!`)(`+)(?!`).+?(?<!`)\1(?!`)"#)
    private static let strong = pattern(#"(?<![\w\\])(\*\*|__)(?=\S).+?(?<=\S)\1(?!\w)"#)
    private static let emphasis = pattern(
        #"(?<![\w\\*_])([*_])(?=[^\s*_])[^*_\n]*?(?<=[^\s])\1(?![\w*_])"#)
    private static let struck = pattern(#"(?<!~)(~~)(?=[^\s~]).+?(?<=\S)\1(?!~)"#)
}
