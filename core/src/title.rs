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
mod tests;
