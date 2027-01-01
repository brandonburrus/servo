//! Sessions a plugin can start, and the turn it can ask one for.
//!
//! A command or a hook runs *inside* a session, so the handle it is given is a
//! [`SessionOps`]: it can start a child, but it has no way to send to the session
//! it is itself running in, which is busy running it. A child the plugin started
//! is a full handle of its own, and asking it for a turn is how a plugin reads a
//! result.
//!
//! A full [`SessionHandle`] is what a frontend drives and what a slash command is
//! run against: [`send`](SessionDriver::send) starts a turn without waiting for
//! it, [`subscribe`](SessionDriver::subscribe) watches the events as the session
//! writes them, and [`interrupt`](SessionDriver::interrupt) stops what is running.
//! The driving calls are refused when made from inside a turn of that session.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use crate::agents::{AgentInfo, AgentLoad, ChildHandle};
use crate::assignment::Assignment;
use crate::attention::Standing;
use crate::changes::{ChangeSet, ChangeView, FileDiff};
use crate::frontend::Completions;
use crate::hooks::{ElicitationOutcome, ElicitationRequest, HookOutcome, HookPayload};
use crate::hosted::{HostedJob, HostedWork, JobPost};
use crate::lines::{LineOutcome, PluginLine, StartRequest};
use crate::protocol::{
    AgentDefinition, AgentWorktree, ApprovalDecision, ApprovalId, ApprovalPolicy, ChildSpawnSpec,
    CommandFilter, ContextEdit, ContextInfo, ContextPart, ContextUse, DEFAULT_MAX_DEPTH, Event,
    ForkTake, GrantDecision, GrantId, ModelRole, PermissionId, PermissionMode, PromptSection,
    QuestionId, QuestionReply, QuestionRequest, QueueId, QueuedInput, ReasoningEffort, SessionId,
    SessionSnapshot, SpendLimits, StoppedBy, TurnId, TurnReason, UnsentInput, prompt_shares,
};
use crate::spending::{SpendingReport, SpendingTotals};
use async_trait::async_trait;

use crate::view::{BlockPage, BlocksFrom, ViewChange, ViewMoment};
use crate::warning::Warning;
use futures::future::BoxFuture;
use futures::stream::BoxStream;

use crate::{
    Error, GlobCheck, PermissionAnswer, PermissionCheck, PermissionPattern, PermissionReport,
    Result, estimate_tokens,
};

pub(crate) use crate::paths::PLUGIN_STATE_DIR;

/// Whose files an agent works on.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentWorkspace {
    /// Those of the session that starts it.
    #[default]
    Given,
    /// Those of a git worktree of its own, which is made for it.
    Own,
    /// Those of this worktree, from [`start_worktree`](SessionOps::start_worktree), which it
    /// does not own.
    Shared(AgentWorktree),
}

impl AgentWorkspace {
    /// A worktree of its own when `own` says so, and else what it is given.
    #[must_use]
    pub fn own_if(own: bool) -> Self {
        if own { Self::Own } else { Self::Given }
    }
}

/// What a plugin asks for when it starts a session of its own: a child with
/// [`spawn`](SessionOps::spawn), or an agent with
/// [`start_child`](SessionOps::start_child).
///
/// A child takes less than an agent. What the one that is asked for does not take is refused,
/// see [`check_child`](Self::check_child) and [`check_agent`](Self::check_agent).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ChildSpec {
    /// The first thing the child is told. It is sent as one turn.
    pub task: String,
    /// The system prompt the child runs on, when it is not the one this session
    /// was built with. It replaces the base block; the command index is still
    /// appended.
    pub system_prompt: Option<String>,
    /// The model the child asks, when it is not the one this session uses. The
    /// name is the `provider/model` form config uses.
    pub model: Option<String>,
    /// The configured role the child's model comes from when `model` names none.
    pub model_role: ModelRole,
    /// Whether the child is offered no tool at all, and refuses any call it makes
    /// anyway. A filter hides plugin commands; this also withholds the shell, for a
    /// child that reads untrusted text and must never run what it reads.
    pub no_tools: bool,
    /// Which commands the child may see and run.
    pub commands: CommandFilter,
    /// The directory the child works in, when it is not the parent's.
    pub cwd: Option<PathBuf>,
    /// The deepest child that may be started below the one being spawned, counted
    /// the way [`SessionHandle::depth`] counts. A session already at this depth
    /// cannot spawn.
    pub max_depth: u8,
    /// Text added to the system prompt after the base block, for a child that keeps
    /// it: what a definition says about the job.
    #[serde(default)]
    pub instructions: Option<String>,
    /// The skills an agent has read when it starts, by name. The host puts what they say
    /// in its system prompt, before the instructions.
    #[serde(default)]
    pub skills: Vec<String>,
    /// The effort the child's requests ask for, when it is not its model's default.
    #[serde(default)]
    pub effort: Option<ReasoningEffort>,
    /// What listings call an agent.
    #[serde(default)]
    pub label: Option<String>,
    /// The definition an agent is started from.
    #[serde(default)]
    pub definition: Option<AgentDefinition>,
    /// Start an agent with a copy of this session's conversation, on this session's
    /// own system prompt and model.
    #[serde(default)]
    pub fork: bool,
    /// Whose files an agent works on.
    #[serde(default)]
    pub workspace: AgentWorkspace,
    /// Give an agent no write access to the project. A child of a read-only session
    /// is read-only whether this is set or not.
    #[serde(default)]
    pub read_only: bool,
    /// Start a read-only agent even where nothing can hold it to that.
    #[serde(default)]
    pub allow_unenforced_read_only: bool,
    /// What the agent and everything below it may spend.
    #[serde(default)]
    pub limits: SpendLimits,
    /// How many agents may work at once below the top session. Only what the top
    /// session asks counts.
    #[serde(default)]
    pub max_running: Option<usize>,
    /// What the agent works for, when that is not the session it is started from. Every
    /// ending of it goes there, and nothing is delivered to the session.
    #[serde(skip)]
    pub assignment: Option<Assignment>,
    /// The step of a workflow that the agent does, as `Test#3`, for the session's record.
    #[serde(default)]
    pub step: Option<String>,
    /// The run that `step` is of, for the same record and for lists of agents.
    #[serde(default)]
    pub workflow: Option<crate::protocol::RunOfWorkflow>,
    /// The number of the [hosted job](crate::HostedJob) that the agent works for. What it
    /// spends counts toward the limits of that job too.
    #[serde(skip)]
    pub job: Option<String>,
    /// The program that does the task, in place of a session.
    #[serde(default)]
    pub program: Option<crate::protocol::AgentProgram>,
    /// What the agent reads with its task and the session that starts it does not, because it
    /// has that already. It is in the log of the agent alone.
    #[serde(skip)]
    pub brief: AgentBrief,
}

/// What an agent reads after its task, from [`ChildSpec::brief`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentBrief {
    /// More of the message that holds the task, with the authority that the task has. Empty
    /// for no more.
    pub text: String,
    /// What comes with that message and is not from the owner.
    pub beside: Vec<crate::OutsideText>,
}

impl AgentBrief {
    #[must_use]
    pub fn new(text: impl Into<String>, beside: Vec<crate::OutsideText>) -> Self {
        Self {
            text: text.into(),
            beside,
        }
    }
}

/// A worktree that a plugin asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SharedWorktree {
    pub worktree: AgentWorktree,
    /// The folder in it that is the one the session works in.
    pub dir: PathBuf,
    /// What the host found and whoever asked should know.
    pub notes: Vec<String>,
}

impl SharedWorktree {
    #[must_use]
    pub fn new(worktree: AgentWorktree, dir: impl Into<PathBuf>, notes: Vec<String>) -> Self {
        Self {
            worktree,
            dir: dir.into(),
            notes,
        }
    }
}

/// What is in a worktree that is over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorktreeLeft {
    /// Lines that Servo vouches for: the branch, how much changed, and where the worktree is
    /// when it stays.
    pub facts: Vec<String>,
    /// Whether its branch has commits that were made in it.
    pub committed: bool,
    /// The files that nobody committed, which it still has. A command named them.
    pub uncommitted: Vec<String>,
}

impl WorktreeLeft {
    #[must_use]
    pub fn new(facts: Vec<String>, committed: bool, uncommitted: Vec<String>) -> Self {
        Self {
            facts,
            committed,
            uncommitted,
        }
    }
}

