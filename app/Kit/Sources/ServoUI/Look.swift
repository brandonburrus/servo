import AppKit
import ServoKit
import SwiftUI

/// The colors of the terminal's theme, and the type of the app.
nonisolated enum Look {
    static let accent = color(dark: 0x5cb2aa, light: 0x037d71)
    /// The button to press next, which is deeper than the accent.
    static let button = color(dark: 0x1e6d66, light: 0x06736a)
    static let buttonOver = color(dark: 0x22746c, light: 0x07796e)
    static let onButton = color(dark: 0xf2fbf9, light: 0xffffff)
    static let buttonEdge = color(dark: 0x6ecdc3, light: 0x00463e, opacity: 0.32, 0.5)
    static let buttonTop = color(dark: 0xa6e8e0, light: 0xffffff, opacity: 0.55, 0.42)
    static let buttonShade = color(dark: 0x000000, light: 0x145048, opacity: 0.34, 0.28)
    static let blue = color(dark: 0x46a3e3, light: 0x006dc7)
    static let violet = color(dark: 0x9c88e3, light: 0x6d3be8)
    static let need = color(dark: 0xeab053, light: 0xa35200)
    static let ok = color(dark: 0x84bd5e, light: 0x2b7c0e)
    static let bad = color(dark: 0xe36764, light: 0xd5180e)
    static let failed = color(dark: 0xe36764, light: 0xd5180e, opacity: 0.11)
    static let ink = color(dark: 0xe6e4ea, light: 0x241f2e)
    /// The text of replies, which is a little quieter than what stands out in it.
    static let prose = color(dark: 0xcdcbd1, light: 0x3e3a46)
    /// The ground of code in a sentence.
    static let code = color(dark: 0xe6e4ea, light: 0x241f2e, opacity: 0.09)
    /// The logo while the app starts, from its upper left to its lower right.
    static let logo = color(dark: 0xffffff, light: 0x241f2e)
    static let logoEnd = color(dark: 0x9ed3dc, light: 0x1b7f78)
    /// The lights around the message field: the light itself, and its tail while Servo works.
    static let lights = [
        color(dark: 0xa5ecf2, light: 0x48aaae), accent, blue,
        color(dark: 0xa078e1, light: 0x9747ff), color(dark: 0xde5dba, light: 0xf20dbd), need,
    ]
    static let dim = color(dark: 0xaaa6b2, light: 0x655f66)
    static let base = color(dark: 0x17151c, light: 0xfffcf4)
    static let paper = color(dark: 0x100e14, light: 0x6e5014, opacity: 1, 0.085)
    static let message = color(dark: 0xffffff, light: 0x4a3714, opacity: 0.075, 0.07)
    static let hair = color(dark: 0xffffff, light: 0x4a3714, opacity: 0.08, 0.12)
    static let bar = color(dark: 0xffffff, light: 0x4a3714, opacity: 0.2, 0.17)
    static let scroller = color(dark: 0xffffff, light: 0x4a3714, opacity: 0.32, 0.34)
    static let scrollerOver = color(dark: 0xffffff, light: 0x4a3714, opacity: 0.5, 0.52)
    static let chip = color(dark: 0xb096e2, light: 0x049a8b, opacity: 0.17, 0.15)
    static let over = color(dark: 0xb096e2, light: 0x049a8b, opacity: 0.09, 0.075)
    static let selection = color(dark: 0x54a0da, light: 0x0089fa, opacity: 0.3, 0.2)
    static let menu = color(dark: 0x26232d, light: 0xfffdf8)
    /// The message field, from its upper to its lower edge, with its own rim and a lit top.
    static let fieldTop = color(dark: 0x2f2d35, light: 0xfffef8)
    static let fieldBottom = color(dark: 0x242229, light: 0xfffdf6)
    static let fieldRim = color(dark: 0xffffff, light: 0xffffff, opacity: 0.16, 0.85)
    static let fieldLit = color(dark: 0xffffff, light: 0xffffff, opacity: 0.3, 1)
    static let fieldShade = color(dark: 0x000000, light: 0x5a3e10, opacity: 0.5, 0.3)
    static let rim = color(dark: 0xffffff, light: 0x4a3714, opacity: 0.2, 0.14)
    static let shade = color(dark: 0x000000, light: 0x4a3714, opacity: 0.45, 0.2)
    static let marked = color(dark: 0xeab053, light: 0xa35200, opacity: 0.22)

    static func color(of kind: Colored.Kind) -> NSColor {
        switch kind {
        case .keyword: color(dark: 0xdb53b4, light: 0xc90b9d)
        case .string: color(dark: 0xe46869, light: 0xd5180e)
        case .type: color(dark: 0x5cb2aa, light: 0x037a6e)
        case .function: color(dark: 0x46a3e3, light: 0x006dc7)
        case .value: color(dark: 0x90c86a, light: 0x2b7c0e)
        case .comment: color(dark: 0x64a165, light: 0x5c7a52)
        case .number: color(dark: 0x9c88e3, light: 0x6d3be8)
        }
    }

    /// `opacity` is for dark, and for light too when `inLight` says nothing.
    private static func color(
        dark: UInt32, light: UInt32, opacity: CGFloat = 1, _ inLight: CGFloat? = nil
    ) -> NSColor {
        let (dark, light) = (plain(dark, opacity), plain(light, inLight ?? opacity))
        return NSColor(name: nil) {
            $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
        }
    }

    private static func plain(_ hex: UInt32, _ opacity: CGFloat) -> NSColor {
        NSColor(
            srgbRed: CGFloat(hex >> 16 & 0xff) / 255, green: CGFloat(hex >> 8 & 0xff) / 255,
            blue: CGFloat(hex & 0xff) / 255, alpha: opacity)
    }

    static func color(of alert: Slab.Alert) -> NSColor {
        switch alert {
        case .note: blue
        case .tip: ok
        case .important: violet
        case .warning: need
        case .caution: bad
        }
    }

    // MARK: Type

    /// The fonts that the app brings, as long as it runs. Whether they are there.
    private static let hasFonts: Bool = {
        let files = Bundle.module.urls(forResourcesWithExtension: "ttf", subdirectory: "Fonts")
        guard let files, !files.isEmpty else { return false }
        for file in files { CTFontManagerRegisterFontsForURL(file as CFURL, .process, nil) }
        return NSFont(name: "Geist-Regular", size: 12) != nil
            && NSFont(name: "JetBrainsMono-Regular", size: 12) != nil
    }()

    private static func font(
        _ name: String, _ size: CGFloat, _ feature: (name: String, value: Int)? = nil
    ) -> NSFont? {
        guard hasFonts, let font = NSFont(name: name, size: size) else { return nil }
        guard let feature else { return font }
        let features: [[NSFontDescriptor.FeatureKey: Any]] = [
            [
                .init(rawValue: kCTFontOpenTypeFeatureTag as String): feature.name,
                .init(rawValue: kCTFontOpenTypeFeatureValue as String): feature.value,
            ]
        ]
        let descriptor = font.fontDescriptor.addingAttributes([.featureSettings: features])
        return NSFont(descriptor: descriptor, size: size) ?? font
    }

    /// JetBrains Mono, for code and what programs print. Without ligatures, so that `->` looks
    /// as it was typed.
    static func mono(_ size: CGFloat, italic: Bool = false, bold: Bool = false) -> NSFont {
        let style = (bold ? "SemiBold" : "") + (italic ? "Italic" : "")
        return font("JetBrainsMono-\(style.isEmpty ? "Regular" : style)", size, ("calt", 0))
            ?? .monospacedSystemFont(ofSize: size, weight: bold ? .semibold : .regular)
    }

    /// Geist, for everything else. `bold` is a little lighter than usual, at 650. Its digits are all as wide with `isEven`.
    static func text(
        _ size: CGFloat, weight: NSFont.Weight = .regular, italic: Bool = false,
        isEven: Bool = false
    ) -> NSFont {
        var style =
            switch weight {
            case .bold: "Strong"
            case .semibold: "SemiBold"
            // It has no italics of its own here.
            case .medium: italic ? "" : "Medium"
            default: ""
            }
        if italic { style += "Italic" }
        return font(
            "Geist-\(style.isEmpty ? "Regular" : style)", size, isEven ? ("tnum", 1) : nil)
            ?? .systemFont(ofSize: size, weight: weight)
    }

    /// `font`, one of the app's, and bold or italic too.
    static func styled(_ font: NSFont, bold: Bool = false, italic: Bool = false) -> NSFont {
        let name = font.fontName
        let isItalic = italic || name.contains("Italic")
        if name.hasPrefix("JetBrains") {
            return mono(font.pointSize, italic: isItalic, bold: bold || name.contains("Bold"))
        }
        let isSemibold = name.contains("SemiBold")
        let isBold = bold || name.contains("Strong")
        return text(
            font.pointSize, weight: isBold ? .bold : isSemibold ? .semibold : .regular,
            italic: isItalic)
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
    static let onButton = Color(nsColor: Look.onButton)
    static let need = Color(nsColor: Look.need)
    static let okay = Color(nsColor: Look.ok)
    static let bad = Color(nsColor: Look.bad)
    static let ink = Color(nsColor: Look.ink)
    static let dim = Color(nsColor: Look.dim)
    static let base = Color(nsColor: Look.base)
    static let paper = Color(nsColor: Look.paper)
    static let hair = Color(nsColor: Look.hair)
    static let chip = Color(nsColor: Look.chip)
    static let over = Color(nsColor: Look.over)
}

extension Font {
    /// The font of the interface.
    static func servo(_ size: CGFloat, _ weight: NSFont.Weight = .regular) -> Font {
        Font(Look.text(size, weight: weight) as CTFont)
    }

    /// The font of code.
    static func code(_ size: CGFloat) -> Font { Font(Look.mono(size) as CTFont) }
}
