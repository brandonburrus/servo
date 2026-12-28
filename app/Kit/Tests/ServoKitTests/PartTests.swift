import Foundation
import ServoProtocol
import XCTest

@testable import ServoKit

/// The parts that need no `servo`.
final class PartTests: XCTestCase {
    func testLinesAreCutWhereverChunksEnd() {
        var lines = Lines()
        let all = Data("one\ntwo\n\nthree\nfo".utf8)
        var got: [String] = []
        for byte in all {
            got += lines.add(Data([byte])).map { String(decoding: $0, as: UTF8.self) }
        }
        XCTAssertEqual(got, ["one", "two", "", "three"])
        XCTAssertEqual(lines.add(Data("ur\nfive\n".utf8)).map(\.count), [4, 4])
    }

    func testPiecesCutNoCharacter() {
        let text = String(repeating: "añ😀", count: 100_000)
        let parts = Link.parts(of: Data(text.utf8))
        XCTAssertGreaterThan(parts.count, 2)
        XCTAssert(
            parts.allSatisfy {
                $0.count <= Link.pieceSize && String(data: $0, encoding: .utf8) != nil
            })
        XCTAssertEqual(Data(parts.joined()), Data(text.utf8))
    }

    func testTheShellsEnvironmentIsRead() async throws {
        let script = FileManager.default.temporaryDirectory.appending(
            path: "sh-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: script) }
        try Data(
            """
            #!/bin/bash
            echo "Welcome"
            export FROM_SHELL=$'two\\nlines'
            sleep 60 &
            exec /bin/bash --norc --noprofile -c "$4"
            """.utf8
        ).write(to: script)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        let own = ["PATH": "/usr/bin:/bin", "HOME": "/tmp"]
        let began = ContinuousClock.now
        let read = await Shell.environment(of: script.path, own: own)
        XCTAssert(read.isOfShell)
        XCTAssertEqual(read.environment["FROM_SHELL"], "two\nlines")
        XCTAssertNil(read.environment["SHLVL"])
        XCTAssertLessThan(ContinuousClock.now - began, .seconds(5))
    }

    func testAShellThatHangsIsGivenUp() async throws {
        let script = FileManager.default.temporaryDirectory.appending(
            path: "sh-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: script) }
        try Data("#!/bin/sh\ntrap '' TERM\nsleep 20\n".utf8).write(to: script)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        let own = ["PATH": "/usr/bin:/bin"]
        let began = ContinuousClock.now
        let read = await Shell.environment(of: script.path, own: own, limit: .milliseconds(300))
        XCTAssertEqual(read, Shell.Read(environment: own, isOfShell: false))
        XCTAssertLessThan(ContinuousClock.now - began, .seconds(5))
    }

    @MainActor func testAProgramThatKeepsEndingIsGivenUp() async throws {
        let server = Server()
        let ends = Server.Launch(
            program: URL(filePath: "/bin/sh"), environment: [:],
            folder: URL(filePath: "/tmp"), version: "0")
        // `sh rpc` finds no such script, and says so.
        server.start(ends)
        try await until("it is given up") {
            if case .failed = server.state { true } else { false }
        }
        guard case .failed(let problem) = server.state else { return }
        XCTAssertEqual(problem.message, "Servo keeps stopping")
        XCTAssert(problem.hint?.contains("rpc") == true, "\(problem)")
    }
}
