//! What the terminal's title line and status line show, as config arranges them.
//!
//! Each line is a left, a center, and a right list of small templates such as
//! `{context.percent} context`, or one program that prints it. A template is checked
//! when the config is read, so a surface only ever draws one that means something.

use std::fmt;
use std::path::PathBuf;

use crate::theme::Role;

/// The environment variables a [`RowScript`] reads start with this.
///
/// Not `SERVO_` alone: Servo reads `SERVO_MODEL` and others as settings, so a script
/// that runs `servo` would change them by accident.
pub const ROW_ENV_PREFIX: &str = "SERVO_LINE_";

/// What the title line and the status line show.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rows {
    /// The first row of the terminal.
    pub titleline: Row,
    /// The last row of the terminal.
    pub statusline: Row,
}

impl Rows {
    with_fields!(
        with_titleline => titleline: Row,
        with_statusline => statusline: Row,
    );
}

impl Default for Rows {
    fn default() -> Self {
        let parts = |templates: &[&str]| -> Vec<RowEntry> {
            templates
                .iter()
                .filter_map(|template| RowTemplate::parse(template).ok())
                .map(RowEntry::Template)
                .collect()
        };
        Self {
            titleline: Row::Parts {
                left: parts(&["{cwd} {branch}"]),
                center: Vec::new(),
                right: parts(&["{context.percent} context", "{cost}"]),
            },
            statusline: Row::Parts {
                left: parts(&["{vim}", "{model}", "{effort}"]),
                center: Vec::new(),
                right: parts(&["{hints}"]),
            },
        }
    }
}

/// How one line is made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Row {
    /// Three lists of pieces.
    Parts {
        left: Vec<RowEntry>,
        center: Vec<RowEntry>,
        right: Vec<RowEntry>,
    },
    /// One program that prints all of it.
    Script(RowScript),
}

impl Row {
    /// The programs it names, in the order it names them.
    pub fn scripts(&self) -> impl Iterator<Item = &RowScript> {
        let (whole, lists) = match self {
            Self::Script(script) => (Some(script), [[].as_slice(); 3]),
            Self::Parts {
                left,
                center,
                right,
            } => (None, [left.as_slice(), center.as_slice(), right.as_slice()]),
        };
        whole
            .into_iter()
            .chain(lists.into_iter().flatten().filter_map(|entry| match entry {
                RowEntry::Script(script) => Some(script),
                RowEntry::Template(_) => None,
            }))
    }
}

/// One piece of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RowEntry {
    Template(RowTemplate),
    Script(RowScript),
}

/// A program that prints one line, which is drawn as a piece or as a whole row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RowScript {
    /// An absolute path, run with no shell.
    pub command: PathBuf,
    pub args: Vec<String>,
    /// The fewest seconds between the starts of two runs.
    pub refresh_s: u32,
    /// Run again after this many seconds though nothing it reads has changed.
    pub every_s: Option<u32>,
    /// The seconds after which a run is stopped.
    pub timeout_s: u32,
}

impl RowScript {
    /// `command` with the timing a script has when config says nothing of it.
    #[must_use]
    pub fn new(command: impl Into<PathBuf>) -> Self {
        Self {
            command: command.into(),
            args: Vec::new(),
            refresh_s: 5,
            every_s: None,
            timeout_s: 2,
        }
    }

    with_fields!(
        with_args => args: Vec<String>,
        with_refresh_s => refresh_s: u32,
        with_every_s => every_s: Option<u32>,
        with_timeout_s => timeout_s: u32,
    );
}