impl ChildSpec {
    /// A child that runs `task` with every command the parent has.
    #[must_use]
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            system_prompt: None,
            model: None,
            model_role: ModelRole::Default,
            no_tools: false,
            commands: CommandFilter::All,
            cwd: None,
            max_depth: DEFAULT_MAX_DEPTH,
            instructions: None,
            skills: Vec::new(),
            effort: None,
            label: None,
            definition: None,
            fork: false,
            workspace: AgentWorkspace::Given,
            read_only: false,
            allow_unenforced_read_only: false,
            limits: SpendLimits::default(),
            max_running: None,
            assignment: None,
            step: None,
            workflow: None,
            job: None,
            program: None,
            brief: AgentBrief::default(),
        }
    }

    with_fields!(
        with_instructions => instructions: Option<String>,
        with_skills => skills: Vec<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_label => label: Option<String>,
        with_definition => definition: Option<AgentDefinition>,
        with_fork => fork: bool,
        with_workspace => workspace: AgentWorkspace,
        with_read_only => read_only: bool,
        with_allow_unenforced_read_only => allow_unenforced_read_only: bool,
        with_limits => limits: SpendLimits,
        with_max_running => max_running: Option<usize>,
        with_assignment => assignment: Option<Assignment>,
        with_step => step: Option<String>,
        with_workflow => workflow: Option<crate::protocol::RunOfWorkflow>,
        with_job => job: Option<String>,
        with_program => program: Option<crate::protocol::AgentProgram>,
        with_brief => brief: AgentBrief,
    );

    /// Refuse what only an agent takes: a child that is none would start without it.
    ///
    /// # Errors
    ///
    /// The spec asks for something that [`SessionOps::spawn`] does not give.
    pub fn check_child(&self) -> Result<()> {
        // No `..`, so that a new field is placed here.
        let Self {
            task: _,
            system_prompt: _,
            model: _,
            model_role: _,
            no_tools: _,
            commands: _,
            cwd: _,
            max_depth: _,
            limits: _,
            instructions,
            skills,
            effort,
            label,
            definition,
            fork,
            workspace,
            read_only,
            allow_unenforced_read_only,
            max_running,
            assignment,
            step,
            workflow,
            job,
            program,
            brief,
        } = self;
        let given = [
            (*fork, "a copy of this conversation"),
            (*workspace != AgentWorkspace::Given, "a worktree"),
            (
                *read_only || *allow_unenforced_read_only,
                "read-only access",
            ),
            (effort.is_some(), "an effort"),
            (instructions.is_some(), "instructions"),
            (!skills.is_empty(), "skills"),
            (*brief != AgentBrief::default(), "a brief"),
            (label.is_some(), "a label"),
            (definition.is_some(), "a definition"),
            (max_running.is_some(), "a limit on running agents"),
            (assignment.is_some() || job.is_some(), "work for a job"),
            (step.is_some() || workflow.is_some(), "a step of a workflow"),
            (program.is_some(), "a program"),
        ];
        match given.into_iter().find(|(is_given, _)| *is_given) {
            None => Ok(()),
            Some((_, what)) => Err(Error::Invalid(format!(
                "only an agent can have {what}; start one with start_child"
            ))),
        }
    }

    /// Refuse what an agent cannot have at once.
    ///
    /// # Errors
    ///
    /// The spec asks for a copy of the conversation with a setup of its own, or for a
    /// read-only agent with a worktree of its own.
    pub fn check_agent(&self) -> Result<()> {
        let own_setup = self.system_prompt.is_some()
            || self.instructions.is_some()
            || !self.skills.is_empty()
            || self.model.is_some()
            || self.effort.is_some()
            || self.definition.is_some();
        if self.fork && own_setup {
            return Err(Error::Invalid(
                "a copy of this conversation keeps its model, effort and instructions".to_owned(),
            ));
        }
        if self.read_only && self.workspace == AgentWorkspace::Own {
            return Err(Error::Invalid(
                "a read-only agent cannot have a worktree".to_owned(),
            ));
        }
        Ok(())
    }

    /// What the log keeps of it, with what may be a secret taken out by `redact`. `granted` is
    /// the commands that the child came up with, once it did.
    ///
    /// The host adds what it found out: the worktree it made, whether anything holds a
    /// read-only agent to that, and the version of a program.
    #[must_use]
    pub fn record(
        &self,
        granted: Option<&[String]>,
        redact: impl Fn(&str) -> String,
    ) -> ChildSpawnSpec {
        // No `..`, so that a new field is recorded, or said not to be.
        let Self {
            task,
            system_prompt,
            model,
            model_role,
            no_tools,
            commands,
            cwd,
            max_depth,
            instructions,
            skills,
            effort,
            definition,
            fork,
            workspace,
            read_only,
            limits,
            max_running,
            step,
            workflow,
            // The event that holds the record has them, or the run and the job they are of.
            label: _,
            assignment: _,
            job: _,
            // It is in the agent's own log.
            brief: _,
            // The host says how each came out.
            allow_unenforced_read_only: _,
            program: _,
        } = self;
        let mut record = ChildSpawnSpec::new(redact(task));
        record.system_prompt = system_prompt.as_deref().map(&redact);
        record.model.clone_from(model);
        record.model_role = (*model_role != ModelRole::Default).then_some(*model_role);
        record.no_tools = *no_tools;
        record.commands = commands.clone();
        record.granted = granted.map(<[String]>::to_vec);
        record.cwd = cwd.as_ref().map(|cwd| cwd.display().to_string());
        record.max_depth = *max_depth;
        record.instructions = instructions.as_deref().map(&redact);
        record.skills = skills.iter().map(|name| redact(name)).collect();
        record.effort.clone_from(effort);
        record.definition.clone_from(definition);
        record.fork = *fork;
        record.worktree = match workspace {
            AgentWorkspace::Shared(worktree) => Some(worktree.clone()),
            AgentWorkspace::Given | AgentWorkspace::Own => None,
        };
        record.read_only = *read_only;
        record.limits = *limits;
        record.max_running = *max_running;
        record.step = step.as_deref().map(&redact);
        record.workflow.clone_from(workflow);
        record
    }

    /// What an agent is opened with again: `task`, and otherwise what [`record`](Self::record)
    /// kept.
    #[must_use]
    pub fn recorded(record: &ChildSpawnSpec, task: String) -> Self {
        // No `..`, so that a new field comes back too.
        let ChildSpawnSpec {
            // What it was first told.
            task: _,
            system_prompt,
            model,
            model_role,
            no_tools,
            commands,
            // The host reads the commands it came up with from the record.
            granted: _,
            cwd,
            max_depth,
            instructions,
            skills,
            effort,
            definition,
            fork,
            read_only,
            unenforced,
            limits,
            worktree,
            max_running,
            step,
            workflow,
            program,
        } = record.clone();
        Self {
            task,
            system_prompt,
            model,
            model_role: model_role.unwrap_or_default(),
            no_tools,
            commands,
            cwd: cwd.map(PathBuf::from),
            max_depth,
            instructions,
            skills,
            effort,
            label: None,
            definition,
            fork,
            workspace: match worktree {
                None => AgentWorkspace::Given,
                Some(worktree) if worktree.shared => AgentWorkspace::Shared(worktree),
                Some(_) => AgentWorkspace::Own,
            },
            read_only,
            allow_unenforced_read_only: unenforced,
            limits,
            max_running,
            assignment: None,
            step,
            workflow,
            job: None,
            program: program.map(|program| program.name),
            brief: AgentBrief::default(),
        }
    }

    /// Run the child on a system prompt of its own.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Ask the child's turns of another model.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Ask the child's turns of a configured role rather than the spawning
    /// session's model. A `with_model` still outranks it.
    #[must_use]
    pub fn with_model_role(mut self, role: ModelRole) -> Self {
        self.model_role = role;
        self
    }

    /// Offer the child no tool: its requests carry none, and a call it makes
    /// anyway is answered with a refusal and never runs. The session still has its
    /// one `bash` tool; the child is simply not given it.
    #[must_use]
    pub fn without_tools(mut self) -> Self {
        self.no_tools = true;
        self
    }

    /// Restrict the commands the child may see.
    #[must_use]
    pub fn with_commands(mut self, commands: CommandFilter) -> Self {
        self.commands = commands;
        self
    }

    /// Run the child somewhere other than the parent's directory.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The depth a spawn may reach, counted the way [`SessionHandle::depth`] counts
    /// rather than as a number of levels below the spawning session: a parent at
    /// depth 0 given `1` may start one child, and that child cannot start another.
    #[must_use]
    pub fn with_max_depth(mut self, max_depth: u8) -> Self {
        self.max_depth = max_depth;
        self
    }
}

/// What a session is doing, as it knows it without waiting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Activity {
    /// Whether a turn or a person's command is running, a turn is queued, or the
    /// session is ending.
    pub busy: bool,
    /// Whether the session has ended: its hooks have run and its log is closed. One that
    /// this surface left, and that goes on, has not.
    pub ended: bool,
    /// How long the current turn has been running, when one is.
    pub turn_ms: Option<u64>,
    /// When the current turn started, in milliseconds since the Unix epoch, for a reader
    /// on another clock than this one.
    pub turn_started_at_ms: Option<u64>,
    /// The turn that ended last, when one has. Shared, because its text can be long and
    /// this is read often.
    pub last: Option<Arc<TurnOutcome>>,
    /// How many surfaces show the session, this one included, when it goes on without them
    /// in a process of its own. `None` for one that ends with the process of its surface.
    pub surfaces: Option<usize>,
    /// The workflow that is running in it, when one is.
    pub workflow: Option<crate::protocol::RunningWorkflow>,
}

impl Activity {
    with_fields!(
        with_busy => busy: bool,
        with_ended => ended: bool,
        with_turn_ms => turn_ms: Option<u64>,
        with_turn_started_at_ms => turn_started_at_ms: Option<u64>,
        with_last => last: Option<Arc<TurnOutcome>>,
        with_surfaces => surfaces: Option<usize>,
        with_workflow => workflow: Option<crate::protocol::RunningWorkflow>,
    );
}

/// Whose work a session's running turn is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOrigin {
    /// The owner's, in a session that they started.
    Owner,
    /// An agent's, in a session that another session started.
    Agent,
    /// A `servo run` that a command of another session started.
    Nested,
    /// An automation's, in a run that a time started.
    Automation,
    /// Text from somewhere else, such as an issue, is part of the turn, or a plugin
    /// started it.
    Outside,
}

/// Read-only facts about a session.
///
/// The handle a command is invoked with is the session that command is running
/// in. It is a [`SessionOps`], which has no `ask`: a session cannot answer while
/// it is waiting for its own command. A handle returned by
/// [`spawn`](SessionOps::spawn) is the child's, and asking it runs one turn. A
/// handle is a name for a session rather than a way of reaching it, so a full
/// handle refuses to ask the session the caller is running inside, however it was
/// come by.
#[async_trait]
pub trait SessionRef: Send + Sync {
    /// The id of the session this handle drives. It is also the name of its
    /// directory in the store.
    fn id(&self) -> SessionId;
    /// How far below the session that was started by hand this one sits. The
    /// session the owner started is 0, its child is 1, and so on.
    fn depth(&self) -> u8;
    /// The model the next turn asks, as `provider/model`.
    ///
    /// It is the session's own answer rather than the log's. A session that has
    /// been opened and not yet sent a turn has committed no `session.created`, so
    /// a reader of the log has nothing to show — and a surface shows the model it
    /// is about to ask before it asks it. A switch updates this, so what a handle
    /// reports is what the next turn will use.
    ///
    /// A handle that cannot say — one that only reproduces a stored log, or a
    /// test's stub — answers with nothing rather than guessing.
    fn model(&self) -> String {
        String::new()
    }
    /// The model the owner chose, as `provider/model`, while it does not answer and
    /// [`model`](Self::model) is a backup of it.
    fn main_model(&self) -> Option<String> {
        None
    }
    /// The directory the session works in, when the handle can say.
    ///
    /// Like [`model`](Self::model) it is the session's own answer: a session that
    /// has not sent a turn has committed no `session.created` to read it from,
    /// and a surface that just opened one in a new worktree has to show that
    /// worktree. A handle that cannot say answers `None`.
    fn cwd(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// The session's own directory in the store, when the handle can say.
    ///
    /// It holds the log and the host's files, so a plugin never writes at its top
    /// level: [`plugin_dir`](Self::plugin_dir) is the place a plugin keeps its
    /// own. A handle that cannot say, such as one that only reproduces a stored
    /// log or a test's stub, answers `None`.
    fn dir(&self) -> Option<PathBuf> {
        None
    }
    /// The session's background process service, when the host has one.
    ///
    /// A handle that only reproduces a stored log or a test's stub answers
    /// `None`.
    fn background(&self) -> Option<Arc<dyn crate::BackgroundProcesses>> {
        None
    }
    /// `text` with what the host would scrub from it removed.
    ///
    /// A plugin reading its own files, such as a job log, passes what it read
    /// through here before showing a person or the model. A handle without a
    /// redactor returns the text unchanged.
    fn redact_text(&self, text: &str) -> String {
        text.to_owned()
    }
    /// Where `plugin` keeps this session's state: `<session>/plugins/<plugin>`.
    ///
    /// The directory is not created. The host write-protects the parent from the
    /// commands the model runs, so a plugin may trust what it finds here, and
    /// removes it with the session. A fork does not copy it, because a plugin's
    /// state describes the session it was made in. `plugin` is the caller's own
    /// id: a plugin reaching into another's directory is a plugin the host
    /// already runs with full trust, and nothing here pretends otherwise.
    fn plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
        self.dir()
            .map(|dir| dir.join(PLUGIN_STATE_DIR).join(plugin))
    }
    /// The session at the top of the tree this one is part of: the one that a surface has
    /// open, when this is an agent's. It is this session itself when nothing is above it.
    fn top_id(&self) -> SessionId {
        self.id()
    }
    /// [`plugin_dir`](Self::plugin_dir) of the session at the [top](Self::top_id), for what
    /// holds for it and all of its agents.
    fn top_plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
        self.plugin_dir(plugin)
    }
    /// Whether all of `plugin`'s hooks are still being called in this session.
    ///
    /// A fail-open hook that errors, panics, runs past its timeout, or gives an
    /// answer its point cannot honour is turned off for the rest of the session
    /// by itself, while the plugin's other hooks keep running. This answers
    /// `false` when the whole plugin is off or any fail-open hook of it is off,
    /// and `true` when every hook it registered is still active. A slash command
    /// that works through its plugin's hooks, such as one that leaves something
    /// for a hook to deliver, asks first and refuses when this is `false`. A
    /// handle that cannot say answers `true`, as one with no hooks of its own
    /// does.
    fn hooks_active(&self, _plugin: &str) -> bool {
        true
    }
    /// What confines this session's commands, when the handle can say.
    ///
    /// A handle that only reproduces a stored log, or a test stub, answers with
    /// nothing rather than guessing; a live session reports its executor's posture.
    fn sandbox(&self) -> Option<crate::SandboxPosture> {
        None
    }
    /// The paths that a file a person attaches may not be read from: the protected paths
    /// and the resolved `sandbox.read_deny`, whether or not a sandbox runs.
    ///
    /// A denied folder stands for everything below it. A surface that reads a file for a
    /// person, from a pasted path say, checks the file it opened against these. `None`
    /// when the handle cannot say, and then only a file inside the session's own folder
    /// may be read.
    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        None
    }

    /// How this session answers approval requests, when the handle can say.
    fn approval_report(&self) -> Option<ApprovalReport> {
        None
    }
    /// What this session works for, when it is an agent that a plugin of the session
    /// above it started for work of its own.
    fn assignment(&self) -> Option<Assignment> {
        None
    }
    /// The work behind the newest [job](SessionOps::host_job) that `plugin` hosts in this
    /// session, also once it has ended. It is how a plugin finds its work again after a
    /// reload, which makes the plugin anew.
    fn hosted_work(&self, _plugin: &str) -> Option<Arc<dyn HostedWork>> {
        None
    }
    /// The reasoning effort the next turn will ask for, and the levels this
    /// model supports.
    ///
    /// A handle that cannot say — one that only reproduces a stored log, or a
    /// test's stub — answers with the default (no effort, no supported levels)
    /// rather than guessing.
    fn reasoning(&self) -> ReasoningInfo {
        ReasoningInfo::default()
    }
    /// The automation whose run this session is, when it is one and the handle can say.
    /// Nobody is there then, until the owner comes to see it.
    fn automation(&self) -> Option<crate::AutomationRun> {
        None
    }
    /// Whether a run is at work that may not reach the network, because somebody else can have
    /// a say in it ([`RunTerms::offline`](crate::RunTerms)). The sandbox holds its commands to
    /// that. A command that a plugin hosts runs outside the sandbox, so it asks this before it
    /// sends anything.
    fn is_offline(&self) -> bool {
        false
    }
    /// What a listing calls the session: the name a person gave it, else a generated
    /// one, else the first line of its first message. A handle that cannot say, and a
    /// session with nothing in it, answers `None`.
    fn title(&self) -> Option<String> {
        None
    }
    /// The other sessions of the owner's that this one waits for, as `wake` has it do.
    fn waits_for(&self) -> Vec<crate::SessionWait> {
        Vec::new()
    }
    /// Whether the session is working now, and how its last turn ended.
    ///
    /// Unlike [`wait_idle`](SessionDriver::wait_idle) it never waits. A handle that
    /// cannot say answers with an idle session that has finished nothing.
    fn activity(&self) -> Activity {
        Activity::default()
    }
    /// Whether the session's work is over and anything is left in it.
    ///
    /// Unlike [`activity`](Self::activity) it counts what will still have the session take
    /// a turn, such as an agent that works. A handle that cannot say claims nothing.
    fn standing(&self) -> Standing {
        Standing::default()
    }
}

