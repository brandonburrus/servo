import AppKit
import SwiftUI

/// A button of the title bar. It has a ground only under the pointer.
struct BarButton: View {
    let name: String
    let icon: String
    let help: String
    let action: () -> Void
    @State private var isOver = false

    var body: some View {
        Button(action: action) {
            Image(systemName: icon).font(.system(size: 16)).foregroundStyle(Color.ink)
                .frame(width: 32, height: 32)
                .background(isOver ? Color.chip : .clear, in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .onHover { isOver = $0 }
        .help(help).accessibilityLabel(name)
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
