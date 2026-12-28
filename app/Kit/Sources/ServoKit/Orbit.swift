import Foundation

/// The two lights that go around the message field, half a turn apart.
///
/// One speed and one brightness ease from state to state, so nothing jumps. Places are in percent
/// of the way around, clockwise from the middle of the top edge.
public struct Orbit: Equatable, Sendable {
    public enum Mode: Sendable {
        /// The field is empty, and the lights are at the middle of its upper and lower edge.
        case idle
        /// Text waits in the field.
        case text
        case typing
        case working
    }

    /// How long typing goes on after the last key, in seconds.
    public static let typing = 0.55

    /// Where the first light is.
    public private(set) var place = 0.0
    /// Percent of the way around in a second.
    public private(set) var speed = 0.0
    public private(set) var brightness = Orbit.look(.idle).brightness
    /// How much of the tails there is, from 0 to 1.
    public private(set) var tails = 0.0
    /// The middle that it rolls on to.
    private var goal: Double?

    public init() {}

    private static func look(_ mode: Mode) -> (speed: Double, brightness: Double, tails: Double) {
        switch mode {
        case .idle: (0, 0.42, 0)
        case .text: (3, 0.72, 0)
        case .typing: (5.5, 0.72, 0)
        case .working: (24, 1, 1)
        }
    }

    /// Go on for `time` seconds. Without `moves` the lights stay in the middle, and with `rests`
    /// they stop where they are while text waits.
    ///
    /// Returns whether something still changes besides the place.
    public mutating func go(
        _ time: Double, _ mode: Mode, moves: Bool = true, rests: Bool = false
    ) -> Bool {
        var to = Orbit.look(mode)
        if rests, mode == .text { to.speed = 0 }
        brightness = Orbit.ease(brightness, to.brightness, time, up: 0.3, down: 0.7)
        tails = Orbit.ease(tails, to.tails, time, up: 0.7, down: 0.5)
        if !moves {
            (place, speed, goal) = (0, 0, nil)
        } else if mode == .idle {
            roll(time)
        } else {
            goal = nil
            speed = Orbit.ease(speed, to.speed, time, up: 0.45, down: 0.9)
            pass(time)
        }
        return goal != nil || brightness != to.brightness || tails != to.tails
            || moves && speed != to.speed
    }

    /// Only the place changes, for `time` seconds.
    public mutating func pass(_ time: Double) {
        place = (place + speed * time).truncatingRemainder(dividingBy: 100)
    }

    /// Go on to the next middle and come to rest there.
    private mutating func roll(_ time: Double) {
        let pull = 2.6
        let to = goal ?? ((place + speed / pull - 0.01) / 50).rounded(.up) * 50
        speed += (pull * pull * (to - place) - 2 * pull * speed) * time
        place += speed * time
        goal = to
        if abs(to - place) < 0.02, abs(speed) < 0.05 { (place, speed, goal) = (0, 0, nil) }
    }

    private static func ease(
        _ now: Double, _ to: Double, _ time: Double, up: Double, down: Double
    ) -> Double {
        let next = now + (to - now) * (1 - exp(-time / (to > now ? up : down)))
        return abs(next - to) < 0.004 ? to : next
    }
}
