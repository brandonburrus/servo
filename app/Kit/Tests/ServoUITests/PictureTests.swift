import AppKit
import ServoKit
import ServoProtocol
import SwiftUI
import XCTest

@testable import ServoUI

/// Draws the conversation without a window, and looks at what is on it.
@MainActor final class PictureTests: XCTestCase {
    private func block(
        _ order: UInt64, _ content: Servo.Block.Content, folds: Bool = false,
        state: Servo.BlockState = .done, text: String = "", counts: Servo.Counts? = nil
    ) -> Servo.Block {
        Servo.Block(
            counts: counts, folds: folds, id: Servo.BlockId(rawValue: "0.\(order)"), order: order,
            state: state, text: text, content: content)
    }

    private let markdown = """
        ## What changed

        The limiter keeps **one bucket** per key in a `DashMap`, so *no lock* is held across the
        whole map. See [the crate](https://docs.rs/dashmap) for `~~how~~` it shards.

        - It refills on read, so there is no timer, and a key that nobody asks for costs nothing
          until it is dropped.
        - Tests:
          1. burst
          2. refill
        - [x] done

        > A quote that says something longer than one line would, so that it wraps around and the
        > bar beside it is as high as it is.

        > [!WARNING]
        > Two servers with their own clocks refill at their own pace.
        >
        > - Each has its own bucket

        ```rust
        /// Takes one token.
        pub fn take(&self, key: &str) -> Result<(), Limited> {
            let mut bucket = self.buckets.entry(key.to_owned()).or_insert(Bucket::full());
            if bucket.tokens < 1.0 { return Err(Limited { after: 0.5 }); }
            Ok(())
        }
        ```

        | Name | Requests | Note |
        |---|--:|:-:|
        | `burst` | 12,000 | A longer note that has to wrap when there is no room for it here |
        | refill | 3 | no |

        ---
        """

    private func rows() -> [Row] {
        let transcript = Transcript()
        let run = Servo.CommandBlock(
            command: "cargo test --all", description: "Run the tests", exitCode: 1,
            output: .init(
                binary: false, bytes: 40, end: "test limiter::refills ... FAILED\n", more: false),
            ran: .failed, tookMs: 4200)
        let live = Servo.CommandBlock(
            command: "cargo build --release", description: "Build it", ran: .running)
        transcript.replay([
            block(
                1, .user(.init(message: "Add a rate limiter to the API.\nKeep it small, please."))),
            block(
                2, .thought(.init(markdown: "I should look first.", tookMs: 3100)), folds: true,
                counts: .init(thoughtMs: 3100)),
            block(3, .command(run), folds: true, counts: .init(commands: 1)),
            block(4, .reply(.init(markdown: markdown))),
            block(
                5,
                .turnEnd(.init(inputTokens: 1, outputTokens: 1, reason: .completed, tookMs: 21_000))
            ),
            block(
                6, .failure(.init(hint: "Check the key in the settings.", retryable: true)),
                text: "The provider refused the key"),
            block(7, .command(live), state: .live),
            block(
                8, .thought(.init(markdown: "**The limiter** refills too early.\n\nSo I look.")),
                folds: true, state: .live),
        ])
        transcript.toggle(1)
        transcript.toggle(3)
        return transcript.rows
    }

