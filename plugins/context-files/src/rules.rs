//! Rule files: Cursor-style `*.mdc`, Copilot-style `*.instructions.md`, and the `*.md` of
//! Claude Code.
//!
//! All are markdown with a small front matter block deciding when the rule
//! applies. The front matter is a handful of `key: value` lines, so it is read by
//! hand rather than by pulling in a YAML parser for three keys.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use globset::{Glob, GlobBuilder, GlobMatcher};

use crate::files;
use crate::gate::Gate;

/// Directory entries one rule directory may contribute before the walk stops.
const WALK_LIMIT: usize = 5_000;
/// How much of one rule file is read. Front matter and the part of the body that
/// can ever be shown fit well inside it, and a huge file costs no more than this.
const RULE_READ_LIMIT: usize = 64 * 1024;

/// Which editor's convention a directory of rules follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `*.mdc` with `description`, `globs`, and `alwaysApply`.
    Cursor,
    /// `*.instructions.md` with `applyTo`.
    Copilot,
    /// `*.md` with `paths`. One without it always applies.
    Claude,
}

impl Kind {
    fn owns(self, name: &str) -> bool {
        match self {
            Self::Cursor => name.ends_with(".mdc"),
            Self::Copilot => name.ends_with(".instructions.md"),
            Self::Claude => name.ends_with(".md"),
        }
    }
}

/// When a rule applies.
#[derive(Clone, Debug)]
pub(crate) enum Mode {
    /// In the prompt, always.
    Always,
    /// Attached to command output when a command names a matching path.
    Glob(Vec<GlobMatcher>),
    /// Listed with its description; the model reads it when it is relevant.
    Described(String),
    /// Listed by path only.
    Manual,
}

#[derive(Clone, Debug)]
pub(crate) struct Rule {
    /// Relative to the workspace root, `/`-separated.
    pub(crate) path: String,
    pub(crate) mode: Mode,
    /// The start of the body, within [`RULE_READ_LIMIT`].
    pub(crate) body: String,
    /// How long the whole body is, so a cut one can say so.
    pub(crate) body_total: u64,
    /// How many lines the whole body has, for the same reason.
    pub(crate) body_lines: u64,
}

impl Rule {
    /// Whether a glob rule covers `relative`, a workspace-relative path.
    pub(crate) fn matches(&self, relative: &str) -> bool {
        match &self.mode {
            Mode::Glob(globs) => globs.iter().any(|glob| glob.is_match(relative)),
            _ => false,
        }
    }
}

/// A rule file that could not be used, and why.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) path: String,
    pub(crate) reason: String,
}

/// Every rule under `dirs` (relative to `root`), sorted by path.
///
/// A directory that does not exist contributes nothing: a repository with no
/// rules is the usual case, not a mistake. A file that cannot be parsed is
/// reported instead of failing the load, so one bad rule cannot hide the others.
pub(crate) fn load(gate: &Gate<'_>, dirs: &[String], kind: Kind) -> (Vec<Rule>, Vec<Problem>) {
    let root = gate.root;
    let mut found = Vec::new();
    for dir in dirs {
        walk(root, &root.join(dir), kind, &mut found);
    }
    found.sort();
    found.dedup();
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    for target in gate.own(found) {
        let path = target
            .path
            .strip_prefix(root)
            .unwrap_or(&target.path)
            .to_string_lossy()
            .replace('\\', "/");
        let read = gate
            .open(&target)
            .and_then(|file| files::read_prefix(file, RULE_READ_LIMIT));
        match read {
            None => problems.push(Problem {
                path,
                reason: "not readable text".to_owned(),
            }),
            Some((text, total, lines)) => match parse(&text, kind) {
                Ok((mode, body, front)) => {
                    // Of a file that was read whole, what is shown is the body alone, without
                    // the blank lines around it.
                    let (body_total, body_lines) = if total == text.len() as u64 {
                        (body.len() as u64, files::lines_of(body.as_bytes()))
                    } else {
                        let front_lines = files::lines_of(&text.as_bytes()[..front]);
                        (total - front as u64, lines.saturating_sub(front_lines))
                    };
                    rules.push(Rule {
                        path,
                        mode,
                        body,
                        body_total,
                        body_lines,
                    });
                }
                Err(reason) => problems.push(Problem { path, reason }),
            },
        }
    }
    (rules, problems)
}

