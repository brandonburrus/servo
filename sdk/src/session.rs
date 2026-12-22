//! Sessions a plugin can start, and the turn it can ask one for.
//!
//! A command runs *inside* a session, so the handle it is given can start a child
//! but cannot send to the session it is itself running in: that session is busy
//! running the command. A child the plugin started is a handle of its own, and
//! asking it for a turn is how a plugin reads a result.
//!
//! The same handle is what a frontend drives: [`send`](SessionHandle::send) starts a
//! turn without waiting for it, [`subscribe`](SessionHandle::subscribe) watches the
//! events as the session writes them, and
//! [`interrupt`](SessionHandle::interrupt) stops what is running. A frontend driving
//! the session it is showing is the one caller that may not ask interrupt from
//! inside a turn of it.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crate::context::ContextInfo;
use crate::hooks::{ElicitationOutcome, ElicitationRequest, HookOutcome, HookPayload};
use crate::protocol::{
    ApprovalDecision, ApprovalId, ApprovalPolicy, ContextEdit, Event, QuestionId, QuestionReply,
    SessionId, SessionSnapshot, StoppedBy, TurnId, TurnReason,
};
use async_trait::async_trait;
use futures::stream::BoxStream;

use crate::Result;

/// How deep children may go by default: a session, its child, and that child's
/// child. The bound exists so a plugin that spawns on every turn cannot fork the
/// process into a tree.
pub const DEFAULT_MAX_DEPTH: u8 = 2;

/// The name, inside a session's own directory, of the directory that holds each
/// plugin's per-session state: `<session>/plugins/<plugin id>/`.
///
/// The name is a constant because three parties have to agree on it: the host that
/// owns the session directory, the plugins that keep state under it, and the
/// executor that decides whether a sandboxed command may write there. The `macos`
/// executor write-protects it, so what a plugin keeps here cannot be rewritten by
/// the commands the model runs.
pub const PLUGIN_STATE_DIR: &str = "plugins";

/// Which of the session's commands a child may see.
///
/// The filter applies to both the index line in the prompt and the `PATH` shim, so
/// a child cannot run a command it was not told about. A name the session does not
/// host is ignored rather than an error: a filter is a wish, and the session it is
/// handed to is the one that knows what it hosts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CommandFilter {
    /// Every command the session hosts.
    #[default]
    All,
    /// Only the named ones.
    Only(Vec<String>),
    /// Every one but the named.
    Except(Vec<String>),
}

impl CommandFilter {
    /// Whether a command by this name is visible to the child.
    #[must_use]
    pub fn allows(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(only) => only.iter().any(|allowed| allowed == name),
            Self::Except(except) => !except.iter().any(|denied| denied == name),
        }
    }
}

/// Which of the configured model roles a child asks, when its spec names no model.
///
/// A role is the config's own: `model.summarizer` is the model for summarizing,
/// and falls back to the default role when the config does not set one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelRole {
    /// The model the spawning session asks.
    #[default]
    Default,
    /// The `model.summarizer` role.
    Summarizer,
}

impl ModelRole {
    /// The name the config and the log spell the role with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Summarizer => "summarizer",
        }
    }
}

/// What a plugin asks for when it starts a session of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// A session a plugin can ask for a turn.
///
/// The handle a command is invoked with is the session that command is running in,
/// and [`ask`](SessionHandle::ask) on it fails with
/// [`Error::Reentrant`](crate::Error::Reentrant): a session cannot answer while it
/// is waiting for its own command. A handle returned by
/// [`spawn`](SessionHandle::spawn) is the child's, and asking it runs one turn.
/// A handle is a name for a session rather than a way of reaching it, so the
/// refusal follows the session: the same session reached through another handle is
/// refused too.
#[async_trait]
pub trait SessionHandle: Send + Sync {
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

    /// Whether `plugin`'s hooks are still being called in this session.
    ///
    /// A hook that errors, panics, or runs past its timeout turns off every hook of
    /// its plugin for the rest of the session, and the host reports it as a plugin
    /// error. A slash command that works with its plugin's hooks, such as one that
    /// leaves something for a hook to deliver, asks first and refuses when they are
    /// off. A handle that cannot say answers `true`, as one with no hooks of its
    /// own does.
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