    /// Every row below the other, as the table has them.
    private func picture(
        _ rows: [Row], width: CGFloat, dark: Bool, remedies: [Failed.Remedy] = [.tryAgain]
    ) async -> NSBitmapImageRep {
        let composer = Composer(width: width - 2 * Look.margin)
        for row in rows {
            for code in composer.lay(.init(row: row)).plain {
                await Painter.shared.paint(code.text, code.language)
            }
        }
        let page = Page(frame: .zero)
        page.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        var y: CGFloat = 10
        for row in rows {
            // What is new begins with the failure.
            let since = row.id.order == rows.dropLast(2).last?.id.order ? "14:02" : nil
            let layout = composer.lay(
                .init(row: row, cost: "$0.40", remedies: remedies, since: since))
            let view = RowView(frame: CGRect(x: 0, y: y, width: width, height: layout.height))
            view.show(layout)
            view.isUnderPointer = true
            page.addSubview(view)
            y += layout.height
        }
        page.frame = CGRect(x: 0, y: 0, width: width, height: y + 10)
        page.layoutSubtreeIfNeeded()
        let image = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(width * 2), pixelsHigh: Int((y + 10) * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        image.size = page.bounds.size
        page.cacheDisplay(in: page.bounds, to: image)
        return image
    }

    private final class Page: NSView {
        override var isFlipped: Bool { true }
        override func draw(_ dirty: NSRect) {
            Look.base.setFill()
            dirty.fill()
        }
    }

    func testTheControlsAreBelowTheMessage() {
        let user = block(1, .user(.init(message: "Add a rate limiter")))
        let reply = block(2, .reply(.init(markdown: "It is there.")))
        let transcript = Transcript()
        transcript.replay([user, reply])
        for row in transcript.rows {
            let layout = Composer(width: 700).lay(.init(row: row))
            let text = layout.pieces.map { $0.origin.y + $0.box.size.height }.max()!
            let button = layout.buttons[0].rect
            XCTAssertGreaterThanOrEqual(button.minY, text)
            XCTAssertLessThanOrEqual(button.maxY, layout.height)
            XCTAssertLessThanOrEqual(button.maxX, 700)
        }
    }

    func testEachIconIsThere() throws {
        for kind in Words.Kind.allCases {
            XCTAssertEqual(Icons.image(of: kind)?.size, CGSize(width: 24, height: 24), "\(kind)")
        }
        // AppKit leaves out the rest of a path that it cannot read, which goes to the bottom here.
        let image = try XCTUnwrap(Icons.image(of: .mcp)?.tiffRepresentation)
        let drawn = try XCTUnwrap(NSBitmapImageRep(data: image))
        let bottom = drawn.pixelsHigh * 22 / 24
        let isThere = (0..<drawn.pixelsWide).contains {
            drawn.colorAt(x: $0, y: bottom)!.alphaComponent > 0.5
        }
        XCTAssertTrue(isThere)
    }

    /// A long thought has a room of its own, and what is out of it is not there for the pointer.
    func testALongThoughtScrollsInItsRoom() async throws {
        let lines = (1...60).map { "Line \($0) of what it thought about." }
        func rows(_ count: Int, live: Bool) -> [Row] {
            let text = lines.prefix(count).joined(separator: "\n\n")
            let transcript = Transcript()
            transcript.replay([
                block(
                    1, .thought(.init(markdown: text, tookMs: live ? nil : 9000)), folds: true,
                    state: live ? .live : .done)
            ])
            transcript.toggle(0)
            return transcript.rows
        }
        let composer = Composer(width: 600)
        XCTAssertNil(composer.lay(.init(row: rows(3, live: false)[0])).pane)
        let done = composer.lay(.init(row: rows(60, live: false)[0]))
        XCTAssertLessThan(done.height, 300)
        XCTAssertEqual(done.pane?.offset, 0)
        let point = CGPoint(x: 100, y: try XCTUnwrap(done.pane).rect.minY + 8)
        let first = done.offset(at: point)
        XCTAssertTrue(done.scroll(by: 300))
        XCTAssertGreaterThan(done.offset(at: point), first)
        // The line above it is still its own.
        XCTAssertEqual(done.button(at: CGPoint(x: 100, y: 12))?.press, .toggle)
        XCTAssertLessThan(done.offset(at: CGPoint(x: 60, y: 12)), 20)
        XCTAssertTrue(done.scroll(by: .infinity))
        XCTAssertFalse(done.scroll(by: 10))
        XCTAssertTrue(done.text(in: NSRange(location: 0, length: done.length)).contains("Line 60"))
        // One that goes on follows its end, until the owner scrolls away from it.
        let live = composer.lay(.init(row: rows(40, live: true)[0]))
        XCTAssertEqual(live.pane?.offset, live.pane?.most)
        let more = composer.lay(.init(row: rows(50, live: true)[0]), after: live)
        XCTAssertEqual(more.pane?.offset, more.pane?.most)
        more.scroll(by: -200)
        let last = composer.lay(.init(row: rows(60, live: true)[0]), after: more)
        XCTAssertEqual(last.pane?.offset, more.pane?.offset)
        for dark in [true, false] {
            try keep(
                await picture(rows(60, live: false), width: 700, dark: dark),
                "thought-\(dark ? "dark" : "light")")
        }
    }

    /// What comes fades in, and the ground of the code that it is in stays as it is.
    func testOnlyTheTextFades() throws {
        func layout(_ code: String) -> RowLayout {
            let transcript = Transcript()
            let markdown = "```\nlet a = 1;\n" + code
            transcript.replay([block(1, .reply(.init(markdown: markdown)), state: .live)])
            return Composer(width: 400).lay(.init(row: transcript.rows[0]))
        }
        func color(_ view: RowView, _ point: CGPoint) throws -> NSColor {
            let image = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: image)
            let scale = CGFloat(image.pixelsWide) / view.bounds.width
            return try XCTUnwrap(image.colorAt(x: Int(point.x * scale), y: Int(point.y * scale)))
        }
        let after = layout("              b")
        let view = RowView(frame: CGRect(x: 0, y: 0, width: 400, height: after.height))
        view.show(layout(""))
        view.show(after)
        let piece = try XCTUnwrap(after.pieces.last)
        // In the spaces before the letter.
        let spot = CGPoint(
            x: view.inset + piece.origin.x + 30, y: piece.origin.y + piece.box.size.height - 6)
        let beside = CGPoint(x: view.inset + 395, y: spot.y)
        XCTAssertGreaterThan(try color(view, beside).alphaComponent, 0)
        XCTAssertEqual(
            try color(view, spot).alphaComponent, try color(view, beside).alphaComponent,
            accuracy: 0.01)
    }

