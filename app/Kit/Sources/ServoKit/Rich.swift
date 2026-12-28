import Foundation
import Markdown

/// Text with the places in it that look or act differently.
public struct Prose: Equatable, Sendable {
    public struct Look: Equatable, Sendable {
        public var isStrong = false
        public var isEmphasized = false
        public var isStruck = false
        public var isCode = false
        /// Where a click leads.
        public var link: String?

        public init() {}
    }

    public struct Span: Equatable, Sendable {
        /// In UTF-16 units, as text on screen counts.
        public var range: Range<Int>
        public var look: Look
    }

    public var text = ""
    public var spans: [Span] = []

    public init(_ text: String = "") { self.text = text }

    /// It without its first `count` UTF-16 units, which have no look of their own.
    func dropFirst(_ count: Int) -> Prose {
        var rest = Prose(String(decoding: text.utf16.dropFirst(count), as: UTF16.self))
        rest.spans = spans.filter { $0.range.lowerBound >= count }.map {
            Span(
                range: ($0.range.lowerBound - count)..<($0.range.upperBound - count), look: $0.look)
        }
        return rest
    }

    mutating func add(_ more: String, _ look: Look) {
        guard !more.isEmpty else { return }
        let start = text.utf16.count
        text += more
        guard look != Look() else { return }
        let end = text.utf16.count
        if let last = spans.last, last.range.upperBound == start, last.look == look {
            spans[spans.count - 1].range = last.range.lowerBound..<end
        } else {
            spans.append(Span(range: start..<end, look: look))
        }
    }
}

/// A piece of Markdown as it is drawn: one below the other.
public struct Slab: Equatable, Sendable {
    public enum Content: Equatable, Sendable {
        case paragraph(Prose)
        case heading(Prose, level: Int)
        case code(String, language: String?)
        case table(Table)
        case rule
    }

    public struct Table: Equatable, Sendable {
        public enum Side: Sendable { case left, center, right }

        public var sides: [Side]
        /// The first row is the header.
        public var rows: [[Prose]]
    }

    /// GitHub's `> [!NOTE]`, and the others like it.
    public enum Alert: String, Sendable, CaseIterable {
        case note, tip, important, warning, caution
    }

    public var content: Content
    /// How many lists it is in.
    public var indent = 0
    /// What stands before it, such as `•` or `2.`.
    public var marker: String?
    /// How many quotes it is in.
    public var quotes = 0
    /// How many of them the one before is in too.
    public var openQuotes = 0
    /// What the quote around it is for.
    public var alert: Alert?
    /// Whether it is the name of that alert, above what it says.
    public var isAlertName = false
    /// Whether it stands close to the one before, as the items of a list do.
    public var isTight = false

    public var isHeading: Bool { if case .heading = content { true } else { false } }

    /// Whether it is a title: a heading, or a line that is only bold, as models often write one.
    public var isTitle: Bool {
        switch content {
        case .heading: return true
        case .paragraph(let prose):
            guard indent == 0, quotes == 0 else { return false }
            var end = 0
            for span in prose.spans where span.look.isStrong {
                guard span.range.lowerBound == end else { return false }
                end = span.range.upperBound
            }
            let rest = prose.text.utf16.dropFirst(end)
            return end > 0 && (rest.isEmpty || rest.elementsEqual(":".utf16))
        default: return false
        }
    }

    /// Its text, when it is one piece of prose.
    public var prose: Prose? {
        switch content {
        case .paragraph(let it), .heading(let it, _): it
        default: nil
        }
    }
}

/// Reads Markdown.
public enum Rich {
    /// Deeper than this, a reader could not follow it, and reading it would take too much stack.
    static let mostNesting = 200

    public static func slabs(_ markdown: String) -> [Slab] {
        guard nesting(of: markdown) <= mostNesting else {
            return [Slab(content: .paragraph(Prose(markdown)))]
        }
        // What the model wrote is shown as it is, so quotes stay straight.
        let document = Document(parsing: markdown, options: [.disableSmartOpts])
        var reader = Reader()
        for child in document.children { reader.read(child, Place()) }
        return reader.slabs
    }

