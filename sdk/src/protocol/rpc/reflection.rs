//! What Servo learned from finished sessions, for the page of an app that lists it, and what
//! the owner makes of its suggestions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::changes::{FileDiff, Hunk};
use crate::protocol::SessionId;
use crate::workflow_runs::PlannedStep;

/// Ask what reflection made of the finished sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadReflection {
    /// Folders in the projects to look in. One that is not trusted is passed over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cwds: Vec<PathBuf>,
}

impl ReadReflection {
    #[must_use]
    pub fn new(cwds: Vec<PathBuf>) -> Self {
        Self { cwds }
    }
}

/// What reflection made of the sessions in some projects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReflectionReport {
    pub settings: ReflectionSettings,
    /// What today cost, over all projects, in millionths of a US dollar.
    pub spent_micros: u64,
    /// Those that wait first, and then those that the owner accepted, the latest first.
    pub suggestions: Vec<Suggested>,
    /// How many more follow once some are decided.
    #[serde(default)]
    pub later: u64,
    /// What it changed in the memories by itself, the latest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<LearnedMemory>,
    /// The sessions that it read, the latest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<SessionRead>,
}

impl ReflectionReport {
    #[must_use]
    pub fn new(settings: ReflectionSettings, spent_micros: u64) -> Self {
        Self {
            settings,
            spent_micros,
            ..Self::default()
        }
    }

    with_fields!(
        with_suggestions => suggestions: Vec<Suggested>,
        with_later => later: u64,
        with_memories => memories: Vec<LearnedMemory>,
        with_read => read: Vec<SessionRead>,
    );

    /// Every text that came from a session or from the project.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let memories = self.memories.iter_mut();
        let suggestions = self.suggestions.iter_mut();
        suggestions
            .flat_map(Suggested::texts_mut)
            .chain(memories.map(|memory| &mut memory.about))
    }
}

/// The settings of reflection that the owner sets on its page, all from their own config.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReflectionSettings {
    /// Whether Servo reads finished sessions by itself.
    pub auto: bool,
    pub every_minutes: u64,
    pub idle_hours: u64,
    /// The most that it costs in a day, in millionths of a US dollar.
    pub day_micros: u64,
    /// Without one it is a small model of the provider that the session ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl ReflectionSettings {
    #[must_use]
    pub fn new(auto: bool, every_minutes: u64, idle_hours: u64, day_micros: u64) -> Self {
        Self {
            auto,
            every_minutes,
            idle_hours,
            day_micros,
            model: None,
        }
    }

    with_fields!(with_model => model: Option<String>);
}

/// What a suggestion is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SuggestionKind {
    /// A line in the files that tell agents how to work in the project.
    Instructions,
    /// To take one out of them.
    OldInstructions,
    /// A command that is denied, or that the owner is asked about.
    Permission,
    /// A command at the end of each turn.
    Hook,
    Workflow,
    Agent,
    Skill,
    /// A correction of something outside the project, such as a ticket.
    Outside,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// What the owner made of a suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SuggestionState {
    Waits,
    Accepted,
    Declined,
}

/// A suggestion as a list has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Suggested {
    pub id: String,
    /// The folder that was asked about.
    pub cwd: PathBuf,
    pub kind: SuggestionKind,
    /// Whether it changes one that is there, where the kind is a file of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes: bool,
    pub title: String,
    /// What it does, where the title is only a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// The file it is for, or the service that has the ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    pub state: SuggestionState,
    /// When it was made, in seconds since 1970.
    pub at: i64,
    /// When it was accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<i64>,
    /// When the owner had to say it again after that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeated_at: Option<i64>,
    /// How many sessions were read after it was accepted.
    #[serde(default)]
    pub read_since: u64,
    /// The first thing that the owner said about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// Whether they did by hand what it is for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
    /// The session that showed it, while it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Where an accepted one went, when that was noted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<SuggestionMade>,
}

impl Suggested {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        cwd: impl Into<PathBuf>,
        kind: SuggestionKind,
        title: impl Into<String>,
        state: SuggestionState,
        at: i64,
    ) -> Self {
        Self {
            id: id.into(),
            cwd: cwd.into(),
            kind,
            changes: false,
            title: title.into(),
            about: None,
            place: None,
            state,
            at,
            decided_at: None,
            repeated_at: None,
            read_since: 0,
            said: None,
            by_hand: false,
            session: None,
            made: None,
        }
    }

    with_fields!(
        with_changes => changes: bool,
        with_about => about: Option<String>,
        with_place => place: Option<String>,
        with_decided_at => decided_at: Option<i64>,
        with_repeated_at => repeated_at: Option<i64>,
        with_read_since => read_since: u64,
        with_said => said: Option<String>,
        with_by_hand => by_hand: bool,
        with_session => session: Option<SessionId>,
        with_made => made: Option<SuggestionMade>,
    );

    /// Every text of it that came from a session or from the project.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let more = self.about.iter_mut().chain(&mut self.said);
        [&mut self.title].into_iter().chain(more)
    }
}

