import AppKit
import SwiftUI

/// What the window shows until the sessions are there.
struct LoadingView: View {
    @State private var isDim = false
    @Environment(\.accessibilityReduceMotion) private var isStill

    var body: some View {
        VStack(spacing: 18) {
            WheelView().frame(width: 64, height: 64)
            Text("Loading").font(.servo(14)).foregroundStyle(Color.dim)
                .opacity(isDim ? 0.4 : 1)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.base)
        .ignoresSafeArea()
        .onAppear {
            guard !isStill else { return }
            withAnimation(
                .timingCurve(0.37, 0, 0.63, 1, duration: Wheel.beat / 2)
                    .repeatForever(autoreverses: true)
            ) {
                isDim = true
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Loading").accessibilityAddTraits(.updatesFrequently)
    }
}

private struct WheelView: NSViewRepresentable {
    func makeNSView(context: Context) -> Wheel { Wheel() }
    func updateNSView(_ view: Wheel, context: Context) {}
}

/// Servo's mark, which turns under a light that stays where it is. Core Animation turns it, so a busy app doesn't stop it.
final class Wheel: NSView {
    /// How long one turn takes, and `Loading` to fade and come back.
    static let beat = 2.2
    private let light = CAGradientLayer()
    private let mark = CAShapeLayer()

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.addSublayer(light)
        light.mask = mark
        // From the upper left to the lower right, a little steeper than the diagonal.
        light.startPoint = CGPoint(x: 0.344, y: 0.947)
        light.endPoint = CGPoint(x: 0.65, y: 0.053)
        light.locations = [0.12, 1]
        mark.fillColor = nil
        mark.strokeColor = .black
        mark.lineCap = .round
        setAccessibilityElement(false)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not from a nib") }

    /// `docs/brand/servo-mark.svg`, whose sides are 720 long, around its middle.
    static func path(size: CGFloat) -> CGPath {
        let scale = size / 720
        let path = CGMutablePath()
        func line(_ from: (CGFloat, CGFloat), _ to: (CGFloat, CGFloat)) {
            path.move(to: CGPoint(x: (from.0 - 512) * scale, y: (from.1 - 512) * scale))
            path.addLine(to: CGPoint(x: (to.0 - 512) * scale, y: (to.1 - 512) * scale))
        }
        line((575, 512), (821, 512))
        line((690.84, 662.07), (748.71, 710.62))
        line((552.54, 741.92), (565.66, 816.31))
        line((480.5, 566.56), (357.5, 779.6))
        line((292.62, 591.85), (221.63, 617.68))
        line((292.62, 432.15), (221.63, 406.32))
        line((480.5, 457.44), (357.5, 244.4))
        line((552.54, 282.08), (565.66, 207.69))
        line((690.84, 361.93), (748.71, 313.38))
        for whole in [233.46, 63] {
            let radius = whole * scale
            path.addEllipse(
                in: CGRect(x: -radius, y: -radius, width: 2 * radius, height: 2 * radius))
        }
        return path
    }

    override func layout() {
        super.layout()
        CATransaction.begin()
        defer { CATransaction.commit() }
        CATransaction.setDisableActions(true)
        let size = min(bounds.width, bounds.height)
        light.frame = CGRect(
            x: bounds.midX - size / 2, y: bounds.midY - size / 2, width: size, height: size)
        mark.path = Wheel.path(size: size)
        // Thinner than in the logo's file.
        mark.lineWidth = 46 * size / 720
        mark.position = CGPoint(x: size / 2, y: size / 2)
        turn()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        turn()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        turn()
    }

    private func turn() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            light.colors = [Look.logo.cgColor, Look.logoEnd.cgColor]
        }
        guard window != nil, mark.animation(forKey: "turn") == nil,
            !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        else { return }
        let turn = CABasicAnimation(keyPath: "transform.rotation.z")
        turn.fromValue = 0
        // Three of its spokes on, where it looks as it did, slowing to a stop each time.
        turn.toValue = -2 * Double.pi / 3
        turn.duration = Wheel.beat
        turn.timingFunction = CAMediaTimingFunction(controlPoints: 0.37, 0, 0.63, 1)
        turn.repeatCount = .infinity
        mark.add(turn, forKey: "turn")
    }
}
