//! Matching a file against a glob such as `migrations/**`.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use regex::{Regex, RegexBuilder};

use super::NAMES_IGNORE_CASE;
use crate::paths::follow_links;
use crate::{Error, Result};

/// Where a path glob starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    /// The root of the checkout.
    Checkout,
    Home,
    Root,
    /// Every place a command can write. A glob that starts with `**` names a
    /// kind of file rather than a place, so moving one out of the project must
    /// not free it.
    Anywhere,
    /// One path as it is, whatever characters it holds.
    Literal,
}

/// A glob that names files.
///
/// `*` stays within one path part and `**` crosses them. A relative glob starts
/// at the root of the checkout and `~/` at the home directory. One whose last
/// part has no wildcard also covers what is under it, so `secrets` guards the
/// folder's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathGlob {
    text: String,
    base: Base,
    /// The parts after the base, none of them empty, `.`, or `..`.
    parts: Vec<String>,
}

/// The folders a glob is read against.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct PathPlaces<'a> {
    /// The root of the checkout the command runs in.
    pub checkout: &'a Path,
    pub home: Option<&'a Path>,
    /// Every other folder the command can write under.
    pub writable: &'a [PathBuf],
}

impl<'a> PathPlaces<'a> {
    #[must_use]
    pub fn new(checkout: &'a Path, home: Option<&'a Path>, writable: &'a [PathBuf]) -> Self {
        Self {
            checkout,
            home,
            writable,
        }
    }
}

/// A glob read against real folders.
///
/// Its [`sources`](Self::sources) are regular expressions over an absolute path,
/// written in the subset the macOS sandbox shares with the `regex` crate, so the
/// check before a command and the sandbox around it cannot disagree.
#[derive(Clone, Debug)]
pub struct PathMatcher {
    sources: Vec<String>,
    compiled: Vec<Regex>,
    starts: Vec<PathBuf>,
    links: Vec<PathBuf>,
}

