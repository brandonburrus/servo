import AppKit
import ServoKit

/// Draws one row of the conversation.
final class RowView: NSView {
    static let name = NSUserInterfaceItemIdentifier("row")

    private(set) var laid: RowLayout?
    /// The part of its text that is selected.
    var selected = NSRange(location: 0, length: 0) {
        didSet { if selected != oldValue { needsDisplay = true } }
    }
    var isUnderPointer = false {
        didSet { if isUnderPointer != oldValue { needsDisplay = true } }
    }
    /// The place of the button that the pointer is on.
    var over: CGRect? {
        didSet { if over != oldValue { needsDisplay = true } }
    }
    /// The button whose text was just copied.
    private var copied: String?
    private var spinner: Spinner?
    private var ticking: Timer?
    var press: ((RowLayout.Press) -> Void)?
    /// The row that is shown.
    var row: Row.ID?
    /// Whether anything fades, which `Reduce motion` turns off.
    var fades = true

    /// What came last of a reply, from where it starts, and when.
    private var arrivals: [(start: Int, at: Double)] = []
    private var arrived: (row: Row.ID?, length: Int, arrives: Bool) = (nil, 0, false)
    private var fading: Timer?
    private var flashing: CALayer?

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layerContentsRedrawPolicy = .onSetNeedsDisplay
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not from a nib") }

    /// Where the column starts, which is in the middle of the room, a scroller's included.
    var inset: CGFloat {
        guard let laid else { return 0 }
        return (((enclosingScrollView?.frame.width ?? bounds.width) - laid.width) / 2).rounded()
    }

    func show(_ layout: RowLayout) {
        laid = layout
        follow(layout)
        if let old = over, !layout.buttons.contains(where: { $0.rect == old }) { over = nil }
        needsDisplay = true
        if layout.spinner != nil {
            let spinner = spinner ?? Spinner()
            if spinner.superview == nil { addSubview(spinner) }
            self.spinner = spinner
        } else {
            spinner?.removeFromSuperview()
            spinner = nil
        }
        tick()
        needsLayout = true
        window?.invalidateCursorRects(for: self)
    }