/// `rules` with one of each text that two tools have a rule for.
///
/// One that always applies wins over the others, since the text is in the prompt then. The
/// first of those that are for some files gets the patterns of the rest.
pub(crate) fn without_copies(rules: Vec<Rule>) -> Vec<Rule> {
    // Of a longer one, only a part was read that can be the same.
    let is_whole = |rule: &Rule| rule.body_total <= RULE_READ_LIMIT as u64;
    let always: HashSet<String> = rules
        .iter()
        .filter(|rule| matches!(rule.mode, Mode::Always) && is_whole(rule))
        .map(|rule| rule.body.clone())
        .collect();
    let mut kept: Vec<Rule> = Vec::new();
    let mut first: HashMap<(bool, String), usize> = HashMap::new();
    for rule in rules {
        let is_always = matches!(rule.mode, Mode::Always);
        let can_be_one = is_always || matches!(rule.mode, Mode::Glob(_));
        if !can_be_one || !is_whole(&rule) {
            kept.push(rule);
            continue;
        }
        if !is_always && always.contains(&rule.body) {
            continue;
        }
        match first.entry((is_always, rule.body.clone())) {
            Entry::Vacant(place) => {
                place.insert(kept.len());
                kept.push(rule);
            }
            Entry::Occupied(place) => {
                if let (Mode::Glob(all), Mode::Glob(more)) =
                    (&mut kept[*place.get()].mode, rule.mode)
                {
                    all.extend(more);
                }
            }
        }
    }
    kept
}

/// Rule files under `dir`, unless a link sends that outside `root`.
fn walk(root: &Path, dir: &Path, kind: Kind, out: &mut Vec<std::path::PathBuf>) {
    if !files::contained(root, dir) {
        return;
    }
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > WALK_LIMIT {
                return;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
            } else if kind.owns(&entry.file_name().to_string_lossy()) && path.is_file() {
                out.push(path);
            }
        }
    }
}

