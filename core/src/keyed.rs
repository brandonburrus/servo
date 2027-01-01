//! What of a message came from the owner's keyboard, or from Servo's own voice input.
//!
//! The log keeps it so that a plugin can tell the owner's words from text that they only
//! handed on. A sender says which bytes those are, and nothing here ever adds one.

use std::ops::Range;

use servo_agent_plugin_sdk::Input;

/// What was typed by hand of `input`, in `logged`: what its owner typed, as the log keeps it.
pub(crate) fn of(input: &Input, logged: &str) -> Vec<Range<usize>> {
    if input.from.is_some() {
        return Vec::new();
    }
    let typed = input.typed.as_ref().unwrap_or(&input.text);
    moved(typed, logged, &input.keyed)
}

/// Those of `keyed` that are a part of `text`, each after the one before it.
pub(crate) fn held(text: &str, keyed: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut end = 0;
    let parts = keyed.iter().filter(|range| {
        let fits = range.start >= end && range.start < range.end;
        let fits = fits && text.get((*range).clone()).is_some();
        if fits {
            end = range.end;
        }
        fits
    });
    parts.cloned().collect()
}

/// Where the parts `keyed` of `text` are in `changed`, which is `text` with its secrets taken
/// out. Of a part that held one, the lines without it are found, and the rest is left out.
pub(crate) fn moved(text: &str, changed: &str, keyed: &[Range<usize>]) -> Vec<Range<usize>> {
    let keyed = held(text, keyed);
    if text == changed {
        return keyed;
    }
    let mut from = 0;
    let mut found = Vec::new();
    let mut find = |part: &str| {
        let part = part.trim();
        if part.is_empty() {
            return true;
        }
        let Some(at) = changed[from..].find(part) else {
            return false;
        };
        let start = from + at;
        from = start + part.len();
        found.push(start..from);
        true
    };
    for range in keyed {
        let part = &text[range];
        if !find(part) {
            for line in part.lines() {
                find(line);
            }
        }
    }
    found
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)] // One range of what was typed is meant.
mod tests {
    use super::*;

    fn words<'a>(text: &'a str, keyed: &[Range<usize>]) -> Vec<&'a str> {
        keyed.iter().map(|range| &text[range.clone()]).collect()
    }

    #[test]
    fn a_part_that_does_not_fit_is_dropped() {
        let text = "né tests";
        let kept = held(text, &[0..1, 1..2, 0..3, 2..5, 4..4, 4..9, 9..40]);
        assert_eq!(kept, [0..1, 4..9]);
    }

    #[test]
    fn a_part_is_found_again_behind_a_secret() {
        let text = "key sk-1234 pasted, then use pnpm";
        let changed = "key [redacted] pasted, then use pnpm";
        let keyed = moved(text, changed, &[25..33]);
        assert_eq!(words(changed, &keyed), ["use pnpm"]);
    }

    #[test]
    fn of_a_part_with_a_secret_the_other_lines_stay() {
        let text = "use pnpm\nthe key is sk-1234\nnever push";
        let changed = "use pnpm\nthe key is [redacted]\nnever push";
        let keyed = moved(text, changed, std::slice::from_ref(&(0..text.len())));
        assert_eq!(words(changed, &keyed), ["use pnpm", "never push"]);
    }

    #[test]
    fn text_from_elsewhere_has_none() {
        let mut input = Input::new("use pnpm").with_keyed(vec![0..8]);
        assert_eq!(of(&input, "use pnpm"), [0..8]);
        input.from = Some("issue".to_owned());
        assert!(of(&input, "use pnpm").is_empty());
    }

    #[test]
    fn it_is_counted_in_the_line_that_was_typed() {
        let input = Input::new("the words of a skill")
            .typed_as("/review slowly")
            .with_keyed(vec![0..14]);
        assert_eq!(of(&input, "/review slowly"), [0..14]);
    }
}