macro_rules! row_values {
    ($($(#[$meta:meta])* $variant:ident = $name:literal),+ $(,)?) => {
        /// A value a template can hold.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum RowValue { $($(#[$meta])* $variant),+ }

        impl RowValue {
            /// Every value, in the order the reference lists them.
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            /// The name a template writes between its braces.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
        }
    };
}

row_values! {
    /// The folder the session works in.
    Cwd = "cwd",
    /// The branch, behind its mark.
    Branch = "branch",
    /// The session's title.
    Title = "title",
    /// The session's ID.
    Session = "session",
    /// The mode of vim editing, while it is on.
    Vim = "vim",
    /// The model's display name, behind its provider's when another model reads the same.
    Model = "model",
    /// The model as config writes it.
    ModelId = "model.id",
    /// The provider's display name.
    Provider = "provider",
    /// The reasoning effort.
    Effort = "effort",
    /// `All`, `Manual`, or `Auto`.
    PermissionMode = "permission_mode",
    /// How full the context is.
    ContextPercent = "context.percent",
    /// The tokens in the context.
    ContextUsed = "context.used",
    /// The tokens the context can hold.
    ContextWindow = "context.window",
    /// What the session and its agents cost.
    Cost = "cost",
    /// The lines the session added.
    DiffAdded = "diff.added",
    /// The lines the session removed.
    DiffRemoved = "diff.removed",
    /// The files the session changed.
    DiffFiles = "diff.files",
    /// The tokens the last reply read.
    TokensIn = "tokens.in",
    /// The tokens the last reply wrote.
    TokensOut = "tokens.out",
    /// The tokens the last reply spent thinking.
    TokensReasoning = "tokens.reasoning",
    /// The background jobs that run.
    Jobs = "jobs",
    /// The agents at work.
    Agents = "agents",
    /// The sandbox.
    Sandbox = "sandbox",
    /// The keys that work now.
    Hints = "hints",
}

impl RowValue {
    /// The environment variable a script reads it from, or `None` for the keys, which
    /// only the terminal has a use for.
    #[must_use]
    pub fn env(self) -> Option<String> {
        (self != Self::Hints).then(|| {
            let name = self.name().replace('.', "_").to_ascii_uppercase();
            format!("{ROW_ENV_PREFIX}{name}")
        })
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|value| value.name() == name)
    }
}

/// The colors a template can give a value, and the role each one is drawn in.
const TONES: &[(&str, Role)] = &[
    ("bright", Role::Prose),
    ("dim", Role::Dim),
    ("faint", Role::Faint),
    ("green", Role::User),
    ("red", Role::Alert),
    ("amber", Role::Warn),
    ("blue", Role::Steer),
    ("cyan", Role::Accent),
];

/// A piece of a line: words with values among them, such as `{context.percent} context`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowTemplate {
    source: String,
    parts: Vec<RowPart>,
}

/// One stretch of a template.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RowPart {
    /// Words drawn as they are.
    Text(String),
    /// A value, in the role the template names or in its own.
    Value(RowValue, Option<Role>),
}

/// Why a template means nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RowTemplateError {
    /// What is wrong, to go after the words that name the key.
    pub problem: String,
    /// What to write in its place.
    pub hint: String,
}

impl RowTemplateError {
    fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }
}

impl RowTemplate {
    /// Read `source`. `{name}` is a value, `{name:color}` gives it a color, and `{{` is a
    /// brace.
    ///
    /// # Errors
    ///
    /// When it has an unknown value or color, a `{` without its `}`, or something beside
    /// `{hints}`, or is the bare name of a value.
    pub fn parse(source: &str) -> Result<Self, RowTemplateError> {
        if let Some(value) = RowValue::named(source) {
            let name = value.name();
            return Err(RowTemplateError::new(
                "which is a word and not a value",
                format!("write \"{{{name}}}\""),
            ));
        }
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut rest = source;
        while let Some(open) = rest.find('{') {
            text.push_str(&rest[..open]);
            rest = &rest[open + 1..];
            if let Some(after) = rest.strip_prefix('{') {
                text.push('{');
                rest = after;
                continue;
            }
            let Some((inside, after)) = rest.split_once('}') else {
                return Err(RowTemplateError::new(
                    "which has a { without its }",
                    "close it, or write {{ for a brace",
                ));
            };
            if !text.is_empty() {
                parts.push(RowPart::Text(std::mem::take(&mut text)));
            }
            parts.push(value(inside)?);
            rest = after;
        }
        text.push_str(rest);
        if !text.is_empty() {
            parts.push(RowPart::Text(text));
        }
        let keys = |part: &RowPart| matches!(part, RowPart::Value(RowValue::Hints, _));
        if parts.iter().any(keys) && parts != [RowPart::Value(RowValue::Hints, None)] {
            return Err(RowTemplateError::new(
                "and {hints} stands by itself, in its own colors",
                "make \"{hints}\" an entry of its own",
            ));
        }
        Ok(Self {
            source: source.to_owned(),
            parts,
        })
    }

    /// Its stretches, in order.
    #[must_use]
    pub fn parts(&self) -> &[RowPart] {
        &self.parts
    }
}

impl fmt::Display for RowTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

