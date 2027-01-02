//! A command that Servo runs for a plugin and that no model wrote as a `bash` call, and
//! the question whether a plugin's work may begin at all.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::ExitStatus;
use crate::protocol::{AgentWorktree, AskingView, WorkflowStart};

/// The most bytes of each of its outputs that [`LineRan`] has.
pub const LINE_OUTPUT_MAX: usize = 1024 * 1024;

/// Hears what a line prints while it runs: the end of its output so far, redacted.
pub type LineTap = Arc<dyn Fn(&str) + Send + Sync>;

/// One line for `bash`, held to the owner's rules, hooks, and sandbox as a line of the
/// model is.
///
/// Unless it is made [`with_commands`](Self::with_commands), it has no way to call the
/// session's own commands. It has no named shell.
#[derive(Clone)]
#[non_exhaustive]
pub struct PluginLine {
    /// The id of the plugin.
    pub plugin: String,
    pub line: String,
    /// What it is for, which hooks and the owner are shown.
    pub description: String,
    /// Where it runs, when that is not the session's own folder.
    pub dir: Option<PathBuf>,
    /// Variables it has besides those of the session's commands, or in their place.
    pub env: Vec<(String, String)>,
    /// An empty folder of its own in the state of the plugin, by its real path. The line
    /// may write there and has it as its temporary folder.
    pub own: PathBuf,
    /// It is stopped after this long.
    pub limit: Duration,
    pub tap: Option<LineTap>,
    /// Where its standard output goes, byte for byte, when that is not in [`LineRan`].
    pub file: Option<LineFile>,
    /// The worktree that it runs in, in the sandbox of a session that works there. `dir` is
    /// then a folder in it.
    pub worktree: Option<AgentWorktree>,
    /// What it reads from standard input, which is empty otherwise.
    pub input: Option<String>,
    /// Whether it may call the commands of the session, such as `memory` and `agent`, as a
    /// line of the model may. It can ask the owner no question.
    pub commands: bool,
    /// The view of an MCP server that wants it, which a question about the line names.
    pub view: Option<AskingView>,
}

/// A file that takes what a line prints.
///
/// The host writes it, and not the line: so a plugin can keep a file that only the sandbox
/// of the line may read, in a place that the line may not write.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LineFile {
    /// Its path. One that is there already is refused.
    pub path: PathBuf,
    /// The most bytes. A line that prints more is stopped, and `cut` says so.
    pub most: u64,
}

impl LineFile {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, most: u64) -> Self {
        Self {
            path: path.into(),
            most,
        }
    }
}

impl PluginLine {
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        line: impl Into<String>,
        description: impl Into<String>,
        own: impl Into<PathBuf>,
        limit: Duration,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            line: line.into(),
            description: description.into(),
            dir: None,
            env: Vec::new(),
            own: own.into(),
            limit,
            tap: None,
            file: None,
            worktree: None,
            input: None,
            commands: false,
            view: None,
        }
    }

    with_fields!(
        with_dir => dir: Option<PathBuf>,
        with_env => env: Vec<(String, String)>,
        with_tap => tap: Option<LineTap>,
        with_file => file: Option<LineFile>,
        with_worktree => worktree: Option<AgentWorktree>,
        with_input => input: Option<String>,
        with_commands => commands: bool,
        with_view => view: Option<AskingView>,
    );
}

impl std::fmt::Debug for PluginLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginLine")
            .field("plugin", &self.plugin)
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

/// What became of a [`PluginLine`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LineOutcome {
    /// It never ran: a rule, a hook, or the owner said no. The text says who and why.
    Refused(String),
    Ran(LineRan),
    /// It was called off before it ended.
    Cancelled,
}

/// A line that ran, with what it printed. Both outputs are redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LineRan {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
    /// Why Servo stopped it, when it did.
    pub stopped: Option<String>,
    /// Whether it printed more than what is here.
    pub cut: bool,
}

impl LineRan {
    #[must_use]
    pub fn new(status: ExitStatus, stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            status,
            stdout: stdout.into(),
            stderr: stderr.into(),
            stopped: None,
            cut: false,
        }
    }

    with_fields!(
        with_stopped => stopped: Option<String>,
        with_cut => cut: bool,
    );
}

/// Work that a command is about to begin and that the owner says yes to first, in every
/// permission mode.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StartRequest {
    /// The command as a permission entry names it, such as `workflow`, `start`, and a
    /// name. An `allow` entry that spells out its first two words answers for the owner.
    pub argv: Vec<String>,
    /// What the owner is asked, in one line.
    pub question: String,
    /// What would begin, a line each.
    pub about: Vec<String>,
    /// The workflow that would start, when that is what they are asked.
    pub workflow: Option<Box<WorkflowStart>>,
    /// Whether an answer can be kept for `argv`. It cannot when the same words can mean
    /// something else the next time.
    pub keeps: bool,
    /// Whether the owner is asked even when an answer for `argv` was kept.
    pub asks: bool,
}

impl StartRequest {
    #[must_use]
    pub fn new(argv: Vec<String>, question: impl Into<String>) -> Self {
        Self {
            argv,
            question: question.into(),
            about: Vec::new(),
            workflow: None,
            keeps: false,
            asks: false,
        }
    }

    /// Whether `workflow` may start.
    #[must_use]
    pub fn of_workflow(argv: Vec<String>, workflow: WorkflowStart) -> Self {
        let mut request = Self::new(argv, workflow.question()).with_about(workflow.lines());
        request.workflow = Some(Box::new(workflow));
        request
    }

    with_fields!(
        with_about => about: Vec<String>,
        with_keeps => keeps: bool,
        with_asks => asks: bool,
    );
}
