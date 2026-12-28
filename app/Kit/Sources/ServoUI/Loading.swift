import AppKit
import ServoKit
import SwiftUI

/// What the window shows until the sessions are there.
struct LoadingView: View {
    @State private var isDim = false
    @Environment(\.accessibilityReduceMotion) private var isStill

    var body: some View {
        VStack(spacing: 16) {
            MarkView().frame(maxWidth: MarkCanvas.size, maxHeight: MarkCanvas.size)
            Text("Loading").font(.servo(14)).foregroundStyle(Color.dim)
                .opacity(isDim ? 0.4 : 1)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.base)
        .ignoresSafeArea()
        .onAppear {
            guard !isStill else { return }
            withAnimation(
                .timingCurve(0.37, 0, 0.63, 1, duration: MarkCanvas.beat / 2)
                    .repeatForever(autoreverses: true)
            ) {
                isDim = true
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Loading").accessibilityAddTraits(.updatesFrequently)
    }
}

private struct MarkView: NSViewRepresentable {
    func makeNSView(context: Context) -> MarkCanvas { MarkCanvas() }
    func updateNSView(_ view: MarkCanvas, context: Context) {
        view.moves = !context.environment.accessibilityReduceMotion
    }
}

/// Servo's mark in dots, which sways and turns under a light that stays where it is.
final class MarkCanvas: NSView {
    /// As high as the 24 rows that it has at most in a terminal.
    static let size: CGFloat = 384
    /// How long `Loading` takes to fade and come back.
    static let beat = 2.0
    /// A pixel for each dot, which the mask makes round.
    private let dots = CALayer()
    private let round = CAShapeLayer()
    private var link: CADisplayLink?
    private var began: Double?
    /// The color of the face and of the side for each diagonal, as bytes.
    private var colors: [(front: UInt32, side: UInt32)] = []
    var moves = true { didSet { link?.isPaused = !moves } }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.addSublayer(dots)
        dots.magnificationFilter = .nearest
        dots.minificationFilter = .nearest
        dots.mask = round
        setAccessibilityElement(false)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not from a nib") }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        let size = min(bounds.width, bounds.height)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        dots.frame = CGRect(
            x: bounds.midX - size / 2, y: bounds.midY - size / 2, width: size, height: size)
        round.frame = dots.bounds
        let step = size / CGFloat(Mark.dots)
        let path = CGMutablePath()
        for row in 0..<Mark.dots {
            for column in 0..<Mark.dots {
                path.addEllipse(
                    in: CGRect(
                        x: CGFloat(column) * step, y: CGFloat(row) * step, width: step,
                        height: step
                    ).insetBy(dx: step * 0.2, dy: step * 0.2))
            }
        }
        round.path = path
        CATransaction.commit()
        if colors.isEmpty { paint() }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        // It would keep this view alive.
        link?.invalidate()
        link = nil
        guard let window else { return }
        let link = displayLink(target: self, selector: #selector(tick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 20, maximum: 60, preferred: 30)
        link.add(to: .main, forMode: .common)
        link.isPaused = !moves
        self.link = link
        for layer in [dots, round] { layer.contentsScale = window.backingScaleFactor }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        paint()
    }

    @objc private func tick() { draw(at: CACurrentMediaTime()) }

    /// White at the upper left, a pale cyan at the lower right.
    private func paint() {
        var ends: [[CGFloat]] = []
        effectiveAppearance.performAsCurrentDrawingAppearance {
            ends = [Look.logo, Look.logoEnd].compactMap { $0.usingColorSpace(.sRGB) }
                .map { [$0.redComponent, $0.greenComponent, $0.blueComponent] }
        }
        guard ends.count == 2 else { return }
        // As far from the page as in the terminal.
        let isDark = effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        dots.opacity = isDark ? 0.18 : 0.31
        CATransaction.commit()
        colors = (0..<(2 * Mark.dots)).map { at in
            let part = CGFloat(at) / CGFloat(2 * Mark.dots - 1)
            func color(_ opacity: CGFloat) -> UInt32 {
                var bytes = UInt32(opacity * 255) << 24
                for index in 0..<3 {
                    let one = ends[0][index] + (ends[1][index] - ends[0][index]) * part
                    bytes |= UInt32(one * opacity * 255) << (8 * UInt32(index))
                }
                return bytes
            }
            return (color(1), color(0.5))
        }
        draw(at: CACurrentMediaTime())
    }

    private func draw(at now: Double) {
        guard !colors.isEmpty else { return }
        let start = began ?? now
        began = start
        var pixels = [UInt32](repeating: 0, count: Mark.dots * Mark.dots)
        Mark(at: now - start).each { column, row, face in
            let color = colors[column + row]
            pixels[row * Mark.dots + column] = face == .front ? color.front : color.side
        }
        let data = pixels.withUnsafeBytes { Data($0) }
        guard let provider = CGDataProvider(data: data as CFData),
            let space = CGColorSpace(name: CGColorSpace.sRGB)
        else { return }
        let info =
            CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        dots.contents = CGImage(
            width: Mark.dots, height: Mark.dots, bitsPerComponent: 8, bitsPerPixel: 32,
            bytesPerRow: 4 * Mark.dots, space: space, bitmapInfo: CGBitmapInfo(rawValue: info),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        CATransaction.commit()
    }
}
