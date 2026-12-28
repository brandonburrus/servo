import XCTest

@testable import ServoKit

final class OrbitTests: XCTestCase {
    /// Go on until it is steady. Returns how long that took.
    @discardableResult private func settle(
        _ orbit: inout Orbit, _ mode: Orbit.Mode, moves: Bool = true, rests: Bool = false
    ) -> Double {
        var time = 0.0
        while orbit.go(1 / 60, mode, moves: moves, rests: rests), time < 20 { time += 1 / 60 }
        return time
    }

    func testEachStateHasItsSpeed() {
        var orbit = Orbit()
        XCTAssertFalse(orbit.go(1 / 60, .idle))
        XCTAssertEqual(orbit.place, 0)
        for (mode, speed) in [(Orbit.Mode.typing, 5.5), (.text, 3), (.working, 24), (.text, 3)] {
            XCTAssertLessThan(settle(&orbit, mode), 10)
            XCTAssertEqual(orbit.speed, speed)
            XCTAssertEqual(orbit.tails, mode == .working ? 1 : 0)
        }
    }

    /// Never back, and to the middle of an edge.
    func testItRollsOnToTheNextMiddle() {
        for wait in stride(from: 0.0, to: 5, by: 0.37) {
            for mode in [Orbit.Mode.text, .working] {
                var orbit = Orbit()
                settle(&orbit, mode)
                orbit.pass(wait)
                var last = orbit.place
                var time = 0.0
                while orbit.go(1 / 60, .idle), time < 20 {
                    time += 1 / 60
                    if orbit.speed != 0 { XCTAssertGreaterThanOrEqual(orbit.place, last - 0.03) }
                    last = orbit.place
                }
                XCTAssertLessThan(time, 6)
                XCTAssertEqual(orbit.place, 0)
                XCTAssertEqual(orbit.speed, 0)
                XCTAssertEqual(orbit.brightness, 0.42)
            }
        }
    }

    func testWithoutMotionOnlyItsLightChanges() {
        var orbit = Orbit()
        settle(&orbit, .working, moves: false)
        XCTAssertEqual(orbit.place, 0)
        XCTAssertEqual(orbit.speed, 0)
        XCTAssertEqual(orbit.brightness, 1)
        XCTAssertEqual(orbit.tails, 1)
    }

    /// A draft that was left stops, and work does not.
    func testItRestsWhileNobodyLooks() {
        var orbit = Orbit()
        settle(&orbit, .text, rests: true)
        XCTAssertEqual(orbit.speed, 0)
        XCTAssertEqual(orbit.brightness, 0.72)
        settle(&orbit, .working, rests: true)
        XCTAssertEqual(orbit.speed, 24)
    }
}