    /// About how deep `markdown` nests: quotes and lists by what a line begins with, links and
    /// emphasis by what is open in a paragraph.
    static func nesting(of markdown: String) -> Int {
        var most = 0
        var lists = 0
        var open = 0
        var isStart = true
        var isEmpty = true
        var before = UInt8(ascii: "\n")
        let bytes = markdown.utf8
        for at in bytes.indices {
            let byte = bytes[at]
            defer { before = byte }
            if byte == UInt8(ascii: "\n") {
                if isEmpty { open = 0 }
                (lists, isStart, isEmpty) = (0, true, true)
                continue
            }
            if byte != UInt8(ascii: " ") { isEmpty = false }
            let next = bytes.index(after: at)
            let isLast = next == bytes.endIndex || bytes[next] == UInt8(ascii: " ")
            if isStart {
                switch byte {
                case UInt8(ascii: ">"): lists += 1
                case UInt8(ascii: "-"), UInt8(ascii: "+"), UInt8(ascii: "."), UInt8(ascii: ")"):
                    // More of them in a row are a rule.
                    if isLast { lists += 1 }
                case UInt8(ascii: " "), UInt8(ascii: "\t"), UInt8(ascii: "0")...UInt8(ascii: "9"):
                    break
                case UInt8(ascii: "*"):
                    // It begins an item or emphasis.
                    lists += 1
                default: isStart = false
                }
                most = max(most, lists)
            }
            switch byte {
            case UInt8(ascii: "["): open += 1
            case UInt8(ascii: "]"): open = max(open - 1, 0)
            case UInt8(ascii: "*"), UInt8(ascii: "_"), UInt8(ascii: "~"):
                let opens =
                    [UInt8(ascii: " "), UInt8(ascii: "\n"), UInt8(ascii: "(")]
                    .contains(before) && !isLast
                open = opens ? open + 1 : before == byte ? open : max(open - 1, 0)
            default: break
            }
            most = max(most, open)
        }
        return most
    }

    private struct Place {
        var indent = 0
        var marker: String?
        /// The number of each quote around it.
        var quotes: [Int] = []
        var alert: Slab.Alert?
        var isTight = false
    }

    private struct Reader {
        var slabs: [Slab] = []
        /// How many quotes there were, and those around the last slab.
        var quotes = 0
        var around: [Int] = []

        mutating func add(_ content: Slab.Content, _ place: Place) {
            let open = zip(around, place.quotes).prefix { $0 == $1 }.count
            around = place.quotes
            slabs.append(
                Slab(
                    content: content, indent: place.indent, marker: place.marker,
                    quotes: place.quotes.count, openQuotes: open, alert: place.alert,
                    isTight: place.isTight))
        }

        mutating func read(_ markup: any Markup, _ place: Place) {
            switch markup {
            case let it as Paragraph: add(.paragraph(prose(it)), place)
            case let it as Heading: add(.heading(prose(it), level: it.level), place)
            case let it as CodeBlock:
                let code = it.code.hasSuffix("\n") ? String(it.code.dropLast()) : it.code
                add(.code(code, language: Rich.language(it.language)), place)
            case is ThematicBreak: add(.rule, place)
            case let it as BlockQuote:
                var place = place
                quotes += 1
                place.quotes.append(quotes)
                place.alert = nil
                guard let (alert, rest) = alert(it) else { return readAll(it.children, place) }
                place.alert = alert
                add(.paragraph(Prose(alert.rawValue.capitalized)), place)
                slabs[slabs.count - 1].isAlertName = true
                place.isTight = true
                place.marker = nil
                if !rest.text.isEmpty {
                    add(.paragraph(rest), place)
                    place.isTight = false
                }
                for child in it.children.dropFirst() {
                    read(child, place)
                    place.isTight = false
                }
            case let it as UnorderedList:
                items(it.listItems, place) { _ in "•" }
            case let it as OrderedList:
                items(it.listItems, place) { "\(Int(it.startIndex) + $0)." }
            case let it as Markdown.Table: add(.table(table(it)), place)
            // Shown as it was written, because nothing here draws it.
            case let it as HTMLBlock:
                add(.paragraph(Prose(it.rawHTML.trimmingCharacters(in: .newlines))), place)
            default: readAll(markup.children, place)
            }
        }

        /// What the quote is for, and what its first paragraph says after that.
        private func alert(_ quote: BlockQuote) -> (Slab.Alert, Prose)? {
            guard let first = quote.child(at: 0) as? Paragraph else { return nil }
            let prose = prose(first)
            for alert in Slab.Alert.allCases {
                let mark = "[!\(alert.rawValue.uppercased())]"
                guard prose.text.uppercased().hasPrefix(mark) else { continue }
                let rest = prose.text.dropFirst(mark.count)
                // It stands alone on its line.
                guard rest.isEmpty || rest.first == " " else { return nil }
                return (alert, prose.dropFirst(mark.utf16.count + (rest.isEmpty ? 0 : 1)))
            }
            return nil
        }

        /// Only the first has the marker.
        mutating func readAll(_ children: MarkupChildren, _ place: Place) {
            var place = place
            for child in children {
                read(child, place)
                place.marker = nil
                place.isTight = false
            }
        }

        private mutating func items(
            _ items: some Sequence<ListItem>, _ place: Place, _ marker: (Int) -> String
        ) {
            for (at, item) in items.enumerated() {
                var inside = place
                inside.indent += 1
                inside.marker =
                    switch item.checkbox {
                    case .checked: "☑"
                    case .unchecked: "☐"
                    case nil: marker(at)
                    }
                inside.isTight = at > 0 || place.indent > 0
                guard item.childCount > 0 else {
                    add(.paragraph(Prose()), inside)
                    continue
                }
                readAll(item.children, inside)
            }
        }