/// What stands between two braces.
fn value(inside: &str) -> Result<RowPart, RowTemplateError> {
    let (name, tone) = match inside.split_once(':') {
        Some((name, tone)) => (name, Some(tone)),
        None => (inside, None),
    };
    let Some(value) = RowValue::named(name) else {
        let near = RowValue::ALL
            .iter()
            .map(|value| (letters_apart(name, value.name()), value.name()))
            .min()
            .filter(|(far, _)| *far <= 3);
        let hint = match near {
            Some((_, near)) => format!("did you mean {{{near}}}?"),
            None => format!(
                "use one of: {}",
                RowValue::ALL
                    .iter()
                    .map(|value| value.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        return Err(RowTemplateError::new(
            format!("and {{{name}}} is not a value"),
            hint,
        ));
    };
    let role = match tone {
        None => None,
        Some(tone) => Some(
            TONES
                .iter()
                .find(|(name, _)| *name == tone)
                .map(|(_, role)| *role)
                .ok_or_else(|| {
                    let names: Vec<&str> = TONES.iter().map(|(name, _)| *name).collect();
                    RowTemplateError::new(
                        format!("and {tone} is not a color"),
                        format!("use one of: {}", names.join(", ")),
                    )
                })?,
        ),
    };
    Ok(RowPart::Value(value, role))
}

/// How many letters apart two names are, for "did you mean".
#[must_use]
pub fn letters_apart(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, one) in a.chars().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, other) in b.iter().enumerate() {
            let change = before + usize::from(one != *other);
            before = row[j + 1];
            row[j + 1] = change.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The one of `known` that `word` was most likely meant to be, whatever its case.
///
/// It is offered only when it is near: one slip, and another for each three letters past the
/// first three. Letters that changed places are one.
#[must_use]
pub fn nearest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let sorted = |word: &str| {
        let mut letters: Vec<char> = word.chars().collect();
        letters.sort_unstable();
        letters
    };
    let word = word.to_lowercase();
    let letters = sorted(&word);
    let far = |name: &str| match letters_apart(&word, name) {
        2 if sorted(name) == letters => 1,
        far => far,
    };
    known
        .into_iter()
        .map(|name| (far(&name.to_lowercase()), name))
        .min_by_key(|(far, _)| *far)
        .filter(|(far, name)| *far <= (name.chars().count() / 3).max(1))
        .map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_word_is_offered_only_when_it_is_near() {
        let known = ["read only", "repeat", "retry", "help"];
        assert_eq!(nearest("readonly", known), Some("read only"));
        assert_eq!(nearest("Repeat", known), Some("repeat"));
        assert_eq!(nearest("hlep", known), Some("help"));
        assert_eq!(nearest("temperature", known), None);
        assert_eq!(nearest("hi", known), None);
    }

    fn refused(source: &str) -> RowTemplateError {
        RowTemplate::parse(source).expect_err("a template that means nothing")
    }

    #[test]
    fn a_template_is_words_with_values_among_them() {
        let read = RowTemplate::parse("{{{branch:green}} at {cost}").expect("a template");
        assert_eq!(
            read.parts(),
            [
                RowPart::Text("{".into()),
                RowPart::Value(RowValue::Branch, Some(Role::User)),
                RowPart::Text("} at ".into()),
                RowPart::Value(RowValue::Cost, None),
            ]
        );
        assert_eq!(read.to_string(), "{{{branch:green}} at {cost}");
        let words = RowTemplate::parse("on call").expect("words alone");
        assert_eq!(words.parts(), [RowPart::Text("on call".into())]);
    }

    #[test]
    fn what_a_template_gets_wrong_is_said_with_what_to_write() {
        assert_eq!(refused("tokens.in").hint, "write \"{tokens.in}\"");
        assert_eq!(refused("{modle}").hint, "did you mean {model}?");
        assert_eq!(refused("{modle}").problem, "and {modle} is not a value");
        assert!(refused("{nothing_like_it}").hint.contains("cwd, branch"));
        assert!(refused("{cost:mauve}").hint.contains("bright, dim"));
        assert!(refused("{cost").problem.contains("without its }"));
    }

    #[test]
    fn every_value_but_the_keys_has_a_variable_of_its_own() {
        let mut names: Vec<String> = RowValue::ALL.iter().filter_map(|v| v.env()).collect();
        assert_eq!(names.len(), RowValue::ALL.len() - 1);
        assert!(names.contains(&"SERVO_LINE_CONTEXT_PERCENT".to_owned()));
        names.sort();
        names.dedup();
        assert_eq!(names.len(), RowValue::ALL.len() - 1);
    }

    #[test]
    fn the_defaults_all_read() {
        let Row::Parts { left, right, .. } = Rows::default().statusline else {
            panic!("lists");
        };
        assert_eq!((left.len(), right.len()), (3, 1));
        let Row::Parts { left, right, .. } = Rows::default().titleline else {
            panic!("lists");
        };
        assert_eq!((left.len(), right.len()), (1, 2));
    }

    #[test]
    fn a_line_says_which_programs_it_runs() {
        let one = RowScript::new("/bin/one");
        assert_eq!(Row::Script(one.clone()).scripts().count(), 1);
        let row = Row::Parts {
            left: vec![RowEntry::Script(one.clone())],
            center: vec![RowEntry::Template(
                RowTemplate::parse("{cwd}").expect("a template"),
            )],
            right: vec![RowEntry::Script(one)],
        };
        assert_eq!(row.scripts().count(), 2);
    }
}
