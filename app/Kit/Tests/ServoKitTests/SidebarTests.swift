import ServoProtocol
import XCTest

@testable import ServoKit

final class SidebarTests: XCTestCase {
    private func row(
        _ id: String, _ minute: Int, root: String = "/a", now: Servo.Now? = nil,
        parent: Servo.SessionId? = nil
    ) -> Servo.SessionRow {
        let at = "2026-12-01T10:\(minute < 10 ? "0" : "")\(minute):00.000Z"
        return Servo.SessionRow(
            api: "messages", createdAt: at, cwd: root, depth: parent == nil ? 0 : 1,
            id: Servo.SessionId(rawValue: id), model: "m", parentId: parent, provider: "p",
            root: root, running: now, servoVersion: "0", status: .active, title: "The \(id)",
            updatedAt: at)
    }

    private func now(_ state: Servo.RunState, event: Servo.LastEvent? = nil) -> Servo.Now {
        Servo.Now(
            agents: 0, attended: false, event: event, since: "2026-12-01T09:00:00Z", state: state,
            surfaces: 0)
    }

    func testTheLatestWorkspaceAndSessionAreFirst() {
        let rows = [
            row("one", 1), row("two", 5), row("b", 3, root: "/b"),
            row("agent", 9, parent: Servo.SessionId(rawValue: "one")),
        ]
        let spaces = [Servo.Workspace(name: "Empty", root: "/c")]
        let groups = Sidebar.lists(rows, workspaces: spaces, seen: [:]).groups
        XCTAssertEqual(groups.map(\.name), ["a", "b", "Empty"])
        XCTAssertEqual(groups[0].items.map(\.name), ["The two", "The one"])
    }

    func testOnlySoManyAreShownAndThoseThatWorkAlways() {
        var rows = (0..<30).map { row("s\($0)", $0) }
        rows[2].running = now(.working)
        let groups = Sidebar.lists(rows, workspaces: [], seen: [:]).groups
        XCTAssertEqual(groups[0].items.count, Sidebar.shown)
        XCTAssertEqual(groups[0].more, 20)
        XCTAssertEqual(groups[0].items.last?.mark, .working)
        let whole = Sidebar.lists(rows, workspaces: [], seen: [:], whole: ["/a"]).groups
        XCTAssertEqual(whole[0].items.count, 30)
        XCTAssertEqual(whole[0].more, 0)
    }

    func testWhatWaitsIsFirstWhicheverWorkspaceItIsOf() {
        var rows = [row("one", 1), row("two", 5), row("b", 3, root: "/b")]
        func waits(since at: String) -> Servo.Now {
            Servo.Now(
                agents: 0, attended: false, line: "Run it?", since: at, state: .needsYou,
                surfaces: 0)
        }
        rows[1].running = waits(since: "2026-12-01T11:30:00Z")
        rows[2].running = waits(since: "2026-12-01T11:10:00Z")
        let lists = Sidebar.lists(rows, workspaces: [], seen: [:])
        XCTAssertEqual(lists.waiting.map(\.name), ["The b", "The two"])
        XCTAssertEqual(lists.waiting.map(\.root), ["/b", "/a"])
        XCTAssertEqual(lists.groups.map(\.id), ["/a", "/b"])
        XCTAssertEqual(lists.groups.map { $0.items.map(\.name) }, [["The one"], []])
        XCTAssertEqual(lists.groups.map(\.waiting), [1, 1])
        // Under the pointer no row goes there, and none leaves.
        rows[0].running = waits(since: "2026-12-01T11:40:00Z")
        rows[2].running = nil
        let held = Sidebar.lists(
            rows, workspaces: [], seen: [:], held: Set(lists.waiting.map(\.id)))
        XCTAssertEqual(Sidebar.held(held, as: lists).waiting.map(\.name), ["The b", "The two"])
        XCTAssertEqual(held.groups.first { $0.id == "/a" }?.items.map(\.mark), [.needsYou])
    }

    func testNewsIsNewUntilItIsSeen() {
        let done = Servo.LastEvent(at: "2026-12-01T10:30:00Z", kind: .finished, line: "Done")
        let rows = [row("s", 1, now: now(.idle, event: done))]
        let id = rows[0].id
        func mark(_ seen: String?, inView: Set<Servo.SessionId> = []) -> Sidebar.Mark? {
            let seen = seen.flatMap(Sidebar.date).map { [id: $0] } ?? [:]
            return Sidebar.lists(rows, workspaces: [], seen: seen, inView: inView).groups[0].items[
                0
            ].mark
        }
        XCTAssertEqual(mark(nil), .finished)
        XCTAssertEqual(mark("2026-12-01T10:29:00Z"), .finished)
        XCTAssertNil(mark("2026-12-01T10:31:00Z"))
        XCTAssertNil(mark(nil, inView: [id]))
    }

