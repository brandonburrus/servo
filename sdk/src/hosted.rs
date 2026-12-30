//! Work of a plugin that goes on after the command that began it, as a job of the
//! session.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::{WorkflowAt, WorkflowState};
use crate::{LimitReached, SpendLimits};

/// Why a hosted job is told to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobStop {
    /// The model asked for it.
    Asked,
    /// The owner asked for it.
    ByOwner,
    /// The session ended.
    SessionEnded,
    /// Servo is going away.
    Exiting,
}

/// What the host asks of the work behind a job.
#[async_trait]
pub trait HostedWork: Any + Send + Sync {
    /// Stop it, and return once nothing of it runs. The work reports its end itself, by
    /// [`JobPost::stands`] and [`JobPost::tell`]. Called again for work that has ended,
    /// it does nothing.
    async fn stop(&self, why: JobStop);

    /// How the work stands, for the model to read beside each message of the owner. It starts
    /// no turn, and the owner does not see it, so it is short and holds only what Servo knows:
    /// what others said stays out. `None`, the default, when there is nothing to say.
    fn beside_message(&self) -> Option<String> {
        None
    }

    /// Where the work is, for the line over the prompt. It is read often, so it is quick.
    fn at(&self) -> Option<WorkflowAt> {
        None
    }
}

/// Something that happened to a job which the session should read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct JobNews {
    /// What the host can vouch for, one line each. The first names the job.
    pub facts: Vec<String>,
    /// What others said, such as an agent or a command's output. It is shown to the
    /// model as data and carries no authority.
    pub words: Option<String>,
    /// Whether it starts a turn when none is running.
    pub wakes: bool,
    /// Whether it only says how the job stands at the moment. Such news is dropped when more
    /// news of the job comes before the session has read it.
    pub is_look: bool,
}

impl JobNews {
    /// News that starts a turn, with nobody else's words in it.
    #[must_use]
    pub fn new(facts: Vec<String>) -> Self {
        Self {
            facts,
            words: None,
            wakes: true,
            is_look: false,
        }
    }

    with_fields!(
        with_words => words: Option<String>,
        with_wakes => wakes: bool,
        with_is_look => is_look: bool,
    );
}

/// What the agents of a job have used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct JobSpent {
    pub requests: u64,
    pub tokens: u64,
    /// Millionths of a US dollar. Absent when some of it has no known price.
    pub cost_micros: Option<u64>,
    /// The limit that leaves no room for another request: one of the [job](HostedJob::limits),
    /// or, with [`above`](LimitReached::above), one of its session or of what started that.
    pub reached: Option<LimitReached>,
}

impl JobSpent {
    #[must_use]
    pub fn new(requests: u64, tokens: u64, cost_micros: Option<u64>) -> Self {
        Self {
            requests,
            tokens,
            cost_micros,
            reached: None,
        }
    }

    with_fields!(with_reached => reached: Option<LimitReached>);
}

/// How a plugin says what became of a job it hosts.
///
/// It keeps nothing of the session alive: once the session has ended, what it is told
/// goes nowhere.
pub trait JobPost: Send + Sync {
    /// The number of the job among the session's jobs.
    fn id(&self) -> String;

    /// What the agents that work for the job have used, with everything below them.
    fn spent(&self) -> JobSpent;

    /// Hold the job to other [limits](HostedJob::limits) from here on.
    fn limit(&self, limits: SpendLimits);

    /// How the work stands now, and a note a listing shows beside it. While it
    /// [goes on](WorkflowState::is_live) the session is not idle, and a headless run waits.
    fn stands(&self, state: WorkflowState, note: Option<String>);

    /// Leave news for the session, and then say how the work stands, in one step: the
    /// session never looks as if it had neither work to wait for nor news to read.
    fn tell(&self, news: JobNews, state: WorkflowState, note: Option<String>);

    /// Leave a line for the next time the session asks the model. It starts no turn.
    fn note(&self, line: &str);

    /// Write `data` into the session's log as a `plugin.event` of the plugin that hosts
    /// the job.
    fn log(&self, kind: &str, data: serde_json::Value);
}

/// A plugin's work, to be hosted as a job.
#[derive(Clone)]
#[non_exhaustive]
pub struct HostedJob {
    /// The id of the plugin.
    pub plugin: String,
    /// What listings call it.
    pub name: String,
    /// Held as long as the session is open, so it lets go of its own handle on the
    /// session once it has stopped.
    pub work: Arc<dyn HostedWork>,
    /// What the agents that work for the job may spend, with everything below them.
    pub limits: SpendLimits,
    /// What it had used before, when it goes on with work that another process began. It
    /// counts toward the limits, and the session has counted it already.
    pub before: JobSpent,
}

impl fmt::Debug for HostedJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostedJob")
            .field("plugin", &self.plugin)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl HostedJob {
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        name: impl Into<String>,
        work: Arc<dyn HostedWork>,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            name: name.into(),
            work,
            limits: SpendLimits::default(),
            before: JobSpent::default(),
        }
    }

    with_fields!(
        with_limits => limits: SpendLimits,
        with_before => before: JobSpent,
    );
}
