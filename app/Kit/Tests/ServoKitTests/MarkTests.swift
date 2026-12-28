import XCTest

@testable import ServoKit

final class MarkTests: XCTestCase {
    private func faces(at time: Double) -> [[Mark.Face?]] {
        var all = [[Mark.Face?]](
            repeating: Array(repeating: nil, count: Mark.dots), count: Mark.dots)
        Mark(at: time).each { all[$1][$0] = $2 }
        return all
    }

    private func sides(_ faces: [[Mark.Face?]], _ columns: Range<Int>) -> Int {
        faces.reduce(0) { $0 + $1[columns].count { $0 == .side } }
    }

    func testItMovesAndComesBack() {
        let first = faces(at: 0)
        XCTAssertNotEqual(first, faces(at: 0.8))
        // One sway on, three quarters of the way are left of a turn.
        XCTAssertNotEqual(first, faces(at: Mark.swayTime))
        XCTAssertEqual(first, faces(at: Mark.swayTime * Mark.turnTime))
    }

    func testItFillsItsRoomAndHasDepth() {
        for time in stride(from: 0.0, to: 32, by: 2.8) {
            let faces = faces(at: time)
            let front = faces.joined().count { $0 == .front }
            let side = sides(faces, 0..<Mark.dots)
            XCTAssertGreaterThan(front, 1500)
            XCTAssertGreaterThan(front, side)
            // Nothing is cut off at the edges.
            for edge in [
                faces.first!, faces.last!, faces.map { $0.first! }, faces.map { $0.last! },
            ] {
                XCTAssertLessThan(edge.count { $0 != nil }, 14)
            }
        }
        // More of the depth shows when it has swayed to a side than from the front.
        XCTAssertGreaterThan(
            sides(faces(at: 0), 0..<Mark.dots),
            sides(faces(at: Mark.swayTime / 4), 0..<Mark.dots))
    }
}
