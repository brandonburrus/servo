//! What a plugin that starts work by itself asks of its host: sessions that go on without
//! anybody, and the small service that starts them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;

use crate::protocol::{
    AutomationRun, PermissionMode, ReasoningEffort, RunTells, RunTerms, SessionId, Sha256Hex,
    TurnId,
};
use crate::{Decision, DecisionRequest, GitHubReader, GitHubRepository, Input, Result};

/// Starts sessions for a plugin, and tells how they stand.
///
/// The composition root implements it, because a plugin has no way to start a session that
/// is not below its own.
#[async_trait]
pub trait RunHost: Send + Sync {
    /// Servo's own folder.
    fn servo_home(&self) -> Result<PathBuf>;

    /// The owner's home folder, when it is known.
    fn user_home(&self) -> Option<PathBuf>;

    /// What a session would come to that is started as `run` says, without starting it.
    /// An error says why it would not start.
    async fn outlook(&self, run: &RunRequest) -> Result<RunOutlook>;

    /// Start a session, and leave it to itself once it has its task.
    async fn start(&self, run: StartRun) -> Result<SessionId>;

    /// The session that was started at `since` or later for just the automation and the item of
    /// `run`, when there is one. It is asked after whoever started it was stopped in between.
    async fn begun(&self, run: &AutomationRun, since: SystemTime) -> Result<Option<SessionId>> {
        let _ = (run, since);
        Ok(None)
    }

    /// Have a run begin with `input` in a session that is there already, and leave it to
    /// itself once it has the message. [`Error::Busy`](crate::Error::Busy) says that the
    /// session is at work, or waits for the owner.
    async fn send(&self, session: &SessionId, input: Input) -> Result<TurnId>;

    /// How the run in `session` stands that began with the session, or else with `turn`. One
    /// whose session is gone is an error.
    async fn status(&self, session: &SessionId, turn: Option<&TurnId>) -> Result<RunStatus>;

    /// The same at a look, without what it cost. It is asked every few seconds, so it reads
    /// nothing that grows.
    fn glance(&self, session: &SessionId) -> RunGlance;

    /// The sessions of the folder `cwd` that are open, those whose log has changed since
    /// `since`, and those of `known` that are still there. The agents of a session are not
    /// among them.
    async fn sessions(
        &self,
        cwd: &Path,
        since: SystemTime,
        known: &[SessionId],
    ) -> Result<Vec<SeenSession>>;

    /// What would run a script whose first line, after its `#!`, is `line`, for work in `cwd`.
    /// An error says why nothing can.
    async fn runner(&self, line: &str, cwd: &Path) -> Result<Runner>;

    /// Run a check script once, and wait for it. An error means that it never began.
    async fn check(&self, script: CheckScript) -> Result<Checked>;

    /// Ask the owner's model for small decisions, which can do nothing but answer.
    async fn ask_model(&self, question: DecisionRequest) -> Result<ModelAnswer>;

    /// The `gh` program that has the owner's login, for work in `cwd`. An error says why there
    /// is none that can be used.
    async fn gh(&self, cwd: &Path) -> Result<PathBuf>;

    /// What reads `repository` with the login of `gh`, for work in `cwd`. An error says why
    /// that is not one to be used any more.
    async fn github(
        &self,
        cwd: &Path,
        gh: &Path,
        repository: &GitHubRepository,
    ) -> Result<Arc<dyn GitHubReader>>;

    /// End the run in `session` and everything that it started.
    async fn stop(&self, session: &SessionId) -> Result<()>;

    /// Show the owner a notification that belongs to no session.
    async fn tell(&self, title: &str, line: &str);

    /// Have the service run whenever the owner is logged in, from now on. One that is there
    /// already is left alone.
    async fn install_service(&self) -> Result<()>;

    /// Stop the service and take it away. It is no error when there is none.
    async fn remove_service(&self) -> Result<()>;
}