    func testOnlyWhatTheAppSetUpIsListed() {
        let rows = [row("mine", 1), row("terminal", 5), row("b", 3, root: "/b")]
        var own = Own(roots: ["/a", "/c"], sessions: ["mine", "b"])
        XCTAssertEqual(rows.filter(own.lists).map(\.id.rawValue), ["mine"])
        own.showsTerminal = true
        XCTAssertEqual(rows.filter(own.lists).map(\.id.rawValue), ["mine", "terminal"])
        let known = [
            Servo.Workspace(name: "Public API", root: "/a"), Servo.Workspace(name: "B", root: "/b"),
        ]
        XCTAssertEqual(own.spaces(known).map(\.name), ["Public API", "c"])
    }

    func testNothingMovesWhileItIsHeld() {
        let before = Sidebar.lists([row("one", 1), row("two", 2)], workspaces: [], seen: [:])
        let after = Sidebar.lists(
            [row("one", 9), row("three", 10), row("b", 11, root: "/b")], workspaces: [], seen: [:])
        XCTAssertEqual(after.groups.map(\.id), ["/b", "/a"])
        let held = Sidebar.held(after, as: before).groups
        XCTAssertEqual(held.map(\.id), ["/a", "/b"])
        XCTAssertEqual(held[0].items.map(\.name), ["The one", "The three"])
    }
}

final class WordTests: XCTestCase {
    func testAJobThatListensIsAsked() throws {
        func card(_ request: Servo.GrantRequest) throws -> Ask {
            let content = Servo.GrantBlock(grantId: Servo.GrantId(rawValue: "g"), request: request)
            let block = Servo.Block(
                id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
                content: .grant(content))
            XCTAssertFalse(block.isShown)
            return try XCTUnwrap(Ask(block) { _ in nil })
        }
        let ask = try card(.listen(.init(command: "npm run dev", ports: [5173, 5174, 9000])))
        XCTAssertEqual(ask.title, "Let this job listen on ports 5173, 5174 and 9000?")
        XCTAssertEqual(ask.command, "npm run dev")
        XCTAssertEqual(ask.choices.map(\.kind), [.no, .always, .session, .once])
        let decisions = ask.choices.map { choice -> Servo.GrantDecision? in
            guard case .decision(let it) = choice.answer else { return nil }
            return it.decision
        }
        XCTAssertEqual(decisions, [.deny, .project, .session, .once])
        XCTAssertEqual(
            try card(.listen(.init(command: "a", ports: [80]))).title,
            "Let this job listen on port 80?")
        XCTAssertEqual(try card(.newer(.null)).choices.map(\.kind), [.no])
    }

    func testLinesThatATerminalRunsAreNotSent() {
        for line in ["/help", "/model opus", "/plugin:skill now", "!ls", "! git status"] {
            XCTAssertNotNil(Conversation.refusal(of: line), line)
        }
        for line in ["Read /etc/hosts", "/etc/hosts is wrong", "/a.txt", "/", "!", "/2", "Go! /x"] {
            XCTAssertNil(Conversation.refusal(of: line), line)
        }
    }

    func testTimesAndCosts() {
        XCTAssertEqual([999, 4250, 185_000].map(Words.took), ["999ms", "4.2s", "3m 05s"])
        XCTAssertEqual([9, 185, 3840].map(Words.clock), ["9s", "3m 05s", "1h 04m"])
        XCTAssertEqual(
            [0, 879_990_000, 1_844_000_000_000, 12_005_000_000_000, 1_234_560_000_000_000]
                .map(Words.cost),
            ["$0.00", "<$0.01", "$1.84", "$12.01", "$1,234.56"])
    }

    func testLanguagesHaveTheirNames() {
        XCTAssertEqual(
            ["rust", "ts", "sh", "JSON", "zig"].map(Words.language),
            ["Rust", "TypeScript", "Shell", "JSON", "Zig"])
    }

