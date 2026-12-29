import ServoProtocol
import XCTest

@testable import ServoKit

/// Applies what a transcript says that changed, as a list on screen does.
@MainActor private final class Mirror: TranscriptWatcher {
    let transcript: Transcript
    var rows: [Row] = []

    init(_ transcript: Transcript) {
        self.transcript = transcript
        transcript.watch(self)
    }

    func rowsChanged(_ change: RowsChange) {
        switch change {
        case .all: rows = transcript.rows
        case .row(let at): rows[at] = transcript.rows[at]
        case .replaced(let at, let removed, let added):
            rows.replaceSubrange(at..<(at + removed), with: transcript.rows[at..<(at + added)])
        }
    }
}

/// XCTest on Linux runs what is on the main actor only when it is `async`.
@MainActor final class RowTests: XCTestCase {
    private func block(
        _ order: UInt64, _ content: Servo.Block.Content, folds: Bool = false,
        state: Servo.BlockState = .done, counts: Servo.Counts? = nil
    ) -> Servo.Block {
        Servo.Block(
            counts: counts, folds: folds, id: Servo.BlockId(rawValue: "0.\(order)"), order: order,
            state: state, text: "text \(order)", content: content)
    }

    private func reply(_ order: UInt64, _ text: String = "Yes", state: Servo.BlockState = .done)
        -> Servo.Block
    { block(order, .reply(.init(markdown: text)), state: state) }

    private func command(_ order: UInt64, state: Servo.BlockState = .done) -> Servo.Block {
        let command = Servo.CommandBlock(
            command: "make", description: "Build \(order)", ran: .ok, tookMs: 1000)
        return block(
            order, .command(command), folds: true, state: state, counts: .init(commands: 1))
    }

    private func said(_ rows: [Row]) -> [String] {
        rows.map { row in
            switch row.content {
            case .fold(let it): "\(it.isOpen ? "v" : ">") \(it.line)"
            case .block(let it, let isOpen, let isInside):
                (isInside ? "  " : "") + (isOpen ? "open " : "") + "\(it.order)"
            }
        }
    }

    func testFinishedWorkIsOnOneLineUntilItIsOpened() async {
        let transcript = Transcript()
        let mirror = Mirror(transcript)
        transcript.show(
            [reply(1), command(2), command(3), reply(4), command(5), command(6, state: .live)],
            older: false)
        XCTAssertEqual(said(mirror.rows), ["1", "> Ran 2 commands", "4", "5", "6"])
        transcript.toggle(1)
        transcript.toggle(2)
        XCTAssertEqual(
            said(mirror.rows),
            ["1", "v Ran 2 commands", "  open 2", "  3", "4", "5", "6"])
        // It grows and stays open.
        transcript.remove(Servo.BlockId(rawValue: "0.4"))
        XCTAssertEqual(
            said(mirror.rows),
            ["1", "v Ran 3 commands", "  open 2", "  3", "  5", "6"])
        transcript.toggle(1)
        XCTAssertEqual(said(mirror.rows), ["1", "> Ran 3 commands", "6"])
        XCTAssertEqual(mirror.rows, transcript.rows)
    }

    func testTheOwnerSaysHowMuchShows() async {
        let transcript = Transcript()
        let mirror = Mirror(transcript)
        transcript.show(
            [reply(1), command(2), command(3), reply(4), command(5)], older: false)
        let before = mirror.rows
        var detail = Detail()
        detail.folds = false
        transcript.detail = detail
        XCTAssertEqual(said(mirror.rows), ["1", "2", "3", "4", "5"])
        // All of them are laid out again.
        XCTAssertNotEqual(before.first, mirror.rows.first)
        detail.commands = .output
        transcript.detail = detail
        XCTAssertEqual(said(mirror.rows), ["1", "open 2", "open 3", "4", "open 5"])
        transcript.toggle(1)
        transcript.put(command(5))
        XCTAssertEqual(said(mirror.rows), ["1", "2", "open 3", "4", "open 5"])
        // Folded work stays one line until it is opened.
        detail.folds = true
        transcript.detail = detail
        XCTAssertEqual(said(mirror.rows), ["1", "> Ran 2 commands", "4", "5"])
        transcript.toggle(1)
        XCTAssertEqual(
            said(mirror.rows), ["1", "v Ran 2 commands", "  2", "  open 3", "4", "5"])
        XCTAssertEqual(mirror.rows, transcript.rows)
    }

