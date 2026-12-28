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
        ])
        transcript.toggle(1)
        transcript.toggle(3)
        return transcript.rows
    }

    /// Every row below the other, as the table has them.
    private func picture(_ rows: [Row], width: CGFloat, dark: Bool) async -> NSBitmapImageRep {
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
            let layout = composer.lay(.init(row: row, cost: "$0.40"))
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

    /// `SERVO_PICTURES` names a folder to look at what is drawn.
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
            if let folder = ProcessInfo.processInfo.environment["SERVO_PICTURES"] {
                try image.representation(using: .png, properties: [:])!
                    .write(to: URL(filePath: folder).appending(path: "rows-\(name).png"))
            }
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
