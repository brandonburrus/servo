import Foundation

/// The environment of the owner's login shell.
///
/// An app that Finder starts has almost none, so tools would not be found and keys in variables
/// would be gone. It is kept in memory only.
public enum Shell {
    public struct Read: Sendable, Equatable {
        public var environment: [String: String]
        /// Whether the shell answered. Otherwise it is the app's own environment.
        public var isOfShell: Bool
    }

    /// Ask the shell, for at most `limit`.
    public static func environment(
        of shell: String? = nil, own: [String: String] = ProcessInfo.processInfo.environment,
        limit: Duration = .seconds(10)
    ) async -> Read {
        let program = shell ?? own["SHELL"] ?? "/bin/zsh"
        let found = await Task.detached { ask(program, own: own, limit: limit) }.value
        guard var found else { return Read(environment: own, isOfShell: false) }
        // What says where the shell itself runs is of no use to what the app starts.
        for name in ["PWD", "OLDPWD", "SHLVL", "_"] { found[name] = nil }
        return Read(environment: found, isOfShell: true)
    }

    private static func ask(_ program: String, own: [String: String], limit: Duration)
        -> [String: String]?
    {
        let mark = "servo-\(UUID().uuidString)"
        let shell = Process()
        shell.executableURL = URL(filePath: program)
        // Startup files can print, so the environment stands between two marks.
        let line = "printf '%s\\0' \(mark); /usr/bin/env -0; printf '%s\\0' \(mark)"
        shell.arguments = ["-l", "-i", "-c", line]
        shell.environment = own
        shell.currentDirectoryURL = FileManager.default.homeDirectoryForCurrentUser
        shell.standardInput = FileHandle.nullDevice
        shell.standardError = FileHandle.nullDevice
        let output = Pipe()
        shell.standardOutput = output
        guard (try? shell.run()) != nil else { return nil }
        // An interactive shell can hold on to the terminate signal, so it is killed.
        defer { if shell.isRunning { kill(shell.processIdentifier, SIGKILL) } }
        return read(from: output.fileHandleForReading, between: mark, until: .now + limit)
    }

    /// Read until the second mark. What the shell left running can hold the output open after it.
    private static func read(
        from output: FileHandle, between mark: String, until deadline: ContinuousClock.Instant
    ) -> [String: String]? {
        let end = Data((mark + "\0").utf8)
        var text = Data()
        while let chunk = next(from: output, until: deadline) {
            text.append(chunk)
            guard let first = text.range(of: end),
                let second = text.range(of: end, in: first.upperBound..<text.endIndex)
            else { continue }
            return parsed(text[first.upperBound..<second.lowerBound])
        }
        return nil
    }

    static func parsed(_ text: Data) -> [String: String] {
        var environment: [String: String] = [:]
        for entry in text.split(separator: 0) {
            let pair = String(decoding: entry, as: UTF8.self)
            guard let equals = pair.firstIndex(of: "="), equals != pair.startIndex else { continue }
            environment[String(pair[..<equals])] = String(pair[pair.index(after: equals)...])
        }
        return environment
    }
}
