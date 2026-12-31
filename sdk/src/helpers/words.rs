//! Words that a page or a command shows, and words that it is asked with.

use crate::protocol::display_safe;

/// `text` on one line that draws as itself, with at most `most` characters.
#[must_use]
pub fn line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = display_safe(&words.join(" ")).trim().to_owned();
    if line.chars().count() <= most {
        return line;
    }
    let kept = most.saturating_sub(1);
    line.chars().take(kept).chain(['\u{2026}']).collect()
}

/// Whether the arguments `argv` of a model command only ask how it, or one of its
/// subcommands, is used. A word that a command substitution stands for is `None`.
#[must_use]
pub fn asks_help(argv: &[Option<String>]) -> bool {
    let words: Vec<Option<&str>> = argv.iter().map(Option::as_deref).collect();
    matches!(
        words.as_slice(),
        [Some("--help" | "-h")] | [Some(_), Some("--help" | "-h")]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_line_and_no_longer_than_asked() {
        assert_eq!(line(" a\n\tb ", 3), "a b");
        assert_eq!(line("abcd", 3), "ab\u{2026}");
        assert_eq!(line("a\u{202e}b", 9).matches('\u{202e}').count(), 0);
    }

    #[test]
    fn help_is_asked_for_alone_or_after_one_word() {
        let asks = |words: &[Option<&str>]| {
            let words: Vec<_> = words.iter().map(|word| word.map(str::to_owned)).collect();
            asks_help(&words)
        };
        assert!(asks(&[Some("--help")]) && asks(&[Some("save"), Some("-h")]));
        assert!(!asks(&[]) && !asks(&[None, Some("--help")]));
        assert!(!asks(&[Some("save"), Some("x"), Some("--help")]));
    }
}