    func testTheFontsAreItsOwn() {
        XCTAssertEqual(Look.text(15).fontName, "Geist-Regular")
        XCTAssertEqual(Look.text(13, weight: .medium).fontName, "Geist-Medium")
        XCTAssertEqual(Look.mono(12.5).fontName, "JetBrainsMono-Regular")
        XCTAssertEqual(Look.mono(12.5, italic: true).fontName, "JetBrainsMono-Italic")
        let strong = Look.styled(Look.text(15), bold: true)
        XCTAssertEqual(strong.fontName, "Geist-Strong")
        XCTAssertEqual(Look.styled(strong, italic: true).fontName, "Geist-StrongItalic")
        XCTAssertEqual(
            Look.styled(Look.text(19, weight: .semibold), italic: true).fontName,
            "Geist-SemiBoldItalic")
        func wide(_ text: String, _ font: NSFont) -> CGFloat {
            NSAttributedString(string: text, attributes: [.font: font]).size().width
        }
        let even = Look.text(12, isEven: true)
        XCTAssertEqual(wide("111", even), wide("888", even), accuracy: 0.01)
        // What a font doesn't have comes from the system.
        XCTAssertGreaterThan(wide("→ ✓ 日本", Look.text(15)), 40)
        // An arrow in code is the two characters that were typed.
        let line = CTLineCreateWithAttributedString(
            NSAttributedString(string: "->", attributes: [.font: Look.mono(12.5)]))
        let run = (CTLineGetGlyphRuns(line) as! [CTRun])[0]
        var glyphs = [CGGlyph](repeating: 0, count: 2)
        CTRunGetGlyphs(run, CFRange(location: 0, length: 2), &glyphs)
        var plain = [CGGlyph](repeating: 0, count: 2)
        CTFontGetGlyphsForCharacters(Look.mono(12.5) as CTFont, Array("->".utf16), &plain, 2)
        XCTAssertEqual(glyphs, plain)
    }

    /// `SERVO_PICTURES` names a folder to look at what is drawn.
    private func keep(_ image: NSBitmapImageRep, _ name: String) throws {
        guard let folder = ProcessInfo.processInfo.environment["SERVO_PICTURES"] else { return }
        try image.representation(using: .png, properties: [:])!
            .write(to: URL(filePath: folder).appending(path: "\(name).png"))
    }

    func testEveryKindOfRowIsDrawn() async throws {
        let rows = rows()
        XCTAssertGreaterThan(rows.count, 7)
        for (name, width, dark) in [
            ("dark", 760.0, true), ("light", 760, false), ("narrow", 380, true),
        ] {
            let image = await picture(rows, width: width, dark: dark)
            var colors = Set<UInt32>()
            for x in stride(from: 0, to: image.pixelsWide, by: 7) {
                for y in stride(from: 0, to: image.pixelsHigh, by: 5) {
                    let color = image.colorAt(x: x, y: y)!
                    colors.insert(
                        UInt32(color.redComponent * 15) << 8 | UInt32(color.greenComponent * 15)
                            << 4
                            | UInt32(color.blueComponent * 15))
                }
            }
            XCTAssertGreaterThan(colors.count, 40, name)
            try keep(image, "rows-\(name)")
        }
    }

    func testWhatIsSelectedIsCopiedAsItReads() throws {
        let layout = Composer(width: 640).lay(
            .init(
                row: rows().first {
                    if case .block(let block, _, _) = $0.content, case .reply = block.content {
                        true
                    } else {
                        false
                    }
                }!))
        let text = layout.text(in: NSRange(location: 0, length: layout.length))
        XCTAssert(
            text.hasPrefix("## What changed\n\nThe limiter keeps one bucket per key in a DashMap"),
            text)
        XCTAssert(text.contains("• Tests:\n  1. burst\n  2. refill\n☑ done"), text)
        XCTAssert(text.contains("Name\tRequests\tNote\nburst\t12,000\t"), text)
        // A place on screen is the same place in the text.
        for piece in layout.pieces where piece.box.length > 4 {
            let rect = piece.box.rects(of: NSRange(location: 2, length: 1), selecting: false)[0]
            let point = CGPoint(x: piece.origin.x + rect.minX + 1, y: piece.origin.y + rect.midY)
            XCTAssertEqual(layout.offset(at: point), piece.start + 2, piece.box.string)
        }
    }

