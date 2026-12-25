//! The error shape every config problem uses.
//!
//! One rule: a person reading this on a terminal knows what to change. That means
//! naming the source (a file path, an environment variable, a flag), the key path,
//! and the fix, in two lines.

use std::fmt;
use std::path::Path;

use crate::trust::ProjectRoot;

/// A configuration problem, rendered as `error:` over a `hint:`.
///
/// The pieces are kept separate rather than pre-formatted so a caller can point at
/// the key that failed without re-parsing a string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    source: Option<String>,
    problem: String,
    hint: String,
    /// Boxed, so every `Result` that carries this error stays small.
    trust_gate: Option<Box<ProjectTrustGate>>,
}

/// The gated keys under which a project has Servo start a program, each as the names it is
/// found under from the top of a file.
const STARTS_PROGRAMS: [[&str; 2]; 2] = [["hooks", "handlers"], ["mcp", "servers"]];

/// The most keys a sentence names before it counts the rest.
const NAMED_KEYS: usize = 8;

/// The most characters of one key's name.
const NAME_CHARS: usize = 64;

/// The longest list of keys that is taken in at a glance, and so is left as it is.
const SHORT_LIST: usize = 80;

/// The untrusted project config that stopped a load, or that a
/// `SkipUntrusted` load skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTrustGate {
    root: ProjectRoot,
    /// The gated keys, written with dots.
    keys: Vec<String>,
    /// The same keys, name by name. A name can hold a dot, so what a key is can only be
    /// told from these.
    paths: Vec<Vec<String>>,
    why: Option<String>,
}

impl ProjectTrustGate {
    /// A refusal or skip for `root` covering the configured gated `keys`.
    pub fn new(root: ProjectRoot, keys: Vec<String>) -> Self {
        let names = |key: &String| key.split('.').map(str::to_owned).collect();
        Self {
            root,
            paths: keys.iter().map(names).collect(),
            keys,
            why: None,
        }
    }

    /// [`new`](Self::new) for keys still held name by name.
    pub(crate) fn from_paths(root: ProjectRoot, paths: Vec<Vec<String>>) -> Self {
        Self {
            root,
            keys: paths.iter().map(|path| path.join(".")).collect(),
            paths,
            why: None,
        }
    }

    /// Add the keys of `other` that this gate does not have.
    pub fn add(&mut self, other: &Self) {
        for (path, key) in other.paths.iter().zip(&other.keys) {
            if !self.paths.contains(path) {
                self.paths.push(path.clone());
                self.keys.push(key.clone());
            }
        }
    }

    /// The same gate, saying why a worktree of a trusted checkout is not trusted.
    #[must_use]
    pub fn because(mut self, why: Option<&str>) -> Self {
        self.why = why.map(str::to_owned);
        self
    }

    /// Why a worktree of a trusted checkout is not trusted, when that is the case.
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    /// The canonical project root the decision applies to.
    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    /// The gated key paths in document order.
    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    /// The gated keys as a sentence shown to a person names them.
    ///
    /// The names are the repository's own. Each is cut at the first character no
    /// identifier has, so that it cannot read as a sentence, and at a length. A list
    /// longer than a glance names the keys that start programs first, each once however
    /// many keys lie under it, and only so many names in all, so that nothing else a file
    /// sets keeps those out of view.
    #[must_use]
    pub fn named_keys(&self) -> String {
        let mut names: Vec<String> = self.keys.iter().map(|key| name_of(key)).collect();
        let whole = names.join(", ");
        if names.len() <= NAMED_KEYS && whole.len() <= SHORT_LIST {
            return whole;
        }
        let mut listed: Vec<String> = STARTS_PROGRAMS
            .iter()
            .filter(|program| self.paths.iter().any(|path| lies_under(path, program)))
            .map(|program| program.join("."))
            .collect();
        let mut paths = self.paths.iter();
        names.retain(|_| {
            paths.next().is_some_and(|path| {
                !STARTS_PROGRAMS
                    .iter()
                    .any(|program| lies_under(path, program))
            })
        });
        let room = NAMED_KEYS - listed.len();
        let more = names.len().saturating_sub(room);
        names.truncate(room);
        listed.append(&mut names);
        match more {
            0 => listed.join(", "),
            more => format!("{}, and {more} more", listed.join(", ")),
        }
    }
}

/// Whether `path` is `key` or lies under it, name by name.
fn lies_under(path: &[String], key: &[&str; 2]) -> bool {
    path.get(..key.len()).is_some_and(|head| head == &key[..])
}

/// `key` as a name: each of its parts up to the first character no identifier has.
fn name_of(key: &str) -> String {
    let parts: Vec<String> = key.split('.').map(|part| cut(part, "_-/:@$")).collect();
    capped(parts.join("."))
}

/// `path`, a file of a repository's own, as names: each of its parts as far as a name
/// goes, so that nothing a repository calls a folder reads as words said to a person.
pub(crate) fn path_name(path: &str) -> String {
    let parts: Vec<String> = path
        .split('/')
        .map(|part| capped(cut(part, "._-:@$")))
        .collect();
    parts.join("/")
}

/// `part` up to the first character that is no letter, digit, or one of `others`.
fn cut(part: &str, others: &str) -> String {
    let in_a_name = |c: char| c.is_ascii_alphanumeric() || others.contains(c);
    match part.find(|c| !in_a_name(c)) {
        Some(end) => format!("{}\u{2026}", &part[..end]),
        None => part.to_owned(),
    }
}

/// `name`, no longer than one name may be.
fn capped(name: String) -> String {
    if name.chars().count() <= NAME_CHARS {
        return name;
    }
    name.chars()
        .take(NAME_CHARS - 1)
        .chain(['\u{2026}'])
        .collect()
}

impl ConfigError {
    /// A problem in a file, named by its path.
    pub fn file(path: &Path, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(path.display().to_string()),
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A problem with an environment variable, named as `$NAME`.
    pub fn env(name: &str, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(format!("${name}")),
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A problem with a command-line flag, named as `--flag`.
    pub fn flag(flag: &str, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(format!("--{flag}")),
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A problem with no single source, such as a required key nothing set.
    pub fn global(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: None,
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A project config that needs explicit trust before it can be loaded.
    pub fn trust_required(gate: ProjectTrustGate) -> Self {
        let listed = gate.named_keys();
        let why = gate
            .why()
            .map_or_else(String::new, |why| format!(" ({why})"));
        Self {
            source: None,
            problem: format!(
                "project {} is not trusted{why}, and its config sets {listed}",
                gate.root()
            ),
            hint: format!(
                "run servo trust grant in {} to trust this project's config",
                gate.root()
            ),
            trust_gate: Some(Box::new(gate)),
        }
    }

    /// The typed trust refusal, when this error is one.
    pub fn trust_gate(&self) -> Option<&ProjectTrustGate> {
        self.trust_gate.as_deref()
    }

    /// Whatever the message points the reader at, if anything.
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// What is wrong, without the `error:` prefix.
    pub fn problem(&self) -> &str {
        &self.problem
    }

    /// The suggested fix.
    pub fn hint(&self) -> &str {
        &self.hint
    }

    /// Attach a source to an error that was built without one.
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Error: ")?;
        if let Some(source) = &self.source {
            write!(f, "{source} ")?;
        }
        writeln!(f, "{}", self.problem)?;
        write!(f, "Hint: {}", self.hint)
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests;
