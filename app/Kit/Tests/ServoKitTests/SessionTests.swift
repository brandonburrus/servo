import ServoProtocol
import XCTest

@testable import ServoKit

/// The app's state against a real `servo rpc`.
@MainActor final class SessionTests: XCTestCase {
    func testASessionStartsWorksIsLeftAndIsReadAgain() async throws {
        let replies: [World.Reply] = [
            .init(thought: "Let me see.", run: ["echo hello", "false"]),
            .init(text: "It says **hello**."), .init(text: "Again."),
        ]
        try await inWorld(replies) { world in
            let desk = try await world.desk()
            XCTAssertEqual(desk.groups, [])
            let root = try await desk.add(folder: world.project)
            let new = desk.newConversation(in: root)
            desk.shows(new)
            new.draft = "Say hello"
            new.send()
            XCTAssertEqual(new.draft, "")
            try await until("the turn ends") { new.lines.last == "end: completed" }
            let id = try XCTUnwrap(new.session)
            try await until("it is listed") { desk.groups.first?.items.first?.name == "The title" }
            XCTAssertEqual(desk.groups.count, 1)
            try await until("it is idle") { !new.isWorking }
            try await until("its context is known") { new.context?.used != nil }

            // Nobody looks, so nothing keeps it open.
            let lines = new.lines
            desk.leaves(new)
            XCTAssertEqual(new.stage, .stored)
            let other = try await world.desk()
            XCTAssert(other.lists(id))
            let again = try XCTUnwrap(other.conversation(id))
            other.shows(again)
            try await until("it is read") { again.isLoaded }
            XCTAssertEqual(again.lines, lines)
            again.draft = "Once more"
            again.send()
            try await until("the second turn ends") {
                again.lines.suffix(3) == ["user: Once more", "reply: Again.", "end: completed"]
            }

            // For another app it is as one that a terminal started.
            let third = try await world.desk("other")
            XCTAssertEqual(third.groups, [])
            XCTAssertFalse(third.lists(id))
            _ = try await third.add(folder: world.project)
            XCTAssertEqual(third.groups.map(\.items), [[]])
            XCTAssertEqual(third.groups.map(\.inTerminal), [1])
            third.showsTerminal = true
            XCTAssertEqual(third.groups.first?.items.map(\.id), [id])
            third.showsTerminal = false
            XCTAssertEqual(third.groups.map(\.items), [[]])
            third.remove(workspace: root)
            XCTAssertEqual(third.groups, [])
        }
    }
}