/// The program that runs a check script, as the owner approved it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Runner {
    /// Its whole path, with no link and no program between it and the script.
    pub program: PathBuf,
    /// What stands after the program in the script's first line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The Homebrew package it is from, any version of which is the same program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// What tells it from another in its place, when it is from no such package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<Sha256Hex>,
    /// Whether a sandbox holds the script to what it is given.
    pub confined: bool,
}

impl Runner {
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            package: None,
            sha256: None,
            confined: false,
        }
    }

    with_fields!(
        with_args => args: Vec<String>,
        with_package => package: Option<String>,
        with_sha256 => sha256: Option<Sha256Hex>,
        with_confined => confined: bool,
    );
}

/// One run of a check script.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckScript {
    /// The automation it belongs to, which gives it its folder for notes.
    pub automation: String,
    /// The name of its file, and the text that was approved.
    pub file: String,
    pub text: String,
    pub runner: Runner,
    /// The files and folders of the owner's that it can read.
    pub reads: Vec<PathBuf>,
    /// The hosts that it can reach, at port 443.
    pub hosts: Vec<String>,
    /// The names of the stored secrets that it is given.
    pub secrets: Vec<String>,
    /// Whether the owner only tries it, so that nothing it does may be left.
    pub trial: bool,
}

impl CheckScript {
    #[must_use]
    pub fn new(
        automation: impl Into<String>,
        file: impl Into<String>,
        text: impl Into<String>,
        runner: Runner,
    ) -> Self {
        Self {
            automation: automation.into(),
            file: file.into(),
            text: text.into(),
            runner,
            reads: Vec::new(),
            hosts: Vec::new(),
            secrets: Vec::new(),
            trial: false,
        }
    }

    with_fields!(
        with_reads => reads: Vec<PathBuf>,
        with_hosts => hosts: Vec<String>,
        with_secrets => secrets: Vec<String>,
        with_trial => trial: bool,
    );
}

/// The variable in which a check script gets the stored secret `name`.
#[must_use]
pub fn check_variable(name: &str) -> String {
    name.to_ascii_uppercase().replace('-', "_")
}

/// How the run of a check script went.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Checked {
    /// It ended well, and printed this.
    Printed(String),
    /// It failed: how, in words that go on from its name, and the end of what it said.
    Failed { how: String, said: String },
    /// None of its hosts can be found, so it says nothing that it failed.
    Offline,
    /// Its program is not the one that was approved, for this reason.
    Changed(String),
}

/// The session that a run would have.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunRequest {
    /// The folder it starts in.
    pub cwd: PathBuf,
    /// The one that the run goes on in, with the model it has. Absent for a new one.
    pub session: Option<SessionId>,
    /// Whether it gets a worktree of its own.
    pub worktree: bool,
    /// Absent for the owner's.
    pub model: Option<String>,
    pub effort: Option<ReasoningEffort>,
    /// The agent definition it follows.
    pub agent: Option<String>,
    /// The mode that is asked for. Absent for the owner's, with `manual` for `auto`.
    pub permissions: Option<PermissionMode>,
    /// The workflow that it begins with, in place of a message.
    pub workflow: Option<RunWorkflow>,
}

/// A workflow that a run begins with. No model starts it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct RunWorkflow {
    pub name: String,
    pub inputs: Vec<RunInput>,
    /// The digest of the files that the owner approved. A run by others does not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<Sha256Hex>,
}

impl RunWorkflow {
    #[must_use]
    pub fn new(name: impl Into<String>, inputs: Vec<RunInput>) -> Self {
        Self {
            name: name.into(),
            inputs,
            sha256: None,
        }
    }

    with_fields!(with_sha256 => sha256: Option<Sha256Hex>);
}

/// What a workflow is given for one of its inputs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct RunInput {
    pub name: String,
    /// One value, or the entries of a list.
    pub values: Vec<String>,
    /// Whether an item fills a part of it, which counts as coming from outside then. Before
    /// there is an item, the values stand for what it will be.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_item: bool,
}

