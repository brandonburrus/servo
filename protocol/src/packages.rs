//! Agent Plugins as a surface lists them, and what one asks for before it is installed.

use serde::{Deserialize, Serialize};

use crate::changes::{ChangedFile, FileDiff};
use crate::plugins::{Adds, Uses};
use crate::rpc::DescribedHook;

/// What is known of one version of a package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageAbout {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Whom it names, or the owner of the repository that it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The repository or the folder that it is from.
    pub from: String,
    /// The branch or the tag, and the commit, in words.
    pub at: String,
    /// The plugin for Servo itself that is in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<PackageHarness>,
    /// What else it runs or connects to outside the sandbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<PackageRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PackagePart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<PackagePart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<PackagePart>,
    /// The programs that commands in the sandbox find by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<PackageVariable>,
    /// The npm packages that it needs and does not have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npm: Vec<String>,
    /// What of it is not loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<PackageSkipped>,
}

impl PackageAbout {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_version => version: Option<String>,
        with_author => author: Option<String>,
        with_description => description: Option<String>,
        with_from => from: String,
        with_at => at: String,
        with_harness => harness: Option<PackageHarness>,
        with_runs => runs: Vec<PackageRun>,
        with_commands => commands: Vec<PackagePart>,
        with_skills => skills: Vec<PackagePart>,
        with_agents => agents: Vec<PackagePart>,
        with_programs => programs: Vec<String>,
        with_variables => variables: Vec<PackageVariable>,
        with_npm => npm: Vec<String>,
        with_skipped => skipped: Vec<PackageSkipped>,
    );

    /// Whether there is nothing in it that Servo loads.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.harness.is_none()
            && self.runs.is_empty()
            && self.commands.is_empty()
            && self.skills.is_empty()
            && self.agents.is_empty()
            && self.programs.is_empty()
    }
}

/// A plugin for Servo itself: a program beside each session, outside the sandbox.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageHarness {
    /// The command line that starts it.
    pub line: String,
    /// What it can do in sessions, besides what it adds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can: Vec<HarnessPower>,
    /// The commands in the model's shell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// The slash commands, without the slash.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub canvases: Vec<String>,
    /// The providers of models, by their `api`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    /// The places for commands to run in, by their `sandbox.mode`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sandboxes: Vec<String>,
    /// What the model reads in every session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

impl PackageHarness {
    /// What the program that `line` starts says it adds and uses.
    #[must_use]
    pub fn new(line: impl Into<String>, adds: Adds, uses: &[Uses]) -> Self {
        let hooks = adds.hooks.into_iter().map(HarnessPower::of_hook);
        let mut can: Vec<_> = hooks.chain(uses.iter().map(|it| (*it).into())).collect();
        can.sort_unstable();
        can.dedup();
        Self {
            line: line.into(),
            can,
            tools: adds.tools,
            commands: adds.commands,
            canvases: adds.canvases,
            providers: adds.providers,
            sandboxes: adds.sandboxes,
            prompt: adds.prompt,
        }
    }
}

/// Something that a [`PackageHarness`] can do in sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HarnessPower {
    CommandsBefore,
    CommandsAfter,
    RequestsBefore,
    Turns,
    Conversation,
    Agents,
    Shell,
    Context,
    Servo,
}

impl HarnessPower {
    fn of_hook(hook: DescribedHook) -> Self {
        match hook {
            DescribedHook::ToolBefore => Self::CommandsBefore,
            DescribedHook::ToolAfter => Self::CommandsAfter,
            DescribedHook::ModelBefore => Self::RequestsBefore,
        }
    }

    /// What the owner reads.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CommandsBefore => "See each command before it runs, and stop or change it",
            Self::CommandsAfter => "Read what commands print, and change what the model sees of it",
            Self::RequestsBefore => "Hear of each request to a model, and stop it",
            Self::Turns => "Start turns, and ask models at your cost",
            Self::Conversation => "Read the conversation, and each message as you send it",
            Self::Agents => "Start agents at your cost",
            Self::Shell => "Run commands in the sandbox, under your permissions",
            Self::Context => "Choose what the model still reads of the conversation",
            Self::Servo => "Use Servo's own commands, such as memory and agent, at your cost",
        }
    }
}

impl From<Uses> for HarnessPower {
    fn from(uses: Uses) -> Self {
        match uses {
            Uses::Turns => Self::Turns,
            Uses::Conversation => Self::Conversation,
            Uses::Agents => Self::Agents,
            Uses::Shell => Self::Shell,
            Uses::Context => Self::Context,
            Uses::Servo => Self::Servo,
        }
    }
}

/// A part of a package that is not loaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageSkipped {
    pub what: String,
    pub why: String,
}

impl PackageSkipped {
    #[must_use]
    pub fn new(what: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            why: why.into(),
        }
    }
}

