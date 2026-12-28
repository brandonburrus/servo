import XCTest

@testable import ServoKit

final class RichTests: XCTestCase {
    private func lines(_ markdown: String) -> [String] {
        Rich.slabs(markdown).map { slab in
            let before =
                String(repeating: ">", count: slab.quotes)
                + String(repeating: " ", count: slab.indent)
                + (slab.marker.map { "\($0) " } ?? "") + (slab.isTight ? "~" : "")
            let said =
                switch slab.content {
                case .paragraph(let it): it.text
                case .heading(let it, let level): "h\(level) \(it.text)"
                case .code(let it, let language): "[\(language ?? "")] \(it)"
                case .table(let it):
                    it.rows.map { $0.map(\.text).joined(separator: "|") }
                        .joined(separator: "/")
                case .rule: "---"
                }
            return before + said
        }
    }

    func testALineThatIsOnlyBoldIsATitle() {
        let titles = Rich.slabs(
            "# a\n\n**b**\n\n**c**:\n\n**d `e` *f***\n\n**g** h\n\ni **j**\n\n- **k**\n\n> **l**\n\nm"
        ).filter(\.isTitle).map { $0.prose?.text }
        XCTAssertEqual(titles, ["a", "b", "c:", "d e f"])
    }

    func testWhatIsInOneQuoteIsKnown() {
        let slabs = Rich.slabs("> a\n>\n> b\n>\n> > c\n\n---\n\n> d\n\n<!-- -->\n\n> e")
        XCTAssertEqual(slabs.filter { $0.quotes > 0 }.map(\.openQuotes), [0, 1, 1, 0, 0])
    }

    func testAlertsHaveTheirNames() {
        let slabs = Rich.slabs("> [!WARNING]\n> A **clock** is off.\n>\n> - one\n\n> [!no] it")
        XCTAssertEqual(
            slabs.map { $0.prose?.text }, ["Warning", "A clock is off.", "one", "[!no] it"])
        XCTAssertEqual(slabs.map(\.alert), [.warning, .warning, .warning, nil])
        XCTAssertEqual(slabs[1].prose?.spans.map(\.range), [2..<7])
    }

    func testEveryKindOfBlock() {
        XCTAssertEqual(
            lines(
                """
                # Title
                It's "plain"
                and goes on.

                - one
                - two
                  1. inner
                - [x] done

                  still two

                > quoted
                > - in it

                ```swift title="a"
                let a = 1

                ```

                | A | B |
                |---|--:|
                | 1 | `2` |

                ---
                <b>html</b>
                """),
            [
                "h1 Title", "It's \"plain\" and goes on.", " • one", " • ~two", "  1. ~inner",
                " ☑ ~done", " still two", ">quoted", "> • in it", "[swift] let a = 1\n",
                "A|B/1|2", "---", "<b>html</b>",
            ])
    }

    func testLooksCoverWhatTheySay() throws {
        let slabs = Rich.slabs("a **b *c*** `d` ~~e~~ [f 😀](https://x.y) ![g](http://z/g.png)")
        guard case .paragraph(let prose) = try XCTUnwrap(slabs.first).content else {
            return XCTFail("\(slabs)")
        }
        XCTAssertEqual(prose.text, "a b c d e f 😀 g")
        let said = prose.spans.map { span in
            let text = String(decoding: Array(prose.text.utf16)[span.range], as: UTF16.self)
            let look = span.look
            let marks = [
                look.isStrong ? "strong" : nil, look.isEmphasized ? "em" : nil,
                look.isCode ? "code" : nil, look.isStruck ? "struck" : nil, look.link,
            ]
            return "\(text): \(marks.compactMap(\.self).joined(separator: " "))"
        }
        XCTAssertEqual(
            said,
            [
                "b : strong", "c: strong em", "d: code", "e: struck", "f 😀: https://x.y",
                "g: http://z/g.png",
            ])
        XCTAssertNotNil(Rich.destination("https://x.y"))
        XCTAssertNil(Rich.destination("file:///etc/passwd"))
        XCTAssertNil(Rich.destination("servo://x"))
    }

    func testTextThatNestsTooDeepIsShownAsItIs() {
        for one in [">", "- ", "[", "*a ", "1. "] {
            let text = String(repeating: one, count: 20_000)
            XCTAssertEqual(Rich.slabs(text), [Slab(content: .paragraph(Prose(text)))])
            // As deep as it is still read.
            XCTAssertFalse(
                Rich.slabs(String(repeating: one, count: Rich.mostNesting / 2) + "x").isEmpty)
        }
        // Long, and not deep.
        let long = String(repeating: "**a** and _b_ in `c` [d](e) ", count: 2000)
        XCTAssertGreaterThan(Rich.slabs(long)[0].prose?.spans.count ?? 0, 7000)
        XCTAssertEqual(lines(String(repeating: "-", count: 5000)), ["---"])
    }

    func testAnUnfinishedReplyIsRead() {
        XCTAssertEqual(lines("Here:\n\n```py\nprint("), ["Here:", "[py] print("])
        XCTAssertEqual(lines("- "), [" • "])
        XCTAssertEqual(lines(""), [])
    }

    func testColorsOfHighlightJs() {
        let html =
            #"<span class="hljs-keyword">let</span> a = <span class="hljs-string">&quot;😀<span class="hljs-subst">\(<span class="hljs-number">1</span>)</span>&quot;</span> <span class="hljs-title function_">f</span>"#
        // let a = "😀\(1)" f
        XCTAssertEqual(
            Colored(html: html).spans,
            [
                .init(range: 0..<3, kind: .keyword), .init(range: 8..<13, kind: .string),
                .init(range: 13..<14, kind: .number), .init(range: 14..<16, kind: .string),
                .init(range: 17..<18, kind: .function),
            ])
    }
}