        private func table(_ table: Markdown.Table) -> Slab.Table {
            let sides = table.columnAlignments.map { side -> Slab.Table.Side in
                switch side {
                case .center: .center
                case .right: .right
                case .left, nil: .left
                }
            }
            var rows = [Array(table.head.cells.map { prose($0) })]
            rows += table.body.rows.map { Array($0.cells.map { prose($0) }) }
            return Slab.Table(sides: sides, rows: rows)
        }

        private func prose(_ markup: any Markup) -> Prose {
            var prose = Prose()
            write(markup.children, Prose.Look(), into: &prose)
            return prose
        }

        private func write(_ children: MarkupChildren, _ look: Prose.Look, into prose: inout Prose)
        {
            for child in children {
                var look = look
                switch child {
                case let it as Text: prose.add(it.string, look)
                case let it as InlineCode:
                    look.isCode = true
                    prose.add(it.code, look)
                case is SoftBreak: prose.add(" ", look)
                case is LineBreak: prose.add("\n", look)
                case let it as InlineHTML: prose.add(it.rawHTML, look)
                case let it as Markdown.Link:
                    look.link = it.destination
                    write(it.children, look, into: &prose)
                // Fetching it would tell somebody that it was read, so it is a link.
                case let it as Image:
                    look.link = it.source
                    let name = it.plainText
                    prose.add(name.isEmpty ? it.source ?? "" : name, look)
                default:
                    if child is Strong { look.isStrong = true }
                    if child is Emphasis { look.isEmphasized = true }
                    if child is Strikethrough { look.isStruck = true }
                    write(child.children, look, into: &prose)
                }
            }
        }
    }

    /// The first word after the fence.
    static func language(_ info: String?) -> String? {
        guard let word = info?.split(whereSeparator: { $0 == " " || $0 == "," || $0 == "{" }).first
        else { return nil }
        return String(word)
    }

    /// What a click on `link` may open. The model wrote it, so other schemes stay text.
    public static func destination(_ link: String) -> URL? {
        guard let url = URL(string: link), let scheme = url.scheme?.lowercased(),
            ["http", "https", "mailto"].contains(scheme)
        else { return nil }
        return url
    }
}

/// The colors of a piece of code, in the kinds that Servo tells apart.
public struct Colored: Equatable, Sendable {
    public enum Kind: Sendable {
        case keyword, string, type, function, value, comment, number
    }

    public struct Span: Equatable, Sendable {
        /// In UTF-16 units.
        public var range: Range<Int>
        public var kind: Kind
    }

    public var spans: [Span]

    /// Read what highlight.js wrote: the code, escaped, with a `span` around each part.
    public init(html: String) {
        var spans: [Span] = []
        var at = 0
        var kinds: [Kind?] = []
        var from = 0
        func close() {
            if at > from, let kind = kinds.last ?? nil {
                if let last = spans.last, last.range.upperBound == from, last.kind == kind {
                    spans[spans.count - 1].range = last.range.lowerBound..<at
                } else {
                    spans.append(Span(range: from..<at, kind: kind))
                }
            }
            from = at
        }
        var units = html.utf16.makeIterator()
        while let unit = units.next() {
            switch unit {
            case 0x3c:
                var tag: [UInt16] = []
                while let next = units.next(), next != 0x3e { tag.append(next) }
                close()
                let words = String(decoding: tag, as: UTF16.self)
                if words.hasPrefix("/") {
                    _ = kinds.popLast()
                } else {
                    // Inside a string, what has no color of its own is still the string.
                    let kind = Colored.kind(of: words)
                    kinds.append(kind ?? kinds.last ?? nil)
                }
            case 0x26:
                // Each entity that it writes stands for one character.
                while let next = units.next(), next != 0x3b {}
                at += 1
            default: at += 1
            }
        }
        close()
        self.spans = spans
    }

    private static func kind(of tag: String) -> Kind? {
        guard let start = tag.range(of: "class=\"") else { return nil }
        let names = tag[start.upperBound...].prefix { $0 != "\"" }.split(separator: " ")
        func has(_ name: Substring) -> Bool { names.contains(name) }
        guard let first = names.first(where: { $0.hasPrefix("hljs-") })?.dropFirst(5) else {
            return nil
        }
        return switch first {
        case "keyword", "selector-tag", "tag", "name", "section", "meta", "doctag", "operator":
            .keyword
        case "string", "regexp", "addition", "link", "quote": .string
        case "type", "built_in", "class": .type
        case "title": has("class_") ? .type : .function
        case "attr", "attribute", "variable", "template-variable", "property", "params",
            "selector-class", "selector-id":
            first == "params" ? nil : .value
        case "comment": .comment
        case "number", "literal", "symbol", "bullet": .number
        default: nil
        }
    }
}
