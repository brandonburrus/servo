/// Text that a person agrees to, with everything in it made visible.
public enum Seen {
    /// Whether a reader could not see `character`, or would take it for something else.
    ///
    /// The same characters as Servo's own `is_hidden`.
    static func isHidden(_ character: Unicode.Scalar) -> Bool {
        if character == " " { return false }
        if character.properties.isWhitespace { return true }
        if character.properties.generalCategory == .control { return true }
        return switch character.value {
        case 0xad, 0x34f, 0x600...0x605, 0x61c, 0x6dd, 0x70f, 0x890...0x891, 0x8e2,
            0x115f...0x1160, 0x17b4...0x17b5, 0x180b...0x180f, 0x200b...0x200f, 0x2028...0x202e,
            0x2060...0x206f, 0x2800, 0x3164, 0xfe00...0xfe0f, 0xfeff, 0xffa0, 0xfff0...0xfffb,
            0x110bd, 0x110cd, 0x13430...0x1343f, 0x1bca0...0x1bca3, 0x1d173...0x1d17a,
            0xe0000...0xe0fff:
            true
        default: false
        }
    }

    /// `text` with each hidden character spelled out. A line break stays one.
    public static func spelled(_ text: String) -> String {
        spelled(text, marks: []).text
    }

    /// The same, with `marks`, which are ranges in bytes, moved along with the text.
    static func spelled(_ text: String, marks: [Range<Int>]) -> (text: String, marks: [Range<Int>])
    {
        var out = String.UnicodeScalarView()
        var written = 0
        var read = 0
        // Where each place after a spelled character went.
        var moves: [(after: Int, by: Int)] = []
        for character in text.unicodeScalars {
            let size = UTF8.width(character)
            read += size
            guard character != "\n", isHidden(character) else {
                out.append(character)
                written += size
                continue
            }
            let name = name(character)
            out.append(contentsOf: name.unicodeScalars)
            written += name.utf8.count
            moves.append((read, written - read))
        }
        func moved(_ at: Int) -> Int { at + (moves.last { $0.after <= at }?.by ?? 0) }
        return (
            String(out),
            marks.map { moved($0.lowerBound)..<max(moved($0.upperBound), moved($0.lowerBound)) }
        )
    }

    /// What a command printed, without what only steers a terminal.
    public static func output(_ text: String) -> String {
        guard text.utf8.contains(where: { $0 < 0x20 && $0 != 0x0a && $0 != 0x09 }) else {
            return text
        }
        var out = String.UnicodeScalarView()
        var line = out.startIndex
        var left = text.unicodeScalars.makeIterator()
        var next = left.next()
        while let character = next {
            next = left.next()
            switch character {
            case "\u{1b}":
                guard let kind = next else { break }
                next = left.next()
                if kind == "[" {
                    while let part = next, !("@"..."~").contains(part) { next = left.next() }
                    next = left.next()
                } else if kind == "]" {
                    // A title or a link, up to a bell or `ESC \`.
                    while let part = next, part != "\u{7}", part != "\u{1b}" { next = left.next() }
                    if next == "\u{1b}" { next = left.next() }
                    next = left.next()
                }
            // A progress bar writes over its own line.
            case "\r":
                if next != "\n" { out.removeSubrange(line...) }
            case "\u{8}": if out.endIndex > line { out.removeLast() }
            case "\n":
                out.append(character)
                line = out.endIndex
            case _ where character.value < 0x20 && character != "\t": break
            default: out.append(character)
            }
        }
        return String(out)
    }

    private static func name(_ character: Unicode.Scalar) -> String {
        switch character {
        case "\t": "\\t"
        case "\r": "\\r"
        default: "\\u{\(String(character.value, radix: 16))}"
        }
    }
}
