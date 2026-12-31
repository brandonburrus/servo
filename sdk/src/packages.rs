//! What the owner's Agent Plugins bring to a session.
//!
//! Core reads, checks, and names them, and hands what may load to every plugin as an
//! extension of the [`HostContext`](crate::HostContext). Each plugin then loads its own kind
//! of part, as it loads the owner's own. The code calls an Agent Plugin a *package*, because
//! a *plugin* extends Servo itself.

use std::path::{Path, PathBuf};
use std::time::Duration;

mod admin;

pub use admin::{
    ListedPackage, PackageAbout, PackageAdmin, PackageAnswers, PackageDifference, PackageFile,
    PackageFound, PackageGrant, PackageInside, PackageListing, PackageNews, PackageOffer,
    PackagePart, PackageRun, PackageSetting, PackageShelf, PackageSkipped, PackageState,
    PackageUpdate, PackageVariable,
};

/// The packages that may load, in the order they were installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Packages {
    pub list: Vec<Package>,
    /// What the owner should know of those that may not load.
    pub warnings: Vec<PackageWarning>,
}

impl Packages {
    #[must_use]
    pub fn new(list: Vec<Package>, warnings: Vec<PackageWarning>) -> Self {
        Self { list, warnings }
    }

    /// Those of a session, from the context that its plugins register with.
    pub fn of(host: &crate::HostContext) -> impl Iterator<Item = &Package> {
        host.extension::<Self>()
            .into_iter()
            .flat_map(|packages| &packages.list)
    }

    /// The folders whose programs `bash` finds after everything on its own `PATH`.
    pub fn program_folders(&self) -> impl Iterator<Item = &Path> {
        self.list
            .iter()
            .filter_map(|package| package.programs.as_deref())
    }
}

/// A problem with one package, and what to do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageWarning {
    pub problem: String,
    pub hint: String,
}

impl PackageWarning {
    #[must_use]
    pub fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }
}

/// One package, with the parts that the owner approved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Package {
    /// Its name, which the name of each part starts with.
    pub name: String,
    /// The installed copy, which nothing changes.
    pub root: PathBuf,
    /// Where its programs keep what they write.
    pub data: PathBuf,
    pub skills: Vec<PackageSkill>,
    pub commands: Vec<PackageCommand>,
    pub agents: Vec<PackageAgent>,
    pub servers: Vec<PackageServer>,
    pub hooks: Vec<PackageHook>,
    /// The folder of the programs that `bash` finds by name, when there are any.
    pub programs: Option<PathBuf>,
}

impl Package {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        root: impl Into<PathBuf>,
        data: impl Into<PathBuf>,
    ) -> Self {
        Self {
            name: name.into(),
            root: root.into(),
            data: data.into(),
            ..Self::default()
        }
    }

    /// `text` of a skill, an agent, or a command, with the folders it names filled in.
    ///
    /// The data folder stays as it is written: it may hold a login, and nothing that the
    /// model runs can open it.
    #[must_use]
    pub fn fill_in(&self, text: &str, skill: Option<&Path>) -> String {
        let root = self.root.display().to_string();
        let mut filled = text
            .replace("${CLAUDE_PLUGIN_ROOT}", &root)
            .replace("${COPILOT_PLUGIN_ROOT}", &root)
            .replace("${PLUGIN_ROOT}", &root);
        if let Some(skill) = skill {
            filled = filled.replace("${CLAUDE_SKILL_DIR}", &skill.display().to_string());
        }
        filled
    }
}

/// A skill, called `<package>:<skill>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageSkill {
    pub name: String,
    /// The folder of its `SKILL.md`.
    pub dir: PathBuf,
}

impl PackageSkill {
    #[must_use]
    pub fn new(name: impl Into<String>, dir: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            dir: dir.into(),
        }
    }
}

/// An agent definition, called `<package>:<agent>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageAgent {
    pub name: String,
    pub file: PathBuf,
    /// Whether it was written for GitHub Copilot, whose names of models are its own, so that
    /// one in the file says nothing here.
    pub for_copilot: bool,
}

