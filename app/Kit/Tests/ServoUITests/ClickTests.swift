import AppKit
import ServoProtocol
import SwiftUI
import XCTest

@testable import ServoKit
@testable import ServoUI

/// Clicks and drags in a session, in a window that is never shown.
@MainActor final class ClickTests: XCTestCase {
    @MainActor private struct Stage {
        let conversation: Conversation
        let place: Place
        let window: NSWindow
        let table: ReaderTable

        var reader: Reader { table.reader! }

        func row(_ at: Int) throws -> RowView {
            try XCTUnwrap(table.view(atColumn: 0, row: at, makeIfNecessary: true) as? RowView)
        }

        /// A place in the column of the row `at`, in the window.
        func spot(_ at: Int, _ x: CGFloat, _ y: CGFloat) throws -> CGPoint {
            let row = try row(at)
            return row.convert(CGPoint(x: row.inset + x, y: y), to: nil)
        }

        func hit(_ point: CGPoint) -> NSView? { window.contentView?.superview?.hitTest(point) }

        func isTable(_ point: CGPoint) -> Bool { hit(point)?.isDescendant(of: table) ?? false }

        /// Press at the first place, drag to the others, and let go at the last.
        ///
        /// A window gives no events to its views until it is shown, so this does what it would:
        /// the view that is hit gets all of them.
        func press(_ points: CGPoint...) throws {
            let view = try XCTUnwrap(hit(points[0]))
            view.mouseDown(with: try event(.leftMouseDown, points[0]))
            for point in points.dropFirst() {
                view.mouseDragged(with: try event(.leftMouseDragged, point))
            }
            view.mouseUp(with: try event(.leftMouseUp, points.last!))
        }

        /// Press at the first place, drag to the second, and stay there for a while.
        func hold(_ from: CGPoint, _ to: CGPoint, _ then: () -> Void = {}) async throws {
            let view = try XCTUnwrap(hit(from))
            view.mouseDown(with: try event(.leftMouseDown, from))
            view.mouseDragged(with: try event(.leftMouseDragged, to))
            then()
            try await Task.sleep(for: .milliseconds(600))
            view.mouseUp(with: try event(.leftMouseUp, to))
        }

        private func event(_ kind: NSEvent.EventType, _ point: CGPoint) throws -> NSEvent {
            try XCTUnwrap(
                NSEvent.mouseEvent(
                    with: kind, location: point, modifierFlags: [], timestamp: 0,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                    clickCount: 1, pressure: 1))
        }
    }

    private func block(
        _ order: UInt64, _ content: Servo.Block.Content, folds: Bool = false,
        state: Servo.BlockState = .done, counts: Servo.Counts? = nil
    ) -> Servo.Block {
        Servo.Block(
            counts: counts, folds: folds, id: Servo.BlockId(rawValue: "0.\(order)"), order: order,
            state: state, text: "", content: content)
    }

