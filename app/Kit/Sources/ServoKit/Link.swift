import Foundation
import ServoProtocol
import Synchronization

/// What came from `servo rpc`, in the order it said it.
public enum Arrived: Sendable {
    case told(Servo.Notification)
    /// A question of a session, with the number to answer it by.
    case asked(id: UInt64, handle: String, Servo.SessionQuestion)
    case answered(id: UInt64, Result<any Sendable, Problem>)
    /// Nothing more comes.
    case over(Over)
}

/// How a `servo rpc` ended.
public struct Over: Sendable, Equatable {
    /// What it wrote to its standard error at the end.
    public var said: String
}

/// One running `servo rpc`: messages go in and come out as lines of JSON.
///
/// Lines are read and decoded on a thread of their own. What they say is handed over on the main
/// actor in one go for all that came meanwhile, so that a fast reply costs one pass for each
/// frame and not one for each piece.
public final class Link: Sendable {
    /// The most bytes one line of a message has. A longer message is sent in pieces.
    static let pieceSize = 256 * 1024
    /// What a shell may print before `servo rpc` says its first word.
    static let noiseLimit = 64 * 1024
    /// How much of its standard error is kept.
    static let mostProblems = 4 * 1024

    private struct Inside {
        var types: [UInt64: any (Decodable & Sendable).Type] = [:]
        var arrived: [Arrived] = []
        var last: UInt64 = 0
        var lastPiece: UInt64 = 0
        var problems = Data()
    }

    private let inside = Mutex(Inside())
    private let process = Process()
    private let input = Pipe()
    private let output = Pipe()
    private let problems = Pipe()
    private let problemsRead = DispatchSemaphore(value: 0)
    private let writing = DispatchQueue(label: "servo.link.writing", qos: .userInitiated)
    private let deliver: @MainActor @Sendable ([Arrived]) -> Void

    /// Start `program` with only `environment`. `deliver` gets all that it says.
    public init(
        program: URL, arguments: [String] = ["rpc"], environment: [String: String], folder: URL,
        deliver: @escaping @MainActor @Sendable ([Arrived]) -> Void
    ) throws {
        self.deliver = deliver
        // A write to a program that has ended is an error here, not the end of the app.
        signal(SIGPIPE, SIG_IGN)
        process.executableURL = program
        process.arguments = arguments
        process.environment = environment
        process.currentDirectoryURL = folder
        process.standardInput = input
        process.standardOutput = output
        process.standardError = problems
        try process.run()
        let reader = Thread { [self] in read() }
        reader.name = "servo.link.reading"
        reader.qualityOfService = .userInteractive
        reader.stackSize = 4 * 1024 * 1024
        reader.start()
        let problemReader = Thread { [self] in readProblems() }
        problemReader.name = "servo.link.problems"
        problemReader.start()
    }

    // MARK: Saying

    /// Send a call and give back its number, by which its answer comes.
    public func call<Call: ServoCall>(_ params: Call) -> UInt64 {
        let id = expect(Call.Reply.self)
        write { try $0.encode(Outgoing.call(params, id: id)) }
        return id
    }

    /// Send a call to the session that is open as `handle`.
    public func call<Call: SessionCall>(_ params: Call, in handle: String) -> UInt64 {
        let id = expect(Call.Reply.self)
        write { try $0.encode(Outgoing.call(params, in: handle, id: id)) }
        return id
    }

    public func tell(_ params: some ServoNotice) {
        write { try $0.encode(Outgoing.tell(params)) }
    }

    public func answer(_ result: some Encodable & Sendable, to id: UInt64) {
        write { try $0.encode(Outgoing.answer(result, id: id)) }
    }

    public func refuse(_ error: Servo.RpcError, to id: UInt64) {
        write { try $0.encode(Outgoing.refuse(error, id: id)) }
    }

    /// Leave on purpose: sessions that work go on. It waits until that is written.
    public func leave() {
        tell(Servo.Bye())
        writing.sync { try? input.fileHandleForWriting.close() }
    }

    /// End the process, as when it does not answer.
    public func end() {
        if process.isRunning { process.terminate() }
    }

    private func expect(_ type: any (Decodable & Sendable).Type) -> UInt64 {
        inside.withLock {
            $0.last += 1
            $0.types[$0.last] = type
            return $0.last
        }
    }

    private func write(_ encode: @escaping @Sendable (JSONEncoder) throws -> Data) {
        writing.async { [self] in
            let encoder = JSONEncoder()
            encoder.outputFormatting = .withoutEscapingSlashes
            guard let whole = try? encode(encoder) else { return }
            for line in lines(whole, with: encoder) {
                // One that has ended says so by itself.
                try? input.fileHandleForWriting.write(contentsOf: line + Data([10]))
            }
        }
    }

    private func lines(_ whole: Data, with encoder: JSONEncoder) -> [Data] {
        guard whole.count > Link.pieceSize else { return [whole] }
        let id = inside.withLock {
            $0.lastPiece += 1
            return $0.lastPiece
        }
        let parts = Link.parts(of: whole)
        return parts.enumerated().compactMap { at, part in
            let piece = Servo.Piece(
                data: String(decoding: part, as: UTF8.self), id: id, last: at == parts.count - 1)
            return try? encoder.encode(Outgoing.tell(piece))
        }
    }

