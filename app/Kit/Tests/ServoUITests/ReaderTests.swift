import AppKit
import ServoProtocol
import SwiftUI
import XCTest

@testable import ServoKit
@testable import ServoUI

/// The conversation's list in a window that is never shown.
@MainActor final class ReaderTests: XCTestCase {
    @MainActor private struct Stage {
        let desk: Desk
        let conversation: Conversation
        let reading: Reading
        let reader: Reader
        let window: NSWindow

        var clip: NSClipView { reader.scroll.contentView }
        var end: CGFloat { reader.end }

        /// The row at the top, and how far it is from there.
        var top: (row: Int, away: CGFloat) {
            let y = clip.bounds.minY + reader.scroll.contentInsets.top
            let row = reader.table.row(at: CGPoint(x: 1, y: y))
            return (row, reader.table.rect(ofRow: row).minY - y)
        }

        func scroll(to y: CGFloat) {
            clip.scroll(to: CGPoint(x: 0, y: y))
            reader.scroll.reflectScrolledClipView(clip)
        }
    }

    private func block(_ order: UInt64, _ text: String? = nil, live: Bool = false) -> Servo.Block {
        let id = Servo.BlockId(rawValue: "0.\(order)")
        let content: Servo.Block.Content =
            order % 4 == 1
            ? .user(.init(message: text ?? "Question \(order)"))
            : .reply(.init(markdown: text ?? Self.text(order)))
        return Servo.Block(
            id: id, order: order, state: live ? .live : .done, text: "", content: content)
    }

    private static func text(_ order: UInt64) -> String {
        let line = "Some **words** about `thing \(order)` that go on until the line has to wrap. "
        let code = "```swift\nlet a\(order) = \"text\" // why\nfunc go() -> Int { 1 }\n```"
        return String(repeating: line, count: Int(order % 5) + 1) + "\n\n- one\n- two\n\n"
            + (order % 6 == 0 ? code : "")
    }

