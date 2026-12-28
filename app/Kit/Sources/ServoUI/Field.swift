import AppKit
import ServoKit
import SwiftUI

/// The text of a message while it is written.
final class FieldText: NSTextView {
    enum Key {
        case send, sendOtherWay, escape
    }

    /// Whether the key was used.
    var pressed: ((Key) -> Bool)?
    var hint = "" { didSet { if hint != oldValue { needsDisplay = true } } }

    static let font = Look.text(15)
    static let height: CGFloat = 22

    static func make() -> FieldText {
        let view = FieldText(usingTextLayoutManager: true)
        view.isRichText = false
        view.importsGraphics = false
        view.allowsUndo = true
        view.drawsBackground = false
        view.font = font
        view.textColor = Look.ink
        view.insertionPointColor = Look.accent
        view.textContainerInset = NSSize(width: 0, height: 6)
        view.textContainer?.lineFragmentPadding = 0
        view.textContainer?.widthTracksTextView = true
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.maxSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        // Commands and code are written here, so what is typed is what is sent.
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.isAutomaticDashSubstitutionEnabled = false
        view.isAutomaticTextReplacementEnabled = false
        view.isAutomaticSpellingCorrectionEnabled = false
        view.isContinuousSpellCheckingEnabled = true
        view.setAccessibilityLabel("Message")
        return view
    }

    /// Show the Markdown in it as what it will be, with its marks.
    func style() {
        // What an input method composes has a look of its own.
        guard let storage = textStorage, !hasMarkedText() else { return }
        let all = NSRange(location: 0, length: storage.length)
        let plain: [NSAttributedString.Key: Any] = [
            .font: FieldText.font, .foregroundColor: Look.ink,
        ]
        let parts = Typed.parts(of: storage.string)
        guard !parts.isEmpty || isStyled else { return }
        isStyled = !parts.isEmpty
        storage.beginEditing()
        storage.setAttributes(plain, range: all)
        for part in parts {
            switch part.kind {
            case .strong, .heading: add(.bold, to: part.range, of: storage)
            case .emphasized: add(.italic, to: part.range, of: storage)
            case .struck:
                storage.addAttribute(
                    .strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: part.range)
            case .code:
                storage.addAttributes(
                    [
                        .font: Look.mono(13.5), .foregroundColor: Look.blue,
                        .backgroundColor: Look.paper,
                    ], range: part.range)
            case .quote:
                storage.addAttribute(.foregroundColor, value: Look.dim, range: part.range)
            case .item:
                storage.addAttribute(.foregroundColor, value: Look.accent, range: part.range)
            case .mark: break
            }
        }
        for part in parts where part.kind == .mark {
            storage.addAttribute(.foregroundColor, value: Look.dim, range: part.range)
        }
        storage.endEditing()
        typingAttributes = plain
    }

    private var isStyled = false

    private func add(
        _ trait: NSFontDescriptor.SymbolicTraits, to range: NSRange, of storage: NSTextStorage
    ) {
        storage.enumerateAttribute(.font, in: range) { font, part, _ in
            guard let font = font as? NSFont else { return }
            let traits = font.fontDescriptor.symbolicTraits.union(trait)
            let new = NSFont(
                descriptor: font.fontDescriptor.withSymbolicTraits(traits), size: font.pointSize)
            if let new { storage.addAttribute(.font, value: new, range: part) }
        }
    }

    override func insertNewline(_ sender: Any?) {
        // While an input method composes, `Return` never gets here.
        let flags = NSApp.currentEvent?.modifierFlags ?? []
        if flags.contains(.shift) || flags.contains(.option) {
            return insertText("\n", replacementRange: selectedRange())
        }
        _ = pressed?(.send)
    }

    override func insertLineBreak(_ sender: Any?) {
        insertText("\n", replacementRange: selectedRange())
    }

    override func cancelOperation(_ sender: Any?) { _ = pressed?(.escape) }
    /// `Esc` would list words here.
    override func complete(_ sender: Any?) { _ = pressed?(.escape) }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection([.command, .shift, .option, .control])
        if flags == .command, event.charactersIgnoringModifiers == "\r",
            window?.firstResponder === self, !hasMarkedText()
        {
            return pressed?(.sendOtherWay) ?? false
        }
        return super.performKeyEquivalent(with: event)
    }

    override func draw(_ dirty: NSRect) {
        super.draw(dirty)
        guard string.isEmpty, !hasMarkedText(), !hint.isEmpty else { return }
        let style = NSMutableParagraphStyle()
        style.lineBreakMode = .byTruncatingTail
        (hint as NSString).draw(
            in: CGRect(x: 0, y: textContainerInset.height, width: bounds.width, height: 20),
            withAttributes: [
                .font: FieldText.font, .foregroundColor: Look.dim, .paragraphStyle: style,
            ])
    }

    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        super.setMarkedText(
            string, selectedRange: selectedRange, replacementRange: replacementRange)
        needsDisplay = true
    }
}

/// Lets a window's commands reach its field.
final class FieldFocus {
    fileprivate(set) weak var text: FieldText?

    func take() { if let text { text.window?.makeFirstResponder(text) } }

    /// Type `event` into the field, from wherever the keyboard was.
    func type(_ event: NSEvent) {
        guard let text else { return }
        take()
        text.moveToEndOfDocument(nil)
        text.interpretKeyEvents([event])
    }
}

/// The message field: one line that grows up to `most`.
struct FieldView: NSViewRepresentable {
    @Binding var text: String
    var hint: String
    var most: CGFloat
    @Binding var height: CGFloat
    let focus: FieldFocus
    var pressed: (FieldText.Key) -> Bool

    final class Coordinator: NSObject, NSTextViewDelegate {
        var field: FieldView
        init(_ field: FieldView) { self.field = field }

        func textDidChange(_ note: Notification) {
            guard let view = note.object as? FieldText else { return }
            field.text = view.string
            view.needsDisplay = true
            view.style()
            measure(view)
        }

        func measure(_ view: FieldText) {
            guard let manager = view.textLayoutManager else { return }
            manager.ensureLayout(for: manager.documentRange)
            let line = ceil(
                FieldText.font.ascender - FieldText.font.descender + FieldText.font.leading)
            let used = max(manager.usageBoundsForTextContainer.height, line)
            let height = min(ceil(used) + 12, field.most)
            guard abs(height - field.height) > 0.5 else { return }
            let binding = field.$height
            // It can be measured while SwiftUI lays out.
            Task { binding.wrappedValue = height }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let view = FieldText.make()
        view.delegate = context.coordinator
        view.string = text
        view.style()
        let scroll = FieldScroll()
        scroll.documentView = view
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.resized = { [weak view, weak coordinator = context.coordinator] in
            if let view { coordinator?.measure(view) }
        }
        focus.text = view
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.field = self
        guard let view = scroll.documentView as? FieldText else { return }
        focus.text = view
        view.hint = hint
        view.pressed = pressed
        if view.string != text, !view.hasMarkedText() {
            view.string = text
            view.style()
            view.undoManager?.removeAllActions(withTarget: view)
            view.moveToEndOfDocument(nil)
            view.needsDisplay = true
        }
        context.coordinator.measure(view)
    }
}

private final class FieldScroll: NSScrollView {
    var resized: (() -> Void)?

    override func setFrameSize(_ size: NSSize) {
        let isWider = size.width != frame.width
        super.setFrameSize(size)
        if isWider { resized?() }
    }
}
