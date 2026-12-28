import Foundation
import ServoProtocol
import XCTest

/// How long an app takes to read what it is sent, as `task app:speed` prints. The targets are
/// in `spec/tech/rpc.md`. A debug build is many times slower, so only a release build is held
/// to them.
final class SpeedTests: XCTestCase {
    private func recorded() throws -> [Data] {
        let file = URL(fileURLWithPath: #filePath)
            .appendingPathComponent("../../../../../core/tests/fixtures/app/conversation.jsonl")
            .standardizedFileURL
        return try Data(contentsOf: file).split(separator: UInt8(ascii: "\n")).map { Data($0) }
    }

    /// The 95th percentile, in microseconds.
    private func p95(_ times: Int, _ work: () throws -> Void) rethrows -> Double {
        var took: [Double] = []
        for _ in 0..<times {
            let start = DispatchTime.now().uptimeNanoseconds
            try work()
            took.append(Double(DispatchTime.now().uptimeNanoseconds - start) / 1000)
        }
        return took.sorted()[times * 95 / 100]
    }

    private func check(_ name: String, _ took: Double, atMost limit: Double, bytes: Int) {
        print("speed: \(name), \(bytes) bytes: \(Int(took)) µs of \(Int(limit)) µs")
        #if !DEBUG
            XCTAssertLessThanOrEqual(took, limit, name)
        #endif
    }

    func testAPieceOfAReply() throws {
        let line = try XCTUnwrap(
            try recorded().first { String(decoding: $0, as: UTF8.self).contains("view.text") })
        let decoder = JSONDecoder()
        let took = try p95(2_000) { _ = try decoder.decode(Incoming.self, from: line) }
        check("a piece of a reply", took, atMost: 200, bytes: line.count)
    }

    func testAPageOfBlocks() throws {
        let decoder = JSONDecoder()
        decoder.userInfo[.servoReplies] = ReplyTypes { _ in Servo.BlockPage.self }
        let last = try XCTUnwrap(try recorded().last)
        guard case .reply(_, let result) = try decoder.decode(Incoming.self, from: last),
            let some = (result as? Servo.BlockPage)?.blocks
        else { return XCTFail("no page") }
        // Text of the length that a reply has.
        var blocks = (0..<200).map { some[$0 % some.count] }
        for at in blocks.indices {
            guard case .reply(var reply) = blocks[at].content else { continue }
            reply.markdown = String(repeating: "Some words with a \"quote\".\n", count: 100)
            blocks[at].content = .reply(reply)
        }
        let page = Servo.BlockPage(blocks: blocks, older: true)
        let line = try JSONEncoder().encode(Outgoing.answer(page, id: 1))
        let took = try p95(50) { _ = try decoder.decode(Incoming.self, from: line) }
        check("a page of 200 blocks", took, atMost: 50_000, bytes: line.count)
    }
}
