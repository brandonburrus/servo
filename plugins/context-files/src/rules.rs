//! Rule files: Cursor-style `*.mdc` and Copilot-style `*.instructions.md`.
//!
//! Both are markdown with a small front matter block deciding when the rule
//! applies. The front matter is a handful of `key: value` lines, so it is read by
//! hand rather than by pulling in a YAML parser for three keys.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use globset::{Glob, GlobBuilder, GlobMatcher};

/// Directory entries one rule directory may contribute before the walk stops.
const WALK_LIMIT: usize = 5_000;

/// Which editor's convention a directory of rules follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `*.mdc` with `description`, `globs`, and `alwaysApply`.
    Cursor,
    /// `*.instructions.md` with `applyTo`.
    Copilot,
}

impl Kind {
    fn owns(self, name: &str) -> bool {
        match self {
            Self::Cursor => name.ends_with(".mdc"),
            Self::Copilot => name.ends_with(".instructions.md"),
        }
    }
}

/// When a rule applies.
#[derive(Debug)]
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

#[derive(Debug)]
pub(crate) struct Rule {
    /// Relative to the workspace root, `/`-separated.
    pub(crate) path: String,
    pub(crate) mode: Mode,
    pub(crate) body: String,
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
pub(crate) fn load(root: &Path, dirs: &[String], kind: Kind) -> (Vec<Rule>, Vec<Problem>) {
    let mut files = Vec::new();
    for dir in dirs {
        walk(&root.join(dir), kind, &mut files);
    }
    files.sort();
    files.dedup();
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    for file in files {
        let path = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        match fs::read(&file) {
            Err(error) => problems.push(Problem {
                path,
                reason: error.to_string(),
            }),
            Ok(bytes) => match String::from_utf8(bytes) {
                Err(_) => problems.push(Problem {
                    path,
                    reason: "not valid UTF-8".to_owned(),
                }),
                Ok(text) => match parse(&text, kind) {
                    Ok((mode, body)) => rules.push(Rule { path, mode, body }),
                    Err(reason) => problems.push(Problem { path, reason }),
                },
            },
        }
    }
    (rules, problems)
}

fn walk(dir: &Path, kind: Kind, out: &mut Vec<std::path::PathBuf>) {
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
fn parse(text: &str, kind: Kind) -> Result<(Mode, String), String> {
    let (fields, body) = front_matter(text)?;
    let body = body.trim().to_owned();
    let mode = match kind {
        Kind::Cursor => cursor_mode(&fields)?,
        Kind::Copilot => copilot_mode(&fields)?,
    };
    Ok((mode, body))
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

/// Patterns from a value that is a list, a comma-separated string, or both.
fn patterns(values: Option<&Vec<String>>) -> Vec<String> {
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
/// segment, and a pattern with no `/` matches at any depth (`*.tsx` is `**/*.tsx`).
fn compile(patterns: &[String]) -> Result<Vec<GlobMatcher>, String> {
    patterns
        .iter()
        .map(|pattern| {
            let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
            let anchored = if pattern.contains('/') {
                pattern.to_owned()
            } else {
                format!("**/{pattern}")
            };
            GlobBuilder::new(&anchored)
                .literal_separator(true)
                .build()
                .map(|glob: Glob| glob.compile_matcher())
                .map_err(|error| format!("bad pattern `{pattern}`: {error}"))
        })
        .collect()
}

/// Split `---` delimited front matter from the body.
///
/// No front matter is not an error: a rule with none is a manual rule. An opening
/// fence with no closing one is, because the rule's whole text would otherwise be
/// read as configuration.
fn front_matter(text: &str) -> Result<(BTreeMap<String, Vec<String>>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let opens = lines.next().is_some_and(|line| line.trim_end() == "---");
    if !opens {
        return Ok((BTreeMap::new(), text));
    }
    let mut fields: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut last: Option<String> = None;
    let mut consumed = text.split_inclusive('\n').next().map_or(0, str::len);
    for line in lines {
        consumed += line.len();
        let trimmed = line.trim();
        if trimmed == "---" {
            return Ok((fields, &text[consumed..]));
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            match &last {
                Some(key) => fields
                    .entry(key.clone())
                    .or_default()
                    .push(unquote(item.trim()).to_owned()),
                None => return Err("a list item before any key in the front matter".to_owned()),
            }
        } else if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim().to_owned();
            let value = value.trim();
            let values =
                if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                    split_commas(inner)
                } else if value.is_empty() {
                    Vec::new()
                } else {
                    vec![unquote(value).to_owned()]
                };
            fields.insert(key.clone(), values);
            last = Some(key);
        } else {
            return Err(format!("cannot read front matter line `{trimmed}`"));
        }
    }
    Err("the front matter is never closed with `---`".to_owned())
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
mod tests {
    use super::*;

    fn cursor(text: &str) -> Result<(Mode, String), String> {
        parse(text, Kind::Cursor)
    }

    fn matches(text: &str, kind: Kind, path: &str) -> bool {
        let (mode, body) = parse(text, kind).unwrap();
        Rule {
            path: "r".to_owned(),
            mode,
            body,
        }
        .matches(path)
    }

    #[test]
    fn always_apply_wins_over_globs_and_description() {
        let (mode, body) =
            cursor("---\nalwaysApply: true\nglobs: *.rs\ndescription: x\n---\nUse tabs.\n")
                .unwrap();
        assert!(matches!(mode, Mode::Always));
        assert_eq!(body, "Use tabs.");
    }

    #[test]
    fn globs_attach_when_not_always() {
        let text = "---\nglobs: src/**/*.tsx\nalwaysApply: false\n---\nbody";
        assert!(matches(text, Kind::Cursor, "src/ui/a.tsx"));
        assert!(!matches(text, Kind::Cursor, "docs/a.tsx"));
    }

    #[test]
    fn a_description_alone_is_listed_not_attached() {
        let (mode, _) =
            cursor("---\ndescription: RPC conventions\nalwaysApply: false\n---\nx").unwrap();
        assert!(matches!(mode, Mode::Described(text) if text == "RPC conventions"));
    }

    #[test]
    fn no_fields_and_no_front_matter_are_manual() {
        assert!(matches!(
            cursor("---\nalwaysApply: false\n---\nx").unwrap().0,
            Mode::Manual
        ));
        let (mode, body) = cursor("just text\n").unwrap();
        assert!(matches!(mode, Mode::Manual));
        assert_eq!(body, "just text");
    }

    #[test]
    fn globs_may_be_comma_separated_a_list_or_braced() {
        for text in [
            "---\nglobs: docs/**/*.md, docs/**/*.mdx\n---\n",
            "---\nglobs:\n  - docs/**/*.md\n  - docs/**/*.mdx\n---\n",
            "---\nglobs: [\"docs/**/*.md\", \"docs/**/*.mdx\"]\n---\n",
            "---\nglobs: docs/**/*.{md,mdx}\n---\n",
        ] {
            assert!(matches(text, Kind::Cursor, "docs/a/b.mdx"), "{text}");
            assert!(matches(text, Kind::Cursor, "docs/x.md"), "{text}");
            assert!(!matches(text, Kind::Cursor, "docs/x.txt"), "{text}");
        }
    }

    #[test]
    fn a_pattern_without_a_slash_matches_at_any_depth_but_star_stays_in_a_segment() {
        let text = "---\nglobs: *.rs\n---\n";
        assert!(matches(text, Kind::Cursor, "main.rs"));
        assert!(matches(text, Kind::Cursor, "a/b/main.rs"));
        let rooted = "---\nglobs: src/*.rs\n---\n";
        assert!(matches(rooted, Kind::Cursor, "src/a.rs"));
        assert!(!matches(rooted, Kind::Cursor, "src/deep/a.rs"));
    }

    #[test]
    fn copilot_apply_to_everything_is_always_and_a_pattern_is_a_glob() {
        for all in ["*", "**", "**/*"] {
            let text = format!("---\napplyTo: \"{all}\"\n---\nx");
            assert!(
                matches!(parse(&text, Kind::Copilot).unwrap().0, Mode::Always),
                "{all}"
            );
        }
        let text = "---\napplyTo: \"**/*.ts,**/*.tsx\"\n---\nx";
        assert!(matches(text, Kind::Copilot, "a/b.tsx"));
        assert!(matches!(
            parse("---\n---\nx", Kind::Copilot).unwrap().0,
            Mode::Manual
        ));
    }

    #[test]
    fn broken_front_matter_is_an_error_not_configuration() {
        assert!(
            cursor("---\nglobs: *.rs\nbody never closed")
                .unwrap_err()
                .contains("never closed")
        );
        assert!(
            cursor("---\nnot a field\n---\n")
                .unwrap_err()
                .contains("cannot read")
        );
        assert!(
            cursor("---\n- orphan\n---\n")
                .unwrap_err()
                .contains("before any key")
        );
        assert!(
            cursor("---\nglobs: {a\n---\n")
                .unwrap_err()
                .contains("bad pattern")
        );
    }

    #[test]
    fn crlf_and_bom_files_still_parse() {
        let (mode, body) = cursor("\u{feff}---\r\nalwaysApply: true\r\n---\r\nBody\r\n").unwrap();
        assert!(matches!(mode, Mode::Always));
        assert_eq!(body, "Body");
    }

    #[test]
    fn load_reads_only_the_kinds_own_extension_and_reports_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let rules = dir.path().join(".cursor/rules/frontend");
        fs::create_dir_all(&rules).unwrap();
        fs::write(rules.join("b.mdc"), "---\nalwaysApply: true\n---\nB").unwrap();
        fs::write(
            dir.path().join(".cursor/rules/a.mdc"),
            "---\ndescription: A\n---\nA",
        )
        .unwrap();
        fs::write(dir.path().join(".cursor/rules/plain.md"), "ignored").unwrap();
        fs::write(
            dir.path().join(".cursor/rules/bad.mdc"),
            "---\nnever closed",
        )
        .unwrap();
        let (rules, problems) = load(
            dir.path(),
            &[".cursor/rules".to_owned(), "missing".to_owned()],
            Kind::Cursor,
        );
        let paths: Vec<&str> = rules.iter().map(|rule| rule.path.as_str()).collect();
        assert_eq!(
            paths,
            [".cursor/rules/a.mdc", ".cursor/rules/frontend/b.mdc"]
        );
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].path, ".cursor/rules/bad.mdc");
    }

    #[test]
    fn copilot_load_wants_instructions_md() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".github/instructions");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("ts.instructions.md"),
            "---\napplyTo: \"**/*.ts\"\n---\nTS",
        )
        .unwrap();
        fs::write(root.join("notes.md"), "ignored").unwrap();
        let (rules, problems) = load(
            dir.path(),
            &[".github/instructions".to_owned()],
            Kind::Copilot,
        );
        assert_eq!(rules.len(), 1);
        assert!(problems.is_empty());
        assert!(rules[0].matches("src/a.ts"));
    }

    #[test]
    fn a_non_utf8_rule_is_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("r")).unwrap();
        fs::write(dir.path().join("r/x.mdc"), [0xff, 0xfe, b'\n']).unwrap();
        let (rules, problems) = load(dir.path(), &["r".to_owned()], Kind::Cursor);
        assert!(rules.is_empty());
        assert_eq!(problems[0].reason, "not valid UTF-8");
    }
}