impl RunInput {
    #[must_use]
    pub fn new(name: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            name: name.into(),
            values,
            from_item: false,
        }
    }

    with_fields!(with_from_item => from_item: bool);
}

/// What a workflow comes to that a run would begin with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkflowOutlook {
    /// The digest of its files, and of those of the workflows that it uses.
    pub sha256: Sha256Hex,
    /// Its steps as an outline, a line for each.
    pub steps: Vec<String>,
    /// Its own limits, in words.
    pub limits: String,
    /// When the session looks in while it runs, in words, unless it does not.
    pub progress: Option<String>,
}

impl WorkflowOutlook {
    #[must_use]
    pub fn new(sha256: Sha256Hex, steps: Vec<String>, limits: impl Into<String>) -> Self {
        Self {
            sha256,
            steps,
            limits: limits.into(),
            progress: None,
        }
    }

    with_fields!(with_progress => progress: Option<String>);
}

impl RunRequest {
    /// A session in `cwd` with what the owner's config says.
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            session: None,
            worktree: false,
            model: None,
            effort: None,
            agent: None,
            permissions: None,
            workflow: None,
        }
    }

    with_fields!(
        with_session => session: Option<SessionId>,
        with_worktree => worktree: bool,
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_agent => agent: Option<String>,
        with_permissions => permissions: Option<PermissionMode>,
        with_workflow => workflow: Option<RunWorkflow>,
    );
}

/// What is known of a session before it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunOutlook {
    /// What lists call it, when it is one that is there already.
    pub title: Option<String>,
    /// The mode it would have, with what its project asks for.
    pub permissions: PermissionMode,
    pub model: String,
    /// Whether the price of `model` is known, so that a limit in dollars holds.
    pub priced: bool,
    /// Whether its commands run in a sandbox.
    pub sandboxed: bool,
    /// The digest of the agent definition it would follow.
    pub agent_sha256: Option<Sha256Hex>,
    /// The model that reviews its commands, when it has the mode `auto`.
    pub reviewer: Option<String>,
    /// The model that [`RunHost::ask_model`] asks.
    pub small_model: String,
    /// The workflow that it would begin with.
    pub workflow: Option<WorkflowOutlook>,
}

impl RunOutlook {
    #[must_use]
    pub fn new(permissions: PermissionMode, model: impl Into<String>) -> Self {
        Self {
            title: None,
            permissions,
            model: model.into(),
            priced: false,
            sandboxed: false,
            agent_sha256: None,
            reviewer: None,
            small_model: String::new(),
            workflow: None,
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_priced => priced: bool,
        with_sandboxed => sandboxed: bool,
        with_agent_sha256 => agent_sha256: Option<Sha256Hex>,
        with_reviewer => reviewer: Option<String>,
        with_small_model => small_model: String,
        with_workflow => workflow: Option<WorkflowOutlook>,
    );
}

/// A run to start.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct StartRun {
    pub session: RunRequest,
    /// What lists call it.
    pub title: String,
    /// The owner's words. Empty for one that begins with a workflow.
    pub task: String,
    /// What starts it, for the log of the session.
    pub automation: AutomationRun,
    /// What the run is held to until it ends.
    pub terms: RunTerms,
    /// The answer of the run before it, which the model is told is not the owner's words.
    pub last_answer: Option<String>,
    /// What was found that it is for, which the model is told is not the owner's words either.
    pub item: Option<RunItem>,
    /// Which ends the owner is told of. They always hear of a question.
    pub tells: RunTells,
}

impl StartRun {
    #[must_use]
    pub fn new(session: RunRequest, automation: AutomationRun, task: impl Into<String>) -> Self {
        Self {
            session,
            title: automation.name.clone(),
            task: task.into(),
            automation,
            terms: RunTerms::default(),
            last_answer: None,
            item: None,
            tells: RunTells::default(),
        }
    }