    private func stage(_ blocks: [Servo.Block], width: CGFloat = 900) async throws -> Stage {
        let desk = Desk(folder: FileManager.default.temporaryDirectory)
        let conversation = desk.newConversation(in: "/tmp/\(UUID().uuidString)")
        conversation.transcript.replay(blocks)
        let reading = Reading()
        let reader = Reader(conversation, reading)
        reader.set(top: 50, bottom: 120)
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: width, height: 700), styleMask: [.borderless],
            backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        reader.scroll.frame = CGRect(x: 0, y: 0, width: width, height: 700)
        window.contentView = reader.scroll
        window.layoutIfNeeded()
        let stage = Stage(
            desk: desk, conversation: conversation, reading: reading, reader: reader,
            window: window)
        try await settle(stage)
        return stage
    }

    /// Wait until the list has what the transcript has.
    private func settle(_ stage: Stage) async throws {
        let rows = stage.conversation.transcript.rows.count
        for _ in 0..<2000 where stage.reader.table.numberOfRows != rows {
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertEqual(stage.reader.table.numberOfRows, rows)
        // What grows waits for the next frame.
        try await Task.sleep(for: .milliseconds(300))
    }

    func testItStaysAtTheEnd() async throws {
        let stage = try await stage((1...60).map { block($0) })
        XCTAssertGreaterThan(stage.end, 1000)
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
        stage.conversation.transcript.put(block(62, live: true))
        stage.conversation.transcript.grow(
            .init(
                add: String(repeating: "More words. ", count: 200),
                id: Servo.BlockId(rawValue: "0.62"), part: .markdown))
        try await settle(stage)
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
        XCTAssertFalse(stage.reading.isAway)
        // More room is taken below, such as by a card.
        stage.reader.set(top: 50, bottom: 300)
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
    }

    /// The room past the end is no part of what the scroller loses.
    func testTheScrollerIsAsHighAsTheConversationAndEasyToHold() async throws {
        let stage = try await stage((1...400).map { block($0) })
        stage.window.layoutIfNeeded()
        let scroller = try XCTUnwrap(stage.reader.scroll.verticalScroller)
        XCTAssertTrue(scroller is ReaderScroller)
        XCTAssertGreaterThan(scroller.frame.height, 600)
        for y in [stage.end, stage.end / 2, -50] {
            stage.scroll(to: y)
            let knob = scroller.rect(for: .knob)
            XCTAssertGreaterThanOrEqual(knob.height, ReaderScroller.least - 6)
            XCTAssertTrue(scroller.bounds.insetBy(dx: 0, dy: -1).contains(knob))
        }
    }

    func testItSaysWhereWhatIsNewBegins() async throws {
        let stage = try await stage((1...10).map { block($0) })
        func marked() -> [Int] {
            (0..<stage.reader.table.numberOfRows).filter { at in
                let view = stage.reader.table.view(atColumn: 0, row: at, makeIfNecessary: true)
                return (view as? RowView)?.laid?.marks.contains {
                    $0.box.string.hasPrefix("New since")
                } == true
            }
        }
        let center = NotificationCenter.default
        center.post(name: NSWindow.didResignKeyNotification, object: stage.window)
        center.post(name: NSWindow.didBecomeKeyNotification, object: stage.window)
        stage.conversation.transcript.put(block(11))
        try await settle(stage)
        XCTAssertEqual(marked(), [])
        center.post(name: NSWindow.didResignKeyNotification, object: stage.window)
        for order: UInt64 in 12...14 { stage.conversation.transcript.put(block(order)) }
        try await settle(stage)
        center.post(name: NSWindow.didBecomeKeyNotification, object: stage.window)
        XCTAssertEqual(marked(), [11])
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
        stage.reading.sent()
        XCTAssertEqual(marked(), [])
    }

    func testAShortConversationIsAtTheTopAndHasNoWayToItsEnd() async throws {
        let stage = try await stage([block(1), block(2)])
        XCTAssertEqual(stage.clip.bounds.minY, -50, accuracy: 1)
        stage.scroll(to: -49)
        stage.scroll(to: -50)
        XCTAssertFalse(stage.reading.isAway)
        stage.reader.set(top: 50, bottom: 200)
        XCTAssertEqual(stage.clip.bounds.minY, -50, accuracy: 1)
        XCTAssertFalse(stage.reading.isAway)
    }

    /// Like the terminal: what is said next has room below, and the view moves once it is full.
    func testItScrollsPastItsEnd() async throws {
        let stage = try await stage((1...60).map { block($0) })
        let past = stage.end + 300
        stage.scroll(to: past)
        XCTAssertFalse(stage.reading.isAway)
        stage.conversation.transcript.put(block(61, "A question"))
        stage.reading.follow()
        try await settle(stage)
        XCTAssertEqual(stage.clip.bounds.minY, past, accuracy: 1)
        XCTAssertLessThan(stage.end, past)
        // The field got lower, as it does when a message is sent.
        stage.reader.set(top: 50, bottom: 100)
        XCTAssertEqual(stage.clip.bounds.minY, past, accuracy: 1)
        stage.conversation.transcript.put(
            block(62, String(repeating: "More words. ", count: 600)))
        try await settle(stage)
        XCTAssertGreaterThan(stage.end, past)
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
        // Down to a little of the last row, and back.
        stage.scroll(to: stage.reader.furthest)
        XCTAssertEqual(stage.clip.bounds.minY, stage.reader.furthest, accuracy: 1)
        stage.reading.goToEnd()
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
    }

    /// Nor does a short one scroll out of view.
    func testAShortConversationKeepsALittleInView() async throws {
        let stage = try await stage([block(1), block(2)])
        let farthest = stage.clip.constrainBoundsRect(
            CGRect(origin: CGPoint(x: 0, y: 5000), size: stage.clip.bounds.size))
        XCTAssertEqual(farthest.minY, stage.reader.furthest, accuracy: 1)
    }

    func testWhatCanBeClickedHasTheHand() async throws {
        let stage = try await stage([block(1, "A question"), block(2, "[A link](https://a.b)")])
        let view = try XCTUnwrap(
            stage.reader.table.view(atColumn: 0, row: 1, makeIfNecessary: true) as? RowView)
        let button = try XCTUnwrap(view.laid?.buttons.first).rect
        XCTAssertEqual(
            view.pointer(at: CGPoint(x: view.inset + button.midX, y: button.midY)), .hand)
        XCTAssertEqual(view.pointer(at: CGPoint(x: view.inset + 10, y: 20)), .hand)
        XCTAssertEqual(view.pointer(at: CGPoint(x: 2, y: 20)), .arrow)
    }

    func testItStaysPutWhenTheOwnerReads() async throws {
        let stage = try await stage((101...160).map { block($0) })
        stage.scroll(to: 1200)
        let before = stage.top
        let id = stage.conversation.transcript.rows[before.row].id
        XCTAssert(stage.reading.isAway)
        stage.conversation.transcript.put(block(162))
        stage.conversation.transcript.put(block(163))
        try await settle(stage)
        XCTAssertEqual(stage.reading.new, 2)
        XCTAssertEqual(stage.top.row, before.row)
        XCTAssertEqual(stage.top.away, before.away, accuracy: 0.6)
        // Older ones come in above it.
        stage.conversation.transcript.put(older: (1...100).map { block($0) }, hasMore: false)
        try await settle(stage)
        XCTAssertEqual(stage.top.row, before.row + 100)
        XCTAssertEqual(stage.top.away, before.away, accuracy: 0.6)
        XCTAssertEqual(stage.conversation.transcript.rows[stage.top.row].id, id)
        stage.reading.goToEnd()
        XCTAssertEqual(stage.clip.bounds.minY, stage.end, accuracy: 1)
        XCTAssertEqual(stage.reading.new, 0)
    }

    func testAnotherWidthKeepsThePlace() async throws {
        let stage = try await stage((1...200).map { block($0) })
        stage.scroll(to: 6000)
        let before = stage.top.row
        stage.window.setContentSize(CGSize(width: 480, height: 700))
        stage.window.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertEqual(stage.top.row, before)
        for row in [0, before, 199] {
            let layout = Composer(width: 480 - 2 * Look.margin)
                .lay(.init(row: stage.conversation.transcript.rows[row]))
            XCTAssertEqual(stage.reader.table.rect(ofRow: row).height, layout.height)
        }
    }

    /// The conversation has the edges that the field has, wherever the scroller is.
    func testTheColumnIsInTheMiddle() async throws {
        for (width, column) in [(1200.0, 820.0), (600, 552)] {
            for style in [NSScroller.Style.overlay, .legacy] {
                let stage = try await stage([block(1), block(2)], width: width)
                stage.reader.scroll.scrollerStyle = style
                stage.window.layoutIfNeeded()
                let view = try XCTUnwrap(
                    stage.reader.table.view(atColumn: 0, row: 1, makeIfNecessary: true)
                        as? RowView)
                XCTAssertEqual(view.laid?.width, CGFloat(column))
                XCTAssertEqual(view.inset, (width - column) / 2)
            }
        }
    }

    func testTextIsSelectedAcrossRowsAndCopied() async throws {
        let stage = try await stage([block(1, "A question"), block(2, "An **answer**")])
        stage.reader.selectAll()
        XCTAssert(stage.reader.hasSelection)
        XCTAssertEqual(stage.reader.selection(), "A question\n\nAn answer")
        XCTAssertEqual(stage.reader.selection(asMarkdown: true), "A question\n\nAn **answer**")
        stage.reader.selectNothing()
        XCTAssertNil(stage.reader.selection())
    }

    /// `SERVO_SPEED=1` measures it. Nothing is asserted, because a shared Mac varies too much.
    func testSpeedWithManyMessages() async throws {
        try XCTSkipIf(ProcessInfo.processInfo.environment["SERVO_SPEED"] == nil)
        let blocks = (1...10_000).map { block(UInt64($0)) }
        let before = Self.memory()
        let clock = ContinuousClock()
        let began = clock.now
        let stage = try await stage(blocks)
        print("SPEED laid out 10,000 messages in", clock.now - began, "with 0.3 s of waiting")
        let image = stage.reader.scroll.bitmapImageRepForCachingDisplay(
            in: stage.reader.scroll.bounds)!
        var steps: [Duration] = []
        var y = stage.end
        for _ in 0..<1500 {
            y -= 90
            steps.append(
                clock.measure {
                    stage.scroll(to: y)
                    stage.reader.table.layoutSubtreeIfNeeded()
                    stage.reader.scroll.cacheDisplay(in: stage.reader.scroll.bounds, to: image)
                })
            if steps.count % 60 == 0 { try await Task.sleep(for: .milliseconds(1)) }
        }
        steps.sort()
        print("SPEED a step of scrolling, all of it drawn: median", steps[750], "p99", steps[1485])
        let live = block(20_002, "", live: true)
        stage.reading.goToEnd()
        stage.conversation.transcript.put(live)
        let grows = clock.measure {
            for _ in 0..<200 {
                stage.conversation.transcript.grow(
                    .init(add: "Some words of it. ", id: live.id, part: .markdown))
            }
        }
        print("SPEED 200 pieces of a reply took in", grows)
        print(
            "SPEED memory", (Self.memory() - before) / 1_048_576, "MB more than", before / 1_048_576
        )
    }

    private static func memory() -> Int {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return result == KERN_SUCCESS ? Int(info.phys_footprint) : 0
    }
}

