import AppKit
import ServoKit
import SwiftUI

/// The lights on the rim of the message field, which say what goes on.
struct OrbitLight: NSViewRepresentable {
    let text: String
    let isWorking: Bool
    let corner: CGFloat

    func makeNSView(context: Context) -> OrbitView {
        let view = OrbitView(corner: corner)
        view.show(text: text, isWorking: isWorking)
        return view
    }

    func updateNSView(_ view: OrbitView, context: Context) {
        view.moves = !context.environment.accessibilityReduceMotion
        view.show(text: text, isWorking: isWorking)
    }
}

/// Core Animation takes the lights around, so nothing runs here while their speed stays the same.
final class OrbitView: NSView {
    private let corner: CGFloat
    private let rim = CALayer()
    /// Only the rim is lit.
    private let line = CAShapeLayer()
    /// The clock of what is in it runs at the speed of the lights: one second is a percent.
    private let clock = CALayer()
    private var lights: [CAGradientLayer] = []
    private var orbit = Orbit()
    /// When `orbit` was where it says.
    private var last = CACurrentMediaTime()
    private var link: CADisplayLink?

    private var text: String?
    private var isWorking = false
    private var typed = -Double.infinity
    var moves = true { didSet { if moves != oldValue { wake() } } }

    /// The light itself, and the five of its tail.
    private static let trail = 6

    init(corner: CGFloat) {
        self.corner = corner
        super.init(frame: .zero)
        wantsLayer = true
        layer?.addSublayer(rim)
        rim.mask = line
        rim.addSublayer(clock)
        line.fillColor = nil
        line.strokeColor = .black
        line.lineWidth = 1.5
        for index in 0..<(2 * OrbitView.trail) {
            let light = CAGradientLayer()
            let isTail = index % OrbitView.trail > 0
            light.type = .radial
            light.startPoint = CGPoint(x: 0.5, y: 0.5)
            light.endPoint = CGPoint(x: 1, y: 1)
            light.locations = isTail ? [0.25, 1] : [0, 0.45, 1]
            // High enough that the rim doesn't leave it where the ends are round.
            light.bounds = CGRect(x: 0, y: 0, width: isTail ? 170 : 200, height: 80)
            // The light is over its tail, and that over what is further behind.
            light.zPosition = CGFloat(OrbitView.trail - index % OrbitView.trail)
            clock.addSublayer(light)
            lights.append(light)
        }
        setAccessibilityElement(false)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not from a nib") }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show(text: String, isWorking: Bool) {
        let isTyped = self.text != nil && self.text != text
        guard isTyped || self.text == nil || self.isWorking != isWorking else { return }
        if isTyped { typed = CACurrentMediaTime() }
        self.text = text
        self.isWorking = isWorking
        wake()
    }

    private var mode: Orbit.Mode {
        if isWorking { return .working }
        guard text?.allSatisfy(\.isWhitespace) == false else { return .idle }
        return CACurrentMediaTime() - typed < Orbit.typing ? .typing : .text
    }

    // MARK: Time

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        let center = NotificationCenter.default
        center.removeObserver(self)
        // It would keep this view alive.
        link?.invalidate()
        link = nil
        guard let window else { return }
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            center.addObserver(self, selector: #selector(wake), name: name, object: window)
        }
        let link = displayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
        scale()
    }

    /// Something else goes on, so follow it frame by frame until the speed is steady again.
    @objc private func wake() {
        guard let link, link.isPaused else { return }
        let now = CACurrentMediaTime()
        orbit.pass(now - last)
        last = now
        link.isPaused = false
    }

    @objc private func tick() {
        let now = CACurrentMediaTime()
        let time = min(max(now - last, 0), 0.1)
        last = now
        let mode = mode
        let changes = orbit.go(
            time, mode, moves: moves, rests: window?.isKeyWindow != true)
        put()
        // Typing ends by itself.
        if !changes, mode != .typing { link?.isPaused = true }
    }

    private func put() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        clock.speed = Float(orbit.speed)
        // One turn more, because its time must not be before its beginning.
        clock.timeOffset = 100 + orbit.place
        clock.beginTime = rim.convertTime(last, from: nil)
        for (index, light) in lights.enumerated() {
            let isTail = index % OrbitView.trail > 0
            light.opacity = Float(isTail ? orbit.tails / 2 : orbit.brightness)
        }
        CATransaction.commit()
    }

    // MARK: Look

    override func layout() {
        super.layout()
        guard bounds.width > 2 * corner, bounds.height > 0, line.frame != bounds else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for layer in [rim, line, clock] { layer.frame = bounds }
        line.path =
            RoundedRectangle(cornerRadius: corner - 0.75, style: .circular)
            .path(in: bounds.insetBy(dx: 0.75, dy: 0.75)).cgPath
        let way = OrbitView.way(around: bounds, corner: corner)
        for (index, light) in lights.enumerated() {
            let around = CAKeyframeAnimation(keyPath: "position")
            around.path = way
            around.calculationMode = .paced
            around.rotationMode = .rotateAuto
            around.duration = 100
            around.repeatCount = .infinity
            around.isRemovedOnCompletion = false
            // The second light is half a turn away, and each part of a tail a little behind.
            let isSecond = index >= OrbitView.trail
            let behind = Double(index % OrbitView.trail) * 4.6
            around.timeOffset = (isSecond ? 50 : 0) + 100 - behind
            // Zero would mean now.
            around.beginTime = 0.001
            light.add(around, forKey: "around")
            light.position = CGPoint(x: bounds.midX, y: isSecond ? bounds.maxY : 0)
        }
        CATransaction.commit()
        paint()
        put(at: CACurrentMediaTime())
    }

    /// Say again where the lights are, without a change of speed.
    private func put(at now: Double) {
        orbit.pass(now - last)
        last = now
        put()
    }

    /// Clockwise around `rect`, from the middle of its upper edge.
    static func way(around rect: CGRect, corner: CGFloat) -> CGPath {
        let corner = min(corner, rect.height / 2)
        let path = CGMutablePath()
        path.move(to: CGPoint(x: rect.midX, y: rect.minY))
        let corners = [
            CGPoint(x: rect.maxX, y: rect.minY), CGPoint(x: rect.maxX, y: rect.maxY),
            CGPoint(x: rect.minX, y: rect.maxY), CGPoint(x: rect.minX, y: rect.minY),
        ]
        for (index, at) in corners.enumerated() {
            let next = index < 3 ? corners[index + 1] : CGPoint(x: rect.midX, y: rect.minY)
            path.addArc(tangent1End: at, tangent2End: next, radius: corner)
        }
        path.closeSubpath()
        return path
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        paint()
    }

    private func paint() {
        CATransaction.begin()
        defer { CATransaction.commit() }
        // A fade would run on the clock of the lights, which stands still while they rest.
        CATransaction.setDisableActions(true)
        let isDark = effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
        // The same light stands out far more on a pale ground.
        rim.opacity = isDark ? 1 : 0.62
        effectiveAppearance.performAsCurrentDrawingAppearance {
            for (index, light) in lights.enumerated() {
                let part = index % OrbitView.trail
                let color = Look.lights[part].cgColor
                let clear = color.copy(alpha: 0) ?? .clear
                light.colors =
                    part > 0 ? [color, clear] : [color, color.copy(alpha: 0.55) ?? color, clear]
            }
        }
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        scale()
    }

    private func scale() {
        let scale = window?.backingScaleFactor ?? 2
        for layer in [rim, line, clock] + lights { layer.contentsScale = scale }
    }
}