impl PackageAgent {
    #[must_use]
    pub fn new(name: impl Into<String>, file: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            file: file.into(),
            for_copilot: false,
        }
    }
}

/// A prompt that only the owner sends, as `/<package>:<command>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageCommand {
    pub name: String,
    pub text: PackageText,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
}

impl PackageCommand {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        text: PackageText,
        description: Option<String>,
        argument_hint: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            text,
            description,
            argument_hint,
        }
    }
}

/// Where a text is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageText {
    File(PathBuf),
    Inline(String),
}

/// An MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageServer {
    /// The command it is reached through, starting with `mcp-`.
    pub command: String,
    /// What it is called in the package.
    pub name: String,
    /// How to reach it, or why that cannot be done here.
    pub transport: Result<PackageTransport, PackageWarning>,
}

impl PackageServer {
    #[must_use]
    pub fn new(
        command: impl Into<String>,
        name: impl Into<String>,
        transport: Result<PackageTransport, PackageWarning>,
    ) -> Self {
        Self {
            command: command.into(),
            name: name.into(),
            transport,
        }
    }
}

/// How to reach a [`PackageServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageTransport {
    /// A program on this machine. It gets [`BASE_ENV`](crate::BASE_ENV) and `env`, and
    /// nothing else of the environment.
    Stdio {
        program: PackageValue,
        args: Vec<PackageValue>,
        env: Vec<(String, PackageValue)>,
        cwd: PathBuf,
    },
    Http {
        url: PackageValue,
        headers: Vec<(String, PackageValue)>,
        /// Whether it speaks the older transport over server-sent events.
        sse: bool,
    },
}

/// A program that is asked when something happens in a session. It can refuse and never
/// approve, whatever it answers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageHook {
    pub event: PackageEvent,
    /// Whose rules its input and its answer follow.
    pub dialect: PackageDialect,
    pub program: PackageProgram,
    /// What it gets beside [`BASE_ENV`](crate::BASE_ENV).
    pub env: Vec<(String, PackageValue)>,
    /// Where it runs, when that is not up to its dialect.
    pub folder: Option<PathBuf>,
    /// The starts of a session that it is asked at, `startup` or `resume`. It is asked at
    /// every one when there are none here.
    pub starts: Vec<String>,
    /// The command lines that it is asked about, as Claude Code writes such a rule: `git *`.
    pub only: Option<String>,
    pub timeout: Duration,
    /// Whether nothing waits for it, and nobody reads its answer.
    pub in_background: bool,
}

impl PackageHook {
    #[must_use]
    pub fn new(event: PackageEvent, dialect: PackageDialect, program: PackageProgram) -> Self {
        Self {
            event,
            dialect,
            program,
            env: Vec::new(),
            folder: None,
            starts: Vec::new(),
            only: None,
            timeout: Duration::from_secs(60),
            in_background: false,
        }
    }
}

/// What a [`PackageHook`] is asked at, by the name that both formats have for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PackageEvent {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    /// After a command that failed, which the specification does not tell apart.
    PostToolUseFailure,
    Stop,
}

impl PackageEvent {
    pub const ALL: [Self; 6] = [
        Self::SessionStart,
        Self::UserPromptSubmit,
        Self::PreToolUse,
        Self::PostToolUse,
        Self::PostToolUseFailure,
        Self::Stop,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::PostToolUseFailure => "PostToolUseFailure",
            Self::Stop => "Stop",
        }
    }
}

/// The format whose rules a [`PackageHook`] was written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageDialect {
    Claude,
    /// The Agent Plugins specification.
    Standard,
    /// GitHub Copilot's, for a hook that has its event by Copilot's own name, `preToolUse`.
    Copilot,
    /// GitHub Copilot's, for one that has it by the name that VS Code and Claude Code give it,
    /// `PreToolUse`. It is told the same in other fields.
    CopilotCompatible,
}

impl PackageDialect {
    #[must_use]
    pub fn is_copilot(self) -> bool {
        matches!(self, Self::Copilot | Self::CopilotCompatible)
    }
}

