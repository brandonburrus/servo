import Foundation
import Observation
import ServoProtocol

/// Why a call has no answer.
public struct Problem: Error, Hashable, Sendable {
    public var message: String
    public var hint: String?
    /// The word that Servo has for it, such as `busy`.
    public var code: String?

    public init(_ message: String, hint: String? = nil, code: String? = nil) {
        self.message = message
        self.hint = hint
        self.code = code
    }

    init(_ error: Servo.RpcError) {
        self.init(
            error.data?.message ?? error.message, hint: error.data?.hint,
            code: error.data?.code.rawValue)
    }

    /// What `error` says. Calls throw nothing but a `Problem`, though their type cannot say so.
    public init(of error: any Error) {
        self = error as? Problem ?? Problem(error.localizedDescription)
    }

    static let gone = Problem("Servo is starting again", code: "gone")
}

/// What `servo rpc` says about more than one session, or about one that is open.
@MainActor public protocol ServerListener: AnyObject {
    func isReady(_ server: Server, _ welcome: Servo.Welcome)
    func told(_ server: Server, _ notification: Servo.Notification)
    func asked(_ server: Server, id: UInt64, handle: String, _ question: Servo.SessionQuestion)
    /// It ended. What was open is not open any more.
    func lost(_ server: Server)
}

/// The `servo rpc` that the app talks to. When it ends, another one takes its place.
@MainActor @Observable public final class Server {
    public enum State: Equatable {
        case starting
        case ready(Servo.Welcome)
        /// It keeps ending, or does not start. The owner can try again.
        case failed(Problem)
    }

    /// What it takes to start one.
    public struct Launch: Sendable {
        public var program: URL
        public var environment: [String: String]
        public var folder: URL
        public var version: String

        public init(
            program: URL, environment: [String: String],
            folder: URL = FileManager.default.homeDirectoryForCurrentUser, version: String
        ) {
            self.program = program
            self.environment = environment
            self.folder = folder
            self.version = version
        }
    }

    /// How often it is started again by itself within ``window``.
    static let mostStarts = 3
    static let window = Duration.seconds(60)
    /// How long it may take to say hello.
    static let patience = Duration.seconds(10)

    public private(set) var state = State.starting
    @ObservationIgnored public weak var listener: (any ServerListener)?

    @ObservationIgnored private var launch: Launch?
    @ObservationIgnored private var link: Link?
    /// Counts the links, so that a late word of an old one is not taken for the new one's.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var waiting: [UInt64: (Result<any Sendable, Problem>) -> Void] = [:]
    @ObservationIgnored private var restarts: [ContinuousClock.Instant] = []
    @ObservationIgnored private var isLeaving = false

    public init() {}

    public var isReady: Bool {
        if case .ready = state { true } else { false }
    }

    public func start(_ launch: Launch) {
        self.launch = launch
        restarts = []
        connect()
    }

    func fail(_ problem: Problem) { state = .failed(problem) }

    /// Start it once more, after it was given up.
    public func tryAgain() {
        restarts = []
        connect()
    }

    /// Leave for good. Sessions that work go on.
    public func leave() {
        isLeaving = true
        link?.leave()
        link = nil
    }

    /// End the process without a word, as a crash would.
    func endForTest() { link?.end() }

    private func connect() {
        guard let launch, !isLeaving else { return }
        state = .starting
        generation += 1
        let mine = generation
        do {
            link = try Link(
                program: launch.program, environment: launch.environment, folder: launch.folder
            ) { [weak self] arrived in
                guard let self, generation == mine else { return }
                for one in arrived { hear(one) }
            }
        } catch {
            state = .failed(
                Problem("Servo could not be started", hint: error.localizedDescription))
            return
        }
        let client = Servo.App(name: "servo-mac", version: launch.version)
        call(Servo.Hello(client: client, protocol: Server.protocolNumber)) { [weak self] answer in
            self?.greeted(answer)
        }
        Task { [weak self] in
            try? await Task.sleep(for: Server.patience)
            guard let self, generation == mine, state == .starting else { return }
            link?.end()
        }
    }

    /// The protocol that this app speaks.
    static let protocolNumber = 1

    private func greeted(_ answer: Result<Servo.Welcome, Problem>) {
        guard case .success(let welcome) = answer else { return }
        guard welcome.protocol == Server.protocolNumber else {
            isLeaving = true
            state = .failed(
                Problem(
                    "This app and Servo \(welcome.version) don't understand each other",
                    hint: "Update the app."))
            return
        }
        state = .ready(welcome)
        listener?.isReady(self, welcome)
    }

    private func hear(_ arrived: Arrived) {
        switch arrived {
        case .told(let notification): listener?.told(self, notification)
        case .asked(let id, let handle, let question):
            listener?.asked(self, id: id, handle: handle, question)
        case .answered(let id, let result):
            waiting.removeValue(forKey: id)?(result)
        case .over(let over): ended(over)
        }
    }

    private func ended(_ over: Over) {
        link = nil
        let left = waiting
        waiting = [:]
        for answer in left.values { answer(.failure(.gone)) }
        listener?.lost(self)
        guard !isLeaving else { return }
        let now = ContinuousClock.now
        restarts.removeAll { now - $0 > Server.window }
        guard restarts.count < Server.mostStarts else {
            state = .failed(
                Problem(
                    "Servo keeps stopping", hint: over.said.isEmpty ? nil : over.said))
            return
        }
        restarts.append(now)
        connect()
    }

    // MARK: Calls

    /// Call and be answered in the order that everything arrives in.
    ///
    /// What was told before the answer has been heard by then, and what is told after it has not.
    public func call<Call: ServoCall>(
        _ params: Call, then: @escaping @MainActor (Result<Call.Reply, Problem>) -> Void
    ) {
        guard let link else { return then(.failure(.gone)) }
        wait(for: link.call(params), then)
    }

    /// The same for a session that is open.
    public func call<Call: SessionCall>(
        _ params: Call, in handle: String,
        then: @escaping @MainActor (Result<Call.Reply, Problem>) -> Void
    ) {
        guard let link else { return then(.failure(.gone)) }
        wait(for: link.call(params, in: handle), then)
    }

    private func wait<Reply: Sendable>(
        for id: UInt64, _ then: @escaping @MainActor (Result<Reply, Problem>) -> Void
    ) {
        waiting[id] = { result in
            then(
                result.flatMap {
                    guard let reply = $0 as? Reply else {
                        return .failure(Problem("Servo's answer is of another kind"))
                    }
                    return .success(reply)
                })
        }
    }

    public func call<Call: ServoCall>(_ params: Call) async throws -> Call.Reply {
        try await withCheckedThrowingContinuation { next in
            call(params) { next.resume(with: $0) }
        }
    }

    public func call<Call: SessionCall>(_ params: Call, in handle: String) async throws
        -> Call.Reply
    {
        try await withCheckedThrowingContinuation { next in
            call(params, in: handle) { next.resume(with: $0) }
        }
    }

    public func answer(_ result: some Encodable & Sendable, to id: UInt64) {
        link?.answer(result, to: id)
    }

    public func refuse(_ problem: String, to id: UInt64) {
        link?.refuse(Servo.RpcError(code: -32601, message: problem), to: id)
    }
}
