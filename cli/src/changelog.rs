//! The changelog this build was compiled with.
//!
//! The whole of the root `CHANGELOG.md` ships inside the binary, so `/changelog`
//! answers offline and for every release. `cli/CHANGELOG.md` is a link to it, which
//! `cargo package` follows, so a published crate carries a copy of its own.

const CHANGELOG: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/CHANGELOG.md"));

/// The notes of every release up to this build, as Markdown, the newest first.
///
/// What is not released yet is in no version anybody runs, so it is left out.
pub(crate) fn installed() -> &'static str {
    let mut at = 0;
    for line in CHANGELOG.split_inclusive('\n') {
        let released = line
            .strip_prefix("## [")
            .is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit()));
        if released {
            return &CHANGELOG[at..];
        }
        at += line.len();
    }
    ""
}

#[cfg(test)]
mod tests;
