import AppKit
import XCTest

@testable import ServoUI

@MainActor
final class FieldTests: XCTestCase {
    func testTheLightGoesAroundTheField() {
        let field = CGRect(x: 0, y: 0, width: 600, height: 48)
        let way = OrbitView.way(around: field, corner: 24)
        XCTAssertEqual(way.boundingBoxOfPath.minX, 0, accuracy: 0.1)
        XCTAssertEqual(way.boundingBoxOfPath.maxX, 600, accuracy: 0.1)
        XCTAssertEqual(way.boundingBoxOfPath.height, 48, accuracy: 0.1)
        // It ends where it begins, in the middle of the upper edge.
        XCTAssertEqual(way.currentPoint, CGPoint(x: 300, y: 0))
        let view = OrbitView(corner: 24)
        view.frame = field
        XCTAssertNil(view.hitTest(CGPoint(x: 300, y: 1)))
    }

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
        XCTAssertEqual(color(9), Look.ink)
        XCTAssertEqual(traits(9)?.contains(.monoSpace), true)
        // Once a mark is gone, so is its look.
        view.string = "a **b"
        view.style()
        XCTAssertEqual(color(4), Look.ink)
        XCTAssertEqual(traits(4)?.contains(.bold), false)
    }
}
