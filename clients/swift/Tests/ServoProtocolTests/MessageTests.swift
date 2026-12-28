import Foundation
import ServoProtocol
import XCTest

final class MessageTests: XCTestCase {
    private func read(_ line: String, replies: ReplyTypes? = nil) throws -> Incoming {
        let decoder = JSONDecoder()
        decoder.userInfo[.servoReplies] = replies
        return try decoder.decode(Incoming.self, from: Data(line.utf8))
    }

    private func written(_ message: some Encodable) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: try JSONEncoder().encode(message))
    }

    func testTheRecordedConversationIsReadWhole() throws {
        let file = URL(fileURLWithPath: #filePath)
            .appendingPathComponent("../../../../../core/tests/fixtures/app/conversation.jsonl")
            .standardizedFileURL
        let decoder = JSONDecoder()
        decoder.userInfo[.servoReplies] = ReplyTypes { _ in Servo.BlockPage.self }
        var shown: [Servo.BlockId: Servo.Block] = [:]
        var pages = 0
        for line in try Data(contentsOf: file).split(separator: UInt8(ascii: "\n")) {
            switch try decoder.decode(Incoming.self, from: line) {
            case .notification(.session(handle: "s1", .event(.event(let item)))):
                if case .newer(let what) = item.event.content { XCTFail("\(what)") }
            case .notification(.session(handle: "s1", .viewBlock(let block))):
                if case .newer(let what) = block.content { XCTFail("\(what)") }
                shown[block.id] = block
            case .notification(.session(handle: "s1", .viewText(let text))):
                XCTAssertNotNil(shown[text.id])
                shown[text.id]?.grow(text)
            case .notification(.session(handle: "s1", .viewRemoved(let gone))):
                shown[gone.id] = nil
            case .reply(id: _, result: let page as Servo.BlockPage):
                XCTAssertEqual(shown.values.sorted { $0.order < $1.order }, page.blocks)
                shown = [:]
                pages += 1
            case let other:
                XCTFail("\(other)")
            }
        }
        XCTAssertEqual(pages, 2)
    }

    func testAMessageThatIsNewerThanThisAppIsKept() throws {
        let app = try read(#"{"method": "sessions.sung", "params": {"song": 1}}"#)
        guard case .notification(.newer(method: "sessions.sung", let params)) = app else {
            return XCTFail("\(app)")
        }
        XCTAssertEqual(params["song"], .int(1))
        let session = try read(
            #"{"method": "session.sing", "params": {"handle": "s1", "params": {}}}"#)
        guard case .notification(.session(handle: "s1", .newer(method: "sing", _))) = session else {
            return XCTFail("\(session)")
        }
    }

    func testAQuestionOfASessionHasANumberToAnswer() throws {
        let line = """
            {"id": 4, "method": "session.ui.switch",
             "params": {"handle": "s1", "params": {"type": "new"}}}
            """
        guard case .question(id: 4, handle: "s1", .uiSwitch(.new)) = try read(line) else {
            return XCTFail(line)
        }
        XCTAssertEqual(
            try written(Outgoing.answer(Servo.EmptyResult(), id: 4)),
            .object(["jsonrpc": .string("2.0"), "id": .int(4), "result": .object([:])]))
    }

    func testAnEventOfAnAgentIsToldFromOneOfTheSession() throws {
        let params = #"{"agent": "a1", "type": "lagged", "dropped": 3}"#
        let line = #"{"method": "session.event", "params": {"handle": "s1", "params": \#(params)}}"#
        guard case .notification(.session(_, .agentEvent(let said))) = try read(line),
            case .lagged(let lagged) = said.message
        else { return XCTFail(line) }
        XCTAssertEqual(said.agent, "a1")
        XCTAssertEqual(lagged.dropped, 3)
    }

    func testACallThatFailedSaysWhy() throws {
        let line = #"{"id": 2, "error": {"code": -32602, "message": "no such session"}}"#
        guard case .failure(id: 2, let error) = try read(line) else { return XCTFail(line) }
        XCTAssertEqual(error.message, "no such session")
    }

    func testCallsAreWrittenAsServoReadsThem() throws {
        let send = Servo.SendInput(text: "Run the tests")
        XCTAssertEqual(
            try written(Outgoing.call(send, in: "s1", id: 7)),
            .object([
                "jsonrpc": .string("2.0"), "id": .int(7), "method": .string("session.send"),
                "params": .object([
                    "handle": .string("s1"),
                    "params": .object(["text": .string("Run the tests")]),
                ]),
            ]))
        let agent = try written(Outgoing.call(ForAgent(agent: "a1", send), in: "s1", id: 8))
        XCTAssertEqual(agent["params"]?["params"]?["agent"], .string("a1"))
        XCTAssertEqual(
            try written(Outgoing.tell(Servo.Bye())),
            .object(["jsonrpc": .string("2.0"), "method": .string("bye"), "params": .object([:])]))
        // The default effort is a `null` that has to be there.
        XCTAssertEqual(try written(Servo.Set.effort(nil)), .object(["effort": .null]))
    }
}