/// A rule's mode and body from its text.
fn parse(text: &str, kind: Kind) -> Result<(Mode, String, usize), String> {
    let (fields, body) = front_matter(text)?;
    let front = text.len() - body.len();
    let body = body.trim().to_owned();
    let mode = match kind {
        Kind::Cursor => cursor_mode(&fields)?,
        Kind::Copilot => copilot_mode(&fields)?,
        Kind::Claude => claude_mode(&fields)?,
    };
    Ok((mode, body, front))
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_parse(text: &str, copilot: bool) -> Result<(String, String, usize), String> {
    let kind = if copilot { Kind::Copilot } else { Kind::Cursor };
    let (mode, body, front) = parse(text, kind)?;
    Ok((format!("{mode:?}"), body, front))
}

fn cursor_mode(fields: &BTreeMap<String, Vec<String>>) -> Result<Mode, String> {
    let always = fields
        .get("alwaysApply")
        .and_then(|values| values.first())
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    if always {
        return Ok(Mode::Always);
    }
    let globs = patterns(fields.get("globs"));
    if !globs.is_empty() {
        return Ok(Mode::Glob(compile(&globs)?));
    }
    let description = fields
        .get("description")
        .and_then(|values| values.first())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    Ok(match description {
        Some(description) => Mode::Described(description.to_owned()),
        None => Mode::Manual,
    })
}

fn copilot_mode(fields: &BTreeMap<String, Vec<String>>) -> Result<Mode, String> {
    let apply = patterns(fields.get("applyTo"));
    if apply.is_empty() {
        return Ok(Mode::Manual);
    }
    if apply
        .iter()
        .any(|pattern| matches!(pattern.as_str(), "*" | "**" | "**/*"))
    {
        return Ok(Mode::Always);
    }
    Ok(Mode::Glob(compile(&apply)?))
}

fn claude_mode(fields: &BTreeMap<String, Vec<String>>) -> Result<Mode, String> {
    let paths = patterns(fields.get("paths"));
    if paths.is_empty() {
        return Ok(Mode::Always);
    }
    Ok(Mode::Glob(compile(&paths)?))
}

/// Patterns from a value that is a list, a comma-separated string, or both.
pub(crate) fn patterns(values: Option<&Vec<String>>) -> Vec<String> {
    values
        .into_iter()
        .flatten()
        .flat_map(|value| split_commas(value))
        .filter(|pattern| !pattern.is_empty())
        .collect()
}

/// Split on commas outside `{...}`, so `**/*.{ts,tsx}` stays one pattern.
fn split_commas(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in value.chars() {
        match ch {
            '{' => {
                depth += 1;
                current.push(ch);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth == 0 => parts.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    parts.push(current);
    parts
        .into_iter()
        .map(|part| unquote(part.trim()).to_owned())
        .collect()
}

/// Compile patterns the way the editors read them: `*` stays inside one path
/// segment, and a pattern with no `/` matches at any depth (`*.tsx` is `**/*.tsx`). One that
/// starts with a `/` starts at the root.
fn compile(patterns: &[String]) -> Result<Vec<GlobMatcher>, String> {
    patterns
        .iter()
        .map(|pattern| {
            let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
            let anchored = if let Some(from_root) = pattern.strip_prefix('/') {
                from_root.to_owned()
            } else if pattern.contains('/') {
                pattern.to_owned()
            } else {
                format!("**/{pattern}")
            };
            GlobBuilder::new(&anchored)
                .literal_separator(true)
                .build()
                .map(|glob: Glob| glob.compile_matcher())
                .map_err(|error| format!("bad pattern {pattern}: {error}"))
        })
        .collect()
}

/// Split `---` delimited front matter from the body.
///
/// No front matter is not an error: a rule with none is a manual rule. An opening
/// fence with no closing one is, because the rule's whole text would otherwise be
/// read as configuration. Values may be plain, quoted, or bracketed lists, may end
/// in a `# comment`, and a `|` or `>` block takes the indented lines under it.
pub(crate) fn front_matter(text: &str) -> Result<(BTreeMap<String, Vec<String>>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut first = text.split_inclusive('\n');
    if first.next().is_none_or(|line| line.trim_end() != "---") {
        return Ok((BTreeMap::new(), text));
    }
    let rest: Vec<&str> = first.collect();
    let mut consumed = text.len() - rest.iter().map(|line| line.len()).sum::<usize>();
    let mut fields: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut last: Option<String> = None;
    let mut at = 0;
    while at < rest.len() {
        let line = rest[at];
        at += 1;
        consumed += line.len();
        if line.trim_end() == "---" {
            return Ok((fields, &text[consumed..]));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            match &last {
                Some(key) => fields
                    .entry(key.clone())
                    .or_default()
                    .push(unquote(strip_comment(item.trim())).to_owned()),
                None => return Err("a list item before any key in the front matter".to_owned()),
            }
        } else if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim().to_owned();
            let value = strip_comment(value.trim());
            let values = if value.starts_with(['|', '>']) {
                let mut parts = Vec::new();
                while at < rest.len()
                    && (rest[at].starts_with([' ', '\t']) || rest[at].trim().is_empty())
                {
                    parts.push(rest[at].trim().to_owned());
                    consumed += rest[at].len();
                    at += 1;
                }
                let joined = parts.join(if value.starts_with('>') { " " } else { "\n" });
                vec![joined.trim().to_owned()]
            } else if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                split_commas(inner)
            } else if value.is_empty() {
                Vec::new()
            } else {
                vec![unquote(value).to_owned()]
            };
            fields.insert(key.clone(), values);
            last = Some(key);
        } else {
            return Err(format!("cannot read front matter line {trimmed}"));
        }
    }
    Err("the front matter is never closed with ---".to_owned())
}

/// `value` without a trailing `# comment`. A `#` only starts one after whitespace
/// and outside quotes, so `"a#b"` and `a#b` keep theirs.
fn strip_comment(value: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut after_space = true;
    for (at, ch) in value.char_indices() {
        match quote {
            Some(open) => {
                if ch == open {
                    quote = None;
                }
            }
            None if (ch == '"' || ch == '\'') && after_space => quote = Some(ch),
            None if ch == '#' && after_space => return value[..at].trim_end(),
            None => {}
        }
        after_space = ch.is_whitespace();
    }
    value
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|v| v.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

#[cfg(test)]
mod tests;