    /// Fire a hook point from inside a plugin without going through the
    /// session mailbox, which would refuse the reentrant call.
    async fn fire_hook(&self, _payload: HookPayload) -> HookOutcome {
        HookOutcome::Continue
    }

    /// Ask the session to resolve an MCP elicitation request from inside a
    /// plugin hook without going through the session mailbox.
    async fn elicit(&self, _request: ElicitationRequest) -> ElicitationOutcome {
        ElicitationOutcome::declined("policy", Some("no_owner".to_owned()))
    }

    /// How this session answers approval requests, when the handle can say.
    fn approval_report(&self) -> Option<ApprovalReport> {
        None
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
    /// A turn already running is not cancelled: this queues behind it, which is
    /// what makes a frontend's send button safe to press twice. The answer arrives
    /// as events; [`wait_idle`](SessionHandle::wait_idle) is how a caller that wants it as
    /// one string waits for it.
    async fn send(&self, input: &str) -> Result<TurnId>;

    /// Deliver input to the turn that is running, or queue it when none can take it.
    ///
    /// A steered input joins the running turn: it is committed as a
    /// `user.message` with `steered` set at the turn's next round boundary, so the
    /// model reads it on its next request without the turn restarting. Once the
    /// turn's last reply is decided, or when the session is idle, there is no turn
    /// to steer and the input is queued as a turn of its own. The answer says which
    /// happened, because a surface shows the two differently.
    ///
    /// The default queues, which is honest for a handle that cannot steer: it
    /// reports [`Delivery::Queued`] rather than claiming a delivery it did not make.
    async fn steer(&self, input: &str) -> Result<Delivery> {
        self.send(input).await.map(Delivery::Queued)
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

    /// The folded log as it stands: the transcript, the turns, and the warnings.
    async fn snapshot(&self) -> Result<SessionSnapshot>;

    /// Stop the turn that is running, if one is.
    ///
    /// Interrupting an idle session is not an error: a frontend's cancel button and
    /// a signal both land here without knowing what the session was doing.
    async fn interrupt(&self) -> Result<()>;

    /// Wait for the session to be idle and report the turn that last ended.
    async fn wait_idle(&self) -> Result<TurnOutcome>;

    /// The reasoning effort the next turn will ask for, and the levels this
    /// model supports.
    ///
    /// A handle that cannot say — one that only reproduces a stored log, or a
    /// test's stub — answers with the default (no effort, no supported levels)
    /// rather than guessing.
    fn reasoning(&self) -> ReasoningInfo {
        ReasoningInfo::default()
    }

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

    /// What the session's context holds: the messages an edit can name, how many
    /// tokens the last request used, the model's limit, and the edits so far.
    ///
    /// A command running inside the session can ask this of it, which `snapshot`
    /// refuses. A handle that cannot say, such as a child's, answers with an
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

    /// The messages `ids` name, as text a model can read: each with its id and
    /// role, and for an assistant message the calls it made and their results.
    ///
    /// This is what a plugin that summarizes context reads, since `context` reports
    /// sizes and not content. Long results are shortened. A handle that cannot say
    /// answers with an error.
    async fn context_text(&self, _ids: &[crate::protocol::MsgId]) -> Result<String> {
        Err(crate::Error::Invalid(
            "this session handle cannot read its context".to_owned(),
        ))
    }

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
    /// Only the handle a frontend drives implements this. The one a command runs
    /// with, and a child's, keep this refusal, and the driven handle also refuses
    /// a caller that is running inside the session, so a command the model started
    /// can never reach it.
    async fn run_shell(&self, _command: &str) -> Result<crate::protocol::CallId> {
        Err(crate::Error::Other(
            "this session handle cannot run a shell command for a person".to_owned(),
        ))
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
}

/// A session's committed messages, for [`SessionHandle::inspect`].
///
/// The struct is `#[non_exhaustive]` so that a field added later does not stop a
/// frontend from compiling; the session builds one from `Default` and fills it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Inspection {
    /// One per message the log committed, in the order it did.
    pub messages: Vec<InspectedMessage>,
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
    /// `user`, `assistant`, or `developer`. A tool result is counted into the
    /// assistant message that made the call, as it is for a context edit, and a
    /// finished `!` shell command folds into a `user` message.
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
}

impl StoredRecord {
    /// The record `kind` at `seq`, with `json` when the log gave it.
    #[must_use]
    pub fn new(seq: u64, kind: impl Into<String>, json: Option<Arc<str>>) -> Self {
        Self {
            seq,
            kind: kind.into(),
            json,
        }
    }
}

/// What one named part of the prompt, or of the tool schema, costs.
///
/// Built with [`PromptSize::new`]: the struct is `#[non_exhaustive]` so that a field
/// added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PromptReport {
    /// The exact text sent as the system message, after redaction.
    pub text: String,
    /// One entry per contribution in the order they render. `core.index` is the
    /// command index the model reads, and `core.base` is the part every session pays.
    /// A secret redacted from the prompt does not change what these measured.
    pub contributions: Vec<PromptSize>,
    /// One entry per tool definition sent beside the prompt. Empty for a session
    /// that was started without tools.
    pub tools: Vec<PromptSize>,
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
    pub warning: Option<String>,
}

/// What an explicit session reload refreshed.
pub struct ReloadReport {
    /// The new rendered prompt hash.
    pub system_prompt_sha256: crate::Sha256Hex,
    /// The new rendered prompt blob reference.
    pub system_prompt_blob: crate::BlobRef,
    /// The enabled plugins after reload.
    pub plugins: Vec<crate::PluginRef>,
    /// The rebuilt slash-command list for the active surface.
    pub slash_commands: Vec<std::sync::Arc<dyn crate::SlashCommand>>,
    /// The rebuilt prompt adornments for the active surface.
    pub prompt_adornments: Vec<std::sync::Arc<dyn crate::PromptAdornment>>,
    /// The rebuilt live status list for the active surface.
    pub statuses: Vec<std::sync::Arc<dyn crate::StatusContribution>>,
    /// What a person should be told about the reloaded session, one line each:
    /// what startup would have warned about, and what the reload changed under
    /// them. A warning never stops a reload.
    pub warnings: Vec<String>,
}

impl std::fmt::Debug for ReloadReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReloadReport")
            .field("system_prompt_sha256", &self.system_prompt_sha256)
            .field("system_prompt_blob", &self.system_prompt_blob)
            .field("plugins", &self.plugins)
            .field("slash_commands", &self.slash_commands.len())
            .field("prompt_adornments", &self.prompt_adornments.len())
            .field("statuses", &self.statuses.len())
            .field("warnings", &self.warnings)
            .finish()
    }
}

