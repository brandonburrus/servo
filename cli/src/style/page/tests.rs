use servo_agent_plugin_sdk::palette::{Palette, Theme};

use super::*;
use crate::verbs::{BARE, VERBS};

/// The terminal's sixteen colours, which every theme falls back to.
fn sixteen() -> Ink {
    Ink::of(Palette::new(Theme::dark(), false, false))
}

/// `text` without the escapes that colour it.
fn stripped(text: &str) -> String {
    let mut parts = text.split('\x1b');
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |plain, part| {
        plain + part.split_once('m').map_or("", |(_, text)| text)
    })
}

#[test]
fn headings_are_bold_names_are_accented_and_values_step_back() {
    let page = "Usage: servo x [options]\n\nOptions:\n  -m, --model <model>  Use `it`, or\n\
                \x20                      --none of it\n";
    let expected = "<b>Usage:</> <a>servo</> <a>x</> <d>[options]</>\n\n<b>Options:</>\n  \
                    <a>-m</><d>,</> <a>--model</> <d><model></>  Use <a>it</>, or\n\
                    \x20                      --none of it\n"
        .replace("<b>", BOLD)
        .replace("<a>", "\x1b[36m")
        .replace("<d>", "\x1b[37m")
        .replace("</>", RESET);
    assert_eq!(sixteen().page(page), expected);
}

#[test]
fn a_name_ends_where_its_description_begins() {
    for (row, name) in [
        ("--limit N    List N", "--limit N"),
        ("--older-than <days> Trim the", "--older-than <days> "),
        ("--files turn|now", "--files turn|now"),
        (
            "fork <id> [--at <turn>] [--files turn|now]",
            "fork <id> [--at <turn>] [--files turn|now]",
        ),
    ] {
        assert_eq!(&row[..name_length(row)], name);
    }
}

#[test]
fn a_sentence_that_ends_with_a_colon_is_no_heading() {
    assert!(is_heading("Options:") && is_heading("Sub-commands:"));
    assert!(!is_heading("its key is usually in:") && !is_heading("Load it like this:"));
}

/// Colour adds to a page and changes no word of it.
#[test]
fn every_page_says_the_same_with_colour_as_without() {
    let plain = Ink::of(Palette::none());
    for verb in VERBS.iter().chain([&BARE]) {
        let painted = sixteen().page(verb.help);
        assert_eq!(stripped(&painted), plain.page(verb.help), "{}", verb.name);
    }
}