/// Operations a command or hook runs on a session.
///
/// Nothing here drives the session: that is [`SessionDriver`].
#[async_trait]
pub trait SessionOps: SessionRef {
    /// Fire a hook point from inside a plugin without going through the
    /// session mailbox, which would refuse the reentrant call.
    async fn fire_hook(&self, _payload: HookPayload) -> HookOutcome {
        HookOutcome::Continue
    }

    /// The context that the hooks of `plugin` get in this session, for a part of that plugin
    /// that is no hook, such as its slash command. `None` for a handle that has none.
    fn plugin_ctx(&self, _plugin: &str) -> Option<crate::SessionCtx> {
        None
    }

    /// Ask the session to resolve an MCP elicitation request from inside a
    /// plugin hook without going through the session mailbox.
    async fn elicit(&self, _request: ElicitationRequest) -> ElicitationOutcome {
        ElicitationOutcome::declined("policy", Some("no_owner".to_owned()))
    }

    /// Ask the owner to let one background job listen on `ports` of this
    /// computer, and answer the ports it may use.
    ///
    /// The ports are validated, checked against `sandbox.network.listen` and the
    /// owner's earlier answers, and the owner is asked for the rest. A session
    /// that cannot grant ports refuses.
    async fn grant_listen(
        &self,
        _ports: &[u16],
        _command: &str,
        _call_id: Option<&crate::CallId>,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<u16>> {
        Err(crate::Error::Invalid(
            "this session cannot allow a local port".to_owned(),
        ))
    }

    /// Ask whether the model may do what `wants` says in the browser of an app: go to a site,
    /// run a script, give a page files, or take one from it.
    ///
    /// The configuration and the owner's earlier answers can settle it without a question.
    async fn ask_browser(
        &self,
        _wants: crate::GrantRequest,
        _call_id: Option<&crate::CallId>,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::BrowserAllowed> {
        Err(crate::Error::Invalid(
            "this session cannot use a browser".to_owned(),
        ))
    }

    /// Start a child, run its task, and hand back the handle that drives it.
    ///
    /// The child gets its own log directory, its own command socket, and a prompt
    /// whose index lists only the commands `spec.commands` allows. `spec.task` is
    /// its first turn, and this does not return until that turn is over: what a
    /// plugin asked a child to do is what it usually wants the answer to.
    /// [`ask`](SessionHandle::ask) continues the conversation.
    ///
    /// Dropping the returned future interrupts the child turn it started, so a
    /// plugin that is stopped does not leave the child working for nobody.
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned>;
    /// Start an agent: a child that works beside this session and reports back by
    /// itself.
    ///
    /// Returns once the agent has an id and is in this session's log, which is
    /// before its session exists when it has to wait for a slot. Whatever can be
    /// refused about the spec is refused here, and then nothing is left behind.
    async fn start_child(&self, _spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        Err(crate::Error::Invalid(
            "this session handle cannot start an agent".to_owned(),
        ))
    }
    /// Host work that goes on after the command that began it, as a job of this session.
    ///
    /// It is a job from the moment this returns. Whoever stops the session's jobs stops
    /// it, and the session's end does.
    async fn host_job(&self, _job: HostedJob) -> Result<Arc<dyn JobPost>> {
        Err(crate::Error::Invalid(
            "this session handle cannot host a job".to_owned(),
        ))
    }
    /// Run one line for a plugin, held to what holds a line of the model: the owner's
    /// rules, `tool_before` hooks, and the sandbox. It returns when the line has ended.
    async fn run_line(
        &self,
        _line: PluginLine,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<LineOutcome> {
        Err(crate::Error::Invalid(
            "this session handle cannot run a command".to_owned(),
        ))
    }
    /// Make a git worktree of the checkout that the session works in, with its files as they
    /// are now, for agents and [lines](Self::run_line) to share. `label` is what it is for,
    /// and part of the name of its branch.
    ///
    /// Whoever asks for it says when it is over with [`end_worktree`](Self::end_worktree).
    ///
    /// # Errors
    ///
    /// Why there is none, such as that the folder is in no repository.
    async fn start_worktree(&self, _label: &str) -> Result<SharedWorktree> {
        Err(crate::Error::Invalid(
            "this session makes no worktrees".to_owned(),
        ))
    }

    /// Say what is in a worktree that nothing works in any more. It is removed when that loses
    /// nothing, and its branch stays when it has commits. Asking again changes nothing.
    async fn end_worktree(&self, _worktree: &AgentWorktree) -> WorktreeLeft {
        WorktreeLeft::default()
    }

    /// Have the owner say yes to work that a command is about to begin, in every
    /// permission mode. An entry of the owner's, or an answer they gave before, can say
    /// it for them.
    ///
    /// # Errors
    ///
    /// Why it may not begin, in words for the model.
    async fn allow_start(
        &self,
        _start: StartRequest,
        _call_id: Option<&crate::CallId>,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session cannot ask its user".to_owned(),
        ))
    }
    /// Stop the [hosted job](Self::host_job) `id`, and wait until it has. `false` when no
    /// hosted job has that number. `by_owner` says who asked: the owner, or else the model.
    async fn stop_job(&self, _id: &str, _by_owner: bool) -> Result<bool> {
        Ok(false)
    }

    /// Have the model read `told`: before its next request while a turn runs, and otherwise in
    /// a turn of its own or with the next one, as `told` says.
    ///
    /// # Errors
    ///
    /// This handle can't, or the session is over.
    fn tell_model(&self, _told: Told) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot tell the model anything".to_owned(),
        ))
    }

    /// Leave a line for the next time the session asks the model. It starts no turn.
    fn leave_note(&self, _line: &str) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot leave the session a note".to_owned(),
        ))
    }
    /// Every agent below this session, each one's own agents right after it.
    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        Ok(Vec::new())
    }
    /// The agent this session names `id`, or `None` when it has none by that name.
    async fn agent(&self, _id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        Ok(None)
    }
    /// How busy the tree this session belongs to is.
    fn agent_load(&self) -> AgentLoad {
        AgentLoad::default()
    }
    /// Whether this session has no write access to its project.
    fn read_only(&self) -> bool {
        false
    }
    /// Keep the session's commands from changing its project, until
    /// [`release_project`](Self::release_project).
    ///
    /// The model's commands, its jobs, and the lines that a plugin runs for it can then
    /// write only where git shows nothing, and [`read_only`](Self::read_only) is true. What
    /// the owner types and what a plugin starts for itself is not held, and neither is what
    /// runs already. It holds over a resume. Asking again looks up the open folders again.
    ///
    /// # Errors
    ///
    /// Another plugin holds the project, or the session's sandbox could not be made for it.
    async fn hold_project(&self, _request: HoldRequest) -> Result<ProjectHold> {
        Err(crate::Error::Invalid(
            "this session handle cannot hold a project".to_owned(),
        ))
    }
    /// Let the commands change the project again. It does nothing when `plugin` does not
    /// hold it.
    fn release_project(&self, _plugin: &str) -> Result<()> {
        Ok(())
    }
    /// How the project is held now.
    fn project_hold(&self) -> Option<ProjectHold> {
        None
    }
    /// The one command that the model of this session can run, when it was
    /// [started like that](crate::NewSession::only_command).
    fn only_command(&self) -> Option<Arc<str>> {
        None
    }
    /// Whose work the running turn is, or `None` for a handle that cannot say.
    fn work_origin(&self) -> Option<WorkOrigin> {
        None
    }
    /// Whether an `allow` entry of the owner covers the command `argv` and spells out
    /// its name and its first argument, with no wildcard in either.
    ///
    /// For a command that a read-only session refuses unless the owner vouched for that
    /// very call. An answer given for the session does not count, nor does an entry
    /// such as `mcp-*`, which is written to stop questions.
    fn allowed_by_name(&self, _argv: &[String]) -> bool {
        false
    }
    /// Name the session, replacing what a listing shows for it.
    ///
    /// The name is trimmed and cut to the length a title is shown at; an empty
    /// one, or one with a control character in it, is refused. It is a committed
    /// `session.renamed`, so it needs no turn to be idle and it survives a
    /// resume. A session that has not started yet has no log to name: it is
    /// refused until the first message makes it one.
    async fn rename(&self, _title: &str) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot be renamed".to_owned(),
        ))
    }
    /// Record in the log of this session, which is a fork, that its changes were taken, or
    /// put back. It changes no file: whoever does that calls this.
    ///
    /// Like a name, it needs no turn to be idle.
    async fn record_take(&self, _take: ForkTake) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle records nothing that is taken from it".to_owned(),
        ))
    }
    /// What the session's context holds: the messages an edit can name, how many
    /// tokens the last request used, the model's limit, and the edits so far.
    ///
    /// A command running inside the session can ask this of it, and it has no
    /// `snapshot`. A handle that cannot say, such as a child's, answers with an
    /// error.
    async fn context(&self) -> Result<ContextInfo> {
        Err(crate::Error::Invalid(
            "this session handle cannot report its context".to_owned(),
        ))
    }
    /// Change what the model is shown of the transcript, by committing a
    /// `context.edit`. The log keeps every message.
    ///
    /// An edit naming no message, a message the session does not hold, or a
    /// summary with no text is refused and commits nothing; the next request
    /// carries an accepted one.
    async fn edit_context(&self, _edit: ContextEdit) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot edit its context".to_owned(),
        ))
    }
    /// Keep `warning` in the log as a `session.warning` under `code`, which is the id of
    /// the plugin that warns.
    ///
    /// It is for what a person has to be able to look up later, such as why something
    /// they asked for did not happen. A handle that cannot answers with an error.
    async fn log_warning(&self, _code: &str, _warning: &Warning) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot keep a warning".to_owned(),
        ))
    }
    /// Keep `warning` where the owner sees it: in the log of the session that they have open,
    /// also when this is one of its agents. Otherwise it is [`log_warning`](Self::log_warning).
    async fn warn_owner(&self, code: &str, warning: &Warning) -> Result<()> {
        self.log_warning(code, warning).await
    }
    /// Have the session take a turn that nobody typed, once what it does now and what waits
    /// for it is done, and say which turn that will be.
    ///
    /// The model reads the plugin's words as the harness's, never as the owner's. It is
    /// for work that the owner asked the plugin to see to, and the turn runs under the
    /// session's own permissions like any other. A session that has ended, and a handle
    /// that cannot, answer with an error.
    async fn start_turn(&self, _turn: OwnTurn) -> Result<TurnId> {
        Err(crate::Error::Invalid(
            "this session handle cannot start a turn".to_owned(),
        ))
    }
    /// Have a config that was just changed apply once the work that runs is over, and before
    /// the next turn, one of [`start_turn`](Self::start_turn) included.
    fn apply_config_later(&self) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot apply a config".to_owned(),
        ))
    }
    /// Write an event of `plugin` into the log, from which a surface draws a line.
    fn log_event(&self, _plugin: &str, _kind: &str, _data: serde_json::Value) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot keep an event".to_owned(),
        ))
    }
    /// Ask the owner something that belongs to no command, and wait for what they say.
    ///
    /// `None` when nobody was there to answer. Dropping the future takes the question
    /// back. The question holds a session that goes on by itself, as any other does.
    async fn ask_owner(&self, _question: QuestionRequest) -> Result<Option<QuestionReply>> {
        Err(crate::Error::Invalid(
            "this session handle cannot ask the user".to_owned(),
        ))
    }
    /// The settings of `plugin` as the config has them now, which can be newer than those the
    /// plugin was registered with.
    async fn plugin_settings(
        &self,
        _plugin: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        Err(crate::Error::Invalid(
            "this session handle cannot read the config".to_owned(),
        ))
    }
    /// Write settings of `plugin` to the owner's own config in one go, each a path below the
    /// plugin's block and the value there, and say which file has them now.
    ///
    /// It is for what the owner just decided in a question of the plugin's. The session goes
    /// by them once the turn that runs is over. Nothing is written when this build would
    /// refuse or ignore one of them.
    async fn save_plugin_settings(
        &self,
        _plugin: &str,
        _settings: Vec<(Vec<String>, serde_json::Value)>,
    ) -> Result<PathBuf> {
        Err(crate::Error::Invalid(
            "this session handle cannot change the config".to_owned(),
        ))
    }
    /// Tell the owner something that they want to know also while they look elsewhere.
    ///
    /// A surface that they have in front of them shows nothing, so this stands beside what
    /// the plugin says in the session. Does nothing for a handle that cannot.
    fn tell_owner(&self, _news: crate::OwnerNews) {}

    /// Whether something will have the session take another turn, or may, once the one that
    /// runs is over: a message that waits, a wake, an agent that works, a question to the
    /// owner, or a plugin that keeps the session open.
    ///
    /// A plugin that would have the session go on by itself asks this first, so that it does
    /// not start a turn while there is something to wait for. A handle that cannot say
    /// answers with `false`.
    fn goes_on(&self) -> bool {
        false
    }

    /// Keep the session from being empty for as long as what this gives is held, because
    /// something goes on that is part of its work and no process of its own.
    ///
    /// It keeps no session from being finished. `None` for a handle that cannot.
    fn stay_open(&self) -> Option<StayOpen> {
        None
    }
    /// The messages `ids` name, as text a model can read: each with its id and
    /// role, and for an assistant message the calls it made and their results.
    ///
    /// This is what a plugin that summarizes context reads, since `context` reports
    /// sizes and not content. A long text, call, or result keeps its start and its
    /// end and loses its middle. A handle that cannot say answers with an error.
    async fn context_text(&self, _ids: &[crate::protocol::MsgId]) -> Result<String> {
        Err(crate::Error::Invalid(
            "this session handle cannot read its context".to_owned(),
        ))
    }
    /// Send one request to the summarizer model, outside the conversation, and
    /// answer what it said.
    ///
    /// No session is started and no tool is offered, so text in `input` cannot make
    /// anything run. The session's redaction applies to what is sent and to what
    /// comes back, a failure worth retrying is retried, and what the request used is
    /// recorded in the log. Several may be out at once. Dropping the future
    /// abandons the request.
    ///
    /// # Errors
    ///
    /// The model could not be reached or its reply broke off. A reply that ended
    /// early is not an error: [`SummarizerReply::end`] says so. A handle that
    /// cannot ask, such as a child's, answers with an error.
    async fn ask_summarizer(&self, _request: SummarizerRequest) -> Result<SummarizerReply> {
        Err(crate::Error::Invalid(
            "this session handle cannot ask the summarizer".to_owned(),
        ))
    }
    /// The model that `choice` is, to be asked beside the conversation on the owner's own
    /// account. What a project's files say of models does not count.
    ///
    /// Nothing is sent before [`OwnModel::ask`](crate::OwnModel::ask). What it uses is kept for
    /// the reports and is no part of this session's cost.
    ///
    /// # Errors
    ///
    /// The model cannot be asked, as when its provider is no longer in the config, or the
    /// handle has none to offer, as a child's.
    fn own_model(&self, _choice: &crate::OwnChoice) -> Result<Arc<dyn crate::OwnModel>> {
        Err(crate::Error::Invalid(
            "this session handle cannot ask another model".to_owned(),
        ))
    }
    /// The models of every configured provider, for a person to choose from with
    /// [`set_model`](SessionDriver::set_model).
    ///
    /// It answers from the lists that are kept, and only waits for a provider that was
    /// never asked. With `refresh` every provider is asked again, which can unlock the
    /// keychain. No provider that fails keeps the others from being offered.
    async fn models(&self, refresh: bool) -> Result<crate::ModelOffers> {
        let _ = refresh;
        Err(crate::Error::Invalid(
            "this session handle cannot list models".to_owned(),
        ))
    }

    /// The sessions of the project that this one is in, for a plugin that says with
    /// [`reads_sessions`](crate::Manifest::reads_sessions) that it reads them.
    ///
    /// # Errors
    ///
    /// The handle knows no store of sessions, as a child's.
    fn past_sessions(&self) -> Result<Arc<dyn crate::PastSessions>> {
        Err(crate::Error::Invalid(
            "this session handle cannot read other sessions".to_owned(),
        ))
    }
    /// The other sessions of the owner's, for the command that asks them.
    ///
    /// # Errors
    ///
    /// The session has none to ask, as an agent and a run of an automation.
    fn other_sessions(&self) -> Result<Arc<dyn crate::OtherSessions>> {
        Err(crate::Error::Invalid(
            "this session cannot ask other sessions".to_owned(),
        ))
    }
    /// The files and directories of the session's workspace that finish `typed`, which is
    /// what a person typed after an `@`, without the quotes around it.
    ///
    /// Each value is a path from the workspace, with a `/` after the name of a directory.
    /// A file that `typed` names in full comes first, which leaves nothing to choose.
    /// Hidden files, what `.gitignore` leaves out, and what the session's sandbox protects
    /// are not among them.
    ///
    /// The answer never waits for the workspace to be read, which begins when this is
    /// first asked: [`Completions::reading`] says that it goes on. The arguments of a
    /// slash command are completed by [`SlashCommand::completions`].
    ///
    /// [`SlashCommand::completions`]: crate::SlashCommand::completions
    async fn complete(&self, _typed: &str) -> Result<Completions> {
        Err(crate::Error::Invalid(
            "this session handle cannot complete the name of a file".to_owned(),
        ))
    }

    /// What the project numbers, such as its issues, that finishes `typed`, the digits a
    /// person typed after a `#`.
    ///
    /// Each value is a number without its `#`. The answer waits for nothing that has to be
    /// fetched, as for [`complete`](Self::complete), and is [`absent`](Completions::absent)
    /// where a `#` names nothing.
    async fn complete_reference(&self, _typed: &str) -> Result<Completions> {
        Ok(Completions::default().with_absent(true))
    }

    /// The other sessions that finish `typed`, what a person typed after an `&`: those of this
    /// project, or with `all` of every project.
    ///
    /// Each value is a title in quotes, or an ID where the title names no single session. The
    /// answer is [`absent`](Completions::absent) where there is none to name.
    async fn complete_session(&self, _typed: &str, _all: bool) -> Result<Completions> {
        Ok(Completions::default().with_absent(true))
    }
}

