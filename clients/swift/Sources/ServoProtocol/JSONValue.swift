/// Any JSON, for what has no type of its own, or none that this app knows yet.
public enum JSONValue: Codable, Hashable, Sendable {
    case null
    case bool(Bool)
    case int(Int)
    /// A whole number that is too large for ``int(_:)``.
    case large(UInt64)
    case double(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    public init(from decoder: any Decoder) throws {
        if let box = try? decoder.container(keyedBy: AnyKey.self) {
            var object: [String: JSONValue] = [:]
            for key in box.allKeys {
                object[key.stringValue] = try box.decode(JSONValue.self, forKey: key)
            }
            self = .object(object)
            return
        }
        let box = try decoder.singleValueContainer()
        if box.decodeNil() {
            self = .null
        } else if let value = try? box.decode(String.self) {
            self = .string(value)
        } else if let value = try? box.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? box.decode(Int.self) {
            self = .int(value)
        } else if let value = try? box.decode(UInt64.self) {
            self = .large(value)
        } else if let value = try? box.decode(Double.self) {
            self = .double(value)
        } else {
            self = .array(try box.decode([JSONValue].self))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        if case .object(let object) = self {
            // As single fields, so that more can be written beside them.
            var box = encoder.container(keyedBy: AnyKey.self)
            for (key, value) in object {
                try box.encode(value, forKey: AnyKey(key))
            }
            return
        }
        var box = encoder.singleValueContainer()
        switch self {
        case .null, .object: try box.encodeNil()
        case .bool(let value): try box.encode(value)
        case .int(let value): try box.encode(value)
        case .large(let value): try box.encode(value)
        case .double(let value): try box.encode(value)
        case .string(let value): try box.encode(value)
        case .array(let value): try box.encode(value)
        }
    }

    /// What an object has under `key`.
    public subscript(key: String) -> JSONValue? {
        guard case .object(let object) = self else { return nil }
        return object[key]
    }
}

private struct AnyKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }

    init(_ key: String) { stringValue = key }
    init?(stringValue: String) { self.init(stringValue) }
    init?(intValue: Int) { nil }
}
