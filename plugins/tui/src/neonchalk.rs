//! The palette a fenced block is highlighted in.
//!
//! A snippet in a reply is a snapshot of the editor the code would be written
//! in, not a piece of the surface, so it does not use the surface's roles. It
//! uses the author's own scheme: the groups below are read from
//! `~/.config/nvim/colors/neonchalk.vim` and recorded here rather than vendored,
//! because that file is one person's editor configuration rather than a
//! dependency of this crate.
//!
//! The scheme's groups are the ones nvim's tree-sitter queries settle on, not
//! the vim grammar's. Two differences matter: regex bodies resolve to special
//! (cyan `#49c0b6`) rather than the scheme's `Regex` violet, and the violet
//! `#364ded` lands on TypeScript's optional and template-interpolation marks.
//! TypeScript also maps its boolean and null words to Keyword, while TSX and
//! JavaScript keep them at Boolean/Constant and Special. Paper gets the same
//! hues with their luminance brought down until each reads.

use std::sync::OnceLock;

use syntect::highlighting::{Color, FontStyle};

/// A semantic token group as the author's editor colours it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    /// A control or storage word, weighted italic.
    Keyword,
    /// A literal string, delimiters included.
    String,
    /// A call or declaration: a function, method, macro, or JSX tag.
    Function,
    /// A name the code introduces or reads: variables, fields, attributes.
    Variable,
    /// A comment, including the marker that opens it.
    Comment,
    /// Punctuation and operators.
    Delimiter,
    /// A type, primitive, builtin or constant-name special.
    Type,
    /// A number or a boolean literal.
    Constant,
    /// A regular expression body, cyan in the tree-sitter captures.
    Regex,
    /// The scheme's violet, spent on TypeScript's special punctuation.
    Special,
    /// An annotation or decorator, grey in the tree-sitter captures.
    PreProc,
    /// Anything the grammar flags as wrong.
    Error,
    /// A section name in a document, and a syntax's own headings.
    Title,
    /// The prose tone: a token the scheme has no opinion about.
    Normal,
}

impl Group {
    pub(crate) const ALL: [Group; 14] = [
        Group::Keyword,
        Group::String,
        Group::Function,
        Group::Variable,
        Group::Comment,
        Group::Delimiter,
        Group::Type,
        Group::Constant,
        Group::Regex,
        Group::Special,
        Group::PreProc,
        Group::Error,
        Group::Title,
        Group::Normal,
    ];

    fn hex(self) -> u32 {
        match self {
            Group::Keyword => 0xda_0c_aa,
            Group::String => 0xe8_21_2f,
            Group::Function => 0x02_a7_ff,
            Group::Variable => 0x82_cb_4d,
            Group::Comment => 0x41_b6_45,
            Group::Delimiter => 0xdd_dd_dd,
            Group::Type => 0x49_c0_b6,
            Group::Constant => 0x72_64_ce,
            Group::Regex => 0x49_c0_b6,
            Group::Special => 0x36_4d_ed,
            Group::PreProc => 0x75_75_75,
            Group::Error => 0xff_50_50,
            Group::Title => 0x70_b9_50,
            Group::Normal => 0xe8_e8_e8,
        }
    }

    pub(crate) fn font_style(self) -> FontStyle {
        match self {
            Group::Keyword => FontStyle::ITALIC,
            _ => FontStyle::empty(),
        }
    }
}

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

/// A group's hue for a frame, adjusted when the frame is paper.
///
/// The scheme is an editor's, and an editor's scheme is a dark one: run as-is on
/// paper, its prose tone (`#e8e8e8`) is a near-white word on a near-white page,
/// which is not dim prose but absent prose. Paper gets the same hues with their
/// luminance brought down until each reads, so a block is one scheme seen against
/// two backgrounds rather than two schemes.
pub(crate) fn color(group: Group, paper: bool) -> Color {
    if paper {
        on_paper(group)
    } else {
        rgb(group.hex())
    }
}

/// The same hue, dark enough to read on paper.
///
/// Luminance is linear in the linear-light channels, so scaling all three by one
/// factor moves the colour's luminance without moving its hue. A colour that
/// already reads is left exactly as it is.
fn on_paper(group: Group) -> Color {
    static CACHE: OnceLock<[Color; 14]> = OnceLock::new();
    let colors = CACHE.get_or_init(|| {
        Group::ALL.map(|group| {
            let color = rgb(group.hex());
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
        })
    });
    let index = Group::ALL
        .iter()
        .position(|candidate| *candidate == group)
        .expect("every group has a cached paper color");
    colors[index]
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
    use super::{Group, PAPER, color, luminance};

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
        for group in Group::ALL {
            let foreground = color(group, true);
            assert!(
                contrast(foreground, PAPER) >= FLOOR,
                "{group:?} holds {:.2}:1",
                contrast(foreground, PAPER)
            );
        }
    }

    /// The dark scheme is the editor's own and is not adjusted: this is a second
    /// view of one scheme, not a second scheme. Paper is the adjusted one, and its
    /// prose tone is ink rather than a near-white.
    #[test]
    fn the_dark_theme_keeps_the_editors_hues() {
        let prose = color(Group::Normal, false);
        assert_eq!((prose.r, prose.g, prose.b), (0xe8, 0xe8, 0xe8));
        let on_paper = color(Group::Normal, true);
        assert!(
            luminance(on_paper) < luminance(PAPER),
            "paper's prose is darker than the page it is drawn on"
        );
    }
}