/// What a plugin holds a project for, with [`SessionOps::hold_project`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldRequest {
    /// The plugin's id.
    pub plugin: String,
    /// What the model reads when a command could not write to the project, before the
    /// places where it can: sentences with a full stop.
    pub why: String,
    /// Where it can write, as the model names it, such as `$SESSION/scratch`. The folders
    /// that git ignores are added to these.
    pub places: Vec<String>,
}

impl HoldRequest {
    #[must_use]
    pub fn new(plugin: impl Into<String>, why: impl Into<String>, places: Vec<String>) -> Self {
        Self {
            plugin: plugin.into(),
            why: why.into(),
            places,
        }
    }
}

/// How a project is held.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProjectHold {
    /// The plugin that holds it.
    pub plugin: String,
    /// Whether a sandbox enforces it. Otherwise the model is only told.
    pub enforced: bool,
    /// Whether the session works in a git repository.
    pub git: bool,
    /// The folders that commands can still write to because git ignores them, each with a
    /// slash at its end, relative to the session's folder. None when nothing is enforced.
    pub folders: Vec<String>,
}

impl ProjectHold {
    #[must_use]
    pub fn new(plugin: String, enforced: bool, git: bool, folders: Vec<String>) -> Self {
        Self {
            plugin,
            enforced,
            git,
            folders,
        }
    }
}

/// A turn that a plugin has a session take.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnTurn {
    /// The plugin's id.
    pub plugin: String,
    /// What it is about, for the owner. A surface writes it after `Servo continued after`, such
    /// as `a failed check on #312: macOS`, or after `Servo continued` when it starts with
    /// `because `.
    pub cause: String,
    /// What the model reads, in the plugin's words.
    pub text: String,
    /// What somebody else wrote, each with the name of where it came from: at most 40
    /// letters, digits, and `-_./#:`. The model reads it as theirs, after `text`.
    pub outside: Vec<(String, String)>,
}