    private func tick() {
        guard laid?.clock != nil, window != nil else {
            ticking?.invalidate()
            ticking = nil
            return
        }
        guard ticking == nil else { return }
        let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let clock = self.laid?.clock else { return }
                self.setNeedsDisplay(clock.rect.offsetBy(dx: self.inset, dy: 0))
            }
        }
        timer.tolerance = 0.1
        RunLoop.main.add(timer, forMode: .common)
        ticking = timer
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        tick()
        if window == nil {
            fading?.invalidate()
            fading = nil
            arrivals = []
        }
    }

    // MARK: Fading

    private static let fade = 0.25

    /// Let what `layout` adds to a reply fade in.
    private func follow(_ layout: RowLayout) {
        let length = layout.length
        let isSame = arrived.row == row
        let before = isSame ? arrived.length : 0
        let was = isSame && arrived.arrives
        arrived = (row, length, layout.arrives)
        // A long one that comes into view was there before.
        guard fades, was || (layout.arrives && length < 80) else {
            arrivals = []
            return
        }
        arrivals.removeAll { $0.start >= length }
        if length > before { arrivals.append((before, CACurrentMediaTime())) }
        guard !arrivals.isEmpty, fading == nil else { return }
        let timer = Timer(timeInterval: 1 / 30, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.fadeOn() }
        }
        RunLoop.main.add(timer, forMode: .common)
        fading = timer
    }

    private func fadeOn() {
        let now = CACurrentMediaTime()
        for (rects, _) in faded(now) {
            for rect in rects { setNeedsDisplay(rect.offsetBy(dx: inset, dy: 0)) }
        }
        arrivals.removeAll { now - $0.at >= RowView.fade }
        if arrivals.isEmpty {
            fading?.invalidate()
            fading = nil
        }
    }

    /// What is not all there yet, and how much of it is missing.
    private func faded(_ now: Double) -> [(rects: [CGRect], missing: CGFloat)] {
        guard let laid else { return [] }
        return arrivals.enumerated().map { index, arrival in
            let end = index + 1 < arrivals.count ? arrivals[index + 1].start : laid.length
            let part = NSRange(location: arrival.start, length: max(end - arrival.start, 0))
            let age = min(max((now - arrival.at) / RowView.fade, 0), 1)
            var rects: [CGRect] = []
            for piece in laid.pieces {
                let own = NSRange(location: piece.start, length: piece.box.length)
                let common = NSIntersectionRange(own, part)
                guard common.length > 0 else { continue }
                let inside = NSRange(
                    location: common.location - own.location, length: common.length)
                rects += piece.box.rects(of: inside, selecting: false).map {
                    $0.offsetBy(dx: piece.origin.x, dy: piece.origin.y)
                }
            }
            return (rects, 0.88 * (1 - age))
        }
    }

    /// Fade in what changed, from what was drawn before.
    func fadeIn(isNew: Bool) {
        guard fades, let layer else { return }
        if isNew {
            let fade = CABasicAnimation(keyPath: "opacity")
            fade.fromValue = 0
            fade.toValue = 1
            fade.duration = 0.2
            layer.add(fade, forKey: "come")
        } else {
            let fade = CATransition()
            fade.type = .fade
            fade.duration = 0.2
            layer.add(fade, forKey: "change")
        }
    }

    /// Light up what was copied for a moment.
    private func flash(_ rect: CGRect) {
        flashing?.removeFromSuperlayer()
        guard fades, let layer else { return }
        let light = CALayer()
        light.frame = rect.offsetBy(dx: inset, dy: 0)
        light.cornerRadius = 10
        effectiveAppearance.performAsCurrentDrawingAppearance {
            light.backgroundColor = Look.accent.cgColor
        }
        light.opacity = 0
        layer.addSublayer(light)
        flashing = light
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.38
        fade.toValue = 0
        fade.duration = 0.5
        fade.timingFunction = CAMediaTimingFunction(name: .easeIn)
        light.add(fade, forKey: "flash")
    }

    /// The place of what `text` was copied from.
    private func ground(of text: String) -> CGRect? {
        guard let laid, let button = laid.buttons.first(where: { $0.press == .copy(text) }) else {
            return nil
        }
        for shape in laid.shapes {
            // Code has a ground of its own.
            if case .ground(let rect, _, _) = shape, rect.contains(button.rect) { return rect }
        }
        // The buttons of a message are below it.
        let words = laid.pieces.map { CGRect(origin: $0.origin, size: $0.box.size) }
        guard let first = words.first else { return nil }
        return words.dropFirst().reduce(first) { $0.union($1) }.insetBy(dx: -10, dy: -7)
    }

    override func layout() {
        super.layout()
        if let rect = laid?.spinner { spinner?.frame = rect.offsetBy(dx: inset, dy: 0) }
    }

    override func setFrameSize(_ size: NSSize) {
        let isWider = size.width != frame.width
        super.setFrameSize(size)
        if isWider {
            needsDisplay = true
            needsLayout = true
        }
    }

    // MARK: Drawing

    override func draw(_ dirty: NSRect) {
        guard let layout = laid, let context = NSGraphicsContext.current?.cgContext else { return }
        context.translateBy(x: inset, y: 0)
        let dirty = dirty.offsetBy(dx: -inset, dy: 0)
        let pane = layout.pane
        for shape in layout.shapes.prefix(pane?.shapes ?? .max) { draw(shape, dirty) }
        if let button = layout.buttons.first(where: { $0.rect == over }) { light(button) }
        for mark in layout.marks.prefix(pane?.marks ?? .max) {
            mark.box.draw(at: mark.origin, in: context, dirty: dirty)
        }
        // Fainter text leaves what is behind it alone, and needs no blending of what is drawn
        // already, which can take far longer than the text itself.
        let faded = faded(CACurrentMediaTime()).map { part in
            (rects: part.rects.filter { $0.intersects(dirty) }, missing: part.missing)
        }.filter { !$0.rects.isEmpty }
        context.saveGState()
        if !faded.isEmpty {
            context.addRect(dirty)
            for part in faded { context.addRects(part.rects) }
            context.clip(using: .evenOdd)
        }
        for piece in layout.pieces.prefix(pane?.pieces ?? .max) { draw(piece, context, dirty) }
        context.restoreGState()
        if let pane { draw(pane, of: layout, context, dirty) }
        for part in faded {
            context.saveGState()
            context.clip(to: part.rects)
            context.setAlpha(1 - part.missing)
            let area = part.rects.reduce(CGRect.null) { $0.union($1) }
            for piece in layout.pieces { draw(piece, context, area) }
            context.restoreGState()
        }
        if let clock = layout.clock {
            write(Words.clock(Int(Date.now.timeIntervalSince(clock.since))), clock.rect)
        }
        if isUnderPointer, let (time, rect) = layout.took { write(time, rect) }
        for (index, button) in layout.buttons.enumerated() {
            guard case .copy(let text) = button.press, isUnderPointer || !button.isHidden,
                button.rect.intersects(dirty), isInView(index, pane)
            else { continue }
            icon(
                copied == text ? "checkmark" : "square.on.square",
                button.rect.insetBy(dx: 5, dy: 5), button.rect == over ? Look.ink : Look.dim)
        }
    }

    /// Whether the pane shows the whole button, if it is in there.
    private func isInView(_ index: Int, _ pane: RowLayout.Pane?) -> Bool {
        guard let pane, let laid, index >= pane.buttons else { return true }
        return pane.rect.contains(laid.buttons[index].rect)
    }

    /// Draw what has a room of its own, fading out where there is more, with a small scroller.
    private func draw(
        _ pane: RowLayout.Pane, of layout: RowLayout, _ context: CGContext, _ dirty: CGRect
    ) {
        let room = pane.rect.insetBy(dx: -12, dy: 0)
        let part = room.intersection(dirty)
        guard !part.isEmpty else { return }
        context.saveGState()
        context.clip(to: room)
        context.beginTransparencyLayer(in: room, auxiliaryInfo: nil)
        for shape in layout.shapes.dropFirst(pane.shapes) { draw(shape, part) }
        for mark in layout.marks.dropFirst(pane.marks) {
            mark.box.draw(at: mark.origin, in: context, dirty: part)
        }
        for piece in layout.pieces.dropFirst(pane.pieces) { draw(piece, context, part) }
        context.setBlendMode(.destinationOut)
        let high: CGFloat = 28
        let above = min(pane.offset, high)
        let below = min(pane.most - pane.offset, high)
        fade(context, room, from: room.minY, to: room.minY + above)
        fade(context, room, from: room.maxY, to: room.maxY - below)
        context.endTransparencyLayer()
        context.restoreGState()
        let length = max(pane.rect.height * pane.rect.height / pane.content, 24)
        let way = (pane.rect.height - length) * pane.offset / pane.most
        (isUnderPointer ? Look.scroller : Look.bar).setFill()
        NSBezierPath(
            roundedRect: CGRect(
                x: pane.rect.maxX - 4, y: pane.rect.minY + way, width: 4, height: length),
            xRadius: 2, yRadius: 2
        ).fill()
    }

    /// Take away what was drawn, all of it at `edge` and nothing at `end`.
    private func fade(_ context: CGContext, _ room: CGRect, from edge: CGFloat, to end: CGFloat) {
        guard edge != end,
            let gradient = CGGradient(
                colorsSpace: CGColorSpaceCreateDeviceGray(),
                colors: [CGColor(gray: 0, alpha: 1), CGColor(gray: 0, alpha: 0)] as CFArray,
                locations: [0, 1])
        else { return }
        context.drawLinearGradient(
            gradient, start: CGPoint(x: 0, y: edge), end: CGPoint(x: 0, y: end), options: [])
    }

    /// Whether a scroll that began here goes on in the pane.
    private var scrollsPane = false

    override func scrollWheel(with event: NSEvent) {
        let isAlone = event.phase.isEmpty && event.momentumPhase.isEmpty
        if event.phase == .began || event.phase == .mayBegin || isAlone {
            let at = place(convert(event.locationInWindow, from: nil))
            scrollsPane = laid?.pane.map { $0.rect.contains(at) && canScroll($0, event) } ?? false
        }
        guard scrollsPane, let laid else { return super.scrollWheel(with: event) }
        let step: CGFloat = event.hasPreciseScrollingDeltas ? 1 : 10
        if laid.scroll(by: -event.scrollingDeltaY * step) { needsDisplay = true }
    }

    /// At its ends the conversation scrolls on.
    private func canScroll(_ pane: RowLayout.Pane, _ event: NSEvent) -> Bool {
        let up = event.scrollingDeltaY
        return up == 0 || (up > 0 ? pane.offset > 0 : pane.offset < pane.most)
    }

    /// The ground of the button that the pointer is on.
    private func light(_ button: RowLayout.Button) {
        var rect = button.rect
        var radius: CGFloat = 6
        switch button.press {
        case .toggle:
            rect = rect.insetBy(dx: -7, dy: -3)
            radius = 8
        case .copy: break
        case .remedy: radius = rect.height / 2
        }
        Look.over.setFill()
        NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
    }

    private func draw(_ shape: RowLayout.Shape, _ dirty: CGRect) {
        switch shape {
        case .ground(let rect, let radius, let color):
            guard rect.intersects(dirty) else { return }
            color.setFill()
            NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
        case .frame(let rect, let radius, let color):
            guard rect.intersects(dirty) else { return }
            color.setStroke()
            NSBezierPath(
                roundedRect: rect.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius
            ).stroke()
        case .top(let rect, let radius, let color):
            guard rect.intersects(dirty) else { return }
            NSGraphicsContext.saveGraphicsState()
            rect.clip()
            color.setFill()
            var whole = rect
            whole.size.height += radius
            NSBezierPath(roundedRect: whole, xRadius: radius, yRadius: radius).fill()
            NSGraphicsContext.restoreGraphicsState()
        case .icon(let name, let rect, let color):
            guard rect.intersects(dirty) else { return }
            icon(name, rect, color)
        case .work(let kind, let rect, let color):
            guard rect.intersects(dirty) else { return }
            Icons.draw(kind, in: rect, color)
        }
    }

    private func draw(_ piece: RowLayout.Piece, _ context: CGContext, _ dirty: CGRect) {
        let box = piece.box
        guard
            CGRect(origin: piece.origin, size: box.size).insetBy(dx: -4, dy: -4)
                .intersects(dirty)
        else { return }
        Look.code.setFill()
        for chip in box.chips {
            for ground in box.grounds(of: chip) {
                let ground = ground.offsetBy(dx: piece.origin.x, dy: piece.origin.y)
                NSBezierPath(roundedRect: ground, xRadius: 5, yRadius: 5).fill()
            }
        }
        let own = NSRange(location: piece.start, length: box.length)
        let part = NSIntersectionRange(own, selected)
        if part.length > 0 {
            Look.selection.setFill()
            let inside = NSRange(location: part.location - own.location, length: part.length)
            for rect in box.rects(of: inside, selecting: true) {
                rect.offsetBy(dx: piece.origin.x, dy: piece.origin.y).fill(using: .sourceOver)
            }
        }
        box.draw(at: piece.origin, in: context, dirty: dirty)
    }

    /// A time, at the right of `rect`.
    private func write(_ time: String, _ rect: CGRect) {
        let font = Look.text(12, isEven: true)
        let text = NSAttributedString(
            string: time, attributes: [.font: font, .foregroundColor: Look.dim])
        let size = text.size()
        // On the baseline of the words at the left, which are larger.
        let words = Look.text(13)
        let own = words.ascender - words.descender + words.leading
        let room = max(rect.height - own, 0)
        let base = rect.minY + room - room.rounded() / 2 + words.ascender
        text.draw(at: CGPoint(x: rect.maxX - size.width, y: base - font.ascender))
    }

    private func icon(_ name: String, _ rect: CGRect, _ color: NSColor) {
        let look = NSImage.SymbolConfiguration(pointSize: rect.height * 0.95, weight: .medium)
            // The mark in a filled square has a color of its own.
            .applying(
                .init(paletteColors: name.hasSuffix(".fill") ? [Look.onButton, color] : [color]))
        guard
            let image = NSImage(systemSymbolName: name, accessibilityDescription: nil)?
                .withSymbolConfiguration(look)
        else { return }
        let size = image.size
        let scale = min(rect.width / size.width, rect.height / size.height, 1)
        let drawn = CGSize(width: size.width * scale, height: size.height * scale)
        image.draw(
            in: CGRect(
                x: rect.midX - drawn.width / 2, y: rect.midY - drawn.height / 2,
                width: drawn.width, height: drawn.height),
            from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
    }

    // MARK: Pointer

    /// `point`, in this view, as a place in the layout.
    func place(_ point: CGPoint) -> CGPoint { CGPoint(x: point.x - inset, y: point.y) }

    func button(at point: CGPoint) -> RowLayout.Button? {
        laid?.button(at: place(point))
    }

    func link(at point: CGPoint) -> URL? {
        laid?.link(at: place(point)).flatMap(Rich.destination)
    }

    func pointer(at point: CGPoint) -> Pointer {
        if button(at: point) != nil || link(at: point) != nil { return .hand }
        return laid?.isText(at: place(point)) == true ? .text : .arrow
    }

    /// Show for a moment that `text` was copied.
    func shows(copied text: String) {
        copied = text
        needsDisplay = true
        if let ground = ground(of: text) { flash(ground) }
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(1.2))
            self?.copied = nil
            self?.needsDisplay = true
        }
    }

    // MARK: Accessibility

    override func isAccessibilityElement() -> Bool { true }

    private var opens: RowLayout.Button? { laid?.buttons.first { $0.press == .toggle } }

    override func accessibilityRole() -> NSAccessibility.Role? {
        opens == nil ? .staticText : .button
    }

    override func accessibilityLabel() -> String? {
        laid.map { $0.text(in: NSRange(location: 0, length: $0.length)) }
    }

    override func accessibilityValue() -> Any? { opens == nil ? accessibilityLabel() : nil }

    override func accessibilityPerformPress() -> Bool {
        guard let opens else { return false }
        press?(opens.press)
        return true
    }

    override func accessibilityCustomActions() -> [NSAccessibilityCustomAction]? {
        laid?.buttons.filter { $0.press != .toggle }.map { button in
            NSAccessibilityCustomAction(name: button.name) { [weak self] in
                self?.press?(button.press)
                return true
            }
        }
    }
}

/// Turns while something goes on.
final class Spinner: NSView {
    private let arc = CAShapeLayer()

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.addSublayer(arc)
        arc.fillColor = nil
        arc.lineWidth = 1.8
        arc.lineCap = .round
        setAccessibilityElement(false)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not from a nib") }

    override func layout() {
        super.layout()
        arc.frame = bounds
        arc.path = CGPath(ellipseIn: bounds.insetBy(dx: 1.5, dy: 1.5), transform: nil)
        arc.strokeEnd = 0.7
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
            arc.strokeColor = Look.accent.cgColor
        }
        guard window != nil, arc.animation(forKey: "turn") == nil,
            !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        else { return }
        let turn = CABasicAnimation(keyPath: "transform.rotation.z")
        turn.fromValue = 0
        turn.toValue = -2 * Double.pi
        turn.duration = 0.9
        turn.repeatCount = .infinity
        arc.add(turn, forKey: "turn")
    }
}