/// One item from a [`SessionHandle`]'s event stream.
#[derive(Clone, Debug)]
pub enum StreamItem {
    /// A committed or transient event, in the order the session wrote it.
    Event {
        /// The event itself. Boxed because an event is mostly payload: a stream
        /// carries hundreds of them and they are read one at a time.
        event: Box<Event>,
        /// When the session handed this to the stream, or `None` for one read
        /// back out of the log.
        ///
        /// A surface measures arrival to render from this, so an event that
        /// waited in a queue is timed with the wait in it. An event replayed from
        /// the log never waited anywhere, and a surface that timed one as if it
        /// had would report a number about the replay rather than the session.
        queued_at: Option<Instant>,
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

/// A session's events, from wherever the caller asked to start.
pub type EventStream = BoxStream<'static, StreamItem>;

/// Where [`SessionHandle::steer`] put an input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Into the running turn, which carries the id named here. It is committed at
    /// the turn's next round boundary and does not start a turn of its own. A turn
    /// that ends first (interrupted, failed, or stopped) never reads it, and the
    /// session then runs it as the next turn instead of losing it.
    Steered(TurnId),
    /// As a turn of its own, named here: the session was idle, or the running turn
    /// had already decided its last reply.
    Queued(TurnId),
}

/// How a turn ended, and what it said.
///
/// Build one with [`TurnOutcome::new`] and [`with_stopped_by`](TurnOutcome::with_stopped_by),
/// not as a struct literal: the struct is `#[non_exhaustive]` so that a field added
/// later, as `stopped_by` was, does not stop a frontend or a test double from
/// compiling.
#[derive(Clone, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReasoningInfo {
    /// The effort the next request carries, when one is in force.
    pub effort: Option<String>,
    /// The levels the model offers, as configured.
    pub supported: Vec<String>,
}