impl OwnTurn {
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        cause: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            cause: cause.into(),
            text: text.into(),
            outside: Vec::new(),
        }
    }

    with_fields!(with_outside => outside: Vec<(String, String)>);
}

/// What a plugin tells the model with [`SessionOps::tell_model`], in the plugin's words.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Told {
    /// The plugin's id.
    pub plugin: String,
    pub text: String,
    /// Whether it is worth a turn when none runs.
    pub starts_turn: bool,
    /// Pin the message for the plugin, in place of those that it pinned before. The text is
    /// what [`ContextEdit::pin_for`] takes.
    pub pin: Option<String>,
}

impl Told {
    #[must_use]
    pub fn new(plugin: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
            text: text.into(),
            starts_turn: false,
            pin: None,
        }
    }

    with_fields!(with_starts_turn => starts_turn: bool, with_pin => pin: Option<String>);
}

/// Keeps a session from being empty until it is dropped. See [`SessionOps::stay_open`].
#[derive(Debug)]
#[must_use]
pub struct StayOpen(Arc<std::sync::atomic::AtomicUsize>);

impl StayOpen {
    /// One more that `count` counts, until it is dropped.
    #[cfg(any(feature = "host", test))]
    pub fn counted(count: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self(Arc::clone(count))
    }
}