    func testWorkThatStandsAloneHasOneLine() async {
        let transcript = Transcript()
        let mirror = Mirror(transcript)
        let thought = block(
            2, .thought(.init(markdown: "Let me see.", tookMs: 262)), folds: true,
            counts: .init(thoughtMs: 262))
        transcript.show([reply(1), thought, reply(4)], older: false)
        XCTAssertEqual(said(mirror.rows), ["1", "2", "4"])
        transcript.toggle(1)
        XCTAssertEqual(said(mirror.rows), ["1", "open 2", "4"])
        // More work beside it makes a line for both, which stays open.
        transcript.put(command(3))
        XCTAssertEqual(
            said(mirror.rows),
            ["1", "v Thought for 262ms and ran 1 command", "  2", "  3", "4"])
        transcript.toggle(1)
        transcript.remove(Servo.BlockId(rawValue: "0.3"))
        XCTAssertEqual(said(mirror.rows), ["1", "2", "4"])
    }

    func testWhatGrowsChangesOneRow() async {
        let transcript = Transcript()
        let mirror = Mirror(transcript)
        transcript.show([reply(1), reply(2, "Wh", state: .live)], older: false)
        transcript.grow(.init(add: "y?", id: Servo.BlockId(rawValue: "0.2"), part: .markdown))
        guard case .block(let block, _, _) = mirror.rows[1].content,
            case .reply(let it) = block.content
        else { return XCTFail() }
        XCTAssertEqual(it.markdown, "Why?")
        // One for a block that isn't there is passed over.
        transcript.grow(.init(add: "y?", id: Servo.BlockId(rawValue: "0.9"), part: .markdown))
        XCTAssertEqual(mirror.rows.count, 2)
    }

    func testOlderBlocksGoBefore() async {
        let transcript = Transcript()
        let mirror = Mirror(transcript)
        transcript.show([command(10), reply(11)], older: true)
        // It is before the first one, so it comes with its page.
        transcript.put(reply(3))
        XCTAssertEqual(said(mirror.rows), ["10", "11"])
        transcript.put(older: [reply(3), command(9)], hasMore: false)
        XCTAssertEqual(said(mirror.rows), ["3", "> Ran 2 commands", "11"])
        XCTAssertEqual(transcript.oldest?.rawValue, "0.3")
    }

    func testAnyChangesInAnyOrderAreToldRight() async {
        var random = Seeded(state: 7)
        for _ in 0..<60 {
            let transcript = Transcript()
            let mirror = Mirror(transcript)
            transcript.show([reply(500)], older: false)
            for _ in 0..<80 {
                let order = UInt64.random(in: 1...40, using: &random)
                switch Int.random(in: 0..<10, using: &random) {
                case 0: transcript.remove(Servo.BlockId(rawValue: "0.\(order)"))
                case 1: transcript.toggle(Int.random(in: 0..<20, using: &random))
                case 2, 3, 4: transcript.put(reply(order, order % 7 == 0 ? "" : "Yes"))
                case 5: transcript.put(command(order, state: .live))
                default: transcript.put(command(order))
                }
                XCTAssertEqual(mirror.rows, transcript.rows)
                XCTAssertEqual(Set(mirror.rows.map(\.id)).count, mirror.rows.count)
            }
        }
    }

    func testManyBlocksAreLaidQuickly() async {
        let blocks = (1...30_000).map { $0 % 3 == 0 ? reply($0) : command($0) }
        let transcript = Transcript()
        transcript.show(blocks, older: false)
        let took = ContinuousClock().measure { transcript.put(command(30_001)) }
        // An unoptimized build needs about a tenth of this.
        XCTAssertLessThan(took, .seconds(1))
    }
}

struct Seeded: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 {
        state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
        return state ^ (state >> 31)
    }
}
