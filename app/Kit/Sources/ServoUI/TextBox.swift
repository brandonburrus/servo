import AppKit

/// Laid out text of a fixed width. It draws itself and knows where each character is.
///
/// It is made on any thread and used by one at a time.
nonisolated final class TextBox: @unchecked Sendable {
    let text: NSAttributedString
    let width: CGFloat
    let size: CGSize
    /// Where text stands on a ground of its own, such as code in a sentence.
    let chips: [NSRange]

    /// How far above the bottom of its line text is drawn.
    private let lift: CGFloat
    private let storage = NSTextContentStorage()
    private let manager = NSTextLayoutManager()
    private let breaks: Breaks

    init(_ text: NSAttributedString, width: CGFloat, chips: [NSRange] = []) {
        self.text = text
        self.width = width
        self.chips = chips
        lift =
            text.length > 0
            ? text.attribute(.servoLift, at: 0, effectiveRange: nil) as? CGFloat ?? 0 : 0
        // In a narrow column all of it has to break.
        breaks = Breaks(storage, width < 280 ? [] : chips.filter { $0.length < 28 })
        let container = NSTextContainer(size: CGSize(width: max(width, 1), height: 0))
        container.lineFragmentPadding = 0
        manager.textContainer = container
        manager.delegate = breaks
        storage.addTextLayoutManager(manager)
        storage.attributedString = text
        manager.ensureLayout(for: storage.documentRange)
        let used = manager.usageBoundsForTextContainer
        size = CGSize(width: min(used.maxX.rounded(.up), width), height: used.maxY.rounded(.up))
    }

    var length: Int { text.length }
    var string: String { text.string }

    /// Draw what of it is in `dirty`, with its top left at `origin`.
    func draw(at origin: CGPoint, in context: CGContext, dirty: CGRect) {
        let origin = CGPoint(x: origin.x, y: origin.y - lift)
        let top = max(dirty.minY - origin.y, 0)
        guard top < size.height, dirty.maxY > origin.y else { return }
        let first = manager.textLayoutFragment(for: CGPoint(x: 0, y: top))?.rangeInElement.location
        manager.enumerateTextLayoutFragments(
            from: first ?? storage.documentRange.location, options: [.ensuresLayout]
        ) { fragment in
            let frame = fragment.layoutFragmentFrame
            if frame.minY + origin.y > dirty.maxY { return false }
            fragment.draw(
                at: CGPoint(x: frame.minX + origin.x, y: frame.minY + origin.y), in: context)
            return true
        }
    }

    /// The rectangles that `range` covers.
    func rects(of range: NSRange, selecting: Bool) -> [CGRect] {
        guard range.length > 0, let place = place(of: range) else { return [] }
        var rects: [CGRect] = []
        manager.enumerateTextSegments(
            in: place, type: selecting ? .selection : .standard, options: [.rangeNotRequired]
        ) { _, rect, _, _ in
            // The last one comes twice when `range` ends with the text.
            if rects.last != rect { rects.append(rect) }
            return true
        }
        return rects
    }

    /// How far the ground of code of `font` goes past it at each side. The characters before and
    /// after it are kept as far away.
    static func room(beside font: NSFont) -> CGFloat { 0.32 * font.pointSize }

    /// The grounds of `chip`, one on each line that it is on.
    func grounds(of chip: NSRange) -> [CGRect] {
        guard let font = text.attribute(.font, at: chip.location, effectiveRange: nil) as? NSFont
        else { return [] }
        let rects = rects(of: chip, selecting: false)
        let room = Self.room(beside: font)
        let next = NSMaxRange(chip)
        let words = string as NSString
        let startsLine = chip.location == 0 || words.character(at: chip.location - 1) == 10
        let endsLine = next >= length || words.character(at: next) == 10
        let high = (font.pointSize * 1.58).rounded()
        return rects.enumerated().map { at, rect in
            // A rectangle has half of the kerning at its ends, unless a line starts or ends there.
            let left = at == 0 && !startsLine && rect.minX > 0 ? room / 2 : 0
            let right = at == rects.count - 1 && !endsLine ? room / 2 : 0
            return CGRect(
                x: rect.minX + left - room, y: rect.midY - high / 2,
                width: rect.width - left - right + 2 * room, height: high)
        }
    }

    private func place(of range: NSRange) -> NSTextRange? {
        let start = storage.documentRange.location
        guard let from = storage.location(start, offsetBy: range.location),
            let to = storage.location(from, offsetBy: range.length)
        else { return nil }
        return NSTextRange(location: from, end: to)
    }

    /// The character at `point`, or the gap between two that is nearest to it.
    func offset(at point: CGPoint, nearest: Bool) -> Int? {
        if nearest {
            if point.y < 0 { return 0 }
            if point.y >= size.height { return length }
        }
        let inside = CGPoint(x: max(point.x, 0), y: min(max(point.y, 0), size.height - 1))
        guard let fragment = manager.textLayoutFragment(for: inside) else {
            return nearest ? length : nil
        }
        let start = storage.offset(
            from: storage.documentRange.location, to: fragment.rangeInElement.location)
        let frame = fragment.layoutFragmentFrame
        let local = CGPoint(x: point.x - frame.minX, y: inside.y - frame.minY)
        let lines = fragment.textLineFragments
        guard
            let line = lines.first(where: { local.y < $0.typographicBounds.maxY }) ?? lines.last
        else { return nearest ? start : nil }
        let bounds = line.typographicBounds
        if !nearest, local.x < bounds.minX || local.x > bounds.maxX { return nil }
        let at = CGPoint(x: local.x - bounds.minX, y: local.y - bounds.minY)
        var index = line.characterIndex(for: at)
        if nearest, line.fractionOfDistanceThroughGlyph(for: at) > 0.5 { index += 1 }
        // The end of a wrapped line is the start of the next, and its line break is not in it.
        let range = line.characterRange
        index = min(max(index, range.location), NSMaxRange(range))
        if nearest, index == NSMaxRange(range), index > range.location,
            (line.attributedString.string as NSString).character(at: index - 1) == 10
        {
            index -= 1
        }
        return min(start + index, length)
    }

    func link(at point: CGPoint) -> String? {
        guard let offset = offset(at: point, nearest: false), offset < length else { return nil }
        return text.attribute(.servoLink, at: offset, effectiveRange: nil) as? String
    }
}

/// Keeps short code in a sentence on one line.
nonisolated private final class Breaks: NSObject, NSTextLayoutManagerDelegate {
    private weak var storage: NSTextContentStorage?
    private let whole: [NSRange]

    init(_ storage: NSTextContentStorage, _ whole: [NSRange]) {
        self.storage = storage
        self.whole = whole
    }

    func textLayoutManager(
        _ manager: NSTextLayoutManager, shouldBreakLineBefore location: any NSTextLocation,
        hyphenating: Bool
    ) -> Bool {
        guard !whole.isEmpty, let storage else { return true }
        let at = storage.offset(from: storage.documentRange.location, to: location)
        return !whole.contains { $0.location < at && at < NSMaxRange($0) }
    }
}

extension NSAttributedString.Key {
    /// Where a link leads. The system's own key would give it the system's look.
    nonisolated static let servoLink = NSAttributedString.Key("servo.link")
    /// How far text is lifted to be in the middle of its line.
    nonisolated static let servoLift = NSAttributedString.Key("servo.lift")
}