impl Drop for StayOpen {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Operations that drive a session: a frontend runs them, a slash command does for
/// the person at it, and a plugin does on a child it spawned.
#[async_trait]
pub trait SessionDriver: SessionOps {
    /// Send one turn and return the text of the child's last reply.
    ///
    /// Fails with [`Error::Reentrant`](crate::Error::Reentrant) when this handle
    /// names the session the caller is running inside, which includes a handle on
    /// that session kept from before the command started.
    ///
    /// On a child's handle, dropping the returned future interrupts the turn it
    /// started, and only that turn: the child stays usable and the next `ask` runs
    /// as any other. An `ask` dropped while it is still queued behind a running
    /// turn never starts, and nothing is committed to the child's log for it.
    ///
    /// A top-level session's handle does not do this. Its turns run to their end
    /// whether or not anyone is still waiting, so dropping the future discards the
    /// answer and leaves the turn running; stopping it is [`interrupt`](SessionHandle::interrupt).
    async fn ask(&self, task: &str) -> Result<String>;
    /// Send one turn and return as soon as it has started.
    ///
    /// A send that opens the next turn returns once its `turn.started` is in the
    /// log, so a surface that records something after awaiting it lands inside the
    /// turn. A turn already running is not cancelled: a send then queues behind it
    /// and returns once the message is in the log, which is what makes a frontend's
    /// send button safe to press twice. That can wait for the provider's key, as a
    /// turn does, and is an error when the session is interrupted first. The answer
    /// arrives as events; [`wait_idle`](SessionHandle::wait_idle) is how a caller that wants it as
    /// one string waits for it.
    ///
    /// Attached files are checked and kept before this answers, so a file the session
    /// cannot take is an error and no turn, also for a send that queues.
    async fn send(&self, input: crate::Input) -> Result<TurnId>;
    /// Deliver input to the turn that is running, or queue it when none can take it.
    ///
    /// A steered input joins the running turn: it is committed as a
    /// `user.message` with `steered` set at the turn's next round boundary, so the
    /// model reads it on its next request without the turn restarting. Once the
    /// turn's last reply is decided or the turn is over, or when the session is idle,
    /// there is no turn to steer and the input is queued as a turn of its own. The
    /// answer says which happened, because a surface shows the two differently.
    ///
    /// Attached files are checked before this answers, whichever way the input
    /// is delivered: a refused file is an error and nothing of the input is
    /// delivered.
    ///
    /// The default queues, which is honest for a handle that cannot steer: it
    /// reports [`Delivery::Queued`] rather than claiming a delivery it did not make.
    async fn steer(&self, input: crate::Input) -> Result<Delivery> {
        self.send(input).await.map(Delivery::Queued)
    }
    /// A copy of this session as it has committed, kept in memory only.
    ///
    /// It is cut at the last point a new message can follow: a call still running,
    /// and the reply that made it, are left out. It is offered the same prompt, tool
    /// schema, model and effort as this session, so the request it sends is this
    /// session's next request with one more message and shares its cached prefix,
    /// and it refuses every call the model makes in answer, so nothing runs. Nothing
    /// it does reaches this session's log, the store, or what observes either, and
    /// it ends when the last handle on it drops.
    ///
    /// It works while a turn is running, answering from what the session has
    /// committed so far. Refused for a session with nothing committed, because
    /// there is nothing to fork. A handle that cannot fork, such as a child's,
    /// answers with an error.
    async fn ephemeral_fork(&self) -> Result<Arc<dyn SessionHandle>> {
        Err(crate::Error::Invalid(
            "this session handle cannot be forked".to_owned(),
        ))
    }
    /// Have this session's model write the message that hands its work to `to`, which knows
    /// nothing of the session. `next` is what the owner typed about what comes next, or
    /// nothing for whatever is left to do.
    ///
    /// It is asked of a copy as [`ephemeral_fork`](Self::ephemeral_fork) makes one, so nothing
    /// of it reaches the conversation, no command runs, and what it used is recorded in this
    /// session as [`HANDOFF_PURPOSE`]. Dropping the future stops it. Nothing is started or
    /// sent: the text is for the owner to edit, and it is a model's, so nothing in it counts
    /// as something they asked for.
    ///
    /// # Errors
    ///
    /// [`Error::Busy`](crate::Error::Busy) while a turn runs. Also for a session with no
    /// finished turn, for an agent, and when the model could not be asked, declined, or wrote
    /// nothing.
    async fn handoff(
        &self,
        next: &str,
        to: &crate::protocol::connection::HandoffTo,
    ) -> Result<crate::protocol::connection::HandoffDraft> {
        let _ = (next, to);
        Err(crate::Error::Invalid(
            "this session cannot be handed off".to_owned(),
        ))
    }
    /// Have a copy of this session, as [`ephemeral_fork`](Self::ephemeral_fork) makes one,
    /// answer what the model of another session of the owner's asks. The copy makes one
    /// request, and what it used is in the answer and in no log of this session.
    ///
    /// # Errors
    ///
    /// The session cannot be asked: it has not said anything yet, takes no questions, is an
    /// agent or a run of an automation, or may read what the one that asks may not. A request
    /// that failed is an answer, since it can have cost something.
    async fn answer_other(
        &self,
        asked: &crate::protocol::connection::AskSession,
    ) -> Result<crate::protocol::connection::SessionAnswer> {
        let _ = asked;
        Err(crate::Error::Invalid(
            "this session cannot be asked".to_owned(),
        ))
    }
    /// Take the message that the model of another session of the owner's wrote.
    ///
    /// # Errors
    ///
    /// The session takes none, cannot be held to the limits of the one that wrote, or got as
    /// many as the owner lets go between two sessions without a word from them.
    async fn tell_other(
        &self,
        told: &crate::protocol::connection::TellSession,
    ) -> Result<Delivery> {
        let _ = told;
        Err(crate::Error::Invalid("it takes no messages".to_owned()))
    }
    /// Wait until the session has nothing left to do, for another session of the owner's. It
    /// has something to do for as long as it waits for the owner's answer.
    ///
    /// # Errors
    ///
    /// The session cannot be waited for, as it could not be written to.
    async fn wait_for_end(
        &self,
        waits: &crate::protocol::connection::WaitForSession,
    ) -> Result<crate::protocol::connection::SessionWaited> {
        let _ = waits;
        Err(crate::Error::Invalid("it can't be waited for".to_owned()))
    }
    /// Answer the pending request named `approval_id`. A request that is not
    /// pending is refused, so a late or repeated answer grants nothing.
    async fn resolve_approval(
        &self,
        approval_id: &ApprovalId,
        _decision: ApprovalDecision,
    ) -> Result<()> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot resolve approval {approval_id}"
        )))
    }
    /// What decides this session's commands: the mode, the entries, and what the
    /// owner allowed for it.
    async fn permissions(&self) -> Result<PermissionReport> {
        Err(crate::Error::Invalid(
            "this session handle cannot report its permissions".to_owned(),
        ))
    }
    /// Say what would happen to `line` if the model ran it now, with the mode the session
    /// is in and what the owner allowed for it. Nothing of it is run.
    async fn check_permissions(&self, _line: &str) -> Result<PermissionCheck> {
        Err(crate::Error::Invalid(
            "this session handle cannot check a command".to_owned(),
        ))
    }
    /// Say whether `glob` would cover item `item` of the permission question that waits as
    /// `permission_id`, by the rules that decide a command.
    async fn check_glob(
        &self,
        permission_id: &PermissionId,
        _item: usize,
        _glob: &str,
    ) -> Result<GlobCheck> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot check a glob for permission {permission_id}"
        )))
    }
    /// Choose the permission mode for this session and the sessions it started,
    /// from their next command. The choice is recorded, so a resume keeps it.
    async fn set_permission_mode(&self, _mode: PermissionMode) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot change the permission mode".to_owned(),
        ))
    }
    /// Set what this session and its agents may cost in all, in millionths of a US dollar
    /// and `None` for no limit, in place of the limit in the config. It holds from the next
    /// request, and it is recorded, so a resume keeps it.
    ///
    /// Refused as [`Error::NotAvailable`](crate::Error::NotAvailable) when no plugin keeps
    /// the session to a limit.
    async fn set_budget(&self, _cost_micros: Option<u64>) -> Result<()> {
        Err(crate::Error::Invalid(
            "this session handle cannot set a budget".to_owned(),
        ))
    }
    /// Take back what the owner allowed for this session: the answers spelled
    /// `pattern`, or all of them. Says how many there were.
    async fn forget_permission(&self, _pattern: Option<&str>) -> Result<usize> {
        Err(crate::Error::Invalid(
            "this session handle cannot forget a permission".to_owned(),
        ))
    }
    /// Answer the pending grant request named `grant_id`. One that is not pending
    /// is refused, so a late or repeated answer grants nothing.
    async fn resolve_grant(&self, grant_id: &GrantId, _decision: GrantDecision) -> Result<()> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot resolve grant {grant_id}"
        )))
    }
    /// Answer the pending permission question named `permission_id`. One that is
    /// not pending is refused, so a late or repeated answer allows nothing.
    async fn resolve_permission(
        &self,
        permission_id: &PermissionId,
        _answer: PermissionAnswer,
    ) -> Result<()> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot resolve permission {permission_id}"
        )))
    }
    /// Answer it with [`PermissionAnswer::Always`], and add the entries for `patterns` to
    /// the owner's config with `write` only once the question is this answer's.
    ///
    /// For a host that writes on behalf of someone else: writing first would leave an entry
    /// behind for a question that a hook, an interrupt, or another surface settled in the
    /// meantime. Answers when `write` is done. One that fails says so itself, and the
    /// answer then holds for this session. It goes on when the returned future is dropped.
    async fn resolve_permission_always(
        &self,
        permission_id: &PermissionId,
        _patterns: Vec<PermissionPattern>,
        _write: BoxFuture<'static, Result<()>>,
    ) -> Result<()> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot resolve permission {permission_id}"
        )))
    }
    /// Answer the pending owner question named `question_id`.
    ///
    /// A question that is not pending, already resolved, or was never asked on
    /// an owner-capable surface is refused. The reply is information for the
    /// waiting command, never an approval.
    async fn resolve_question(
        &self,
        question_id: &QuestionId,
        _reply: QuestionReply,
    ) -> Result<()> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot resolve question {question_id}"
        )))
    }
    /// Watch the session's events.
    ///
    /// With a `since`, every committed event after that sequence number is
    /// replayed before the live ones, which is what lets a frontend that was
    /// detached catch up without having to re-read the log itself. Without one,
    /// the stream is live only. Transient events are delivered to whoever is
    /// reading at the time: they are not in the log, so a subscriber that was away
    /// during one never sees it.
    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream>;
    /// The session at one moment, and everything that happens after it.
    ///
    /// This is how a surface joins a session that is already working: it is given the
    /// newest page of the log, the reply and output that are still arriving, what is
    /// queued, and the requests that wait for an answer. The stream carries on from
    /// exactly there, so nothing is missed and nothing is given twice.
    async fn watch(&self, _from: WatchFrom) -> Result<Watched> {
        Err(crate::Error::Invalid(
            "this session handle cannot be watched".to_owned(),
        ))
    }
    /// The page of committed events that ends just before `before`, for a surface
    /// that scrolls past the page [`watch`](Self::watch) gave it.
    async fn history(&self, _before: u64, _limit: usize) -> Result<HistoryPage> {
        Err(crate::Error::Invalid(
            "this session handle cannot read its history".to_owned(),
        ))
    }
    /// The person at this surface has the session in view from here on, or has not. A surface
    /// that never says is taken to have it in view.
    fn set_in_view(&self, _in_view: bool) {}
    /// The conversation as blocks that a surface can draw as they are: about `limit` of the
    /// newest, and what changes after that.
    async fn view(&self, _limit: usize) -> Result<Viewed> {
        Err(crate::Error::Invalid(
            "this session handle cannot give its conversation as blocks".to_owned(),
        ))
    }
    /// Take back a message that is queued and not yet read, or unsent, with its files.
    ///
    /// [`Moment::queue`], [`Moment::unsent`], and the `queue.changed` event name what can
    /// be taken. One the session has started on is refused, so a message is either edited
    /// or run, never both. An unsent one comes back as the log has it, which is redacted.
    async fn take_queued(&self, id: &QueueId) -> Result<crate::Input> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot take back message {id}"
        )))
    }
    /// Drop a message that is queued and not yet read, or unsent.
    ///
    /// It is refused as [`take_queued`](Self::take_queued) is, and works for an unsent
    /// message whose files cannot be read any more.
    async fn drop_queued(&self, id: &QueueId) -> Result<()> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot drop message {id}"
        )))
    }
    /// Send a message of [`Moment::unsent`], as [`send`](Self::send) sends a new one.
    ///
    /// One that is refused, because the model does not take its files for example, stays
    /// unsent.
    async fn send_unsent(&self, id: &QueueId) -> Result<TurnId> {
        Err(crate::Error::Invalid(format!(
            "this session handle cannot send message {id}"
        )))
    }
    /// Go on with the newest turn, which failed, as a turn of its own and without a new
    /// message.
    ///
    /// Refused as [`Error::Busy`](crate::Error::Busy) while a turn runs, and as
    /// [`Error::NotAvailable`](crate::Error::NotAvailable) when the newest turn did not fail.
    async fn retry_turn(&self) -> Result<TurnId> {
        Err(crate::Error::Invalid(
            "this session handle cannot try a turn again".to_owned(),
        ))
    }
    /// The folded log as it stands: the transcript, the turns, and the warnings.
    async fn snapshot(&self) -> Result<SessionSnapshot>;
    /// Stop the turn that is running, if one is.
    ///
    /// Interrupting an idle session is not an error: a frontend's cancel button and
    /// a signal both land here without knowing what the session was doing.
    async fn interrupt(&self) -> Result<()>;
    /// [`interrupt`](Self::interrupt), and end the run that began with a message's terms, with
    /// the agents and jobs that it started. Only the turn is stopped where a session has no
    /// such runs.
    async fn interrupt_run(&self) -> Result<()> {
        self.interrupt().await
    }
    /// Wait for the session to be idle and report the turn that last ended.
    async fn wait_idle(&self) -> Result<TurnOutcome>;
    /// Set the effort the next turns ask for, or clear the override so the
    /// model's own default applies again.
    ///
    /// A level the model does not support is refused and leaves the session
    /// unchanged. `None` clears the override.
    async fn set_reasoning(&self, _effort: Option<&str>) -> Result<ReasoningInfo> {
        Err(crate::Error::Invalid(
            "this session handle cannot change reasoning effort".to_owned(),
        ))
    }
    /// Ask the next turns of another model, and report what the session is on now.
    ///
    /// The name is the `provider/model` form config uses, resolved against the
    /// config the session started with. A name that does not resolve leaves the
    /// session on the model it was using.
    async fn set_model(&self, spec: &str) -> Result<ModelInfo>;
    /// Explicitly reload config, plugins, the prompt, and session wiring for
    /// later turns.
    ///
    /// Refused while a turn is running. On success the session commits
    /// `session.reloaded`; on failure its previous state is untouched.
    async fn reload(&self) -> Result<ReloadReport> {
        Err(crate::Error::Other(
            "this session cannot be reloaded from this handle".to_owned(),
        ))
    }
    /// Have a config that was just changed apply, without waiting for a turn that runs.
    ///
    /// An idle session [`reload`](Self::reload)s before this returns. A busy one reloads
    /// when its work ends, before the next message is read, and once however often it was
    /// asked meanwhile. What it says about permissions applies to the next command
    /// either way. A config that does not load is refused at once where that shows, and
    /// one that fails later leaves the session as it was, with a `config_not_applied`
    /// warning in its log.
    async fn apply_config(&self) -> Result<ConfigApplied> {
        Err(crate::Error::Other(
            "this session cannot be reloaded from this handle".to_owned(),
        ))
    }
    /// Run `command` for the person driving this session, outside any turn, and
    /// return its id as soon as it has started.
    ///
    /// The command runs through the session's own executor with the environment a
    /// `bash` call gets, so the sandbox applies to it exactly as it does to the
    /// model's commands. It is not a model call: no `ToolBefore` or `ToolAfter`
    /// hook sees it. The session commits `shell.started` before this returns,
    /// broadcasts `shell.output` while it runs, and commits `shell.finished` when
    /// it ends; that record folds into a message the model reads before its next
    /// turn.
    ///
    /// Refused while a turn is running or queued, and while another command of
    /// this kind is running. [`interrupt`](SessionHandle::interrupt) stops it, and
    /// the `shell.finished` it commits says it was interrupted. A
    /// [`send`](SessionHandle::send) made while it runs queues behind it.
    ///
    /// Only the handle a frontend drives implements this. A child's keeps this
    /// refusal, and the driven handle also refuses a caller that is running inside
    /// the session, so a command the model started can never reach it.
    async fn run_shell(&self, _command: &str) -> Result<crate::protocol::CallId> {
        Err(crate::Error::Other(
            "this session handle cannot run a shell command for a person".to_owned(),
        ))
    }

    /// The system prompt the session runs with, as the model reads it, and what each
    /// part of it costs.
    ///
    /// It is what the session published when it started and each time a reload
    /// rebuilt it, so it never waits for a turn that is running and it is the prompt
    /// the next request carries. A hook that rewrites a request's prompt changes what
    /// that request sent and not what is reported here: `servo session inspect
    /// request` shows what was sent. A handle that cannot say answers with an error.
    async fn system_prompt(&self) -> Result<PromptReport> {
        Err(crate::Error::Other(
            "this session handle cannot report its system prompt".to_owned(),
        ))
    }

    /// Every message the session has committed, with what it cost and the records it
    /// was written from, for a surface that shows the session as it is stored.
    ///
    /// It reads the committed log and nothing the session keeps in memory, so it
    /// answers while a turn runs and shows the same session after a resume. The
    /// records are the log's own lines, verbatim; one the log cannot produce is
    /// reported as missing rather than left out. A handle that cannot say answers
    /// with an error.
    async fn inspect(&self) -> Result<Inspection> {
        Err(crate::Error::Other(
            "this session handle cannot be inspected".to_owned(),
        ))
    }

    /// The states of the files that can be compared now, in the order a surface offers
    /// them. An agent's own worktree is not among them: whoever knows the agent asks for
    /// [`ChangeView::Agent`]. Empty when no plugin can compare any.
    async fn change_views(&self) -> Result<Vec<ChangeView>> {
        Ok(Vec::new())
    }

    /// The files that differ in `view` now, whoever changed them. It answers while a turn
    /// runs. An error says why the view cannot be given.
    async fn changes(&self, _view: &ChangeView) -> Result<ChangeSet> {
        Err(crate::Error::Other(
            "this session handle cannot compare files".to_owned(),
        ))
    }

    /// What the session and everything below it spent so far. It answers while a turn runs.
    /// `None` when no plugin keeps count.
    async fn spending_report(&self) -> Result<Option<SpendingReport>> {
        Ok(None)
    }

    /// The sums of [`SessionDriver::spending_report`] alone, for what is shown all the time:
    /// the report of a long session is large, and one in another process sends it over.
    async fn spending_totals(&self) -> Result<Option<SpendingTotals>> {
        let report = self.spending_report().await?;
        Ok(report.map(|report| report.totals()))
    }

    /// How full the context is, and what takes the space: [`SessionOps::context`]
    /// without the messages, for what is shown all the time. It answers while a turn runs.
    async fn context_use(&self) -> Result<ContextUse> {
        let context = self.context().await?;
        let used = context.in_use();
        // How full it is can be said without the prompt.
        let Ok(prompt) = self.system_prompt().await else {
            return Ok(used);
        };
        let shares = if prompt.sections.is_empty() {
            let contributions = prompt.contributions.iter();
            prompt_shares(contributions.map(|it| (it.id.as_str(), it.bytes, "")))
        } else {
            let pieces = PromptSection::pieces(&prompt.text, &prompt.sections).into_iter();
            prompt_shares(pieces.map(|(id, text)| (id.unwrap_or_default(), text.len(), text)))
        };
        let mut parts: Vec<ContextPart> = shares
            .into_iter()
            .map(|(name, bytes)| ContextPart::new(name, estimate_tokens(bytes)))
            .collect();
        let tools = prompt.tools.iter().map(|tool| tool.tokens).sum();
        if tools > 0 {
            parts.insert(parts.len().min(1), ContextPart::new("Tools", tools));
        }
        // The provider counts everything at once. What has a size of its own is estimated, and
        // the rest is what was said.
        if let Some(all) = used.used {
            let begins: u64 = parts.iter().map(|part| part.tokens).sum();
            let conversation = all.saturating_sub(begins);
            let output = crate::context::output_tokens(&context).min(conversation);
            parts.push(ContextPart::new("Conversation", conversation - output));
            if output > 0 {
                parts.push(ContextPart::new("Command output", output));
            }
        }
        Ok(used.with_parts(parts))
    }

    /// What the command that ended with the event `seq` printed, from byte `offset` on and
    /// at most `limit` bytes, from the file that all of it was saved in. It answers while a
    /// turn runs. An error when none was saved, or storage limits have removed it.
    async fn read_output(
        &self,
        _seq: u64,
        _offset: u64,
        _limit: Option<usize>,
    ) -> Result<crate::protocol::connection::OutputPart> {
        Err(crate::Error::Other(
            "this session handle cannot read a saved output".to_owned(),
        ))
    }

    /// The newest run of a workflow in this session. `None` from a handle that cannot say, and
    /// then the [`SessionWorkflows`](crate::SessionWorkflows) of this process knows.
    async fn workflow(&self) -> Result<Option<crate::WorkflowLook>> {
        Ok(None)
    }

    /// End that run, and return once it has ended. `false` from a handle that cannot, as for
    /// [`workflow`](Self::workflow).
    async fn stop_workflow(&self) -> Result<bool> {
        Ok(false)
    }

    /// The bytes of a file that was sent with a message. It answers while a turn runs.
    async fn read_blob(&self, _blob: &crate::BlobRef) -> Result<Vec<u8>> {
        Err(crate::Error::Other(
            "this session handle cannot read a stored file".to_owned(),
        ))
    }

    /// What the owner's widgets show in this session now. Only a handle that a surface draws
    /// from knows.
    fn widgets(&self) -> Vec<crate::ShownWidget> {
        Vec::new()
    }

    /// Tell `widget` that its button `id` was pressed.
    async fn press_widget(&self, _widget: &str, _id: &str) -> Result<crate::WidgetAnswer> {
        Err(crate::Error::Other(
            "this session handle has no widgets".to_owned(),
        ))
    }

    /// How the file at index `file` of `set` differs, as it was when the set was made, with
    /// up to `around` unchanged lines before and after each change.
    async fn file_changes(&self, _set: &ChangeSet, _file: usize, _around: u32) -> Result<FileDiff> {
        Err(crate::Error::Other(
            "this session handle cannot compare files".to_owned(),
        ))
    }
}

