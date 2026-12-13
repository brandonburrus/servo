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

/// The theme, built once.
pub(crate) fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(build)
}

fn build() -> Theme {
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
    theme.settings.foreground = Some(rgb(NORMAL));
    for (selector, hex, font_style) in items {
        let scope = ScopeSelectors::from_str(selector).expect("a selector in this table parses");
        theme.scopes.push(ThemeItem {
            scope,
            style: StyleModifier {
                foreground: Some(rgb(hex)),
                background: None,
                font_style: Some(font_style),
            },
        });
    }
    theme
}

fn rgb(hex: u32) -> Color {
    Color {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
        a: 0xff,
    }
}
