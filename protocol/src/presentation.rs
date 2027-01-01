//! How a surface presents a session, and where a new or forked one works.

use serde::{Deserialize, Serialize};

use crate::changes::ChangedFile;
use crate::{
    CommandLevel, EditingMode, KeyNames, Logo, Notifications, PromptLights, Rows, SessionId,
    SubmitWhileRunning, ThinkingVerbosity, TranscriptVerbosity,
};

/// Whether a new session works in a git worktree of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeChoice {
    /// Follow the `worktree.auto` setting: a session in a main checkout may be
    /// moved into a new worktree before its first prompt, through
    /// [`SessionControl::before_first_send`].
    #[default]
    Auto,
    /// Work in the directory itself, whatever the setting says.
    Off,
    /// Create a worktree branched from the directory's HEAD now and work there,
    /// under the given name or a random one.
    New(Option<String>),
}

/// How a frontend should present a workspace's session.
///
/// A resumed session runs where it was stored, so its surface reads the
/// presentation settings of that workspace rather than those of the directory the
/// resume was typed in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Presentation {
    /// How much of a command the surface shows by default.
    pub commands: CommandLevel,
    /// How much working the transcript folds into a summary.
    pub transcript: TranscriptVerbosity,
    /// What a line sent while a turn runs does by default.
    pub submit_while_running: SubmitWhileRunning,
    /// How keys edit the line in the prompt field.
    pub editing_mode: EditingMode,
    /// Whether changed lines are filled with a color where they are shown.
    #[serde(default = "on")]
    pub diff_tint: bool,
    /// What the person is told while they look elsewhere, and how. A host from before it
    /// had this says nothing of it.
    #[serde(default)]
    pub notifications: Notifications,
    /// How much of a thought the surface shows while the model has it.
    #[serde(default)]
    pub thinking: ThinkingVerbosity,
    /// The most columns the conversation takes, or `None` for all there are.
    #[serde(default = "widest")]
    pub max_width: Option<u16>,
    /// Whether an empty conversation shows a tip.
    #[serde(default = "on")]
    pub tips: bool,
    /// Whether new text fades in, and what is only news fades out.
    #[serde(default = "on")]
    pub motion: bool,
    /// Whether the terminal's tab says how the session stands.
    #[serde(default = "on")]
    pub tab_status: bool,
    /// Whether misspelled words of a message are marked.
    #[serde(default = "on")]
    pub spelling: bool,
    /// The lights around the prompt.
    #[serde(default)]
    pub prompt_lights: PromptLights,
    /// What an empty conversation has behind it.
    #[serde(default)]
    pub logo: Logo,
    /// The most options a completion list shows at once, or 0 for no list.
    #[serde(default = "most_completions")]
    pub max_completions: u8,
    /// How the keys that the surface teaches are named.
    #[serde(default)]
    pub key_names: KeyNames,
    /// What the title line and the status line show. It never leaves the process: it can
    /// name programs to run, and a surface runs only those of the config it read itself.
    #[serde(skip)]
    pub rows: Rows,
}

/// The most columns the conversation takes until config says otherwise.
fn widest() -> Option<u16> {
    Some(120)
}

/// The options a completion list shows until config says otherwise.
fn most_completions() -> u8 {
    8
}

/// What a flag is until config says otherwise, and what a peer that does not know it does.
fn on() -> bool {
    true
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            commands: CommandLevel::default(),
            transcript: TranscriptVerbosity::default(),
            submit_while_running: SubmitWhileRunning::default(),
            editing_mode: EditingMode::default(),
            diff_tint: on(),
            notifications: Notifications::default(),
            thinking: ThinkingVerbosity::default(),
            max_width: widest(),
            tips: on(),
            motion: on(),
            tab_status: on(),
            spelling: on(),
            prompt_lights: PromptLights::default(),
            max_completions: most_completions(),
            key_names: KeyNames::default(),
            logo: Logo::default(),
            rows: Rows::default(),
        }
    }
}

impl Presentation {
    with_fields!(
        with_commands => commands: CommandLevel,
        with_transcript => transcript: TranscriptVerbosity,
        with_submit_while_running => submit_while_running: SubmitWhileRunning,
        with_editing_mode => editing_mode: EditingMode,
        with_diff_tint => diff_tint: bool,
        with_notifications => notifications: Notifications,
        with_thinking => thinking: ThinkingVerbosity,
        with_max_width => max_width: Option<u16>,
        with_tips => tips: bool,
        with_motion => motion: bool,
        with_tab_status => tab_status: bool,
        with_spelling => spelling: bool,
        with_prompt_lights => prompt_lights: PromptLights,
        with_max_completions => max_completions: u8,
        with_key_names => key_names: KeyNames,
        with_logo => logo: Logo,
        with_rows => rows: Rows,
    );
}

/// Which files a fork starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForkFiles {
    /// As they were at the end of the turn it is forked at.
    Turn,
    /// As they are now.
    Now,
}

impl ForkFiles {
    /// Read what a command line calls it.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Turn, Self::Now]
            .into_iter()
            .find(|files| files.as_str() == name)
    }

    /// What a command line calls it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Now => "now",
        }
    }
}

/// What a person chooses between when a session went on after the turn it is forked at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkStart {
    /// The turn the fork ends on, counted from 1.
    pub turn: u32,
    /// The files that are not as that turn left them. With none, and `unknown` absent, there
    /// is nothing to choose.
    pub changed: Vec<ChangedFile>,
    /// Why the files as that turn left them are not known, as the end of a sentence. The
    /// fork can then only start with the files as they are now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

impl ForkStart {
    /// A fork at `turn` with nothing to choose.
    #[must_use]
    pub fn new(turn: u32) -> Self {
        Self {
            turn,
            ..Self::default()
        }
    }

    /// Whether [`ForkOpts::files`] has to say which files the fork gets.
    #[must_use]
    pub fn is_choice(&self) -> bool {
        self.unknown.is_some() || !self.changed.is_empty()
    }

    with_fields!(
        with_changed => changed: Vec<ChangedFile>,
        with_unknown => unknown: Option<String>,
    );
}

/// What is new in a fork that has a worktree of its own, for a person to look at before it
/// is taken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkChanges {
    /// The fork.
    pub session: SessionId,
    /// The branch it works on.
    pub branch: String,
    /// The checkout it was forked from, which the changes go into.
    pub to: String,
    /// What differs from what the fork started with, or from what was taken last. Empty when
    /// nothing is new.
    pub files: Vec<ChangedFile>,
    /// What changed and is never taken: submodules, and files that configure Servo.
    pub left_out: Vec<String>,
    /// The files that do not fit what is in `to` now. With any, nothing can be taken.
    pub misfits: Vec<String>,
    /// What still runs in either session and may be writing files, as a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<String>,
    /// What a take is told that the person saw. Only whoever made it knows what it means.
    pub seen: String,
}

impl ForkChanges {
    /// The changes of the fork `session` on `branch`, which go into `to`.
    #[must_use]
    pub fn new(
        session: SessionId,
        branch: impl Into<String>,
        to: impl Into<String>,
        seen: impl Into<String>,
    ) -> Self {
        Self {
            session,
            branch: branch.into(),
            to: to.into(),
            files: Vec::new(),
            left_out: Vec::new(),
            misfits: Vec::new(),
            busy: None,
            seen: seen.into(),
        }
    }

    with_fields!(
        with_files => files: Vec<ChangedFile>,
        with_left_out => left_out: Vec<String>,
        with_misfits => misfits: Vec<String>,
        with_busy => busy: Option<String>,
    );
}