/// What SwiftUI draws, in a window that is never shown.
@MainActor final class PanelTests: XCTestCase {
    private func picture(_ name: String, _ size: CGSize, _ view: some View) async throws {
        for dark in [true, false] {
            let host = NSHostingView(
                rootView: view.frame(width: size.width, height: size.height)
                    .background(Color.base).foregroundStyle(Color.ink).tint(.accent))
            let window = NSWindow(
                contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless],
                backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = host
            window.layoutIfNeeded()
            // The buttons of the card about trust wait before they can be pressed.
            try await Task.sleep(for: .milliseconds(700))
            window.layoutIfNeeded()
            let image = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: image)
            if let folder = ProcessInfo.processInfo.environment["SERVO_PICTURES"] {
                try image.representation(using: .png, properties: [:])!
                    .write(
                        to: URL(filePath: folder)
                            .appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
        }
    }

    private func conversation() -> (Desk, Conversation) {
        let desk = Desk(folder: FileManager.default.temporaryDirectory)
        return (desk, desk.newConversation(in: "/tmp/\(UUID().uuidString)/api"))
    }

    private struct Card: View {
        let conversation: Conversation
        let ask: Ask
        @FocusState var isFocused: Bool

        var body: some View {
            AskCard(conversation: conversation, ask: ask, count: 3, focus: $isFocused)
                .frame(width: 660)
        }
    }

    private func permission(_ line: String) -> Ask {
        let mark = Servo.PermissionItem(
            cause: .mode(.init(mode: .manual, source: "/tmp/config.json")), end: 9, kind: .command,
            start: 0, suggested: "git push", verdict: .ask)
        let block = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .permission(
                .init(items: [mark], line: line, permissionId: Servo.PermissionId(rawValue: "p"))))
        return Ask(block) { _ in
            Servo.CommandBlock(
                command: line, description: "Push the branch to GitHub", ran: .waiting)
        }!
    }

