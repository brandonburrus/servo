//! The theme a fenced block is highlighted in.
//!
//! A snippet in a reply is a snapshot of the editor the code would be written
//! in, not a piece of the surface, so it does not use the surface's roles. It
//! uses the author's own scheme: the groups below are read from
//! `~/.config/nvim/colors/neonchalk.vim` and recorded here rather than vendored,
//! because that file is one person's editor configuration rather than a
//! dependency of this crate.
//!
//! Two of the scheme's choices are unusual and deliberate. `String` is red, not
//! green, which is the scheme's real matrix. And `Regex` is `#364ded`, which is
//! 2.7:1 on a dark terminal — the least legible token in a block. Both are kept:
//! fidelity to the snapshot the snippet is quoting beats contrast on one group,
//! and lifting the violet would make the block a thing the editor never shows.

use std::str::FromStr;
use std::sync::OnceLock;

use syntect::highlighting::{Color, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem};

/// Words that carry meaning in the grammar: control words, and the storage
/// class of a definition.
const KEYWORD: u32 = 0xda_0c_aa;
/// A literal string, delimiters excluded — the scheme puts those at Delimiter.
const STRING: u32 = 0xe8_21_2f;
/// A call: a function's name, whether it is the code's own or the library's.
const FUNCTION: u32 = 0x02_a7_ff;
/// A name the code introduces or reads: variables, and the name a definition
/// gives its subject.
const IDENTIFIER: u32 = 0x82_cb_4d;
/// A comment, including the marker that opens it.
const COMMENT: u32 = 0x41_b6_45;
/// Delimiter and operator: braces, parens, commas, the marks around a string.
const DELIMITER: u32 = 0xdd_dd_dd;
/// A type: primitives, structures, the name of a class.
const TYPE: u32 = 0x49_c0_b6;
/// A number, a boolean, a constant the language defines.
const CONSTANT: u32 = 0x72_64_ce;
/// A regular expression body.
const REGEX: u32 = 0x36_4d_ed;
/// Anything the grammar flags as wrong.
const ERROR: u32 = 0xff_50_50;
/// A section name in a document, and a syntax's own headings.
const TITLE: u32 = 0x70_b9_50;
/// The prose tone: a token the theme has no opinion about.
const NORMAL: u32 = 0xe8_e8_e8;

/// The paper the light frame is drawn on, which the palette only names in prose:
/// a block has to know it to place its hues over it.
const PAPER: Color = Color {
    r: 0xfd,
    g: 0xf6,
    b: 0xe3,
    a: 0xff,
};

/// What the hues are brought down to: a step above the 4.5:1 floor the palette's
/// text roles hold, because the terminal is given eight bits a channel and
/// rounding to them can take a hair off a ratio that was solved exactly.
const TARGET: f64 = 4.6;

/// The theme for a frame, built once per background.
///
/// The scheme is an editor's, and an editor's scheme is a dark one: run as-is on
/// paper, its prose tone (`#e8e8e8`) is a near-white word on a near-white page,
/// which is not dim prose but absent prose. Paper gets the same hues with their
/// luminance brought down until each reads, so a block is one scheme seen against
/// two backgrounds rather than two schemes.
pub(crate) fn theme(paper: bool) -> &'static Theme {
    static DARK: OnceLock<Theme> = OnceLock::new();
    static PAPER: OnceLock<Theme> = OnceLock::new();
    if paper {
        PAPER.get_or_init(|| build(true))
    } else {
        DARK.get_or_init(|| build(false))
    }
}

