import AppKit
import XCTest

@testable import ServoUI

@MainActor
final class FieldTests: XCTestCase {
    func testMarkdownIsStyledWhileItIsTyped() throws {
        let view = FieldText.make()
        func color(_ at: Int) -> NSColor? {
            view.textStorage?.attribute(.foregroundColor, at: at, effectiveRange: nil) as? NSColor
        }
        func traits(_ at: Int) -> NSFontDescriptor.SymbolicTraits? {
            (view.textStorage?.attribute(.font, at: at, effectiveRange: nil) as? NSFont)?
                .fontDescriptor.symbolicTraits
        }
        view.string = "a **b** `c`"
        view.style()
        XCTAssertEqual(view.string, "a **b** `c`")
        XCTAssertEqual(color(2), Look.dim)
        XCTAssertEqual(color(4), Look.ink)
        XCTAssertEqual(traits(4)?.contains(.bold), true)
        XCTAssertEqual(color(9), Look.blue)
        XCTAssertEqual(traits(9)?.contains(.monoSpace), true)
        // Once a mark is gone, so is its look.
        view.string = "a **b"
        view.style()
        XCTAssertEqual(color(4), Look.ink)
        XCTAssertEqual(traits(4)?.contains(.bold), false)
    }
}
