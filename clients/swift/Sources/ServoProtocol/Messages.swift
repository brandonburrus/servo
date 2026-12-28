import Foundation

/// The types of `servo rpc`, under one name so that `Servo.State` and `Servo.Data` can stand
/// beside those of SwiftUI and Foundation.
public enum Servo {
    static let inSession = "session."
}

/// What an app asks `servo rpc`.
public protocol ServoCall: Encodable, Sendable {
    associatedtype Reply: Decodable & Sendable
    static var method: String { get }
}

/// What an app tells `servo rpc`, which doesn't answer it.
public protocol ServoNotice: Encodable, Sendable {
    static var method: String { get }
}

/// What an app asks a session that it has open.
public protocol SessionCall: Encodable, Sendable {
    associatedtype Reply: Decodable & Sendable
    static var method: String { get }
}

/// A call to a session that can also be about one of its agents, as ``ForAgent``.
public protocol AgentCall: SessionCall {
    associatedtype AgentReply: Decodable & Sendable
}

/// What a session asks an app. `Reply` is what the app answers.
public protocol SessionAsk: Decodable, Sendable {
    associatedtype Reply: Encodable & Sendable
    static var method: String { get }
}

/// A message about one of a session's agents: the message as it is for the session, with the
/// agent named beside it.
public struct ForAgent<Message> {
    public var agent: String
    public var message: Message

    public init(agent: String, _ message: Message) {
        self.agent = agent
        self.message = message
    }
}

private enum AgentKey: String, CodingKey {
    case agent
}

extension ForAgent: Equatable where Message: Equatable {}
extension ForAgent: Hashable where Message: Hashable {}
extension ForAgent: Sendable where Message: Sendable {}

extension ForAgent: Encodable where Message: Encodable {
    public func encode(to encoder: any Encoder) throws {
        try message.encode(to: encoder)
        var box = encoder.container(keyedBy: AgentKey.self)
        try box.encode(agent, forKey: .agent)
    }
}

extension ForAgent: Decodable where Message: Decodable {
    public init(from decoder: any Decoder) throws {
        agent = try decoder.container(keyedBy: AgentKey.self).decode(String.self, forKey: .agent)
        message = try Message(from: decoder)
    }
}

extension ForAgent: SessionCall where Message: AgentCall {
    public typealias Reply = Message.AgentReply
    public static var method: String { Message.method }
}

enum AboutAgent {
    static func isSo(_ params: any Decoder) throws -> Bool {
        try params.container(keyedBy: AgentKey.self).contains(.agent)
    }
}

/// One message to `servo rpc`, to be written as one line.
public struct Outgoing<Params: Encodable>: Encodable {
    let id: UInt64?
    let method: String?
    let params: Params?
    let result: Params?
    let error: Servo.RpcError?

    private enum CodingKeys: String, CodingKey {
        case jsonrpc, id, method, params, result, error
    }

    public func encode(to encoder: any Encoder) throws {
        var box = encoder.container(keyedBy: CodingKeys.self)
        try box.encode("2.0", forKey: .jsonrpc)
        try box.encodeIfPresent(id, forKey: .id)
        try box.encodeIfPresent(method, forKey: .method)
        try box.encodeIfPresent(params, forKey: .params)
        try box.encodeIfPresent(result, forKey: .result)
        try box.encodeIfPresent(error, forKey: .error)
    }
}

/// The parameters of every `session.*` message.
public struct ToSession<Params: Encodable>: Encodable {
    let handle: String
    let params: Params
}

extension Outgoing {
    /// A call to `servo rpc`. `id` is the app's own number for it, which the answer repeats.
    public static func call(_ params: Params, id: UInt64) -> Self where Params: ServoCall {
        Self(id: id, method: Params.method, params: params, result: nil, error: nil)
    }

    /// Something that `servo rpc` doesn't answer.
    public static func tell(_ params: Params) -> Self where Params: ServoNotice {
        Self(id: nil, method: Params.method, params: params, result: nil, error: nil)
    }

