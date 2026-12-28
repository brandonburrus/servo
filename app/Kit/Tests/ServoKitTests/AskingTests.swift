import ServoProtocol
import XCTest

@testable import ServoKit

/// Being asked, waiting messages, and a `servo rpc` that ends, against a real one.
@MainActor final class AskingTests: XCTestCase {
    private func begin(_ world: World, _ text: String) async throws -> (Desk, Conversation) {
        let desk = try await world.desk()
        let new = desk.newConversation(in: try await desk.add(folder: world.project))
        desk.shows(new)
        new.draft = text
        new.send()
        return (desk, new)
    }

    func testACommandWaitsForTheOwner() async throws {
        let replies: [World.Reply] = [
            .init(run: ["touch made.txt"]), .init(run: ["touch other.txt"]), .init(text: "Fine."),
        ]
        try await inWorld(replies, mode: "manual") { world in
            let (desk, it) = try await begin(world, "Make a file")
            try await until("it asks") { !it.asks.isEmpty }
            let ask = try XCTUnwrap(it.asks.first)
            XCTAssertEqual(ask.command, "touch made.txt")
            XCTAssertEqual(ask.title, "Step 1")
            XCTAssertEqual(ask.choices.map(\.kind), [.no, .always, .session, .once])
            try await until("the sidebar says so") {
                desk.lists.waiting.first?.mark == .needsYou && desk.groups.first?.waiting == 1
            }
            XCTAssertEqual(ask.rules.map(\.glob), ["touch"])
            it.answer(ask, with: try XCTUnwrap(ask.choices.last))
            try await until("it asks again") { it.asks.first.map { $0.id != ask.id } ?? false }
            let second = try XCTUnwrap(it.asks.first)
            it.answer(second, with: second.choices[0])
            try await until("the turn ends") { it.lines.last?.hasPrefix("end") == true }
            let files = FileManager.default
            XCTAssert(files.fileExists(atPath: world.project.path + "/made.txt"))
            XCTAssertFalse(files.fileExists(atPath: world.project.path + "/other.txt"))
        }
    }

    func testARuleIsChangedBeforeItIsKept() async throws {
        let replies: [World.Reply] = [
            .init(run: ["touch made.txt"]), .init(run: ["touch made-too.txt"]),
            .init(run: ["touch other.txt"]), .init(text: "Fine."),
        ]
        try await inWorld(replies, mode: "manual") { world in
            let (_, it) = try await begin(world, "Make files")
            try await until("it asks") { !it.asks.isEmpty }
            let ask = try XCTUnwrap(it.asks.first)
            let rule = try XCTUnwrap(ask.rules.first)
            for (glob, isGood) in [
                ("touch", true), (" touch made* ", true), ("touch other*", false), ("", false),
                ("git", false), ("touch\u{202E}", false),
            ] {
                let objection = await it.objection(to: glob, for: rule)
                XCTAssertEqual(objection == nil, isGood, "\(glob): \(objection ?? "")")
            }
            let session = try XCTUnwrap(ask.choices.first { $0.kind == .session })
            it.answer(ask, with: session, globs: [" touch made* "])
            // The second line is allowed by it, and the third is not.
            try await until("it asks about another") { it.asks.first?.command == "touch other.txt" }
            it.answer(it.asks[0], with: it.asks[0].choices[0])
            try await until("the turn ends") { it.lines.last?.hasPrefix("end") == true }
            let made = world.project.path + "/made-too.txt"
            XCTAssert(FileManager.default.fileExists(atPath: made))
        }
    }

    func testAFailedTurnIsTriedAgain() async throws {
        let replies: [World.Reply] = [.init(refuse: 401), .init(refuse: 401), .init(text: "Now.")]
        try await inWorld(replies) { world in
            let (_, it) = try await begin(world, "Begin")
            try await until("it fails") { it.failed != nil }
            XCTAssertEqual(it.failed?.remedies, [.tryAgain])
            let first = it.failed?.id
            it.take(.tryAgain)
            XCTAssertNil(it.failed)
            try await until("it fails again") { it.failed.map { $0.id != first } ?? false }
            it.take(.tryAgain)
            try await until("it answers") { it.lines.last == "end: completed" }
            XCTAssertNil(it.failed)
            XCTAssertNil(it.notice)
            XCTAssertEqual(it.lines.filter { $0.hasPrefix("user") }, ["user: Begin"])
            XCTAssert(it.lines.contains("reply: Now."))
        }
    }