    func testAFailedTurnHasItsButton() async throws {
        let transcript = Transcript()
        transcript.replay([
            block(
                1,
                .failure(
                    .init(hint: "Compact it to go on, or begin a new session.", retryable: false)),
                text: "The conversation is longer than the model can read")
        ])
        for (name, width, dark) in [
            ("dark", 760.0, true), ("light", 760, false), ("narrow", 380, true),
        ] {
            let image = await picture(
                transcript.rows, width: width, dark: dark, remedies: [.compact])
            try keep(image, "failed-\(name)")
        }
        for width in [704.0, 324] {
            let layout = Composer(width: width)
                .lay(.init(row: transcript.rows[0], remedies: [.compact]))
            let button = try XCTUnwrap(layout.buttons.first { $0.press == .remedy(.compact) })
            XCTAssertLessThanOrEqual(button.rect.maxX, width - 14)
            for piece in layout.pieces {
                let text = CGRect(origin: piece.origin, size: piece.box.size)
                XCTAssertFalse(text.intersects(button.rect))
            }
        }
    }

    func testLinesAreAsHighAsTheyShouldBe() {
        for (font, height) in [
            (Look.text(15), 24.0), (Look.text(13), 20), (Look.mono(12.5), 20),
            (Look.text(19, weight: .semibold), 27),
        ] {
            let look = Look.attributes(font, Look.ink, height: height)
            let box = TextBox(
                NSAttributedString(string: "Mon\nMon\nMon", attributes: look), width: 300)
            XCTAssertEqual(box.size.height, 3 * height)
            // The capital letter of the second line is in the middle of it.
            let capital = ink(of: box).filter { $0 > height && $0 < 2 * height }
            XCTAssertEqual(
                (capital.min()! + capital.max()!) / 2, height * 1.5, accuracy: 1.5, "\(font)")
        }
    }

    /// The heights at which `box` draws something in its first six points.
    private func ink(of box: TextBox) -> [CGFloat] {
        let high = Int(box.size.height * 2)
        let image = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 12, pixelsHigh: high, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: image)!.cgContext
        context.translateBy(x: 0, y: CGFloat(high))
        context.scaleBy(x: 2, y: -2)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
        box.draw(at: .zero, in: context, dirty: CGRect(origin: .zero, size: box.size))
        NSGraphicsContext.restoreGraphicsState()
        return (0..<high).filter { y in
            (0..<12).contains { image.colorAt(x: $0, y: y)!.alphaComponent > 0.5 }
        }.map { CGFloat($0) / 2 }
    }

    func testTheGroundOfCodeIsAsWideEverywhere() {
        let font = Look.mono(16 * 0.84)
        let code = NSAttributedString(string: "burst", attributes: [.font: font])
        let wide = code.size().width + 2 * TextBox.room(beside: font)
        for text in ["`burst`", "`burst`, now", "now `burst`", "now `burst` then", "(`burst`)"] {
            let transcript = Transcript()
            transcript.replay([block(1, .reply(.init(markdown: text)))])
            let box = Composer(width: 640).lay(.init(row: transcript.rows[0])).pieces[0].box
            let grounds = box.grounds(of: box.chips[0])
            XCTAssertEqual(grounds.count, 1, text)
            XCTAssertEqual(grounds[0].width, wide, accuracy: 0.1, text)
            XCTAssertGreaterThanOrEqual(grounds[0].minX, -0.1, text)
            XCTAssertEqual(grounds[0].midY, 13, text)
        }
    }

    func testShortCodeStaysOnOneLine() {
        let transcript = Transcript()
        let text = String(repeating: "Run `task docs:check-current` and then ", count: 12)
        transcript.replay([block(1, .reply(.init(markdown: text)))])
        for width in stride(from: 400.0, to: 700, by: 23) {
            let box = Composer(width: width).lay(.init(row: transcript.rows[0])).pieces[0].box
            XCTAssertEqual(box.chips.count, 12)
            for chip in box.chips { XCTAssertEqual(box.grounds(of: chip).count, 1, "\(width)") }
        }
    }

    func testTheSameTextIsLaidOnce() {
        let composer = Composer(width: 640)
        func row(_ text: String) -> Row {
            let transcript = Transcript()
            transcript.replay([block(1, .reply(.init(markdown: text)), state: .live)])
            return transcript.rows[0]
        }
        let one = composer.lay(.init(row: row("First.\n\nSecond")))
        let two = composer.lay(.init(row: row("First.\n\nSecond grows")), after: one)
        XCTAssert(one.pieces[0].box === two.pieces[0].box)
        XCTAssertFalse(one.pieces[1].box === two.pieces[1].box)
    }
}
