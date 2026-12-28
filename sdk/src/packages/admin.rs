//! Looking at, installing, updating, and removing the owner's packages from a session.
//!
//! An install and an update each take two steps: the host fetches a version and says what is
//! in it, and [`PackageOffer::install`] puts exactly that in place. Everything a package
//! says of itself is somebody else's text, so a surface shows it as such.

use std::fmt;
use std::path::Path;

use async_trait::async_trait;

use crate::Result;
use crate::changes::{ChangedFile, FileDiff};

/// What is known of one version of a package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageAbout {
    pub name: String,
    pub version: Option<String>,
    /// Whom it names, or the owner of the repository that it is in.
    pub author: Option<String>,
    pub description: Option<String>,
    /// The repository or the folder that it is from.
    pub from: String,
    /// The branch or the tag, and the commit, in words.
    pub at: String,
    /// What it runs or connects to outside the sandbox.
    pub runs: Vec<PackageRun>,
    pub commands: Vec<PackagePart>,
    pub skills: Vec<PackagePart>,
    pub agents: Vec<PackagePart>,
    /// The programs that commands in the sandbox find by name.
    pub programs: Vec<String>,
    pub variables: Vec<PackageVariable>,
    /// The npm packages that it needs and does not have.
    pub npm: Vec<String>,
    /// What of it is not loaded, each with the reason.
    pub skipped: Vec<(String, String)>,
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
        with_runs => runs: Vec<PackageRun>,
        with_commands => commands: Vec<PackagePart>,
        with_skills => skills: Vec<PackagePart>,
        with_agents => agents: Vec<PackagePart>,
        with_programs => programs: Vec<String>,
        with_variables => variables: Vec<PackageVariable>,
        with_npm => npm: Vec<String>,
        with_skipped => skipped: Vec<(String, String)>,
    );

    /// Whether there is nothing in it that Servo loads.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
            && self.commands.is_empty()
            && self.skills.is_empty()
            && self.agents.is_empty()
            && self.programs.is_empty()
    }
}

/// Something that a package runs, or connects to, outside the sandbox.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageRun {
    /// The command line, or the address.
    pub line: String,
    /// When it runs and what it gets, a sentence each.
    pub notes: Vec<String>,
    /// The command that the model reaches it by, when it is a server.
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackagePart {
    /// Its whole name, `<package>:<part>`.
    pub name: String,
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageVariable {
    pub name: String,
    /// What the owner gave it.
    pub given: Option<PackageGrant>,
    /// Whether the environment of Servo has it.
    pub in_environment: bool,
    /// Whether the servers do without it.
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
#[derive(Clone, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageListing {
    pub about: PackageAbout,
    pub state: PackageState,
    /// The version that it could have, when a look has found one.
    pub update: Option<PackageNews>,
    /// The variables that its servers need and were not given.
    pub missing: Vec<String>,
    /// How many bytes its programs have saved.
    pub saved: u64,
    /// Whether it follows a branch, so that it can update by itself.
    pub follows: bool,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageNews {
    pub version: Option<String>,
    /// The day Servo first saw it, such as `2026-12-20`.
    pub since: String,
    /// Whether it waits for the owner, because of what it changes.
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

/// A version of a package that was fetched and waits for the owner's yes. Dropping it
/// removes what was fetched.
#[async_trait]
pub trait PackageOffer: Send + Sync {
    fn about(&self) -> &PackageAbout;

    /// Put it in place, with what `answers` says that it may have.
    async fn install(self: Box<Self>, answers: PackageAnswers) -> Result<()>;
}

/// What the owner said to the questions of an install.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageAnswers {
    /// The variables of the environment that it may read.
    pub variables: Vec<String>,
    /// Whether the npm packages in [`PackageAbout::npm`] may be fetched.
    pub npm: bool,
}

impl PackageAnswers {
    #[must_use]
    pub fn new(variables: Vec<String>, npm: bool) -> Self {
        Self { variables, npm }
    }
}

/// What a source led to.
#[derive(Debug)]
#[non_exhaustive]
pub enum PackageFound {
    One(Box<dyn PackageOffer>),
    Several(Box<dyn PackageShelf>),
}

impl fmt::Debug for dyn PackageOffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PackageOffer")
            .field(&self.about().name)
            .finish()
    }
}

/// The packages of one list. Dropping it removes what was fetched.
#[async_trait]
pub trait PackageShelf: Send + Sync {
    fn packages(&self) -> &[ListedPackage];

    /// The one that the list calls `name`, which is fetched when it is in another repository.
    async fn open(&self, name: &str) -> Result<Box<dyn PackageOffer>>;
}

impl fmt::Debug for dyn PackageShelf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.packages().iter().map(|listed| &listed.about.name);
        f.debug_list().entries(names).finish()
    }
}

/// One package of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageInside {
    /// Everything in it is in its [`PackageAbout`].
    Read,
    /// It has to be opened first: it is in another repository, or the list is long.
    Unread,
    /// It cannot be installed, and why.
    Refused(String),
}

/// What a look for another version came to.
#[derive(Debug)]
#[non_exhaustive]
pub enum PackageUpdate {
    /// It has the version it would get.
    Current,
    /// It is held to this tag or commit.
    Held(String),
    /// There is a newer one, which it may have from this day on.
    TooYoung(String),
    Ready(Box<dyn PackageOffer>, Box<PackageDifference>),
}

/// What differs between the installed version and another one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageDifference {
    /// Whether it is the approved version again, whose files were changed.
    pub restores: bool,
    /// The installed version. Its parts are missing when its files were changed.
    pub before: PackageAbout,
    /// Where the package was, when it is somewhere else now.
    pub moved_from: Option<String>,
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageFile {
    pub file: ChangedFile,
    /// Absent when there are too many files to compare the lines of each.
    pub diff: Option<FileDiff>,
}

impl PackageFile {
    #[must_use]
    pub fn new(file: ChangedFile, diff: Option<FileDiff>) -> Self {
        Self { file, diff }
    }
}

/// A setting of one package.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageSetting {
    Enabled(bool),
    UpdatesByItself(bool),
    WaitDays(u16),
    /// Where the value of this variable comes from, or `None` to keep it from the package.
    Variable(String, Option<PackageGrant>),
}

/// The owner's packages. Only a person uses it, so a host refuses a command that the model
/// ran.
#[async_trait]
pub trait PackageAdmin: Send + Sync + 'static {
    /// Every installed package, by name.
    async fn packages(&self) -> Result<Vec<PackageListing>>;

    /// Fetch what `source` names, as `servo plugin add` takes it, for the owner to look at. A
    /// folder is relative to `cwd`, and `name` picks one of a list. Nothing of it runs.
    async fn find_package(
        &self,
        source: &str,
        name: Option<&str>,
        cwd: &Path,
    ) -> Result<PackageFound>;

    /// Look for the version that `name` may have now, or for the newest one with `latest`.
    /// One whose files were changed gets those back that were approved.
    async fn find_update(&self, name: &str, latest: bool) -> Result<PackageUpdate>;

    async fn change_package(&self, name: &str, setting: PackageSetting) -> Result<()>;

    /// Remove `name` and its settings, and with `saved` also what its programs have saved.
    async fn remove_package(&self, name: &str, saved: bool) -> Result<()>;
}