/// Where an accepted suggestion went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionMade {
    /// The branch that has it as a commit. Without one it is in the files that are open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The pull request that Servo opened for the branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<SuggestionPull>,
    /// Whether it can be taken back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_undo: bool,
}

impl SuggestionMade {
    #[must_use]
    pub fn new(branch: Option<String>, pull: Option<SuggestionPull>, can_undo: bool) -> Self {
        Self {
            branch,
            pull,
            can_undo,
        }
    }
}

/// The pull request of a branch with suggestions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionPull {
    pub number: u64,
    pub url: String,
}

impl SuggestionPull {
    #[must_use]
    pub fn new(number: u64, url: impl Into<String>) -> Self {
        Self {
            number,
            url: url.into(),
        }
    }
}

/// A change that reflection made to a memory, which still stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LearnedMemory {
    pub cwd: PathBuf,
    /// The memory, for [`ChangeMemory`](super::ChangeMemory).
    pub name: String,
    pub about: String,
    pub did: LearnedChange,
    pub session: SessionId,
    /// When, in seconds since 1970.
    pub at: i64,
}

impl LearnedMemory {
    #[must_use]
    pub fn new(
        cwd: impl Into<PathBuf>,
        name: impl Into<String>,
        about: impl Into<String>,
        did: LearnedChange,
        session: SessionId,
        at: i64,
    ) -> Self {
        Self {
            cwd: cwd.into(),
            name: name.into(),
            about: about.into(),
            did,
            session,
            at,
        }
    }
}

/// What reflection did to a memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LearnedChange {
    Added,
    Corrected,
    Removed,
}

/// A session that reflection read, the last time that it did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionRead {
    pub session: SessionId,
    pub cwd: PathBuf,
    /// When, in seconds since 1970.
    pub at: i64,
    pub suggestions: u64,
    pub memories: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
}

impl SessionRead {
    #[must_use]
    pub fn new(session: SessionId, cwd: impl Into<PathBuf>, at: i64) -> Self {
        Self {
            session,
            cwd: cwd.into(),
            at,
            suggestions: 0,
            memories: 0,
            cost_micros: None,
        }
    }

    with_fields!(
        with_suggestions => suggestions: u64,
        with_memories => memories: u64,
        with_cost_micros => cost_micros: Option<u64>,
    );
}

/// Read one suggestion whole, with what it would change now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSuggestion {
    /// The [`Suggested::cwd`].
    pub cwd: PathBuf,
    pub id: String,
}

impl ReadSuggestion {
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>, id: impl Into<String>) -> Self {
        Self {
            cwd: cwd.into(),
            id: id.into(),
        }
    }
}

/// One suggestion whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionDetail {
    pub suggestion: Suggested,
    /// What tells this change from another, for [`DecideSuggestion::seen`].
    pub seen: String,
    /// What it changes, one entry for each file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<SuggestionEdit>,
    /// Why it cannot be accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot: Option<String>,
    /// The words of it that the owner can change, when there are some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The steps of a workflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<PlannedStep>,
    /// What one run of a workflow may use, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<String>,
    /// What there is to know before it is accepted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// What speaks for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<SuggestionEvidence>,
    /// The model that wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Where it can go. Absent for what is no file of a project in git.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub places: Option<SuggestionPlaces>,
}

impl SuggestionDetail {
    #[must_use]
    pub fn new(suggestion: Suggested, seen: impl Into<String>) -> Self {
        Self {
            suggestion,
            seen: seen.into(),
            edits: Vec::new(),
            cannot: None,
            text: None,
            plan: Vec::new(),
            limits: None,
            notes: Vec::new(),
            evidence: Vec::new(),
            model: None,
            places: None,
        }
    }

    with_fields!(
        with_edits => edits: Vec<SuggestionEdit>,
        with_cannot => cannot: Option<String>,
        with_text => text: Option<String>,
        with_plan => plan: Vec<PlannedStep>,
        with_limits => limits: Option<String>,
        with_notes => notes: Vec<String>,
        with_evidence => evidence: Vec<SuggestionEvidence>,
        with_model => model: Option<String>,
        with_places => places: Option<SuggestionPlaces>,
    );

    /// Every text of it that came from a session or from the project, but for
    /// [`text`](Self::text), which goes back as it came.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let edits = self.edits.iter_mut().flat_map(SuggestionEdit::texts_mut);
        let evidence = self.evidence.iter_mut();
        self.suggestion
            .texts_mut()
            .chain(edits)
            .chain(self.plan.iter_mut().flat_map(PlannedStep::texts_mut))
            .chain(&mut self.cannot)
            .chain(evidence.flat_map(SuggestionEvidence::texts_mut))
    }
}

