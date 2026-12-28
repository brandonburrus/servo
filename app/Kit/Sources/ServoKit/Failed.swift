import ServoProtocol

/// A turn that failed, and what the owner can do about it.
public struct Failed: Equatable, Sendable {
    public enum Remedy: Sendable {
        case compact, tryAgain

        public var name: String {
            switch self {
            case .compact: "Compact and try again"
            case .tryAgain: "Try again"
            }
        }
    }

    /// Where the block stands that says why.
    public var id: UInt64
    public var remedies: [Remedy]

    init(_ failure: Servo.FailureBlock, _ block: Servo.Block) {
        id = block.order
        remedies =
            switch failure.cause?.rawValue {
            case "context_length": [.compact]
            // The owner can do something about each of these first.
            case "invalid_key", "quota", "no_model", "rate_limit", "overloaded", "connect":
                [.tryAgain]
            default: failure.retryable ? [.tryAgain] : []
            }
    }
}
