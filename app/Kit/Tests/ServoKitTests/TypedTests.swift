import XCTest

@testable import ServoKit

final class TypedTests: XCTestCase {
    private func said(_ text: String) -> [String] {
        Typed.parts(of: text).filter { $0.kind != .mark }.map {
            "\($0.kind): " + (text as NSString).substring(with: $0.range)
        }
    }

    func testMarkdownIsSeenWhileItIsTyped() {
        XCTAssertEqual(
            said("# Plan\nTwo **small** things, *now*:\n- Put `LEEWAY **x**` in\n2. ~~no~~\n> why"),
            [
                "heading: # Plan", "strong: **small**", "emphasized: *now*", "item: -",
                "code: `LEEWAY **x**`", "item: 2.", "struck: ~~no~~", "quote: > why",
            ])
        XCTAssertEqual(
            Typed.parts(of: "é **a**").filter { $0.kind == .mark }.map(\.range),
            [NSRange(location: 2, length: 2), NSRange(location: 5, length: 2)])
    }

    func testWhatOnlyLooksLikeItIsPlain() {
        for text in ["a * b * c", "snake_case_name", "#1 and #2", "2 ** 3 ** 4", "it's 3.5", "`"] {
            XCTAssertEqual(said(text), [], text)
        }
    }

    func testAFenceGoesOnUntilItIsClosed() {
        XCTAssertEqual(
            said("```rust\nlet **a**\n```\n**b**"), ["code: let **a**\n", "strong: **b**"])
        XCTAssertEqual(said("```\n# one\n# two"), ["code: # one\n", "code: # two"])
    }
}
