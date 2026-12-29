import AppKit
import ServoKit

/// The icons of finished work, as the docs have them.
enum Icons {
    private static var known: [Words.Kind: NSImage] = [:]

    private static func file(_ kind: Words.Kind) -> String {
        switch kind {
        case .thought: "message-circle-dashed"
        case .command: "terminal"
        case .job: "monitor-cog"
        case .question: "message-circle-dashed-check"
        case .skill: "scroll-text"
        case .memory: "brain"
        case .mcp: "brand-mcp"
        case .agent: "bot"
        case .hook: "square-arrow-right-exit"
        }
    }

    static func image(of kind: Words.Kind) -> NSImage? {
        if let image = known[kind] { return image }
        guard
            let file = Bundle.module.url(
                forResource: file(kind), withExtension: "svg", subdirectory: "Icons"),
            let image = NSImage(contentsOf: file)
        else { return nil }
        known[kind] = image
        return image
    }

    /// Draw the icon of `kind` in `rect` of a flipped view.
    static func draw(_ kind: Words.Kind, in rect: CGRect, _ color: NSColor) {
        guard let image = image(of: kind), let context = NSGraphicsContext.current?.cgContext
        else { return }
        context.saveGState()
        defer { context.restoreGState() }
        context.beginTransparencyLayer(in: rect, auxiliaryInfo: nil)
        image.draw(
            in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true,
            hints: nil)
        color.setFill()
        rect.fill(using: .sourceIn)
        context.endTransparencyLayer()
    }
}
