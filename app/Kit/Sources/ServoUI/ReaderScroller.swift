import AppKit

/// The scroller of the conversation, which stays easy to take hold of in a long one.
///
/// It is there while the owner scrolls and while the pointer is over it, or always when the
/// system's scrollers are.
final class ReaderScroller: NSScroller {
    /// The least length of its knob.
    static let least: CGFloat = 56
    private var isOver = false { didSet { if isOver != oldValue { needsDisplay = true } } }
    private var rest: Timer?

    override var isOpaque: Bool { false }

    /// Show it for a while.
    func wake() {
        show(1, 0.1)
        rest?.invalidate()
        let timer = Timer(timeInterval: 1.4, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.sleep() }
        }
        RunLoop.main.add(timer, forMode: .common)
        rest = timer
    }

    private func sleep() {
        guard !isOver, NSScroller.preferredScrollerStyle == .overlay else { return }
        show(0, 0.3)
    }

    private func show(_ alpha: CGFloat, _ time: Double) {
        guard alphaValue != alpha else { return }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = time
            animator().alphaValue = alpha
        }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        sleep()
    }

    override func draw(_ dirty: NSRect) { drawKnob() }

    override var knobProportion: CGFloat {
        get { super.knobProportion }
        set {
            let room = rect(for: .knobSlot).height
            super.knobProportion = room > 0 ? max(newValue, min(Self.least / room, 1)) : newValue
        }
    }

    override func drawKnobSlot(in slot: NSRect, highlight: Bool) {}

    override func drawKnob() {
        let knob = rect(for: .knob)
        let width: CGFloat = isOver ? 11 : 8
        let bar = CGRect(
            x: bounds.maxX - width - 3, y: knob.minY + 2, width: width,
            height: max(knob.height - 4, width))
        (isOver ? Look.scrollerOver : Look.scroller).setFill()
        NSBezierPath(roundedRect: bar, xRadius: width / 2, yRadius: width / 2).fill()
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        for area in trackingAreas where area.userInfo?["over"] != nil { removeTrackingArea(area) }
        addTrackingArea(
            NSTrackingArea(
                rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                owner: self, userInfo: ["over": true]))
    }

    override func mouseEntered(with event: NSEvent) {
        super.mouseEntered(with: event)
        isOver = true
        wake()
    }

    override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        isOver = false
        wake()
    }
}