/// Something that a package runs, or connects to, outside the sandbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageRun {
    /// The command line, or the address.
    pub line: String,
    /// When it runs and what it gets, a sentence each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The command that the model reaches it by, when it is a server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl PackageRun {
    #[must_use]
    pub fn new(line: impl Into<String>, notes: Vec<String>, command: Option<String>) -> Self {
        Self {
            line: line.into(),
            notes,
            command,
        }
    }
}

/// A command, a skill, or an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackagePart {
    /// Its whole name, `<package>:<part>`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl PackagePart {
    #[must_use]
    pub fn new(name: impl Into<String>, description: Option<String>) -> Self {
        Self {
            name: name.into(),
            description,
        }
    }
}

/// A variable that the servers of a package name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageVariable {
    pub name: String,
    /// What the owner gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<PackageGrant>,
    /// Whether the environment of Servo has it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_environment: bool,
    /// Whether the servers do without it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_default: bool,
}

impl PackageVariable {
    #[must_use]
    pub fn new(name: impl Into<String>, given: Option<PackageGrant>) -> Self {
        Self {
            name: name.into(),
            given,
            in_environment: false,
            has_default: false,
        }
    }

    with_fields!(
        with_in_environment => in_environment: bool,
        with_has_default => has_default: bool,
    );
}

/// Where the value of a [`PackageVariable`] comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PackageGrant {
    /// This variable of Servo's own environment.
    Environment(String),
    /// The secret stored under this name.
    Secret(String),
    /// Text in the settings, which is not shown.
    Settings,
}

/// An installed package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageListing {
    pub about: PackageAbout,
    pub state: PackageState,
    /// The version that it could have, when a look has found one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<PackageNews>,
    /// The variables that its servers need and were not given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// How many bytes its programs have saved.
    pub saved: u64,
    /// Whether it follows a branch, so that it can update by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follows: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub updates_by_itself: bool,
    /// For how many days a version has to have been known.
    pub wait_days: u16,
}

impl PackageListing {
    #[must_use]
    pub fn new(about: PackageAbout, state: PackageState) -> Self {
        Self {
            about,
            state,
            update: None,
            missing: Vec::new(),
            saved: 0,
            follows: false,
            updates_by_itself: false,
            wait_days: 0,
        }
    }

    with_fields!(
        with_update => update: Option<PackageNews>,
        with_missing => missing: Vec<String>,
        with_saved => saved: u64,
        with_follows => follows: bool,
        with_updates_by_itself => updates_by_itself: bool,
        with_wait_days => wait_days: u16,
    );
}

/// Whether an installed package loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PackageState {
    On,
    /// The owner turned it off.
    Off,
    /// Its files are not the ones that were approved, so it is off.
    Changed,
    /// It is on, but for this many parts that were never shown.
    PartlyApproved(usize),
}

/// A version that Servo knows of and that is not installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageNews {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The day Servo first saw it, such as `2026-12-20`.
    pub since: String,
    /// Whether it waits for the owner, because of what it changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
}

impl PackageNews {
    #[must_use]
    pub fn new(version: Option<String>, since: impl Into<String>, waits: bool) -> Self {
        Self {
            version,
            since: since.into(),
            waits,
        }
    }
}

/// One package of a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListedPackage {
    pub about: PackageAbout,
    pub inside: PackageInside,
}

impl ListedPackage {
    #[must_use]
    pub fn new(about: PackageAbout, inside: PackageInside) -> Self {
        Self { about, inside }
    }
}

/// How much of a [`ListedPackage`] is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PackageInside {
    /// Everything in it is in its [`PackageAbout`].
    Read,
    /// It has to be opened first: it is in another repository, or the list is long.
    Unread,
    /// It cannot be installed, and why.
    Refused(String),
}

/// What differs between the installed version and another one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageDifference {
    /// Whether it is the approved version again, whose files were changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restores: bool,
    /// The installed version. Its parts are missing when its files were changed.
    pub before: PackageAbout,
    /// Where the package was, when it is somewhere else now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PackageFile>,
}

impl PackageDifference {
    #[must_use]
    pub fn new(before: PackageAbout, files: Vec<PackageFile>) -> Self {
        Self {
            before,
            files,
            ..Self::default()
        }
    }

    with_fields!(
        with_restores => restores: bool,
        with_moved_from => moved_from: Option<String>,
    );
}

/// One file that another version has otherwise.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PackageFile {
    pub file: ChangedFile,
    /// Absent when there are too many files to compare the lines of each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<FileDiff>,
}

impl PackageFile {
    #[must_use]
    pub fn new(file: ChangedFile, diff: Option<FileDiff>) -> Self {
        Self { file, diff }
    }
}

/// A setting of one package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PackageSetting {
    Enabled(bool),
    UpdatesByItself(bool),
    WaitDays(u16),
    /// Where the value of the variable `name` comes from, or nothing to keep it from the
    /// package.
    Variable {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<PackageGrant>,
    },
}