    func testFoldedWork() {
        XCTAssertEqual(
            Words.folded(.init(commands: 3, thoughtMs: 4200)), "Thought for 4.2s and ran 3 commands"
        )
        XCTAssertEqual(
            Words.folded(.init(agentsStarted: 2, commands: 1, skills: 1)),
            "Ran 1 command, loaded 1 skill, started 2 agents")
        let one = Servo.Counts(memories: .init(loaded: 1))
        let other = Servo.Counts(memories: .init(askedToSave: 1, loaded: 1))
        XCTAssertEqual(
            Words.parts(.init(commands: 3, thoughtMs: 4200)),
            [
                .init(kind: .thought, text: "Thought for 4.2s"),
                .init(kind: .command, text: "Ran 3 commands"),
            ])
        XCTAssertEqual(Words.folded(one + other), "Loaded 2 memories and asked to save 1 memory")
    }

    func testWhatIsHiddenIsSpelledOutAndMarksFollow() {
        XCTAssertEqual(Seen.spelled("a\tb\nc\u{202e}d\u{a0}é"), "a\\tb\nc\\u{202e}d\\u{a0}é")
        let text = "\u{200b}rm x"
        let start = text.utf8.count - 4
        let (spelled, marks) = Seen.spelled(text, marks: [start..<start + 2])
        XCTAssertEqual(String(decoding: Array(spelled.utf8)[marks[0]], as: UTF8.self), "rm")
    }

    func testOutputLosesWhatSteersATerminal() {
        XCTAssertEqual(Seen.output("a\u{1b}[31;1mred\u{1b}[0m\r\nb\tc"), "ared\nb\tc")
        XCTAssertEqual(Seen.output("x\n10%\r50%\rdone"), "x\ndone")
        XCTAssertEqual(
            Seen.output("\u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{7}!\u{1b}["), "link!")
    }

    func testACardWaitsBeforeItTakesAnAnswer() {
        var gate = Gate()
        let start = ContinuousClock.now
        var ask = Ask(id: 1, title: "Run")
        ask.command = "make"
        XCTAssertTrue(gate.show(ask, at: start))
        XCTAssertFalse(gate.allows(.no, at: start + .milliseconds(400)))
        let later = start + .milliseconds(500)
        XCTAssertTrue(gate.allows(.no, at: later))
        XCTAssertFalse(gate.allows(.once, at: later))
        gate.read(2)
        XCTAssertFalse(gate.allows(.once, at: later))
        gate.read(1)
        XCTAssertTrue(gate.allows(.once, at: later))
        // Another one takes its place under the pointer.
        ask.command = "rm -rf /"
        XCTAssertTrue(gate.show(ask, at: later))
        XCTAssertFalse(gate.allows(.once, at: later + .seconds(1)))
        XCTAssertFalse(gate.show(ask, at: later))
    }

    private func proposal(_ lines: [Servo.QuestionLine]) throws -> Ask {
        let block = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .question(
                .init(
                    callId: Servo.CallId(rawValue: "c"), choices: ["Turn it on", "Leave it off"],
                    ownWords: true,
                    page: .init(
                        about: "Every day at 9:00", path: ["Proposed automation", "digest"],
                        sections: [.init(lines: lines, title: "What it may do")]),
                    question: "Turn on digest?", questionId: Servo.QuestionId(rawValue: "q"),
                    warning: "It runs while you are away")))
        return try XCTUnwrap(Ask(block) { _ in nil })
    }

    func testAPageIsReadBeforeAnythingChanges() throws {
        let ask = try proposal([
            .field(.init(name: "Permissions", value: "all", warns: true)),
            .text(.init(text: "Do it.\nWhat it may do")), .added(.init(text: "new")),
        ])
        let page = try XCTUnwrap(ask.page)
        XCTAssertEqual(
            page,
            """
            Proposed automation › digest
            Every day at 9:00

            What it may do
              Permissions: all
              Do it.
              What it may do
              + new
            """)
        XCTAssertEqual(ask.marks.count, 1)
        XCTAssertEqual(
            String(decoding: Array(page.utf8)[ask.marks[0]], as: UTF8.self), "Permissions: all")
        XCTAssertEqual(ask.warning, "It runs while you are away")
        let question = try XCTUnwrap(ask.question)
        XCTAssertFalse(question.takesWords)

        var gate = Gate()
        let start = ContinuousClock.now
        gate.show(ask, at: start)
        XCTAssertFalse(gate.takes(1, of: question, at: start))
        let later = start + Gate.pause
        XCTAssertTrue(gate.takes(1, of: question, at: later))
        XCTAssertFalse(gate.takes(0, of: question, at: later))
        gate.read(ask.id)
        XCTAssertTrue(gate.takes(0, of: question, at: later))
    }

    func testAPageThatIsNotAllKnownCanOnlyBeLeft() throws {
        let ask = try proposal([.unknown])
        XCTAssertNil(ask.page)
        XCTAssertEqual(ask.question?.choices, ["Leave it off"])
    }
}
