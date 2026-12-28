import AppKit
import SwiftUI

extension View {
    /// The hand of what can be clicked.
    func hand(_ isThere: Bool = true) -> some View { pointerStyle(isThere ? .link : nil) }
}

/// A button that is only words. They are dim until the pointer is on them.
struct WordButton: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(isOver ? Color.ink : .dim)
            .opacity(!isEnabled ? 0.45 : configuration.isPressed ? 0.7 : 1)
            // It is easier to hit than its letters.
            .contentShape(.rect.inset(by: -4))
            .onHover { isOver = $0 && isEnabled }
            .hand(isEnabled)
    }
}

/// A button of the title bar. It has a ground only under the pointer.
struct BarButton: View {
    let name: String
    let icon: String
    let help: String
    var size: CGFloat = 32
    let action: () -> Void
    @State private var isOver = false

    var body: some View {
        Button(action: action) {
            Image(systemName: icon).font(.system(size: 16)).foregroundStyle(Color.ink)
                .frame(width: size, height: size)
                .background(isOver ? Color.over : .clear, in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .onHover { isOver = $0 }
        .hand()
        .help(help).accessibilityLabel(name)
    }
}

/// The ground of the button to press next: a soft gradient, a lit top edge, and it sinks in.
struct MainGround<Around: InsettableShape>: View {
    let shape: Around
    var isOver = false
    var isPressed = false

    var body: some View {
        let edge = Color(nsColor: Look.buttonEdge)
        let shade = Color(nsColor: Look.buttonShade)
        shape.fill(Color(nsColor: isOver && !isPressed ? Look.buttonOver : Look.button))
            .overlay {
                shape.fill(
                    LinearGradient(
                        stops: isPressed
                            ? [
                                .init(color: .black.opacity(0.09), location: 0),
                                .init(color: .clear, location: 0.6),
                            ]
                            : [
                                .init(color: .white.opacity(0.13), location: 0),
                                .init(color: .white.opacity(0.015), location: 0.55),
                                .init(color: .black.opacity(0.09), location: 1),
                            ], startPoint: .top, endPoint: .bottom))
            }
            .overlay { shape.strokeBorder(edge, lineWidth: 0.75) }
            .overlay {
                shape.strokeBorder(
                    LinearGradient(
                        colors: [isPressed ? shade : Color(nsColor: Look.buttonTop), .clear],
                        startPoint: .top, endPoint: .init(x: 0.5, y: 0.35)), lineWidth: 1)
            }
            .shadow(color: isPressed ? .clear : shade, radius: 1, y: 1)
    }
}

/// The logo of a provider, in the color of the text beside it.
struct Logo: View {
    let provider: String

    var body: some View {
        if let image = Logo.image(of: provider) {
            Image(nsImage: image).resizable().scaledToFit().frame(width: 13, height: 13)
                .accessibilityHidden(true)
        }
    }

    private static let names = [
        "anthropic", "deepseek", "google", "mistral", "ollama", "openai", "openrouter", "xai",
    ]
    private static var known: [String: NSImage] = [:]

    /// The logo for what the config or the catalog calls a provider, such as `openai-codex`.
    static func image(of provider: String) -> NSImage? {
        let provider = provider.lowercased()
        guard let name = names.first(where: { provider.hasPrefix($0) }) else { return nil }
        if let image = known[name] { return image }
        guard
            let file = Bundle.module.url(
                forResource: name, withExtension: "svg", subdirectory: "Logos"),
            let image = NSImage(contentsOf: file)
        else { return nil }
        image.isTemplate = true
        known[name] = image
        return image
    }
}
