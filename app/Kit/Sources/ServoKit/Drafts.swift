import Foundation

/// What stands unsent in the field of each session, kept in a file of the app's own.
@MainActor public final class Drafts {
    private let file: URL
    private var texts: [String: String]
    private var saving: Task<Void, Never>?

    public init(in folder: URL) {
        file = folder.appending(path: "drafts.json")
        let data = try? Data(contentsOf: file)
        texts = data.flatMap { try? JSONDecoder().decode([String: String].self, from: $0) } ?? [:]
    }

    /// The key of the message that starts a session in the project at `root`.
    static func new(in root: String) -> String { "new:\(root)" }

    func of(_ key: String) -> String { texts[key] ?? "" }

    func keep(_ text: String, for key: String) {
        guard of(key) != text else { return }
        texts[key] = text.isEmpty ? nil : text
        guard saving == nil else { return }
        saving = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(300))
            self?.saving = nil
            self?.save()
        }
    }

    func move(_ key: String, to other: String) {
        let text = of(key)
        keep("", for: key)
        if !text.isEmpty { keep(text, for: other) }
    }

    /// Write them now, as when the app quits.
    public func save() {
        let folder = file.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        guard let data = try? JSONEncoder().encode(texts) else { return }
        try? data.write(to: file, options: .atomic)
        // They can hold what a message would.
        try? FileManager.default.setAttributes(
            [.posixPermissions: 0o600], ofItemAtPath: file.path)
    }
}
