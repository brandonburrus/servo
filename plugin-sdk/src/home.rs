//! Paths as a person reads them: `~` in place of their home folder.
//!
//! Text that a program or a model reads keeps whole paths, so whoever prints decides.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The home folder of whoever runs this: `HOME`, or the account's when that is unset or
/// empty.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| !home.as_os_str().is_empty())
}

/// `path` with `~` in place of `home`, when it is `home` or something below it.
#[must_use]
pub fn shown_path(path: &Path, home: Option<&Path>) -> String {
    let home = home.filter(|home| home.parent().is_some());
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// `text` with `~` wherever it names the folder `home` or something in it.
#[must_use]
pub fn tilde<'a>(text: &'a str, home: &str) -> Cow<'a, str> {
    rewritten(text, home, |_| false)
}

/// What Servo says to a person, with `~` wherever it names their home folder.
///
/// A path that a shell would not read with `~` stays whole, because the text may be a
/// command to copy: one in quotes, and one that follows a `=` or a `:`.
#[must_use]
pub fn tilde_said(text: &str) -> Cow<'_, str> {
    static HOME: OnceLock<Option<String>> = OnceLock::new();
    let home = HOME.get_or_init(|| home_dir().map(|home| home.display().to_string()));
    match home {
        Some(home) => said(text, home),
        None => Cow::Borrowed(text),
    }
}

fn said<'a>(text: &'a str, home: &str) -> Cow<'a, str> {
    rewritten(text, home, |before| {
        matches!(before, '\'' | '"' | '=' | ':')
    })
}

fn rewritten<'a>(text: &'a str, home: &str, stays: impl Fn(char) -> bool) -> Cow<'a, str> {
    let home = home.trim_end_matches('/');
    if home.is_empty() || !text.contains(home) {
        return Cow::Borrowed(text);
    }
    let in_a_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (at, _) in text.match_indices(home) {
        let before = text[..at].chars().next_back();
        let mut after = text[at + home.len()..].chars();
        let ends = match after.next() {
            // The end of a sentence, and not of a name.
            Some('.') => !after.next().is_some_and(in_a_name),
            next => !next.is_some_and(in_a_name),
        };
        if ends && !before.is_some_and(|c| in_a_name(c) || c == '/' || stays(c)) {
            out.push_str(&text[done..at]);
            out.push('~');
            done = at + home.len();
        }
    }
    out.push_str(&text[done..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests;