    with_fields!(
        with_title => title: String,
        with_terms => terms: RunTerms,
        with_last_answer => last_answer: Option<String>,
        with_item => item: Option<RunItem>,
        with_tells => tells: RunTells,
    );
}

/// Something that a check found, which starts a run.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct RunItem {
    /// What tells it from the others that the same check finds.
    pub id: String,
    /// One line for lists.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether somebody with no say in the project wrote it, or what it is about.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_stranger: bool,
}

impl RunItem {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            text: None,
            url: None,
            by_stranger: false,
        }
    }

    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    #[must_use]
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    #[must_use]
    pub fn with_by_stranger(mut self, by_stranger: bool) -> Self {
        self.by_stranger = by_stranger;
        self
    }

    /// Everything that it says, for the model.
    #[must_use]
    pub fn whole(&self) -> String {
        let parts = [Some(&self.title), self.text.as_ref(), self.url.as_ref()];
        let parts: Vec<_> = parts.into_iter().flatten().map(String::as_str).collect();
        parts.join("\n")
    }
}

/// A session as somebody who waits for its end sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SeenSession {
    pub id: SessionId,
    pub title: Option<String>,
    /// Whether a process has it.
    pub open: bool,
    /// Whether an automation started it.
    pub automation: bool,
    /// When its log last changed.
    pub changed: SystemTime,
}

impl SeenSession {
    #[must_use]
    pub fn new(id: SessionId, changed: SystemTime) -> Self {
        Self {
            id,
            title: None,
            open: false,
            automation: false,
            changed,
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_open => open: bool,
        with_automation => automation: bool,
    );
}

/// How a run looks from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunGlance {
    Working,
    /// All that is left of it waits for the owner.
    NeedsYou,
    /// Nobody works on it now.
    Over,
    /// Its session is not there any more.
    Gone,
}

/// What a model answered to [`RunHost::ask_model`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ModelAnswer {
    pub decision: Decision,
    /// In millionths of a US dollar. What has no known price is left out.
    pub cost_micros: u64,
    pub tokens: u64,
}

impl ModelAnswer {
    #[must_use]
    pub fn new(decision: Decision) -> Self {
        Self {
            decision,
            ..Self::default()
        }
    }

    with_fields!(
        with_cost_micros => cost_micros: u64,
        with_tokens => tokens: u64,
    );
}

/// A commit that was made in the checkout of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunCommit {
    /// Its whole hash.
    pub id: String,
    pub at: SystemTime,
}

impl RunCommit {
    #[must_use]
    pub fn new(id: impl Into<String>, at: SystemTime) -> Self {
        Self { id: id.into(), at }
    }
}

/// How a run stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunStatus {
    pub state: RunState,
    /// What it cost so far, its agents included, in millionths of a US dollar. What has no
    /// known price is left out.
    pub cost_micros: u64,
    pub tokens: u64,
    /// Whether something that it started is still at work, or could be.
    pub busy: bool,
    /// The commits that were made in its checkout since it began, by it or by whoever else
    /// works there.
    pub commits: Vec<RunCommit>,
}

impl RunStatus {
    #[must_use]
    pub fn new(state: RunState) -> Self {
        Self {
            state,
            cost_micros: 0,
            tokens: 0,
            busy: false,
            commits: Vec::new(),
        }
    }

    with_fields!(
        with_cost_micros => cost_micros: u64,
        with_tokens => tokens: u64,
        with_busy => busy: bool,
        with_commits => commits: Vec<RunCommit>,
    );
}

/// Where a run is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunState {
    Working,
    /// All that is left of it waits for the owner.
    NeedsYou,
    /// It did what it was to do. This is its answer, when it gave one.
    Completed(Option<String>),
    /// A limit, a hook, or the owner stopped it, for this reason when it is known.
    Stopped(Option<String>),
    Failed(Option<String>),
}

#[cfg(test)]
mod tests;
