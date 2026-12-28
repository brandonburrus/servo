import Foundation
import ServoProtocol
import XCTest

/// Reads what `scripts/app-types.py --samples` wrote into the folder that `SERVO_SAMPLES`
/// names. `task app:test` does both.
final class SampleTests: XCTestCase {
    private struct Sample: Decodable {
        let type: String
        let value: JSONValue
        let newer: Bool
    }

    private func samples() throws -> [Sample] {
        guard let folder = ProcessInfo.processInfo.environment["SERVO_SAMPLES"] else {
            throw XCTSkip("run this with `task app:test`")
        }
        let file = URL(fileURLWithPath: folder).appendingPathComponent("samples.jsonl")
        let lines = try Data(contentsOf: file).split(separator: UInt8(ascii: "\n"))
        return try lines.map { try JSONDecoder().decode(Sample.self, from: $0) }
    }

    private func again(_ type: any Codable.Type, _ value: JSONValue) throws -> JSONValue {
        let read = try JSONDecoder().decode(type, from: try JSONEncoder().encode(value))
        return try JSONDecoder().decode(JSONValue.self, from: try JSONEncoder().encode(read))
    }

    private func line(_ value: JSONValue) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        return (try? encoder.encode(value)).map { String(decoding: $0, as: UTF8.self) } ?? "\(value)"
    }

    func testEveryFormOfEveryTypeIsWrittenAsItWasRead() throws {
        var seen: Set<String> = []
        for sample in try samples() where !sample.newer {
            let type = try XCTUnwrap(everyType[sample.type], sample.type)
            seen.insert(sample.type)
            do {
                let written = try again(type, sample.value)
                let same = written.withoutNulls == sample.value.withoutNulls
                XCTAssert(same, "\(sample.type): \(line(sample.value)) is now \(line(written))")
            } catch {
                XCTFail("\(sample.type): \(error) in \(line(sample.value))")
            }
        }
        XCTAssertEqual(seen, Set(everyType.keys))
    }

    func testWhatANewerServoAddsIsPassedOver() throws {
        for sample in try samples() where sample.newer {
            let type = try XCTUnwrap(everyType[sample.type], sample.type)
            XCTAssertNoThrow(try again(type, sample.value), "\(sample.type): \(sample.value)")
        }
    }
}

extension JSONValue {
    /// The same without the fields that say `null`, which mean no more than a missing one.
    fileprivate var withoutNulls: JSONValue {
        switch self {
        case .object(let object):
            .object(object.filter { $0.value != .null }.mapValues(\.withoutNulls))
        case .array(let array): .array(array.map(\.withoutNulls))
        default: self
        }
    }
}