/// Who answers a session's approval requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovalReport {
    /// Whether a person is asked. When not, `headless` answers.
    pub asks: bool,
    /// The policy for runs with nobody to ask, child sessions included.
    pub headless: ApprovalPolicy,
}

/// The model a session is asking now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    /// The provider id, as the config resolved it.
    pub provider: String,
    /// The model name the provider is asked for.
    pub model: String,
    /// The encoder serving the provider.
    pub api: String,
}

/// How the child's first turn ended, which says whether its reply can be trusted
/// to be all of what it meant to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// A child session, and what it answered when it was started.
#[derive(Clone)]
pub struct Spawned {
    /// The handle that drives the child, for follow-up turns.
    pub session: Arc<dyn SessionHandle>,
    /// The child's reply to [`ChildSpec::task`].
    pub reply: String,
    /// Whether that reply is the whole answer.
    pub end: ReplyEnd,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle that can only say what the caller built it with: where its
    /// session is, and which plugin's hooks, if any, have been turned off.
    struct Rooted(Option<PathBuf>, Option<&'static str>);

    #[async_trait]
    impl SessionHandle for Rooted {
        fn id(&self) -> SessionId {
            SessionId::from("sess_1")
        }
        fn depth(&self) -> u8 {
            0
        }
        fn dir(&self) -> Option<PathBuf> {
            self.0.clone()
        }
        fn hooks_active(&self, plugin: &str) -> bool {
            self.1 != Some(plugin)
        }
        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(crate::Error::Invalid("not here".to_owned()))
        }
        async fn ask(&self, _task: &str) -> Result<String> {
            Err(crate::Error::Invalid("not here".to_owned()))
        }
        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(crate::Error::Invalid("not here".to_owned()))
        }
        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(crate::Error::Invalid("not here".to_owned()))
        }
        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }
        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }
        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(crate::Error::Invalid("no turn".to_owned()))
        }
        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(crate::Error::Invalid("not here".to_owned()))
        }
    }

    #[test]
    fn a_plugins_directory_is_named_under_the_session_directory() {
        let handle = Rooted(Some(PathBuf::from("/s/sessions/01J")), None);
        assert_eq!(
            handle.plugin_dir("checkpoints"),
            Some(PathBuf::from("/s/sessions/01J/plugins/checkpoints"))
        );
        assert_eq!(
            handle.plugin_dir("other"),
            Some(PathBuf::from("/s/sessions/01J/plugins/other")),
            "each plugin has its own"
        );
    }

    #[test]
    fn a_handle_that_cannot_name_its_directory_names_no_plugin_directory() {
        assert_eq!(Rooted(None, None).dir(), None);
        assert_eq!(Rooted(None, None).plugin_dir("checkpoints"), None);
    }

    #[test]
    fn a_handle_that_does_not_say_has_its_plugins_hooks_running() {
        let handle = Rooted(None, None);
        assert!(handle.hooks_active("checkpoints"));
        assert!(handle.hooks_active("anything"));
    }

    #[test]
    fn a_handle_can_say_one_plugins_hooks_are_off_and_no_other() {
        let handle = Rooted(None, Some("checkpoints"));
        assert!(!handle.hooks_active("checkpoints"));
        assert!(handle.hooks_active("jobs"));
    }

    #[tokio::test]
    async fn a_handle_has_no_pending_question_to_resolve() {
        let error = Rooted(None, None)
            .resolve_question(&QuestionId::from("q_1"), QuestionReply::Declined)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("cannot resolve question q_1"));
    }

    #[test]
    fn reasoning_info_defaults_to_no_effort_and_no_levels() {
        let info = ReasoningInfo::default();
        assert_eq!(info.effort, None);
        assert!(info.supported.is_empty());
    }

    #[test]
    fn all_lets_every_command_through() {
        assert!(CommandFilter::All.allows("hello"));
    }

    #[test]
    fn only_names_the_commands_it_lets_through() {
        let filter = CommandFilter::Only(vec!["hello".to_owned()]);
        assert!(filter.allows("hello"));
        assert!(!filter.allows("job"));
    }

    #[test]
    fn except_names_the_commands_it_holds_back() {
        let filter = CommandFilter::Except(vec!["job".to_owned()]);
        assert!(!filter.allows("job"));
        assert!(filter.allows("hello"));
    }

    #[test]
    fn a_child_spec_asks_the_default_role_until_told_otherwise() {
        let spec = ChildSpec::new("summarize this");
        assert_eq!(spec.model_role, ModelRole::Default);
        let summarizer = spec.with_model_role(ModelRole::Summarizer);
        assert_eq!(summarizer.model_role, ModelRole::Summarizer);
        assert_eq!(summarizer.model, None, "a role is not a named model");
    }

    #[test]
    fn a_child_spec_offers_tools_until_told_not_to() {
        let spec = ChildSpec::new("read this");
        assert!(!spec.no_tools);
        let bare = spec.without_tools();
        assert!(bare.no_tools);
        assert_eq!(
            bare.commands,
            CommandFilter::All,
            "the filter is a separate wish"
        );
    }

    /// A handle that implements only what the trait requires, which is how a
    /// command's `CurrentSession`, a child's handle, and most test stubs read.
    struct Bare;

    #[async_trait]
    impl SessionHandle for Bare {
        fn id(&self) -> SessionId {
            SessionId::from("bare")
        }
        fn depth(&self) -> u8 {
            0
        }
        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(crate::Error::Other("no children".to_owned()))
        }
        async fn ask(&self, _task: &str) -> Result<String> {
            Err(crate::Error::Other("no asking".to_owned()))
        }
        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(crate::Error::Other("no sending".to_owned()))
        }
        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(crate::Error::Other("no events".to_owned()))
        }
        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Err(crate::Error::Other("no snapshot".to_owned()))
        }
        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }
        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(crate::Error::Other("no turn".to_owned()))
        }
        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(crate::Error::Other("no models".to_owned()))
        }
    }

    /// Running a command for a person is a frontend's call, so a handle that does
    /// not drive a session says so instead of running anything: this is what keeps
    /// a command's own handle, and a child's, from reaching it.
    #[tokio::test]
    async fn a_handle_that_does_not_drive_a_session_refuses_to_run_a_persons_command() {
        let refused = Bare
            .run_shell("echo hi")
            .await
            .expect_err("the default runs nothing");
        assert!(
            matches!(&refused, crate::Error::Other(message) if message.contains("cannot run a shell command")),
            "{refused:?}"
        );
    }

    #[test]
    fn a_turn_outcome_names_no_plugin_until_told_one_stopped_it() {
        let outcome = TurnOutcome::new(TurnId::from("turn_1"), TurnReason::Completed, "done");
        assert_eq!(outcome.turn_id, TurnId::from("turn_1"));
        assert_eq!(outcome.reason, TurnReason::Completed);
        assert_eq!(outcome.text, "done");
        assert_eq!(outcome.stopped_by, None);
    }

    #[test]
    fn a_turn_outcome_says_which_plugin_stopped_it_and_why() {
        let stopped_by = StoppedBy {
            plugin: "budgeting".to_owned(),
            reason: "budget reached: 2 of 2 requests".to_owned(),
        };
        let outcome = TurnOutcome::new(TurnId::from("turn_1"), TurnReason::Stopped, "")
            .with_stopped_by(stopped_by.clone());
        assert_eq!(outcome.reason, TurnReason::Stopped);
        assert_eq!(outcome.stopped_by, Some(stopped_by));
    }

    #[test]
    fn a_child_spec_starts_with_every_command_and_the_default_depth() {
        let spec = ChildSpec::new("look at the tests");
        assert_eq!(spec.commands, CommandFilter::All);
        assert_eq!(spec.cwd, None);
        assert_eq!(spec.max_depth, DEFAULT_MAX_DEPTH);
        assert_eq!(spec.system_prompt, None);
        assert_eq!(spec.model, None);
    }

    /// A handle that never said it can fork answers with a refusal that says so,
    /// rather than with a copy of itself that would write where it must not.
    #[tokio::test]
    async fn a_handle_that_cannot_fork_says_so() {
        let Err(error) = Bare.ephemeral_fork().await else {
            panic!("the default refuses");
        };
        assert!(
            matches!(&error, crate::Error::Invalid(message) if message.contains("cannot be forked")),
            "{error}"
        );
    }
}