    func testAQuestionWithChoicesTakesOwnWords() async throws {
        let line = "ask-user -c 'The same' -c 'No limit' -- Which limit?"
        try await inWorld([.init(run: [line]), .init(text: "Good.")]) { world in
            let (_, it) = try await begin(world, "Begin")
            try await until("it asks") { it.asks.first?.question != nil }
            let question = try XCTUnwrap(it.asks.first?.question)
            XCTAssertEqual(question.choices, ["The same", "No limit"])
            XCTAssert(question.takesWords)
            it.reply(to: question, "Ten times more")
            try await until("the turn ends") { it.lines.last == "end: completed" }
            XCTAssertNil(it.notice)
            XCTAssertEqual(it.draft, "")
            let said = it.transcript.lastBlock { block -> String? in
                guard case .question(let it) = block.content else { return nil }
                return block.text + String(describing: it.outcome)
            }
            XCTAssert(
                said?.contains("Ten") ?? false || said?.contains("answered") ?? false,
                "\(said ?? "")")
        }
    }

    func testMessagesWaitAndAreTakenBack() async throws {
        let long = String(repeating: "word ", count: 60)
        let replies: [World.Reply] = [
            .init(text: long, pause: 0.03), .init(text: "Second."), .init(text: "Third."),
        ]
        try await inWorld(replies) { world in
            let (_, it) = try await begin(world, "Begin")
            try await until("it answers") { it.lines.last?.hasPrefix("reply") == true }
            it.draft = "Next"
            it.send(.queue)
            it.draft = "Later"
            it.send(.queue)
            try await until("both wait") { it.queue.map(\.text) == ["Next", "Later"] }
            it.take(it.queue[1].id)
            try await until("one is back") { it.draft == "Later" && it.queue.count == 1 }
            try await until("the other was answered") { it.lines.contains("reply: Second.") }
        }
    }

    func testWhatWasSentSurvivesTheEndOfServoRpc() async throws {
        try await inWorld([.init(text: "One."), .init(text: "Two.")]) { world in
            let (desk, it) = try await begin(world, "First")
            try await until("the turn ends") { it.lines.last == "end: completed" }
            desk.server.endForTest()
            it.draft = "Second"
            it.send()
            try await until("it goes on") {
                it.lines.suffix(3) == ["user: Second", "reply: Two.", "end: completed"]
            }
            XCTAssertNil(it.notice)
        }
    }

    func testATurnIsStopped() async throws {
        let long = String(repeating: "word ", count: 400)
        try await inWorld([.init(text: long, pause: 0.02)]) { world in
            let (_, it) = try await begin(world, "Talk")
            try await until("it answers") { it.lines.last?.hasPrefix("reply") == true }
            try await until("it works") { it.isWorking }
            XCTAssertNotNil(it.turnBegan)
            it.stop()
            try await until("it stops") { it.lines.last == "end: interrupted" }
        }
    }

    func testAModelIsChosen() async throws {
        try await inWorld([.init(text: "One.")]) { world in
            let desk = try await world.desk()
            let it = desk.newConversation(in: try await desk.add(folder: world.project))
            _ = try await it.offers()
            it.set(mode: .manual)
            it.draft = "/help"
            it.send()
            XCTAssertEqual(it.draft, "/help")
            XCTAssertNotNil(it.notice)
            it.notice = nil
            it.draft = "Hello"
            desk.shows(it)
            it.send()
            try await until("the turn ends") { it.lines.last == "end: completed" }
            XCTAssertEqual(it.mode, .manual)
            it.set(mode: .all)
            try await until("the mode is another") { it.mode == .all }
        }
    }
}