/// A session's committed messages, for [`SessionHandle::inspect`].
///
/// The struct is `#[non_exhaustive]` so that a field added later does not stop a
/// frontend from compiling; the session builds one from `Default` and fills it.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Inspection {
    /// One per message the log committed, in the order it did.
    pub messages: Vec<InspectedMessage>,
    /// Everything the session did, in the order it did it. Every record of the log is on
    /// at least one step.
    pub steps: Vec<crate::InspectedStep>,
    /// The agents the session started and the ones those started, each with its own steps.
    pub agents: Vec<crate::InspectedAgent>,
    /// What the session sent to its model.
    pub sent: crate::SentRequests,
    /// What is wrong with the log on disk, when something is: it could not be read, it
    /// is gone, the session keeps none, or some of its lines are not records. Every
    /// record's `json` is `None` when it could not be read at all, and only some are
    /// when it could be read in part. A surface says it once, where the person will
    /// see it before they wonder why a record is missing.
    pub unread: Option<String>,
}

/// One committed message: who said it, what it cost, what it ran, and what the log
/// holds about it.
///
/// Built with [`InspectedMessage::new`]: the struct is `#[non_exhaustive]` so that a
/// field added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct InspectedMessage {
    /// The id an edit names it by.
    pub id: crate::protocol::MsgId,
    /// `user`, `assistant`, `developer`, or `outside` for text that came from somewhere
    /// else. A tool result is counted into the assistant message that made the call, as
    /// it is for a context edit, and a finished `!` shell command folds into a `user`
    /// message.
    pub role: String,
    /// The text the message adds to the transcript, in bytes, with the results of
    /// its tool calls: the size `context` reports for it.
    pub bytes: usize,
    /// The estimated tokens for those bytes. An estimate, not a tokenizer's count.
    pub tokens: u64,
    /// The `seq` of the record the message was written from.
    pub seq: u64,
    /// The type of that record, such as `user.message`, `developer.message`,
    /// `shell.finished`, or `model.response`.
    pub kind: String,
    /// The command line of each call the message made that ran, in the order they
    /// ran. Empty for a message that ran nothing.
    pub commands: Vec<String>,
    /// Every record about the message, in log order: its own, the start and the end
    /// of each call it made, the commands those calls invoked, the approvals they
    /// asked for, and the context edits that name it.
    pub records: Vec<StoredRecord>,
}

impl InspectedMessage {
    /// A message `id` said by `role`, written from the record `kind` at `seq`, with no
    /// size, no commands and no records yet.
    #[must_use]
    pub fn new(
        id: crate::protocol::MsgId,
        role: impl Into<String>,
        seq: u64,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            id,
            role: role.into(),
            bytes: 0,
            tokens: 0,
            seq,
            kind: kind.into(),
            commands: Vec::new(),
            records: Vec::new(),
        }
    }
}

/// One record of the log, as it is stored.
///
/// Built with [`StoredRecord::new`]: the struct is `#[non_exhaustive]` so that a field
/// added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredRecord {
    /// Its place in the log, counted from 1.
    pub seq: u64,
    /// Its type: `tool.started`, `model.response`, and the rest of the event schema.
    pub kind: String,
    /// The line the log holds for it, verbatim and whole, or `None` when the log on
    /// disk has no such line to give. Shared between records that come from the same
    /// line, so a context edit naming many messages does not copy it for each one.
    pub json: Option<Arc<str>>,
    /// When it was written, in milliseconds since the Unix epoch, when that was asked.
    pub at_ms: Option<u64>,
    /// The same instant as a clock in this place shows it: `18:22:26`.
    pub clock: String,
}

impl StoredRecord {
    /// The record `kind` at `seq`, with `json` when the log gave it.
    #[must_use]
    pub fn new(seq: u64, kind: impl Into<String>, json: Option<Arc<str>>) -> Self {
        Self {
            seq,
            kind: kind.into(),
            json,
            at_ms: None,
            clock: String::new(),
        }
    }
}

/// What one named part of the prompt, or of the tool schema, costs.
///
/// Built with [`PromptSize::new`]: the struct is `#[non_exhaustive]` so that a field
/// added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptSize {
    /// What the part is: a contribution id such as `core.base`, or a tool's name.
    pub id: String,
    /// Bytes of rendered text, or of the tool's JSON.
    pub bytes: usize,
    /// The estimated tokens for those bytes. An estimate, not a tokenizer's count.
    pub tokens: u64,
}

impl PromptSize {
    /// A part called `id` that takes `bytes`, estimated at `tokens`.
    #[must_use]
    pub fn new(id: impl Into<String>, bytes: usize, tokens: u64) -> Self {
        Self {
            id: id.into(),
            bytes,
            tokens,
        }
    }
}

/// A session's system prompt and what it costs, for [`SessionHandle::system_prompt`].
///
/// The struct is `#[non_exhaustive]` so that a field added later does not stop a
/// frontend from compiling; the session builds one from `Default` and fills it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptReport {
    /// The exact text sent as the system message, after redaction.
    pub text: String,
    /// One entry per contribution in the order they render. `core.index` is the
    /// command index the model reads, and `core.base` is the part every session pays.
    /// A secret redacted from the prompt does not change what these measured.
    pub contributions: Vec<PromptSize>,
    /// Where each contribution's block stands in [`Self::text`], in the order they
    /// stand, without the blank lines that join them. Empty when a redaction
    /// straddled two blocks, which leaves no range to trust, and for an agent that
    /// sends its parent's prompt as it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<PromptSection>,
    /// One entry per tool definition sent beside the prompt. Empty for a session
    /// that was started without tools.
    pub tools: Vec<PromptSize>,
    /// The definitions `tools` measures, as the model is sent them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub definitions: Vec<crate::protocol::ToolDefinition>,
    /// The estimated size of the whole prompt, tools not included.
    pub total_tokens: u64,
    /// The estimated size of the base contribution.
    pub base_tokens: u64,
    /// What the base contribution is held to.
    pub base_budget_tokens: u64,
    /// The `budgets.system_prompt_warn_limit` the prompt is measured against.
    pub system_prompt_warn_limit: u64,
    /// What a person is told when the prompt is over that limit, and `None` when it
    /// is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// How to resolve [`Self::warning`], and `None` when there is no warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning_hint: Option<String>,
}

/// Facade for callers that hold a session without caring which role it serves.
#[async_trait]
pub trait SessionHandle: SessionDriver {}

impl<T: SessionDriver + ?Sized> SessionHandle for T {}

/// What an explicit session reload refreshed, as data.
///
/// The live slash commands, prompt adornments, and statuses a reload rebuilt are
/// objects, so they are read from the session's
/// [`SessionSurfaces`](crate::SessionSurfaces) instead.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReloadReport {
    /// The new rendered prompt hash.
    pub system_prompt_sha256: crate::Sha256Hex,
    /// The new rendered prompt blob reference.
    pub system_prompt_blob: crate::BlobRef,
    /// The enabled plugins after reload.
    pub plugins: Vec<crate::PluginRef>,
    /// The names of the rebuilt slash commands.
    pub slash_commands: Vec<String>,
    /// What a person should be told about the reloaded session, one line each:
    /// what startup would have warned about, and what the reload changed under
    /// them. A warning never stops a reload.
    pub warnings: Vec<Warning>,
    /// The `warnings` to show even where the rest are not: how commands are
    /// confined changed, a setting is ignored, or the reasoning effort was
    /// cleared.
    #[serde(default)]
    pub attention: Vec<Warning>,
}

impl ReloadReport {
    /// A reload that rendered this prompt and has nothing else to report yet.
    #[must_use]
    pub fn new(system_prompt_sha256: crate::Sha256Hex, system_prompt_blob: crate::BlobRef) -> Self {
        Self {
            system_prompt_sha256,
            system_prompt_blob,
            plugins: Vec::new(),
            slash_commands: Vec::new(),
            warnings: Vec::new(),
            attention: Vec::new(),
        }
    }

    /// Set the plugins enabled after the reload.
    #[must_use]
    pub fn with_plugins(mut self, plugins: Vec<crate::PluginRef>) -> Self {
        self.plugins = plugins;
        self
    }

    /// Set the names of the rebuilt slash commands.
    #[must_use]
    pub fn with_slash_commands(mut self, slash_commands: Vec<String>) -> Self {
        self.slash_commands = slash_commands;
        self
    }

    /// Set what a person should be told about the reloaded session.
    #[must_use]
    pub fn with_warnings(mut self, warnings: Vec<Warning>) -> Self {
        self.warnings = warnings;
        self
    }

    /// Set the warnings to show even where the rest are not. Each is also one of
    /// the [`warnings`](Self::warnings).
    #[must_use]
    pub fn with_attention(mut self, attention: Vec<Warning>) -> Self {
        self.attention = attention;
        self
    }
}

/// When a changed config applies, for [`SessionDriver::apply_config`].
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "when", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConfigApplied {
    /// It applies already.
    Now(ReloadReport),
    /// It applies when the work that is running ends.
    AfterTurn,
}

/// One item from a [`SessionHandle`]'s event stream.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum StreamItem {
    /// A committed or transient event, in the order the session wrote it.
    Event {
        /// The event itself. Boxed because an event is mostly payload: a stream
        /// carries hundreds of them and they are read one at a time.
        event: Box<Event>,
        /// When the session handed this to the stream, in microseconds since the
        /// Unix epoch, or `None` for one read back out of the log.
        ///
        /// A surface measures arrival to render from this, so an event that
        /// waited in a queue is timed with the wait in it. An event replayed from
        /// the log never waited anywhere, and a surface that timed one as if it
        /// had would report a number about the replay rather than the session.
        /// The wall clock can step backwards, so a reader treats a wait that
        /// comes out negative as zero.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued_at_unix_us: Option<u64>,
    },
    /// The reader fell behind and this many transient events were dropped.
    ///
    /// Only events that are not in the log can be dropped: a committed event a
    /// subscriber missed is replayed from the log rather than skipped, so a
    /// frontend that reconnects with [`subscribe`](SessionHandle::subscribe) and
    /// a `since` loses nothing it could have recorded.
    Lagged {
        /// How many events never reached the reader.
        dropped: u64,
    },
}

/// Where [`SessionDriver::watch`] starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WatchFrom {
    /// The newest page, of about this many events.
    Newest(usize),
    /// The committed events after this `seq`, for a surface that was here before. After a
    /// long absence they can be more than one page holds, and it is then the newest of
    /// them: a first event past the next `seq` says so, and
    /// [`history`](SessionDriver::history) has those between.
    After(u64),
}