    /// Cut `whole` where no character is cut.
    static func parts(of whole: Data) -> [Data] {
        var parts: [Data] = []
        var from = whole.startIndex
        while from < whole.endIndex {
            var to = min(from + pieceSize, whole.endIndex)
            while to < whole.endIndex, whole[to] & 0b1100_0000 == 0b1000_0000 { to -= 1 }
            parts.append(whole[from..<to])
            from = to
        }
        return parts
    }

    // MARK: Hearing

    private func read() {
        let decoder = JSONDecoder()
        decoder.userInfo[.servoReplies] = ReplyTypes { [self] id in
            inside.withLock { $0.types.removeValue(forKey: id) }
        }
        var lines = Lines()
        var pieces: [UInt64: String] = [:]
        var noise = 0
        var hasGreeted = false
        while let chunk = next(from: output.fileHandleForReading) {
            for line in lines.add(chunk) where !line.isEmpty {
                do {
                    let said = try decoder.decode(Incoming.self, from: line)
                    hasGreeted = true
                    guard case .notification(.piece(let piece)) = said else {
                        hand(said)
                        continue
                    }
                    let joined = (pieces.removeValue(forKey: piece.id) ?? "") + piece.data
                    if piece.last {
                        hand(try decoder.decode(Incoming.self, from: Data(joined.utf8)))
                    } else {
                        pieces[piece.id] = joined
                    }
                } catch  where !hasGreeted {
                    noise += line.count
                    if noise > Link.noiseLimit { end() }
                } catch {
                    // One message that this app can't read must not end the others. What waits for
                    // it is told below, when its number can be read.
                    fail(line, decoder, error)
                }
            }
        }
        // It has ended, or it says nothing more, which is the same. What a program that it left
        // running holds open is not waited for.
        end()
        _ = problemsRead.wait(timeout: .now() + .milliseconds(200))
        let said = inside.withLock { String(decoding: $0.problems, as: UTF8.self) }
        hand(.over(Over(said: said.trimmingCharacters(in: .whitespacesAndNewlines))))
    }

    /// Keep the end of what it writes to its standard error, which must not fill up.
    private func readProblems() {
        while let chunk = next(from: problems.fileHandleForReading) {
            inside.withLock {
                $0.problems.append(chunk)
                $0.problems = Data($0.problems.suffix(Link.mostProblems))
            }
        }
        problemsRead.signal()
    }

    private func fail(_ line: Data, _ decoder: JSONDecoder, _ error: any Error) {
        guard case .int(let id)? = try? decoder.decode(JSONValue.self, from: line)["id"] else {
            return
        }
        let problem = Servo.RpcError(
            code: -32700, message: "Servo's answer could not be read: \(error)")
        hand(.answered(id: UInt64(id), .failure(Problem(problem))))
    }

    private func hand(_ said: Incoming) {
        switch said {
        case .notification(let told): hand(.told(told))
        case .question(let id, let handle, let asked): hand(.asked(id: id, handle: handle, asked))
        case .reply(let id, let result): hand(.answered(id: id, .success(result)))
        case .failure(let id?, let error):
            inside.withLock { _ = $0.types.removeValue(forKey: id) }
            hand(.answered(id: id, .failure(Problem(error))))
        case .failure(nil, _): break
        }
    }

    private func hand(_ arrived: Arrived) {
        let isFirst = inside.withLock {
            $0.arrived.append(arrived)
            return $0.arrived.count == 1
        }
        guard isFirst else { return }
        DispatchQueue.main.async { [self] in
            let all = inside.withLock {
                let all = $0.arrived
                $0.arrived.removeAll(keepingCapacity: true)
                return all
            }
            MainActor.assumeIsolated { deliver(all) }
        }
    }
}

/// What there is to read from `file` now, once there is anything, or nothing at the end and once
/// `deadline` has passed.
///
/// `FileHandle.read(upToCount:)` waits until it has all that it was asked for.
func next(from file: FileHandle, until deadline: ContinuousClock.Instant? = nil) -> Data? {
    var bytes = [UInt8](repeating: 0, count: 64 * 1024)
    while true {
        if let deadline {
            let left = max(.zero, deadline - .now) / .milliseconds(1)
            var asked = pollfd(fd: file.fileDescriptor, events: Int16(POLLIN), revents: 0)
            let ready = poll(&asked, 1, Int32(left.rounded(.up)))
            if ready == 0 { return nil }
            if ready < 0, errno == EINTR { continue }
        }
        let count = read(file.fileDescriptor, &bytes, bytes.count)
        if count > 0 { return Data(bytes[..<count]) }
        if count == 0 || errno != EINTR { return nil }
    }
}

/// Cuts what arrives into lines.
struct Lines {
    private var rest = Data()

    /// The lines that are whole now, without their ends.
    mutating func add(_ chunk: Data) -> [Data] {
        var whole: [Data] = []
        var from = chunk.startIndex
        while let end = chunk[from...].firstIndex(of: 10) {
            if rest.isEmpty {
                whole.append(chunk[from..<end])
            } else {
                rest.append(chunk[from..<end])
                whole.append(rest)
                rest = Data()
            }
            from = end + 1
        }
        rest.append(chunk[from...])
        return whole
    }
}