impl PathGlob {
    /// Read a glob. It must name something, without `..`.
    pub fn parse(text: &str) -> Result<Self> {
        let invalid = |problem: &str| Err(Error::Invalid(problem.to_owned()));
        if text.trim().is_empty() {
            return invalid("a file glob cannot be empty");
        }
        if text.chars().any(char::is_control) {
            return invalid("a file glob is one line of plain text");
        }
        let (base, rest) = if text == "~" {
            (Base::Home, "")
        } else if let Some(rest) = text.strip_prefix("~/") {
            (Base::Home, rest)
        } else if text.starts_with('~') {
            return invalid("a file glob reaches only this user's home, as ~/");
        } else if let Some(rest) = text.strip_prefix('/') {
            (Base::Root, rest)
        } else if text == "**" || text.starts_with("**/") {
            (Base::Anywhere, text)
        } else {
            (Base::Checkout, text)
        };
        let parts: Vec<String> = rest
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_owned)
            .collect();
        if parts.iter().any(|part| part == "..") {
            return invalid("a file glob cannot hold ..");
        }
        if parts.iter().any(|part| part.contains("**") && part != "**") {
            return invalid("** stands alone between slashes, as in src/**/*.sql");
        }
        Ok(Self {
            text: text.to_owned(),
            base,
            parts,
        })
    }

    /// The path itself and everything under it, with nothing in it read as a
    /// wildcard. `path` is absolute.
    #[must_use]
    pub fn literal(path: &Path) -> Self {
        Self {
            text: path.display().to_string(),
            base: Base::Literal,
            parts: path
                .components()
                .filter_map(|part| match part {
                    Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect(),
        }
    }

    /// The glob as it was written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Read the glob against real folders, following links in the part of it
    /// that names one, because the sandbox sees only where a link leads.
    pub fn resolve(&self, places: &PathPlaces<'_>) -> Result<PathMatcher> {
        let fixed = self.fixed();
        let bases: Vec<PathBuf> = match self.base {
            Base::Root | Base::Literal => vec![PathBuf::from("/")],
            Base::Checkout => vec![places.checkout.to_path_buf()],
            Base::Home => vec![
                places
                    .home
                    .ok_or_else(|| Error::Invalid(format!("{} needs a home directory", self.text)))?
                    .to_path_buf(),
            ],
            Base::Anywhere => std::iter::once(places.checkout.to_path_buf())
                .chain(places.writable.iter().cloned())
                .collect(),
        };
        let mut starts = Vec::new();
        let mut links = Vec::new();
        for mut start in bases {
            start.extend(&self.parts[..fixed]);
            let (real, followed) = follow_links(&start);
            links.extend(followed);
            for start in [real, start] {
                if !starts.contains(&start) {
                    starts.push(start);
                }
            }
        }
        let rest = self.rest(&self.parts[fixed..]);
        let mut sources = Vec::with_capacity(starts.len());
        for start in &starts {
            let Some(text) = start.to_str() else {
                return Err(Error::Invalid(format!(
                    "{} is under a folder whose name is not text",
                    self.text
                )));
            };
            sources.push(format!("^{}{rest}$", spelled(text.trim_end_matches('/'))));
        }
        let compiled = sources
            .iter()
            .map(|source| {
                RegexBuilder::new(source)
                    // A file name may hold a line break.
                    .dot_matches_new_line(true)
                    .build()
                    .map_err(|_| Error::Invalid(format!("{} is too long a glob", self.text)))
            })
            .collect::<Result<_>>()?;
        Ok(PathMatcher {
            sources,
            compiled,
            starts,
            links,
        })
    }

    /// A glob for each level of folders between the named start and the files.
    /// One left where it is but renamed, or moved elsewhere, would take its files
    /// to a name this does not match.
    ///
    /// `contained` leaves out the folders a leading `**` stands for, which would be
    /// every folder there is. It is right when nothing can be moved out of reach
    /// of the glob.
    #[must_use]
    pub fn folders_below(&self, contained: bool) -> Vec<Self> {
        let first = self.fixed();
        let base = match self.base {
            Base::Checkout => "./",
            Base::Home => "~/",
            Base::Root | Base::Literal => "/",
            Base::Anywhere => "",
        };
        (first + 1..self.parts.len())
            .filter(|end| !contained || self.parts[first..*end].iter().any(|part| part != "**"))
            .map(|end| Self {
                text: format!("{base}{}", self.parts[..end].join("/")),
                base: self.base,
                parts: self.parts[..end].to_vec(),
            })
            .collect()
    }

    /// How many parts come before the first wildcard.
    fn fixed(&self) -> usize {
        let wild = |part: &&String| self.base != Base::Literal && part.contains('*');
        self.parts.iter().take_while(|part| !wild(part)).count()
    }

    /// The expression for the parts from the first wildcard on, each led by its
    /// slash.
    fn rest(&self, parts: &[String]) -> String {
        let mut out = String::new();
        for (index, part) in parts.iter().enumerate() {
            let last = index + 1 == parts.len();
            match part.as_str() {
                "**" if last => out.push_str("/.*"),
                "**" => out.push_str("(/.*)?"),
                part => {
                    out.push('/');
                    for (index, text) in part.split('*').enumerate() {
                        if index > 0 {
                            out.push_str("[^/]*");
                        }
                        out.push_str(&spelled(text));
                    }
                }
            }
        }
        if parts.last().is_none_or(|part| !part.contains('*')) {
            out.push_str("(/.*)?");
        }
        out
    }
}

impl fmt::Display for PathGlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl PathMatcher {
    /// One anchored expression for each folder the glob starts from.
    #[must_use]
    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    /// The named part before the first wildcard, for each folder the glob
    /// starts from. Moving one of these, or a folder above it, would take the
    /// files out from under the rule.
    #[must_use]
    pub fn starts(&self) -> &[PathBuf] {
        &self.starts
    }

    /// Every link on the way to those folders. One that is made to lead elsewhere
    /// takes the files out from under the rule as well.
    #[must_use]
    pub fn links(&self) -> &[PathBuf] {
        &self.links
    }

    /// Whether the glob names `path`, which is absolute and has no `..`.
    #[must_use]
    pub fn is_match(&self, path: &Path) -> bool {
        path.to_str()
            .is_some_and(|path| self.compiled.iter().any(|regex| regex.is_match(path)))
    }
}

/// `text` as an expression that matches it and nothing else, apart from case
/// where names ignore it.
fn spelled(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            letter if NAMES_IGNORE_CASE && letter.is_ascii_alphabetic() => {
                out.push('[');
                out.push(letter.to_ascii_lowercase());
                out.push(letter.to_ascii_uppercase());
                out.push(']');
            }
            '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\' => {
                out.push('\\');
                out.push(character);
            }
            other => out.push(other),
        }
    }
    out
}