/// How a suggestion changes one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionEdit {
    /// From the top of the project, or what the ticket is called.
    pub path: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_new: bool,
    pub diff: FileDiff,
}

impl SuggestionEdit {
    #[must_use]
    pub fn new(path: impl Into<String>, is_new: bool, diff: FileDiff) -> Self {
        Self {
            path: path.into(),
            is_new,
            diff,
        }
    }

    /// Every line of the file.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let hunks: &mut [Hunk] = match &mut self.diff {
            FileDiff::Hunks { hunks } => hunks,
            _ => &mut [],
        };
        let lines = hunks.iter_mut().flat_map(|hunk| &mut hunk.lines);
        lines.map(|line| &mut line.text)
    }
}

/// One thing that speaks for a suggestion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionEvidence {
    /// What the part is called, such as `You said`.
    pub title: String,
    /// What there is to say about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What somebody typed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// When the quotes are from, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

impl SuggestionEvidence {
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            note: None,
            quotes: Vec::new(),
            commands: Vec::new(),
            at: None,
        }
    }

    with_fields!(
        with_note => note: Option<String>,
        with_quotes => quotes: Vec<String>,
        with_commands => commands: Vec<String>,
        with_at => at: Option<i64>,
    );

    /// Every text of it that came from a session.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let quotes = self.quotes.iter_mut();
        self.note.iter_mut().chain(quotes).chain(&mut self.commands)
    }
}

/// The branches that an accepted suggestion can go to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionPlaces {
    /// What a new branch would be called.
    pub branch: String,
    /// The branch that the last accepted one went to, while it has no pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// The branch that is checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// Whether Servo can ask GitHub for a pull request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_pull: bool,
}

impl SuggestionPlaces {
    #[must_use]
    pub fn new(branch: impl Into<String>) -> Self {
        Self {
            branch: branch.into(),
            last: None,
            open: None,
            can_pull: false,
        }
    }

    with_fields!(
        with_last => last: Option<String>,
        with_open => open: Option<String>,
        with_can_pull => can_pull: bool,
    );
}

/// Say what the owner makes of a suggestion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DecideSuggestion {
    /// The [`Suggested::cwd`].
    pub cwd: PathBuf,
    pub id: String,
    /// The [`SuggestionDetail::seen`] that they had in front of them. To accept needs it, and
    /// when the change is another by now, nothing is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    pub decision: SuggestionDecision,
}

impl DecideSuggestion {
    #[must_use]
    pub fn new(
        cwd: impl Into<PathBuf>,
        id: impl Into<String>,
        decision: SuggestionDecision,
    ) -> Self {
        Self {
            cwd: cwd.into(),
            id: id.into(),
            seen: None,
            decision,
        }
    }

    with_fields!(with_seen => seen: Option<String>);
}

/// What the owner decides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "do", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SuggestionDecision {
    /// Make the change.
    Accept { to: SuggestionPlace },
    /// It is not suggested again.
    Decline,
    /// Take the last decision back, with the change that it made.
    TakeBack,
    /// Change its words. It still waits then.
    Edit { text: String },
}

/// Where an accepted suggestion goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SuggestionPlace {
    /// A commit on a new branch, beside the files that are open.
    #[default]
    NewBranch,
    /// A commit on [`SuggestionPlaces::last`].
    LastBranch,
    /// The files that are open, without a commit. What is outside the project goes here too.
    OpenFiles,
}

/// What became of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SuggestionDecided {
    /// Where an accepted one went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<SuggestionMade>,
}

impl SuggestionDecided {
    #[must_use]
    pub fn new(made: Option<SuggestionMade>) -> Self {
        Self { made }
    }
}

/// Push a branch that has accepted suggestions, and open a pull request for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PullSuggestions {
    /// The [`Suggested::cwd`].
    pub cwd: PathBuf,
    /// The [`SuggestionMade::branch`].
    pub branch: String,
}

impl PullSuggestions {
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>, branch: impl Into<String>) -> Self {
        Self {
            cwd: cwd.into(),
            branch: branch.into(),
        }
    }
}

/// Say that a session, which was opened for that, is there to talk a suggestion over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewSuggestion {
    /// The [`Suggested::cwd`].
    pub cwd: PathBuf,
    pub id: String,
    pub session: SessionId,
}

impl ReviewSuggestion {
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>, id: impl Into<String>, session: SessionId) -> Self {
        Self {
            cwd: cwd.into(),
            id: id.into(),
            session,
        }
    }
}
