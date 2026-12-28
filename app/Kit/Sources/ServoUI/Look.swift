import AppKit
import ServoKit
import SwiftUI

/// The colors of the terminal's theme, and the type of the app.
nonisolated enum Look {
    static let accent = color(dark: 0x49c0b6, light: 0x17756c)
    static let onAccent = color(dark: 0x0e0c12, light: 0xfffdf6)
    static let blue = color(dark: 0x24adff, light: 0x0a62a8)
    static let need = color(dark: 0xffb52e, light: 0x8a5200)
    static let ok = color(dark: 0x82cb4d, light: 0x2f6e1c)
    static let bad = color(dark: 0xff5f5f, light: 0xc0201c)
    static let failed = color(dark: 0xff5f5f, light: 0xc0201c, opacity: 0.11)
    static let ink = color(dark: 0xeeecf1, light: 0x2a2433)
    static let dim = color(dark: 0xaaa6b2, light: 0x635d58)
    static let base = color(dark: 0x17151c, light: 0xfdf6e3)
    static let paper = color(dark: 0x0e0c12, light: 0xfffdf6)
    static let message = color(dark: 0x2b2833, light: 0xefe7d2)
    static let hair = color(dark: 0xffffff, light: 0x2a2433, opacity: 0.12)
    static let chip = color(dark: 0xffffff, light: 0x2a2433, opacity: 0.08)
    static let selection = color(dark: 0x24adff, light: 0x0a62a8, opacity: 0.32)
    static let marked = color(dark: 0xffb52e, light: 0x8a5200, opacity: 0.22)

    static func color(of kind: Colored.Kind) -> NSColor {
        switch kind {
        case .keyword: color(dark: 0xf541c6, light: 0xb30a8b)
        case .string: color(dark: 0xff6166, light: 0xb8202a)
        case .type: color(dark: 0x49c0b6, light: 0x17706a)
        case .function: color(dark: 0x24adff, light: 0x0a62a8)
        case .value: color(dark: 0x8fd65a, light: 0x356b1f)
        case .comment: color(dark: 0x5fae62, light: 0x4d6b45)
        case .number: color(dark: 0xa78bff, light: 0x5b3fc4)
        }
    }

    private static func color(dark: UInt32, light: UInt32, opacity: CGFloat = 1) -> NSColor {
        let (dark, light) = (plain(dark, opacity), plain(light, opacity))
        return NSColor(name: nil) {
            $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
        }
    }

    private static func plain(_ hex: UInt32, _ opacity: CGFloat) -> NSColor {
        NSColor(
            srgbRed: CGFloat(hex >> 16 & 0xff) / 255, green: CGFloat(hex >> 8 & 0xff) / 255,
            blue: CGFloat(hex & 0xff) / 255, alpha: opacity)
    }

    // MARK: Type

    static func mono(_ size: CGFloat, italic: Bool = false, bold: Bool = false) -> NSFont {
        let font = NSFont.monospacedSystemFont(ofSize: size, weight: bold ? .semibold : .regular)
        guard italic else { return font }
        return NSFont(descriptor: font.fontDescriptor.withSymbolicTraits(.italic), size: size)
            ?? font
    }

    static func text(_ size: CGFloat, weight: NSFont.Weight = .regular, italic: Bool = false)
        -> NSFont
    {
        let font = NSFont.systemFont(ofSize: size, weight: weight)
        guard italic else { return font }
        return NSFont(descriptor: font.fontDescriptor.withSymbolicTraits(.italic), size: size)
            ?? font
    }

    /// Attributes for lines of `height`, with the text in their middle.
    ///
    /// Text stands at the bottom of a line that is higher than its font, and a baseline offset
    /// takes its size from the height of the line, so ``TextBox`` lifts it.
    static func attributes(
        _ font: NSFont, _ color: NSColor, height: CGFloat, breaking: NSLineBreakMode? = nil
    ) -> [NSAttributedString.Key: Any] {
        let style = NSMutableParagraphStyle()
        style.minimumLineHeight = height
        style.maximumLineHeight = height
        if let breaking { style.lineBreakMode = breaking }
        let own = font.ascender - font.descender + font.leading
        return [
            .font: font, .foregroundColor: color, .paragraphStyle: style,
            .servoLift: max(height - own, 0).rounded() / 2,
        ]
    }

    // MARK: Measures

    /// The widest that the conversation, the cards, and the field get. All have the same edges.
    static let column: CGFloat = 820
    /// The least room at each side of them.
    static let margin: CGFloat = 24
}

extension Color {
    static let accent = Color(nsColor: Look.accent)
    static let onAccent = Color(nsColor: Look.onAccent)
    static let need = Color(nsColor: Look.need)
    static let okay = Color(nsColor: Look.ok)
    static let bad = Color(nsColor: Look.bad)
    static let ink = Color(nsColor: Look.ink)
    static let dim = Color(nsColor: Look.dim)
    static let base = Color(nsColor: Look.base)
    static let paper = Color(nsColor: Look.paper)
    static let hair = Color(nsColor: Look.hair)
    static let chip = Color(nsColor: Look.chip)
}