    func testCards() async throws {
        let (_, it) = conversation()
        try await picture(
            "card-permission", CGSize(width: 720, height: 270),
            Card(conversation: it, ask: permission("git push origin main --force-with-lease")))
        let push = "git push origin main"
        let run = "docker run --rm --volume /Users/me/api:/work registry.example.com/limiter:latest"
        func item(_ start: Int, _ end: Int, _ glob: String) -> Servo.PermissionItem {
            Servo.PermissionItem(
                cause: .mode(.init(mode: .manual, source: "/tmp/config.json")), end: end,
                kind: .command, start: start, suggested: glob, verdict: .ask)
        }
        let from = push.utf8.count + 4
        let two = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .permission(
                .init(
                    items: [
                        item(0, push.utf8.count, "git push"),
                        item(from, from + run.utf8.count, run),
                    ], line: "\(push) && \(run)", permissionId: Servo.PermissionId(rawValue: "p"))))
        try await picture(
            "card-rules", CGSize(width: 720, height: 390),
            Card(conversation: it, ask: Ask(two) { _ in nil }!))
        let long = (1...40).map { "echo line \($0) of a long command" }.joined(separator: "\n")
        try await picture(
            "card-long", CGSize(width: 720, height: 460),
            Card(conversation: it, ask: permission(long)))
        let port = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .grant(
                .init(
                    grantId: Servo.GrantId(rawValue: "g"),
                    request: .listen(.init(command: "npm run dev -- --port 5173", ports: [5173])))))
        try await picture(
            "card-port", CGSize(width: 720, height: 230),
            Card(conversation: it, ask: Ask(port) { _ in nil }!))
        let question = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .question(
                .init(
                    callId: Servo.CallId(rawValue: "c"),
                    choices: ["PostgreSQL, which the other services use", "SQLite"],
                    question: "Which database should the limiter use?",
                    questionId: Servo.QuestionId(rawValue: "q"))))
        try await picture(
            "card-question", CGSize(width: 720, height: 260),
            Card(conversation: it, ask: Ask(question) { _ in nil }!))
        let several = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .question(
                .init(
                    callId: Servo.CallId(rawValue: "c"),
                    choices: ["Every request", "Only those that were refused", "The burst"],
                    multiple: true, question: "What should the limiter count?",
                    questionId: Servo.QuestionId(rawValue: "q"))))
        try await picture(
            "card-several", CGSize(width: 720, height: 300),
            Card(conversation: it, ask: Ask(several) { _ in nil }!))
        let page = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "",
            content: .question(
                .init(
                    callId: Servo.CallId(rawValue: "c"),
                    choices: ["Turn it on", "Leave it off"], onlyChoices: true,
                    page: .init(
                        about: "Every weekday at 9:00", path: ["Proposed automation", "digest"],
                        sections: [
                            .init(
                                lines: [
                                    .field(.init(name: "Folder", value: "~/api")),
                                    .field(.init(name: "Permissions", value: "all", warns: true)),
                                ], title: "How it runs"),
                            .init(
                                lines: (1...12).map { .text(.init(text: "Step \($0)")) },
                                title: "What it is told"),
                        ]),
                    question: "Turn on digest?", questionId: Servo.QuestionId(rawValue: "q"),
                    warning: "It runs every command without asking")))
        try await picture(
            "card-page", CGSize(width: 720, height: 460),
            Card(conversation: it, ask: Ask(page) { _ in nil }!))
        try await picture(
            "card-trust", CGSize(width: 720, height: 280),
            NeedCard(
                conversation: it,
                need: .trust(
                    digest: "d", root: "/Users/me/api",
                    files: [".servo.json", ".servo/agents/a.md"],
                    keys: ["mcp_servers"])
            ).frame(width: 660))
    }

    private func asked(_ content: Servo.Block.Content, _ command: String? = nil) throws -> Ask {
        let block = Servo.Block(
            id: Servo.BlockId(rawValue: "0.9"), order: 9, state: .live, text: "", content: content)
        return try XCTUnwrap(
            Ask(block) { _ in command.map { Servo.CommandBlock(command: $0, ran: .waiting) } })
    }

    /// The buttons in `node`, by name, which those of a scroll bar do not have.
    ///
    /// The nodes of SwiftUI have the methods of `NSAccessibilityProtocol`, but do not say that they
    /// conform to it.
    private func buttons(in node: NSObject) -> [(name: String, node: NSObject)] {
        func get(_ name: String) -> Any? {
            node.responds(to: Selector(name))
                ? node.perform(Selector(name))?.takeUnretainedValue() : nil
        }
        let inside = (get("accessibilityChildren") as? [NSObject] ?? []).flatMap(buttons)
        guard get("accessibilityRole") as? String == NSAccessibility.Role.button.rawValue,
            let name = get("accessibilityLabel") as? String, !name.isEmpty
        else { return inside }
        return [(name, node)] + inside
    }

    private func says(_ name: String, _ node: NSObject) -> Bool {
        typealias Method = @convention(c) (NSObject, Selector) -> Bool
        return unsafeBitCast(node.method(for: Selector(name)), to: Method.self)(
            node, Selector(name))
    }

    /// Each button of a card answers from the first moment that it is there.
    func testACardIsAnsweredAtOnce() async throws {
        NSApplication.shared.accessibilitySetValue(
            true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let desk = Desk(folder: folder)
        // It writes what it is told to a file with the name of its argument, which is `rpc`.
        desk.server.start(
            .init(
                program: URL(filePath: "/usr/bin/tee"), environment: [:], folder: folder,
                version: "1"))
        defer {
            desk.server.leave()
            try? FileManager.default.removeItem(at: folder)
        }
        let it = desk.newConversation(in: "/tmp/\(UUID().uuidString)/api")
        it.handle = "h"

        func answers() -> [NSDictionary] {
            let said = try? String(contentsOf: folder.appending(path: "rpc"), encoding: .utf8)
            return (said ?? "").split(separator: "\n").compactMap {
                let line = try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? NSDictionary
                guard line?["method"] as? String == "session.answer" else { return nil }
                return line?.value(forKeyPath: "params.params") as? NSDictionary
            }
        }
        /// Press `name` on a card that was just made, and give back what Servo was told.
        func press(_ name: String, _ ask: Ask, isIgnored: Bool = false) async throws
            -> NSDictionary?
        {
            let before = answers().count
            let window = NSWindow(
                contentRect: CGRect(x: 0, y: 0, width: 720, height: 500),
                styleMask: [.borderless], backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            let host = NSHostingView(rootView: Card(conversation: it, ask: ask))
            window.contentView = host
            window.layoutIfNeeded()
            let all = buttons(in: host)
            for button in all {
                XCTAssert(
                    says("isAccessibilityEnabled", button.node), "\(button.name) of \(ask.title)")
            }
            let button = try XCTUnwrap(
                all.first { $0.name.hasPrefix(name) }, "\(name) in \(all.map(\.name))")
            _ = says("accessibilityPerformPress", button.node)
            for _ in 0..<(isIgnored ? 20 : 200) where answers().count == before {
                try await Task.sleep(for: .milliseconds(10))
            }
            return answers().count == before ? nil : answers().last
        }
        func written(_ answer: Servo.Answer) throws -> NSDictionary? {
            try JSONSerialization.jsonObject(with: JSONEncoder().encode(answer)) as? NSDictionary
        }

        let wraps = "docker run --rm --volume /Users/me/api:/work registry.example.com/limiter "
        let long = (1...40).map { "echo line \($0) of a long command" }.joined(separator: "\n")
        let call = Servo.CallId(rawValue: "c")
        let approval = Servo.ApprovalId(rawValue: "a")
        let denied = Servo.Escalation(
            denials: [.init(operation: "write", target: "/Users/me/.cache/go")], exitCode: 1,
            grant: .init(write: ["/Users/me/.cache/go"]))
        let cards = [
            permission("git push"), permission(wraps + wraps), permission(long),
            try asked(
                .sandbox(.init(approvalId: approval, callId: call, detail: denied)), "go build"),
            // A command that reads a secret has not run yet.
            try asked(
                .sandbox(.init(approvalId: approval, callId: call, detail: .init(denials: []))),
                "cat .npmrc"),
            try asked(
                .grant(
                    .init(
                        grantId: Servo.GrantId(rawValue: "g"),
                        request: .listen(.init(command: "npm run dev", ports: [5173]))))),
        ]
        for ask in cards {
            XCTAssertGreaterThan(ask.choices.count, 1)
            for choice in ask.choices {
                let told = try await press(choice.name, ask)
                XCTAssertEqual(told, try written(choice.answer), "\(choice.name) of \(ask.title)")
            }
        }

        let id = Servo.QuestionId(rawValue: "q")
        let plain = try asked(
            .question(
                .init(
                    callId: call, choices: ["PostgreSQL", "SQLite"], question: "Which database?",
                    questionId: id)))
        let page = try asked(
            .question(
                .init(
                    callId: call, choices: ["Turn it on", "Leave it off"], onlyChoices: true,
                    page: .init(
                        about: "Every weekday", path: ["digest"],
                        sections: [
                            .init(
                                lines: (1...40).map { .text(.init(text: "Step \($0)")) },
                                title: "What it is told")
                        ]), question: "Turn on digest?", questionId: id)))
        for ask in [plain, page] {
            for choice in try XCTUnwrap(ask.question).choices {
                let told = try await press(choice, ask)
                let reply = Servo.QuestionReply.answeredChoices(.init(choices: [choice]))
                let answer = Servo.Answer.questionId(.init(questionId: id, reply: reply))
                XCTAssertEqual(told, try written(answer), choice)
            }
            let told = try await press("Skip", ask)
            let answer = Servo.Answer.questionId(.init(questionId: id, reply: .declined))
            XCTAssertEqual(told, try written(answer))
        }

        // The first press of a double click can bring another card under the pointer.
        for clicks in [2, 1] {
            let up = try XCTUnwrap(
                NSEvent.mouseEvent(
                    with: .leftMouseUp, location: .zero, modifierFlags: [], timestamp: 0,
                    windowNumber: 0, context: nil, eventNumber: 0, clickCount: clicks, pressure: 0))
            NSApplication.shared.postEvent(up, atStart: true)
            _ = NSApplication.shared.nextEvent(
                matching: .leftMouseUp, until: nil, inMode: .default, dequeue: true)
            XCTAssertEqual(NSApplication.shared.currentEvent?.clickCount, clicks)
            let told = try await press("Once", cards[0], isIgnored: clicks == 2)
            XCTAssertEqual(told == nil, clicks == 2)
        }
    }

    func testANewSession() async throws {
        let (desk, it) = conversation()
        let place = Place(desk)
        place.new(in: it.root)
        try await picture(
            "new-session", CGSize(width: 860, height: 560),
            SessionView(conversation: it, place: place, desk: desk))
        it.draft = "Add a rate limiter.\nKeep it small.\nAnd test it."
        try await picture(
            "new-session-typed", CGSize(width: 860, height: 560),
            SessionView(conversation: it, place: place, desk: desk))
    }

    /// The whole window with its title bar, which is never on a screen.
    func testTheWindow() async throws {
        for (name, width) in [("window", 1280.0), ("window-narrow", 760), ("window-new", 1280)] {
            let (desk, it) = conversation()
            let id = Servo.SessionId(rawValue: "one")
            desk.show(
                .init(groups: [
                    .init(
                        id: it.root, name: "api", isMissing: false,
                        items: [.init(id: id, name: "Rate limiter", mark: .working, used: .now)],
                        more: 0, waiting: 0)
                ]))
            let host = NSHostingController(rootView: WindowView(desk: desk))
            host.sceneBridgingOptions = [.toolbars, .title]
            let window = NSWindow(
                contentRect: CGRect(x: 0, y: 0, width: width, height: 700),
                styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
                backing: .buffered, defer: true)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: .darkAqua)
            window.contentViewController = host
            window.setContentSize(CGSize(width: width, height: 700))
            window.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(300))
            // Off the screen the sidebar gets no width of its own.
            let split = try XCTUnwrap(find(NSSplitView.self, in: window.contentView!))
            split.setPosition(264, ofDividerAt: 0)
            if name != "window-new" {
                it.stage = .stored
                it.title = "Rate limiter"
                it.branch = "rate-limit"
                it.transcript.replay([
                    block(1, .user(.init(message: "Add a rate limiter to the API."))),
                    block(
                        2,
                        .reply(.init(markdown: String(repeating: "Some words of it. ", count: 60)))),
                ])
            }
            try await Task.sleep(for: .milliseconds(700))
            window.layoutIfNeeded()
            if name != "window-new" {
                let table = try XCTUnwrap(find(ReaderTable.self, in: window.contentView!))
                let row = try XCTUnwrap(
                    table.view(atColumn: 0, row: 1, makeIfNecessary: true) as? RowView)
                let field = try XCTUnwrap(find(FieldText.self, in: window.contentView!))
                let column = row.convert(
                    CGRect(x: row.inset, y: 0, width: row.laid!.width, height: 1), to: nil)
                // The text of the field starts 18 points inside its edge.
                let edge = field.convert(field.bounds, to: nil).minX - 18
                XCTAssertEqual(edge, column.minX, accuracy: 1, name)
                XCTAssertEqual(table.reader?.reading.isAway, false, name)
            }
            let whole = try XCTUnwrap(window.contentView?.superview)
            let image = try XCTUnwrap(whole.bitmapImageRepForCachingDisplay(in: whole.bounds))
            whole.cacheDisplay(in: whole.bounds, to: image)
            // The title bar has no band of its own.
            let scale = image.pixelsWide / Int(whole.bounds.width)
            for y in [6, 48] {
                let color = try XCTUnwrap(
                    image.colorAt(x: (Int(width) - 14) * scale, y: y * scale))
                // `Look.base` in dark, as the picture has it, in whatever color space.
                XCTAssertEqual(color.redComponent, 0x17 / 255, accuracy: 0.012, name)
                XCTAssertEqual(color.greenComponent, 0x15 / 255, accuracy: 0.012, name)
            }
            if let folder = ProcessInfo.processInfo.environment["SERVO_PICTURES"] {
                try image.representation(using: .png, properties: [:])!
                    .write(to: URL(filePath: folder).appending(path: "\(name).png"))
            }
        }
    }

    private func find<Found: NSView>(_ kind: Found.Type, in view: NSView) -> Found? {
        if let found = view as? Found { return found }
        for inside in view.subviews {
            if let found = find(kind, in: inside) { return found }
        }
        return nil
    }

    private func block(_ order: UInt64, _ content: Servo.Block.Content) -> Servo.Block {
        Servo.Block(
            id: Servo.BlockId(rawValue: "0.\(order)"), order: order, state: .done, text: "",
            content: content)
    }

    func testTheMenus() async throws {
        var picked: [String] = []
        let modes = [("All", "shield.slash"), ("Auto", "checkmark.shield")].map {
            (name: String, icon: String) -> Choice in
            Choice(
                id: name, name: name, icon: .symbol(icon),
                about: "Says in a few words what it does, on as many lines as that takes.",
                isOn: name == "Auto"
            ) { picked.append(name) }
        }
        let efforts = (1...4).map { (step: Int) -> Choice in
            Choice(
                id: "\(step)", name: "Level \(step)", icon: .bars(Double(step) / 4),
                head: step == 1 ? "Anthropic" : nil, isApart: step == 4, isOn: step == 3
            ) {}
        }
        for (name, choices, width) in [
            ("menu-modes", modes, 330.0), ("menu-efforts", efforts, 200),
        ] {
            try await picture(
                name, CGSize(width: 380, height: 260),
                DropMenu(name: name, choices: choices, corner: .bottomLeading) {}
                    .frame(width: width))
        }
        XCTAssertEqual(picked, [])
    }

    func testLoading() async throws {
        try await picture("loading", CGSize(width: 1000, height: 700), LoadingView())
    }

    func testTheSidebar() async throws {
        let desk = Desk(folder: FileManager.default.temporaryDirectory)
        func item(_ name: String, _ mark: Sidebar.Mark?, _ line: String? = nil) -> Sidebar.Item {
            Sidebar.Item(
                id: Servo.SessionId(rawValue: name), name: name, mark: mark, line: line, used: .now)
        }
        desk.show(
            .init(
                waiting: [item("Export as CSV", .needsYou, "Run a command: git push")],
                groups: [
                    .init(
                        id: "/Users/me/api", name: "Public API", isMissing: false,
                        items: [
                            item("Rate limiter", .working),
                            item("Fix the flaky login test that fails about once a day", .finished),
                            item("Upgrade the packages", .failed), item("Docs", nil),
                        ], more: 12, waiting: 1),
                    .init(
                        id: "/Users/me/billing", name: "Billing", isMissing: false, items: [],
                        more: 0,
                        waiting: 0),
                ]))
        try await picture(
            "sidebar", CGSize(width: 264, height: 400), SidebarView(desk: desk, place: Place(desk)))
    }
}