    /// A call to the session that `sessions.open` gave `handle` for.
    public static func call<Call: SessionCall>(_ params: Call, in handle: String, id: UInt64) -> Self
    where Params == ToSession<Call> {
        let params = ToSession(handle: handle, params: params)
        return Self(
            id: id, method: Servo.inSession + Call.method, params: params, result: nil, error: nil)
    }

    /// The answer to a question of a session, by the number that the question had.
    public static func answer(_ result: Params, id: UInt64) -> Self {
        Self(id: id, method: nil, params: nil, result: result, error: nil)
    }
}

extension Outgoing where Params == JSONValue {
    /// What an app says when it can't answer a question.
    public static func refuse(_ error: Servo.RpcError, id: UInt64) -> Self {
        Self(id: id, method: nil, params: nil, result: nil, error: error)
    }
}

struct InSession<Message> {
    let handle: String
    let message: Message

    private enum CodingKeys: String, CodingKey {
        case handle, params
    }

    private init(from params: any Decoder, read: (any Decoder) throws -> Message) throws {
        let box = try params.container(keyedBy: CodingKeys.self)
        handle = try box.decode(String.self, forKey: .handle)
        message = try read(try box.superDecoder(forKey: .params))
    }
}

extension InSession where Message == Servo.SessionNotification {
    init(method: String, from params: any Decoder) throws {
        let method = String(method.dropFirst(Servo.inSession.count))
        try self.init(from: params) { try Message(method: method, from: $0) }
    }
}

extension InSession where Message == Servo.SessionQuestion {
    init(method: String, from params: any Decoder) throws {
        let method = String(method.dropFirst(Servo.inSession.count))
        try self.init(from: params) { try Message(method: method, from: $0) }
    }
}

/// One message from `servo rpc`, which is one line.
///
/// An answer doesn't say what it answers, so the reader gives the decoder a ``ReplyTypes``:
///
/// ```swift
/// decoder.userInfo[.servoReplies] = ReplyTypes { id in pending[id]?.reply }
/// ```
public enum Incoming: Decodable, Sendable {
    case notification(Servo.Notification)
    case question(id: UInt64, handle: String, Servo.SessionQuestion)
    /// `result` has the type that ``ReplyTypes`` gave, or is a ``JSONValue`` when it gave none.
    case reply(id: UInt64, result: any Sendable)
    /// The call failed. Without an `id`, a line that the app sent could not be read.
    case failure(id: UInt64?, Servo.RpcError)

    private enum CodingKeys: String, CodingKey {
        case id, method, params, result, error
    }

    public init(from decoder: any Decoder) throws {
        let box = try decoder.container(keyedBy: CodingKeys.self)
        let id = try box.decodeIfPresent(UInt64.self, forKey: .id)
        if let method = try box.decodeIfPresent(String.self, forKey: .method) {
            let params = try box.superDecoder(forKey: .params)
            guard let id else {
                self = .notification(try Servo.Notification(method: method, from: params))
                return
            }
            let asked = try InSession<Servo.SessionQuestion>(method: method, from: params)
            self = .question(id: id, handle: asked.handle, asked.message)
        } else if let error = try box.decodeIfPresent(Servo.RpcError.self, forKey: .error) {
            self = .failure(id: id, error)
        } else {
            let id = try box.decode(UInt64.self, forKey: .id)
            let types = decoder.userInfo[.servoReplies] as? ReplyTypes
            let type = types?.of(id) ?? JSONValue.self
            self = .reply(id: id, result: try type.init(from: try box.superDecoder(forKey: .result)))
        }
    }
}

/// Says what type the answer to each of an app's calls has.
public struct ReplyTypes: Sendable {
    let of: @Sendable (UInt64) -> (any (Decodable & Sendable).Type)?

    public init(_ of: @escaping @Sendable (UInt64) -> (any (Decodable & Sendable).Type)?) {
        self.of = of
    }
}

extension CodingUserInfoKey {
    public static let servoReplies = CodingUserInfoKey(rawValue: "servo.replies")!
}
