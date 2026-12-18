//! The title a listing shows for a session.
//!
//! A session's title is the first line of its first message until a person names
//! it. Both end up the same shape, so a listing never has to know which it is
//! showing: one line, no longer than [`TITLE_CHARS`].

use std::fmt;

/// The longest title a listing shows, in characters.
pub(crate) const TITLE_CHARS: usize = 60;

/// Why a name cannot become a session's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameRefusal {
    /// Nothing is left of it once the spaces around it are gone.
    Empty,
    /// It holds a control character, which is a line break or an escape rather
    /// than a name: a listing prints one title to a line.
    Control,
}

impl fmt::Display for NameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a name needs at least one character besides spaces"),
            Self::Control => {
                f.write_str("a name cannot hold a control character, such as a line break")
            }
        }
    }
}

/// A line of text cut to the length a title is shown at.
pub(crate) fn shorten(line: &str) -> String {
    if line.chars().count() <= TITLE_CHARS {
        return line.to_owned();
    }
    // An ellipsis says the text goes on; a bare cut looks like a short title.
    let mut title: String = line.chars().take(TITLE_CHARS - 1).collect();
    title.push('…');
    title
}

/// A name a person typed, as a listing will show it.
///
/// It is trimmed and cut like a title taken from a message is, and not refused
/// for being long: the person chose a name, and the listing has to fit it. What
/// is refused is a name that is nothing, or that is not one line.
pub(crate) fn chosen_title(name: &str) -> Result<String, NameRefusal> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameRefusal::Empty);
    }
    if name.chars().any(char::is_control) {
        return Err(NameRefusal::Control);
    }
    Ok(shorten(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_trimmed() {
        assert_eq!(
            chosen_title("  fix the parser \n").as_deref(),
            Ok("fix the parser")
        );
    }

    #[test]
    fn a_name_of_nothing_is_refused() {
        assert_eq!(chosen_title(""), Err(NameRefusal::Empty));
        assert_eq!(chosen_title(" \t\n "), Err(NameRefusal::Empty));
    }

    #[test]
    fn a_name_with_a_control_character_inside_is_refused() {
        for name in [
            "two\nlines",
            "bell\u{7}",
            "esc\u{1b}[31m",
            "tab\there",
            "del\u{7f}",
        ] {
            assert_eq!(chosen_title(name), Err(NameRefusal::Control), "{name:?}");
        }
    }

    #[test]
    fn a_name_of_exactly_the_limit_is_kept_whole() {
        let name = "x".repeat(TITLE_CHARS);
        assert_eq!(chosen_title(&name), Ok(name));
    }

    #[test]
    fn a_longer_name_is_cut_with_an_ellipsis_at_the_limit() {
        let title = chosen_title(&"x".repeat(TITLE_CHARS + 1)).expect("a title");
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.ends_with('…'), "{title}");
    }

    #[test]
    fn the_limit_counts_characters_not_bytes() {
        let name = "é".repeat(TITLE_CHARS);
        assert_eq!(chosen_title(&name).as_deref(), Ok(name.as_str()));
    }

    #[test]
    fn a_refusal_says_what_to_change() {
        assert!(NameRefusal::Empty.to_string().contains("at least one"));
        assert!(NameRefusal::Control.to_string().contains("line break"));
    }
}