/// Some consecutive committed events, cut where no call is still open.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HistoryPage {
    /// The events, oldest first.
    pub events: Vec<Event>,
    /// Whether the log holds events before these.
    pub more: bool,
}

impl HistoryPage {
    /// A page of `events`, with `more` before them or not.
    #[must_use]
    pub fn new(events: Vec<Event>, more: bool) -> Self {
        Self { events, more }
    }
}

/// A session at one moment, for a surface that joins it.
///
/// Apply `page`, then `waiting` where the page does not already hold them, then
/// `live`: they are ordinary events, so a surface folds them as it folds the stream.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Moment {
    /// The newest committed events, or those after the asked `seq`.
    pub page: HistoryPage,
    /// The reply and command output so far that no committed event holds yet, as
    /// broadcast events with their pieces joined. Output keeps only its end.
    pub live: Vec<Event>,
    /// The `approval.requested` and `question.requested` events with no answer yet.
    pub waiting: Vec<Event>,
    /// Messages sent and not yet read by the model, in the order they will be.
    pub queue: Vec<QueuedInput>,
    /// Messages left unsent when the session was last open, in the order they had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsent: Vec<UnsentInput>,
    /// The `seq` of the last committed event, which is where to ask from again.
    pub position: u64,
    /// What there was to say of how the session started, for a client that did not see it start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl Moment {
    /// A moment holding `page` and nothing in progress, at `position`.
    #[must_use]
    pub fn new(page: HistoryPage, position: u64) -> Self {
        Self {
            page,
            position,
            ..Self::default()
        }
    }

    with_fields!(
        with_live => live: Vec<Event>,
        with_waiting => waiting: Vec<Event>,
        with_queue => queue: Vec<QueuedInput>,
        with_unsent => unsent: Vec<UnsentInput>,
        with_warnings => warnings: Vec<Warning>,
    );
}

/// What [`SessionDriver::watch`] answers with.
#[non_exhaustive]
pub struct Watched {
    /// The session as it was when the stream starts.
    pub moment: Moment,
    /// Every event after that moment.
    pub events: EventStream,
}

impl Watched {
    /// `moment`, followed by `events`.
    #[must_use]
    pub fn new(moment: Moment, events: EventStream) -> Self {
        Self { moment, events }
    }
}

impl fmt::Debug for Watched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Watched")
            .field("moment", &self.moment)
            .finish_non_exhaustive()
    }
}

/// A conversation as blocks, from [`SessionHandle::view`].
#[non_exhaustive]
pub struct Viewed {
    pub moment: ViewMoment,
    /// Every change after that moment.
    pub changes: ViewStream,
    pub pages: Arc<dyn ViewPages>,
}

impl Viewed {
    #[must_use]
    pub fn new(moment: ViewMoment, changes: ViewStream, pages: Arc<dyn ViewPages>) -> Self {
        Self {
            moment,
            changes,
            pages,
        }
    }
}

impl fmt::Debug for Viewed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Viewed")
            .field("moment", &self.moment)
            .finish_non_exhaustive()
    }
}

/// The other blocks of a conversation that is [viewed](Viewed).
pub trait ViewPages: Send + Sync {
    /// About `limit` blocks, as of the last change that was taken from
    /// [`changes`](Viewed::changes). It may read the log.
    fn page(&self, from: BlocksFrom, limit: usize) -> BlockPage;
}

/// The changes of a conversation. It ends when the session does.
pub type ViewStream = BoxStream<'static, ViewItem>;

/// One change of a conversation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ViewItem {
    pub change: ViewChange,
    /// When the session made what it comes from, in microseconds since the Unix epoch. `None`
    /// for what is told again because the reader fell behind.
    pub made_at_unix_us: Option<u64>,
}

impl ViewItem {
    #[must_use]
    pub fn new(change: ViewChange, made_at_unix_us: Option<u64>) -> Self {
        Self {
            change,
            made_at_unix_us,
        }
    }
}

/// A session's events, from wherever the caller asked to start.
pub type EventStream = BoxStream<'static, StreamItem>;

/// Where [`SessionHandle::steer`] put an input.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Delivery {
    /// Into the running turn, which carries the id named here. It is committed at
    /// the turn's next round boundary and does not start a turn of its own. A turn
    /// that ends first (interrupted, failed, or stopped) never reads it, and the
    /// session then runs it as the next turn instead of losing it.
    Steered(TurnId),
    /// As a turn of its own, named here: the session was idle, or the running turn
    /// had already decided its last reply or was over.
    Queued(TurnId),
}

/// How a turn ended, and what it said.
///
/// Build one with [`TurnOutcome::new`] and [`with_stopped_by`](TurnOutcome::with_stopped_by),
/// not as a struct literal: the struct is `#[non_exhaustive]` so that a field added
/// later, as `stopped_by` was, does not stop a frontend or a test double from
/// compiling.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnOutcome {
    /// The turn that just finished.
    pub turn_id: TurnId,
    /// Why it stopped.
    pub reason: TurnReason,
    /// The text of the last reply, which is empty for a turn that said nothing.
    pub text: String,
    /// The plugin that ended the turn, and what it said. Set only when `reason` is
    /// [`TurnReason::Stopped`]: every other ending has no plugin behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
}

impl TurnOutcome {
    /// A turn that ended for `reason` with `text` as its last reply, and no plugin
    /// behind it.
    #[must_use]
    pub fn new(turn_id: TurnId, reason: TurnReason, text: impl Into<String>) -> Self {
        Self {
            turn_id,
            reason,
            text: text.into(),
            stopped_by: None,
        }
    }

    /// Name the plugin that stopped the turn and the reason it gave.
    #[must_use]
    pub fn with_stopped_by(mut self, stopped_by: StoppedBy) -> Self {
        self.stopped_by = Some(stopped_by);
        self
    }
}

/// The reasoning effort a session is asking for and what its model supports.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningInfo {
    /// The effort the next request carries, when one is in force.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The levels the model offers, as its source lists them.
    pub supported: Vec<String>,
    /// Who listed `supported`, in words such as `your config`. Absent when nothing
    /// lists levels for the model, so that any is sent; with a source, an empty
    /// `supported` is a model that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ReasoningInfo {
    with_fields!(
        with_effort => effort: Option<String>,
        with_supported => supported: Vec<String>,
        with_source => source: Option<String>,
    );
}

/// Who answers a session's approval requests.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ApprovalReport {
    /// Whether a person is asked. When not, `headless` answers.
    pub asks: bool,
    /// The policy for runs with nobody to ask, child sessions included.
    pub headless: ApprovalPolicy,
    /// Absolute folders a headless `always` may grant writes under. Empty
    /// means no write is auto-granted.
    pub roots: Vec<PathBuf>,
    /// Hosts a headless `always` may grant network access to. Empty means no
    /// host is auto-granted.
    pub hosts: Vec<String>,
}

impl ApprovalReport {
    /// A session that asks nothing and has approved nothing.
    #[must_use]
    pub fn new(headless: ApprovalPolicy) -> Self {
        Self {
            asks: false,
            headless,
            roots: Vec::new(),
            hosts: Vec::new(),
        }
    }

    with_fields!(
        with_asks => asks: bool,
        with_roots => roots: Vec<PathBuf>,
        with_hosts => hosts: Vec<String>,
    );
}

/// The model a session is asking now.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelInfo {
    /// The provider id, as the config resolved it.
    pub provider: String,
    /// The model name the provider is asked for.
    pub model: String,
    /// The encoder serving the provider.
    pub api: String,
}

impl ModelInfo {
    /// `model` of `provider`, reached through `api`.
    #[must_use]
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        api: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            api: api.into(),
        }
    }
}

/// How a reply ended (a child's first turn, or a [`SummarizerReply`]), which says
/// whether it can be trusted to be all of what the model meant to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReplyEnd {
    /// The model finished its answer.
    Complete,
    /// The model hit its output token limit: the reply is cut off mid-thought.
    Truncated,
    /// The model declined, or the endpoint's content filter ended the reply
    /// (finish reason `refusal` or `content_filter`): whatever text there is is
    /// what was said instead of an answer to the task.
    Refused,
    /// The turn was interrupted or stopped: the reply is whatever had arrived.
    Interrupted,
}

/// The purpose of a [`SummarizerRequest`] whose answer takes the place of older messages.
pub const COMPACTION_PURPOSE: &str = "compaction";

/// The purpose of a request that answers a question asked beside the conversation.
pub const BTW_PURPOSE: &str = "btw";

/// The purpose of a request for the message that hands the work to a fresh session.
pub const HANDOFF_PURPOSE: &str = "handoff";

/// The purpose of a request that answers what this session asked of another one.
pub const ASK_PURPOSE: &str = "ask";

/// The purpose of a request for the session's title.
pub const TITLE_PURPOSE: &str = "title";

/// Whether a request made for `purpose` counts as one of the session's requests, in
/// reports and toward limits. What it used counts either way.
///
/// That number is about the model at work, so what it leaves out is what nobody asked of
/// that model: a review, a title, a side question, a handoff, and a question to another
/// session.
#[must_use]
pub fn counts_as_request(purpose: Option<&str>) -> bool {
    !matches!(
        purpose,
        Some(crate::REVIEW_PURPOSE | BTW_PURPOSE | HANDOFF_PURPOSE | ASK_PURPOSE | TITLE_PURPOSE)
    )
}

/// One request for [`SessionOps::ask_summarizer`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SummarizerRequest {
    /// What the model is told it is for, as its system prompt.
    pub instructions: String,
    /// The text it works on, as the one user message.
    pub input: String,
    /// What the request is for, as `model.side_request` records it.
    pub purpose: String,
}

impl SummarizerRequest {
    /// Ask for what `instructions` say to be done with `input`.
    #[must_use]
    pub fn new(
        purpose: impl Into<String>,
        instructions: impl Into<String>,
        input: impl Into<String>,
    ) -> Self {
        Self {
            instructions: instructions.into(),
            input: input.into(),
            purpose: purpose.into(),
        }
    }
}

/// What the summarizer model answered.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SummarizerReply {
    pub text: String,
    /// Whether `text` is the whole answer.
    pub end: ReplyEnd,
    /// What the endpoint says the request used; zero when it did not say.
    pub usage: crate::protocol::Usage,
}

impl SummarizerReply {
    /// A reply that said `text` and ended as `end` says.
    #[must_use]
    pub fn new(text: impl Into<String>, end: ReplyEnd, usage: crate::protocol::Usage) -> Self {
        Self {
            text: text.into(),
            end,
            usage,
        }
    }
}

/// A child session, and what it answered when it was started.
#[derive(Clone)]
#[non_exhaustive]
pub struct Spawned {
    /// The handle that drives the child, for follow-up turns.
    pub session: Arc<dyn SessionHandle>,
    /// The child's reply to [`ChildSpec::task`].
    pub reply: String,
    /// Whether that reply is the whole answer.
    pub end: ReplyEnd,
}

impl Spawned {
    /// A child that replied `reply` and ended as `end` says.
    #[must_use]
    pub fn new(session: Arc<dyn SessionHandle>, reply: impl Into<String>, end: ReplyEnd) -> Self {
        Self {
            session,
            reply: reply.into(),
            end,
        }
    }
}

impl fmt::Debug for Spawned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spawned")
            .field("session", &self.session)
            .field("reply", &self.reply)
            .field("end", &self.end)
            .finish()
    }
}

impl fmt::Debug for dyn SessionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionHandle")
            .field("id", &self.id())
            .field("depth", &self.depth())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for dyn SessionOps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionOps")
            .field("id", &self.id())
            .field("depth", &self.depth())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
