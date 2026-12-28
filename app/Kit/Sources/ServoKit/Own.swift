import Foundation
import ServoProtocol

/// What the owner set up in the app: the workspaces that they opened here, and the sessions that
/// were started or continued here. A terminal has its own, which show only when asked for.
struct Own: Codable, Equatable {
    /// The roots of the workspaces.
    var roots: [String] = []
    var sessions: Set<String> = []
    /// Whether sessions of a terminal are listed too, in these workspaces.
    var showsTerminal = false

    func has(root: String) -> Bool { roots.contains(root) }

    /// Whether the session belongs in the sidebar.
    func lists(_ row: Servo.SessionRow) -> Bool {
        has(root: row.root ?? row.cwd) && (showsTerminal || sessions.contains(row.id.rawValue))
    }

    /// The workspaces, with what Servo knows of them.
    func spaces(_ known: [Servo.Workspace]) -> [Servo.Workspace] {
        roots.map { root in
            known.first { $0.root == root }
                ?? Servo.Workspace(name: URL(filePath: root).lastPathComponent, root: root)
        }
    }

    // MARK: Its file

    private static func file(in folder: URL) -> URL { folder.appending(path: "workspaces.json") }

    static func read(in folder: URL) -> Own {
        let data = try? Data(contentsOf: file(in: folder))
        return data.flatMap { try? JSONDecoder().decode(Own.self, from: $0) } ?? Own()
    }

    func write(in folder: URL) {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        guard let data = try? JSONEncoder().encode(self) else { return }
        try? data.write(to: Own.file(in: folder), options: .atomic)
    }
}