fn build(paper: bool) -> Theme {
    // Specificity, not order, decides between two rules that match the same
    // token: the deeper scope wins. Broad groups are listed first and the ones
    // that narrow a group follow, so the table reads the way it resolves.
    let items = [
        ("keyword", KEYWORD, FontStyle::ITALIC),
        ("storage.type", KEYWORD, FontStyle::ITALIC),
        ("string", STRING, FontStyle::empty()),
        ("comment", COMMENT, FontStyle::empty()),
        ("constant", CONSTANT, FontStyle::empty()),
        (
            "variable, variable.other, entity.name",
            IDENTIFIER,
            FontStyle::empty(),
        ),
        (
            "entity.name.function, support.function, variable.function, meta.function-call",
            FUNCTION,
            FontStyle::empty(),
        ),
        (
            "entity.name.type, entity.name.struct, entity.name.impl, entity.name.class, support.type, support.class, storage.type.primitive",
            TYPE,
            FontStyle::empty(),
        ),
        (
            "keyword.operator, punctuation, meta.brace",
            DELIMITER,
            FontStyle::empty(),
        ),
        ("invalid", ERROR, FontStyle::empty()),
        (
            "entity.name.section, markup.heading",
            TITLE,
            FontStyle::empty(),
        ),
        // A comment's opening marker belongs to the comment, not to the
        // delimiter it looks like, or a comment loses the half that names it.
        ("punctuation.definition.comment", COMMENT, FontStyle::ITALIC),
        // Deeper than `string`, so a regex is violet inside a red group.
        ("string.regexp", REGEX, FontStyle::empty()),
    ];
    let mut theme = Theme {
        name: Some("neonchalk".to_owned()),
        author: Some("servo".to_owned()),
        ..Theme::default()
    };
    // No background: a block is drawn on the terminal's own, and painting one
    // would make a snippet a panel rather than a passage of text.
    let ink = |hex: u32| if paper { on_paper(rgb(hex)) } else { rgb(hex) };
    theme.settings.foreground = Some(ink(NORMAL));
    for (selector, hex, font_style) in items {
        let scope = ScopeSelectors::from_str(selector).expect("a selector in this table parses");
        theme.scopes.push(ThemeItem {
            scope,
            style: StyleModifier {
                foreground: Some(ink(hex)),
                background: None,
                font_style: Some(font_style),
            },
        });
    }
    theme
}

/// The same hue, dark enough to read on paper.
///
/// Luminance is linear in the linear-light channels, so scaling all three by one
/// factor moves the colour's luminance without moving its hue. A colour that
/// already reads is left exactly as it is.
fn on_paper(color: Color) -> Color {
    let y = luminance(color);
    let limit = (luminance(PAPER) + 0.05) / TARGET - 0.05;
    if y <= limit {
        return color;
    }
    let scale = limit / y;
    let channel = |v: u8| to_srgb(linear(v) * scale);
    Color {
        r: channel(color.r),
        g: channel(color.g),
        b: channel(color.b),
        a: 0xff,
    }
}

/// A channel as it is used in luminance arithmetic.
fn linear(value: u8) -> f64 {
    let value = f64::from(value) / 255.0;
    if value <= 0.039_28 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// A linear channel back to the eight bits the terminal is given.
fn to_srgb(value: f64) -> u8 {
    let value = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

fn luminance(color: Color) -> f64 {
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn rgb(hex: u32) -> Color {
    Color {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
        a: 0xff,
    }
}

#[cfg(test)]
mod tests {
    use super::{PAPER, luminance, theme};

    /// The floor every token holds against the page, the same one the palette's
    /// text roles hold.
    const FLOOR: f64 = 4.5;

    fn contrast(one: syntect::highlighting::Color, other: syntect::highlighting::Color) -> f64 {
        let (a, b) = (luminance(one), luminance(other));
        let (light, dark) = if a > b { (a, b) } else { (b, a) };
        (light + 0.05) / (dark + 0.05)
    }

    /// Every hue the scheme spends reads on paper, the prose tone first: an
    /// unhighlighted line taking the dark scheme's near-white would be a snippet
    /// nobody can see against the page it is drawn on.
    #[test]
    fn every_token_holds_its_contrast_on_paper() {
        let scheme = theme(true);
        let prose = scheme
            .settings
            .foreground
            .expect("the theme has a prose tone");
        assert!(
            contrast(prose, PAPER) >= FLOOR,
            "prose holds {:.2}:1",
            contrast(prose, PAPER)
        );
        for item in &scheme.scopes {
            let Some(color) = item.style.foreground else {
                continue;
            };
            assert!(
                contrast(color, PAPER) >= FLOOR,
                "{:?} holds {:.2}:1",
                item.scope,
                contrast(color, PAPER)
            );
        }
    }

    /// The dark scheme is the editor's own and is not adjusted: this is a second
    /// view of one scheme, not a second scheme. Paper is the adjusted one, and its
    /// prose tone is ink rather than a near-white.
    #[test]
    fn the_dark_theme_keeps_the_editors_hues() {
        let prose = theme(false)
            .settings
            .foreground
            .expect("the theme has a prose tone");
        assert_eq!((prose.r, prose.g, prose.b), (0xe8, 0xe8, 0xe8));
        let on_paper = theme(true)
            .settings
            .foreground
            .expect("the theme has a prose tone");
        assert!(
            luminance(on_paper) < luminance(PAPER),
            "paper's prose is darker than the page it is drawn on"
        );
    }
}
