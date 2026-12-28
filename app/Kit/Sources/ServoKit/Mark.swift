import Foundation

/// Servo's mark with a little depth, in dots, as the terminal draws it behind an empty
/// conversation (`plugins/tui/src/logo.rs`).
///
/// It sways about its upright axis, which shows its depth on one edge and then the other, and
/// turns in its own plane meanwhile.
public struct Mark: Sendable {
    public enum Face: Sendable { case front, side }

    /// How many dots it has across and down.
    public static let dots = 96
    /// How long one sway there and back takes, and one turn. The terminal takes four times as
    /// long, but the app is ready before much of that would be seen.
    static let swayTime = 4.0
    static let turnTime = 15.0

    private static let reach: Float = 354
    private static let halfStroke: Float = 22
    private static let depth: Float = 64
    private static let slices = 10
    private static let eye: Float = 2600
    private static let sway: Float = 0.593
    private static let lean: Float = 0.244
    private static let rings: [Float] = [233.46, 63]

    private struct Stroke {
        var x, y, alongX, alongY: Float
        init(_ x: Float, _ y: Float, _ toX: Float, _ toY: Float) {
            (self.x, self.y, alongX, alongY) = (x, y, toX - x, toY - y)
        }
    }

    /// The spokes and teeth, from its center.
    private static let strokes = [
        Stroke(63, 0, 309, 0),
        Stroke(178.84, 150.07, 236.71, 198.62),
        Stroke(40.54, 229.92, 53.66, 304.31),
        Stroke(-31.5, 54.56, -154.5, 267.6),
        Stroke(-219.38, 79.85, -290.37, 105.68),
        Stroke(-219.38, -79.85, -290.37, -105.68),
        Stroke(-31.5, -54.56, -154.5, -267.6),
        Stroke(40.54, -229.92, 53.66, -304.31),
        Stroke(178.84, -150.07, 236.71, -198.62),
    ]

    private let sinSway, cosSway, sinTurn, cosTurn: Float
    private let sinLean = sin(Mark.lean)
    private let cosLean = cos(Mark.lean)

    /// How it stands `time` seconds after it began.
    public init(at time: Double) {
        let part = { (whole: Double) in
            Float(time.truncatingRemainder(dividingBy: whole) / whole * 2 * .pi)
        }
        let sway = -Mark.sway * cos(part(Mark.swayTime))
        let turn = part(Mark.turnTime)
        (sinSway, cosSway) = (sin(sway), cos(sway))
        (sinTurn, cosTurn) = (sin(turn), cos(turn))
    }

    /// Call `found` with the column and row of each dot that is set. Rows go down.
    public func each(_ found: (Int, Int, Face) -> Void) {
        let unit = 2 * Mark.reach / Float(Mark.dots)
        let middle = Float(Mark.dots) / 2
        for row in 0..<Mark.dots {
            for column in 0..<Mark.dots {
                let x = (Float(column) + 0.5 - middle) * unit
                let y = (Float(row) + 0.5 - middle) * unit
                switch meets(x, y) {
                case .front: found(column, row, .front)
                // Every other dot, so the side is the darker of the two.
                case .side where (column + row).isMultiple(of: 2): found(column, row, .side)
                default: break
                }
            }
        }
    }

    /// What the line of sight through `(x, y)` meets first.
    private func meets(_ x: Float, _ y: Float) -> Face? {
        guard x * x + y * y <= Mark.reach * Mark.reach else { return nil }
        let atEye = sinSway * x - cosSway * sinLean * y
        let perStep = atEye / Mark.eye + cosSway * cosLean
        for slice in 0...Mark.slices {
            let behind = Mark.depth * Float(slice) / Float(Mark.slices)
            let along = (behind - atEye) / perStep
            let spread = 1 + along / Mark.eye
            let (across, down) = (x * spread, y * spread)
            let u = cosSway * across + sinSway * sinLean * down - sinSway * cosLean * along
            let v = cosLean * down + sinLean * along
            // The turn is undone, so the mark itself never moves.
            if Mark.isOn(u * cosTurn + v * sinTurn, v * cosTurn - u * sinTurn) {
                return slice == 0 ? .front : .side
            }
        }
        return nil
    }

    /// Whether `(u, v)`, from the center of the flat mark, is on one of its lines.
    private static func isOn(_ u: Float, _ v: Float) -> Bool {
        let out = (u * u + v * v).squareRoot()
        if out > reach { return false }
        if rings.contains(where: { abs(out - $0) <= halfStroke }) { return true }
        return strokes.contains { stroke in
            let length = stroke.alongX * stroke.alongX + stroke.alongY * stroke.alongY
            let part = ((u - stroke.x) * stroke.alongX + (v - stroke.y) * stroke.alongY) / length
            let near = min(max(part, 0), 1)
            let x = u - stroke.x - near * stroke.alongX
            let y = v - stroke.y - near * stroke.alongY
            return x * x + y * y <= halfStroke * halfStroke
        }
    }
}