/// What a [`PackageHook`] runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageProgram {
    Direct {
        program: String,
        args: Vec<String>,
    },
    /// A line that `bash` reads.
    Shell(String),
}

/// A text with values in it that are looked up only when a program or a request gets them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageValue(pub Vec<PackagePiece>);

/// A part of a [`PackageValue`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackagePiece {
    Text(String),
    /// What this variable of the environment holds.
    Env(String),
    /// The secret that is stored under this name.
    Secret(String),
}

impl PackageValue {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self(vec![PackagePiece::Text(text.into())])
    }

    /// The text, when nothing in it has to be looked up.
    #[must_use]
    pub fn as_text(&self) -> Option<String> {
        self.0
            .iter()
            .map(|piece| match piece {
                PackagePiece::Text(text) => Some(text.as_str()),
                PackagePiece::Env(_) | PackagePiece::Secret(_) => None,
            })
            .collect()
    }
}

impl std::fmt::Display for PackageValue {
    /// As a person may see it, with the name of what is looked up in place of its value.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|piece| match piece {
            PackagePiece::Text(text) => formatter.write_str(text),
            PackagePiece::Env(name) => write!(formatter, "${{{name}}}"),
            PackagePiece::Secret(name) => write!(formatter, "(secret {name})"),
        })
    }
}

/// A `${NAME}` or `${NAME:-default}` in a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Placeholder<'a> {
    pub name: &'a str,
    pub default: Option<&'a str>,
    /// Where it starts, and where the text after it does.
    pub from: usize,
    pub to: usize,
}

/// The placeholders in `text`, in order. Anything else after a `$` is text.
#[must_use]
pub fn placeholders(text: &str) -> Vec<Placeholder<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find("${").map(|start| at + start) {
        let Some(end) = text[start..].find('}').map(|end| start + end) else {
            break;
        };
        let inner = &text[start + 2..end];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        if is_variable(name) {
            found.push(Placeholder {
                name,
                default,
                from: start,
                to: end + 1,
            });
            at = end + 1;
        } else {
            at = start + 2;
        }
    }
    found
}

/// `written` as a name: in lower case, with one hyphen for each run of characters that are not
/// letters, digits, or in `also`.
#[must_use]
pub fn plain_name(written: &str, also: &str) -> String {
    let mut name = String::with_capacity(written.len());
    for c in written.trim().chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || also.contains(c) {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    name
}

/// Whether `name` can be the name of an environment variable.
#[must_use]
pub fn is_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_in_a_text_are_filled_in() {
        let package = Package::new("demo", "/p/demo", "/d/demo");
        let text = "${CLAUDE_PLUGIN_ROOT}/a ${CLAUDE_SKILL_DIR}/b ${CLAUDE_PLUGIN_DATA}/c $1";
        assert_eq!(
            package.fill_in(text, Some(Path::new("/p/demo/skills/x"))),
            "/p/demo/a /p/demo/skills/x/b ${CLAUDE_PLUGIN_DATA}/c $1"
        );
    }

    #[test]
    fn a_value_shows_names_and_not_what_they_hold() {
        let value = PackageValue(vec![
            PackagePiece::Text("Bearer ".to_owned()),
            PackagePiece::Secret("pat".to_owned()),
            PackagePiece::Env("USER".to_owned()),
        ]);
        assert_eq!(value.to_string(), "Bearer (secret pat)${USER}");
        assert_eq!(value.as_text(), None);
        assert_eq!(PackageValue::text("a").as_text().as_deref(), Some("a"));
    }

    #[test]
    fn the_programs_of_each_package_are_found() {
        let mut with = Package::new("a", "/p/a", "/d/a");
        with.programs = Some("/p/a/bin".into());
        let without = Package::new("b", "/p/b", "/d/b");
        let packages = Packages::new(vec![with, without], Vec::new());
        let folders: Vec<&Path> = packages.program_folders().collect();
        assert_eq!(folders, [Path::new("/p/a/bin")]);
        let host = crate::HostContext::new().with_extension(packages);
        assert_eq!(Packages::of(&host).count(), 2);
        assert_eq!(Packages::of(&crate::HostContext::new()).count(), 0);
    }
}
