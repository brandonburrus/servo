import ServoProtocol
import XCTest

@testable import ServoKit

@MainActor final class PaceTests: XCTestCase {
    private var time = 0.0

    private func transcript() -> Transcript {
        let transcript = Transcript()
        transcript.now = { self.time }
        transcript.holds = true
        transcript.isEven = true
        return transcript
    }

    private func id(_ order: UInt64) -> Servo.BlockId { Servo.BlockId(rawValue: "0.\(order)") }

    private func command(_ order: UInt64, _ state: Servo.BlockState) -> Servo.Block {
        Servo.Block(
            counts: .init(commands: 1), folds: true, id: id(order), order: order, state: state,
            text: "make", content: .command(.init(command: "make", ran: .ok)))
    }

    private func thought(_ order: UInt64, _ text: String, _ state: Servo.BlockState = .live)
        -> Servo.Block
    {
        Servo.Block(
            counts: .init(thoughtMs: 9), folds: true, id: id(order), order: order, state: state,
            text: "Thought", content: .thought(.init(markdown: text)))
    }

    private func reply(_ order: UInt64, _ text: String, _ state: Servo.BlockState = .live)
        -> Servo.Block
    {
        Servo.Block(
            id: id(order), order: order, state: state, text: "",
            content: .reply(.init(markdown: text)))
    }

    private func said(_ transcript: Transcript) -> [String] {
        transcript.rows.map { row in
            if case .fold(let it) = row.content {
                it.line
            } else {
                row.id.isFold ? "\(row.id.order) folded" : "\(row.id.order)"
            }
        }
    }

    func testAQuickCommandStaysAndThenTheNewestShows() async {
        let transcript = transcript()
        transcript.show([reply(1, "Hi", .done)], older: false)
        for order: UInt64 in 2...5 {
            transcript.put(command(order, .live))
            transcript.put(command(order, .done))
            time += 0.1
        }
        XCTAssertEqual(said(transcript), ["1", "2"])
        time = 0.85
        transcript.pass()
        XCTAssertEqual(said(transcript), ["1", "2"])
        time = 0.95
        transcript.pass()
        XCTAssertEqual(said(transcript), ["1", "Ran 3 commands", "5"])
        time = 1.9
        transcript.pass()
        XCTAssertEqual(said(transcript), ["1", "Ran 4 commands"])
        XCTAssertNil(transcript.due)
    }

    func testAnAnswerFoldsThemAtOnce() async {
        let transcript = transcript()
        transcript.put(command(2, .done))
        transcript.put(command(3, .live))
        XCTAssertEqual(said(transcript), ["2"])
        // Nothing to read yet.
        transcript.put(reply(4, ""))
        XCTAssertEqual(said(transcript), ["2"])
        transcript.grow(.init(add: "So", id: id(4), part: .markdown))
        XCTAssertEqual(said(transcript), ["2 folded", "3", "4"])
        // What a page brings was finished long ago.
        transcript.show([command(2, .done)], older: false)
        XCTAssertEqual(said(transcript), ["2 folded"])
    }

    func testAThoughtShowsItsNewestLineForASecond() async {
        let transcript = transcript()
        transcript.put(thought(1, "**Read"))
        XCTAssertEqual(transcript.rows[0].line, "Read")
        time = 0.2
        transcript.grow(.init(add: "ing** the file\n\n", id: id(1), part: .markdown))
        XCTAssertEqual(transcript.rows[0].line, "Reading the file")
        transcript.grow(.init(add: "Second", id: id(1), part: .markdown))
        transcript.grow(.init(add: " one\nThird", id: id(1), part: .markdown))
        XCTAssertEqual(transcript.rows[0].line, "Reading the file")
        time = 1
        transcript.pass()
        XCTAssertEqual(transcript.rows[0].line, "Third")
        // All of it is there once it is opened.
        transcript.toggle(0)
        guard case .block(let block, true, _) = transcript.rows[0].content,
            case .thought(let it) = block.content
        else { return XCTFail() }
        XCTAssertEqual(it.markdown, "**Reading** the file\n\nSecond one\nThird")
        transcript.put(thought(1, "All", .done))
        XCTAssertNil(transcript.due)
    }

    func testTextComesEvenlyAndIsNeverLate() async {
        let transcript = transcript()
        transcript.put(reply(1, ""))
        func shown() -> Int {
            guard let row = transcript.rows.first, case .block(let block, _, _) = row.content,
                case .reply(let it) = block.content
            else { return 0 }
            return it.markdown.count
        }
        var lengths: [Int] = []
        var most = 0
        for frame in 0..<60 {
            time = Double(frame) * 0.033
            if frame < 40, frame % 4 == 0 {
                transcript.grow(
                    .init(add: String(repeating: "a", count: 40), id: id(1), part: .markdown))
            }
            transcript.pass()
            most = max(most, shown() - (lengths.last ?? 0))
            lengths.append(shown())
            // All that came 0.14 s ago is there.
            XCTAssertGreaterThanOrEqual(shown(), min(max(frame - 5, -1) / 4 + 1, 10) * 40 - 40)
        }
        XCTAssertEqual(lengths.last, 400)
        XCTAssertLessThan(most, 32)
        XCTAssertNil(transcript.due)
        // What ends it shows it whole.
        transcript.grow(.init(add: "bbbbbbbbbb", id: id(1), part: .markdown))
        XCTAssertEqual(shown(), 402)
        transcript.put(reply(1, "Done and whole", .done))
        XCTAssertEqual(shown(), 14)
        XCTAssertNil(transcript.due)
    }

    /// Without a clock of the test's own.
    func testItGoesOnByItself() async throws {
        let transcript = Transcript()
        transcript.holds = true
        transcript.put(command(1, .done))
        XCTAssertEqual(said(transcript), ["1"])
        try await Task.sleep(for: .seconds(1.3))
        XCTAssertEqual(said(transcript), ["1 folded"])
    }
}
