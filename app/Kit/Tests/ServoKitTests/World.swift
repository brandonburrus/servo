import Foundation
import ServoProtocol
import XCTest

@testable import ServoKit

/// A home of its own with a scripted model, and the real `servo` that `SERVO_BIN` names.
@MainActor final class World {
    struct Reply: Encodable {
        var text = ""
        var thought = ""
        var run: [String] = []
        var pause = 0.0
        /// The status of an answer that refuses, such as 401.
        var refuse = 0
    }

    let home: URL
    let project: URL
    let launch: Server.Launch
    private let model = Process()
    /// The model ends when this does.
    private let alive = Pipe()
    private(set) var desks: [Desk] = []

    init(_ replies: [Reply], mode: String = "all") throws {
        guard let servo = ProcessInfo.processInfo.environment["SERVO_BIN"] else {
            throw XCTSkip("SERVO_BIN names no servo")
        }
        let files = FileManager.default
        // Short, because a socket's path is.
        home = URL(filePath: "/tmp/servo-app-\(UUID().uuidString.prefix(8))")
            .resolvingSymlinksInPath()
        project = home.appending(path: "work")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        try files.createDirectory(
            at: home.appending(path: ".servo"), withIntermediateDirectories: true)
        let config = #"{"sandbox": {"mode": "none"}, "permissions": {"mode": "\#(mode)"}}"#
        try Data(config.utf8).write(to: home.appending(path: ".servo/config.json"))

        let script = home.appending(path: "script.json")
        try JSONEncoder().encode(replies).write(to: script)
        let program = URL(filePath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().appending(path: "model.py")
        let said = Pipe()
        model.executableURL = URL(filePath: "/usr/bin/env")
        model.arguments = ["python3", program.path, script.path]
        model.standardInput = alive
        model.standardOutput = said
        model.standardError = FileHandle.nullDevice
        try model.run()
        let port = String(decoding: said.fileHandleForReading.availableData, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        launch = Server.Launch(
            program: URL(filePath: servo),
            environment: [
                "PATH": ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin",
                "HOME": home.path, "SERVO_MODEL": "mock/scenario",
                "SERVO_BASE_URL": "http://127.0.0.1:\(port)/v1",
                "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key",
                "SERVO_MODELS_DEV_URL": "",
            ], folder: home, version: "0")
    }

    /// An app that has listed the sessions.
    /// An app. Each `name` is one of its own, with nothing of what another set up.
    func desk(_ name: String = "app") async throws -> Desk {
        let desk = Desk(folder: home.appending(path: name))
        desks.append(desk)
        desk.start(launch)
        try await until("the sessions are listed") { desk.isListed }
        return desk
    }

    func end() async {
        for desk in desks {
            await desk.stop(desk.working.map(\.id))
            desk.leave()
        }
        let stop = Process()
        stop.executableURL = launch.program
        stop.arguments = ["session", "stop", "--all"]
        stop.environment = launch.environment
        stop.standardOutput = FileHandle.nullDevice
        stop.standardError = FileHandle.nullDevice
        try? stop.run()
        stop.waitUntilExit()
        model.terminate()
        try? FileManager.default.removeItem(at: home)
    }
}

/// Run `test` in a world of its own, and end all that it started.
@MainActor func inWorld(
    _ replies: [World.Reply], mode: String = "all", _ test: (World) async throws -> Void
) async throws {
    let world = try World(replies, mode: mode)
    do {
        try await test(world)
    } catch {
        await world.end()
        throw error
    }
    await world.end()
}

/// Wait until `it` holds, or fail and say what never came.
@MainActor func until(
    _ what: String, file: StaticString = #filePath, line: UInt = #line, _ it: () -> Bool
) async throws {
    let giveUp = ContinuousClock.now + .seconds(10)
    while !it() {
        guard ContinuousClock.now < giveUp else {
            XCTFail("never: \(what)", file: file, line: line)
            throw CancellationError()
        }
        try await Task.sleep(for: .milliseconds(5))
    }
}

extension Conversation {
    /// Each row as a line, for a test to compare.
    var lines: [String] {
        transcript.rows.map { row in
            switch row.content {
            case .fold(let fold): "fold: \(fold.line.replacing(/[\d.]+m?s/, with: "…"))"
            case .block(let block, _, _):
                switch block.content {
                case .user(let it): "user: \(it.message)"
                case .reply(let it): "reply: \(it.markdown)"
                case .command(let it): "command: \(it.command) (\(it.ran.rawValue))"
                case .turnEnd(let it): "end: \(it.reason.rawValue)"
                default: "\(block.text)"
                }
            }
        }
    }
}