    private func stage(more: [Servo.Block] = [], grows: Bool = false) async throws -> Stage {
        let desk = Desk(folder: FileManager.default.temporaryDirectory)
        let conversation = desk.newConversation(in: "/tmp/\(UUID().uuidString)/api")
        conversation.stage = .stored
        let words = String(repeating: "Some words of it. ", count: 50)
        conversation.transcript.replay(
            [
                block(1, .user(.init(message: "Add a rate limiter to the API."))),
                block(
                    2, .thought(.init(markdown: "I should look first.", tookMs: 3100)),
                    folds: true, counts: .init(thoughtMs: 3100)),
                block(
                    3,
                    .command(
                        .init(
                            command: "cargo test", description: "Run the tests", exitCode: 0,
                            ran: .ok, tookMs: 4200)), folds: true, counts: .init(commands: 1)),
                block(4, .reply(.init(markdown: words))),
            ] + more)
        let place = Place(desk)
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: 1000, height: 700),
            styleMask: [.titled, .fullSizeContentView], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let view = SessionView(conversation: conversation, place: place, desk: desk)
        if grows {
            // It is as small as it can be before it gets its size.
            window.contentViewController = NSHostingController(rootView: view)
            window.setContentSize(CGSize(width: 1000, height: 700))
        } else {
            let host = NSHostingView(rootView: view)
            host.sizingOptions = []
            window.contentView = host
        }
        window.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(700))
        window.layoutIfNeeded()
        return Stage(
            conversation: conversation, place: place, window: window,
            table: try XCTUnwrap(find(ReaderTable.self, in: window.contentView!)))
    }

    private func find<Found: NSView>(_ kind: Found.Type, in view: NSView) -> Found? {
        if let found = view as? Found { return found }
        return view.subviews.lazy.compactMap { self.find(kind, in: $0) }.first
    }

    func testItOpensAtItsEndInAWindowThatGrows() async throws {
        let words = String(repeating: "More words of it. ", count: 200)
        for more in [[], [block(5, .reply(.init(markdown: words)))]] {
            let stage = try await stage(more: more, grows: true)
            XCTAssertEqual(
                stage.reader.scroll.contentView.bounds.minY, stage.reader.end, accuracy: 1)
            XCTAssertFalse(stage.place.reading.isAway)
        }
    }

    func testAClickOpensAFoldedLine() async throws {
        let stage = try await stage()
        XCTAssertEqual(stage.table.numberOfRows, 3)
        let line = try XCTUnwrap(
            try stage.row(1).laid?.buttons.first { $0.press == .toggle }
        ).rect
        let spot = try stage.spot(1, line.minX + 20, line.midY)
        try stage.press(spot)
        XCTAssertEqual(stage.table.numberOfRows, 5)
        try stage.press(spot)
        XCTAssertEqual(stage.table.numberOfRows, 3)
    }

    func testADragSelectsText() async throws {
        let stage = try await stage()
        try stage.press(try stage.spot(2, 1, 40), try stage.spot(2, 300, 40))
        XCTAssertGreaterThan(stage.reader.selection()?.count ?? 0, 20)
    }

    /// A drag moves nothing until it is past an edge of what is seen, wherever that is.
    func testADragScrollsOnlyPastTheEdge() async throws {
        let stage = try await stage(
            more: (5...30).map {
                block($0, .reply(.init(markdown: String(repeating: "More. ", count: 300))))
            })
        let scroll = stage.reader.scroll
        let clip = scroll.contentView
        clip.scroll(to: CGPoint(x: 0, y: 900))
        scroll.reflectScrolledClipView(clip)
        try await Task.sleep(for: .milliseconds(200))
        let foot = scroll.foot
        let start = CGPoint(x: 400, y: 500)
        for y in [560, 400, 300, foot + 10] {
            try await stage.hold(start, CGPoint(x: 600, y: y))
            XCTAssertEqual(clip.bounds.minY, 900, accuracy: 0.5, "\(y) of \(foot)")
            XCTAssertNotNil(stage.reader.selection())
        }
        try await stage.hold(start, CGPoint(x: 600, y: foot - 40))
        let down = clip.bounds.minY
        XCTAssertGreaterThan(down, 920)
        XCTAssertLessThan(down, stage.reader.end)
        try await stage.hold(start, CGPoint(x: 600, y: 690))
        XCTAssertLessThan(clip.bounds.minY, down - 20)
        // What comes meanwhile leaves the text under the pointer where it is.
        stage.reader.goToEnd()
        let end = clip.bounds.minY
        try await stage.hold(start, CGPoint(x: 600, y: 400)) {
            let words = String(repeating: "New. ", count: 900)
            stage.conversation.told(.viewBlock(block(31, .reply(.init(markdown: words)))))
        }
        XCTAssertEqual(clip.bounds.minY, end, accuracy: 0.5)
        XCTAssertGreaterThan(stage.reader.end, end + 100)
        XCTAssert(stage.place.reading.isAway)
        // A click with a hand that shakes is a click.
        try stage.press(start, CGPoint(x: 401, y: 501))
        XCTAssertNil(stage.reader.selection())
    }

    /// The room below the end lies over the rows, and what floats over them has its own clicks.
    func testClicksGoToWhatIsSeen() async throws {
        let item = Servo.PermissionItem(
            cause: .mode(.init(mode: .manual, source: "/tmp/config.json")), end: 8, kind: .command,
            start: 0, suggested: "git push", verdict: .ask)
        let ask = Servo.Block.Content.permission(
            .init(items: [item], line: "git push", permissionId: .init(rawValue: "p")))
        for hasCard in [false, true] {
            // More than there is room for, so that a row is everywhere.
            let words = String(repeating: "More words of it. ", count: 300)
            let stage = try await stage(more: [block(5, .reply(.init(markdown: words)))])
            if hasCard {
                stage.conversation.told(.viewBlock(block(9, ask, state: .live)))
                try await Task.sleep(for: .milliseconds(500))
                stage.window.layoutIfNeeded()
            }
            let scroll = stage.reader.scroll
            let foot = scroll.foot
            XCTAssert(hasCard ? foot > 200 : foot < 150, "\(foot)")
            // The scroller is at the right of the last one.
            for x in [20.0, 120, 500, 975] {
                for y in stride(from: foot + 4, to: 700 - scroll.contentInsets.top - 4, by: 40) {
                    let point = CGPoint(x: x, y: y)
                    XCTAssert(stage.isTable(point), "\(point) of \(foot)")
                }
            }
            let field = try XCTUnwrap(find(FieldText.self, in: stage.window.contentView!))
            let inField = field.convert(CGPoint(x: 20, y: 10), to: nil)
            XCTAssert(stage.hit(inField)?.isDescendant(of: field) ?? false)
            // Nothing in the foot reaches a row that is hidden behind it.
            for y in stride(from: 4, to: foot - 12, by: 12) {
                XCTAssertFalse(stage.isTable(CGPoint(x: 500, y: y)), "\(y) of \(foot)")
            }
        }
    }

    func testTheButtonToTheEndIsBeforeTheText() async throws {
        let stage = try await stage(
            more: (5...30).map {
                block($0, .reply(.init(markdown: String(repeating: "More. ", count: 300))))
            })
        let foot = stage.reader.scroll.foot
        let button = CGPoint(x: 500, y: foot + 20)
        XCTAssert(stage.isTable(button))
        let clip = stage.reader.scroll.contentView
        clip.scroll(to: CGPoint(x: 0, y: 300))
        stage.reader.scroll.reflectScrolledClipView(clip)
        try await Task.sleep(for: .milliseconds(500))
        stage.window.layoutIfNeeded()
        XCTAssert(stage.place.reading.isAway)
        XCTAssertFalse(stage.isTable(button))
        XCTAssert(stage.isTable(CGPoint(x: 400, y: foot + 20)))
    }
}
