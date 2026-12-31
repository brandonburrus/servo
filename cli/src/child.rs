//! Child sessions: what a plugin's `spawn` builds.
//!
//! A child is an ordinary session in the store, one directory beside its parent's
//! and linked by `parent_id`, with its own log, its own command socket, its own
//! prompt and its own model. The only thing that makes it a child is that a plugin
//! asked for it and the parent's log says so.
//!
//! Nothing a child renders reaches this process's terminal: the plugin reads the
//! child's last reply, and the full account of what it did is in its own log.

use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value};
use servo_agent_core::{
    AgentOpen, AgentSetup, AgentWork, ChildHost, ChildRequest, Children, DiscardEvents, Emitter,
    LOGGING_WARNING_CODE, LinePlace, Lineage, NewSession, OpenSession, OpenedAgent, Permissions,
    PluginSet, ProgramFound, ProgramOpen, ProjectConfigPolicy, RedactionBoundary, Session,
    SessionStore, StoredConversation, commands_from, granted_from,
};
use servo_agent_sdk::{
    AgentProgram, AgentWorktree, ApprovalReport, ChildSpawnSpec, ProgramLaunch, ProgramPlace,
    ReasoningEffort, SharedWorktree, SpendLimits, WorktreeLeft,
};
use servo_agent_sdk::{CommandFilter, Error, Result as PluginResult};
use servo_agent_sdk::{CommittedPayload, Event, EventPayload, SessionId, SessionMeta, Warning};

use crate::agent::RunSandbox;
use crate::app::{self, Given};
use crate::args::Fail;
use crate::assemble::held::RunApproval;
use crate::logging::LoggingCell;
use crate::plan::{PlanInput, Role, RunHooks, Scope, SessionPlan, SharedPermissions, Socket};
use crate::sessions;
use crate::telemetry::TelemetryCell;
use crate::version::VERSION as SERVO_VERSION;

/// Builds the session a plugin asked for.
///
/// The parent's plugin set is not reused: the child resolves its own config for its
/// own directory, which is what lets a child in another workspace run with that
/// workspace's settings. Everything that differs between one child and the next
/// comes in the request, so one factory serves every depth of them.
pub(crate) struct ChildSessions {
    pub(crate) store: SessionStore,
    /// The children of this process, which outlive the handles on them so that
    /// their `session.end` hooks run before `servo` exits.
    pub(crate) children: Children,
    /// What every request this process makes carries besides its prompt, such as
    /// `--no-stream`. A child asks the same endpoint its parent asks, so a knob
    /// that governs how the parent asks has to reach the children too: a delegated
    /// request that streamed under `--no-stream` would answer in a shape the run
    /// was told not to expect.
    pub(crate) params: Map<String, Value>,
    /// The process's one OTLP handle, shared by every descendant.
    pub(crate) telemetry: TelemetryCell,
    /// The process's one local diagnostic log, shared by every descendant.
    pub(crate) logging: LoggingCell,
    /// How the parent treated project config, so a child in the same untrusted
    /// workspace skips it too instead of demanding a second trust decision.
    pub(crate) policy: ProjectConfigPolicy,
    /// The command line's `-c` overrides, which a child's config is read under
    /// as its parent's was.
    pub(crate) overrides: Given,
    /// The parent's headless policy. A child has nobody to ask, and its own
    /// directory's config must not answer for the person who started the run.
    pub(crate) headless: HeadlessPolicy,
    /// The run's sandbox settings, which its agents run under wherever they work.
    pub(crate) sandbox: RunSandbox,
    /// The run's hook handlers, which its agents keep likewise.
    pub(crate) hooks: RunHooks,
    /// What decides the parent's commands decides its children's, answers and
    /// later changes included.
    pub(crate) permissions: Arc<Permissions>,
}

/// The approval policy and scope of the run, shared with whatever reloads its
/// config so that children started afterwards follow it.
pub(crate) type HeadlessPolicy = Arc<Mutex<ApprovalReport>>;

#[async_trait]
impl ChildHost for ChildSessions {
    async fn build(self: Arc<Self>, request: ChildRequest<'_>) -> PluginResult<Session> {
        // The same factory builds grandchildren: nothing in it is about one
        // session, so there is nothing per-child to carry but the child itself.
        let host = self.clone();
        self.build_inner(request, host)
            .await
            .map_err(|fail| Error::Other(fail.message()))
    }

    async fn prepare_agent(&self, request: &ChildRequest<'_>) -> PluginResult<AgentSetup> {
        self.check_agent(request)
            .await
            .map_err(|fail| Error::Invalid(fail.message()))
    }

    async fn forget_agent(&self, spec: &ChildSpawnSpec) {
        if let Some(worktree) = spec.worktree.as_ref().filter(|held| !held.shared) {
            self.forget_worktree(worktree).await;
        }
    }

    async fn open_agent(self: Arc<Self>, open: AgentOpen<'_>) -> PluginResult<OpenedAgent> {
        self.open_agent_inner(open)
            .await
            .map_err(|fail| Error::Other(fail.message()))
    }

    async fn can_continue(&self, session: &SessionId, spec: &ChildSpawnSpec) -> PluginResult<()> {
        self.check_continue(session, spec)
            .await
            .map_err(|fail| Error::Invalid(fail.message()))
    }

    async fn uncommitted(&self, spec: &ChildSpawnSpec) -> Vec<String> {
        match &spec.worktree {
            Some(worktree) => self.uncommitted_files(worktree).await,
            None => Vec::new(),
        }
    }

    async fn close_agent(&self, spec: &ChildSpawnSpec) -> AgentWork {
        match &spec.worktree {
            // It is not the agent's to end.
            Some(worktree) if worktree.shared => AgentWork::default(),
            Some(worktree) => self.end_worktree(worktree, false).await,
            None => AgentWork::default(),
        }
    }

    async fn retire_agent(&self, spec: &ChildSpawnSpec) {
        // Also one that is shared: nothing works in it once the session ends, and it is made
        // again for a run that goes on.
        if let Some(worktree) = &spec.worktree {
            self.end_worktree(worktree, true).await;
        }
    }

    async fn start_shared(
        &self,
        session: &SessionId,
        cwd: &Path,
        label: &str,
    ) -> PluginResult<SharedWorktree> {
        self.shared_worktree(session, cwd, label)
            .await
            .map_err(|fail| Error::Invalid(fail.message()))
    }

    async fn end_shared(&self, worktree: &AgentWorktree) -> WorktreeLeft {
        let left = self.end_worktree(worktree, false).await;
        WorktreeLeft::new(left.facts, !left.files.is_empty(), left.uncommitted)
    }

    async fn line_place(
        &self,
        worktree: &AgentWorktree,
        cwd: &Path,
        session_dir: Option<PathBuf>,
    ) -> PluginResult<LinePlace> {
        self.place_in(worktree, cwd, session_dir)
            .await
            .map_err(|fail| Error::Other(fail.message()))
    }

    async fn find_program(&self, request: &ChildRequest<'_>) -> PluginResult<ProgramFound> {
        self.check_program(request)
            .await
            .map_err(|fail| Error::Invalid(fail.message()))
    }

    async fn allow_program(
        &self,
        cwd: &Path,
        program: AgentProgram,
        place: ProgramPlace,
    ) -> PluginResult<()> {
        self.keep_allowed(cwd, program, place)
            .await
            .map_err(|fail| Error::Other(fail.message()))
    }

    async fn open_program(self: Arc<Self>, open: ProgramOpen<'_>) -> PluginResult<ProgramLaunch> {
        self.launch(open)
            .await
            .map_err(|fail| Error::Other(fail.message()))
    }

    fn program_log(&self, session: &SessionId, number: u64) -> PluginResult<PathBuf> {
        let dir = self
            .store
            .dir(session)
            .map_err(|error| Error::Other(error.to_string()))?;
        Ok(dir.join("agents").join(format!("{number}.jsonl")))
    }

    fn stored(&self, session: &SessionId) -> PluginResult<Vec<Event>> {
        self.store
            .committed(session)
            .map_err(|error| Error::Other(error.to_string()))
    }

    fn conversation(&self, session: &SessionId) -> PluginResult<StoredConversation> {
        self.store
            .conversation(session)
            .map_err(|error| Error::Other(error.to_string()))
    }

    fn saved_output(&self, session: &SessionId, path: &str) -> PluginResult<File> {
        self.store
            .saved_output(session, path)
            .map_err(|error| Error::Other(error.to_string()))
    }
}

impl ChildSessions {
    /// The config, model and plugins of a child that works in `dir`.
    pub(crate) fn prepare_child(
        &self,
        request: &ChildRequest<'_>,
        dir: &Path,
        policy: ProjectConfigPolicy,
    ) -> Result<app::Prepared, Fail> {
        let spec = request.spec;
        // The child's own config layers: its directory is its workspace, and a
        // model override is resolved the way `run -m` resolves one. A child that
        // names no model asks the one its parent asked.
        let loaded = app::read_at(Some(dir), policy, &self.overrides)?;
        let mut prepared = app::prepare_from(
            &loaded,
            &self.overrides,
            spec.model.as_deref(),
            Some(request.parent_model),
            None,
        )?;
        // A spec that names a role and no model asks that role's model, from the
        // child's own config. A role that resolves to the model it already has
        // needs no second selection.
        if spec.model.is_none() {
            let role = prepared.config.role_selector(spec.model_role);
            if role != prepared.config.model_selector() {
                // On the provider the child already runs on, the endpoint is the
                // one the parent's overrides gave it. On another provider the
                // overrides are not its own, and neither is the parent's key.
                let same_provider = role.split_once('/').map(|(provider, _)| provider)
                    == Some(prepared.config.model.provider.as_str());
                let loaded = if same_provider {
                    loaded
                } else {
                    loaded.without_default_overrides()
                };
                let plugins = Some(prepared.plugins);
                prepared = app::prepare_from(&loaded, &self.overrides, Some(&role), None, plugins)?;
            }
        }
        // Here, where every child is prepared, so one that is continued after the
        // plugin was turned off is refused as a new one is.
        let limited =
            !spec.limits.is_empty() || !request.place.tree.limits(&request.parent).is_empty();
        check_limits_kept(&prepared.plugins, limited)?;
        Ok(prepared)
    }

    /// The run's approval policy, for a session with nobody to ask.
    pub(crate) fn unattended(&self) -> ApprovalReport {
        let mut approval = self
            .headless
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        approval.asks = false;
        approval
    }

    /// The folder `request` is for: the one it names, from the folder of its parent on, or that
    /// one itself.
    pub(crate) fn folder(&self, request: &ChildRequest<'_>) -> PathBuf {
        resolved(&request.spec.cwd.clone().map_or_else(
            || request.parent_cwd.to_path_buf(),
            |cwd| request.parent_cwd.join(cwd),
        ))
    }

    /// What the session `below` another one is built from: all but what `below` says comes
    /// from the run and from the session that starts it.
    pub(crate) fn plan_input<'a>(
        &self,
        request: &ChildRequest<'_>,
        prepared: &'a app::Prepared,
        below: Below,
    ) -> PlanInput<'a> {
        let Below {
            open,
            workspace,
            role,
            effort,
            emitter,
            host,
        } = below;
        PlanInput {
            open,
            prepared,
            workspace,
            role,
            params: self.params.clone(),
            effort,
            parent_id: Some(request.parent.clone()),
            depth: request.depth,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            approval: Some(self.unattended()),
            parent_redaction: Some(request.parent_redaction.clone()),
            asks: false,
            approve: RunApproval::default(),
            socket: Socket::StartOn(self.children.runtime()),
            emitter,
            host,
            children: self.children.clone(),
            policy: self.policy,
            headless: Arc::clone(&self.headless),
            permissions: SharedPermissions {
                held: Arc::clone(&self.permissions),
                own: false,
                above: None,
                hooks: self.hooks.clone(),
            },
            sandbox: Arc::clone(&self.sandbox),
            place: request.place.clone(),
        }
    }

    async fn build_inner(
        &self,
        request: ChildRequest<'_>,
        host: Arc<dyn ChildHost>,
    ) -> Result<Session, Fail> {
        let spec = request.spec;
        // A relative `cwd` is relative to the parent's, which is the directory the
        // plugin named it from — not to whatever this process happens to be in.
        // `..` is resolved before the config is read, so `../../elsewhere` is the
        // directory it names and not a path that happens to still start inside the
        // parent's workspace.
        let dir = self.folder(&request);
        // The directory is written into the child's own session and read back as
        // text by its shell, by its log and by any grandchild. A path that is not
        // text is refused here rather than replaced with one that names nothing.
        let cwd = dir
            .to_str()
            .ok_or_else(|| {
                Fail::new(
                    format!(
                        "the directory for a child session is not UTF-8: {}",
                        dir.display()
                    ),
                    "give ChildSpec::cwd a path that is valid UTF-8",
                )
            })?
            .to_owned();
        let prepared = self.prepare_child(&request, &dir, self.policy)?;

        let open = Arc::new(
            self.store
                .create_child(
                    &request.parent,
                    request.depth,
                    new_session(&prepared, cwd.clone()),
                )
                .map_err(sessions::fail)?,
        );
        let id = open.meta().id;
        // Redact before storing and hashing, the same way the top-level session
        // does, so a secret in the spawned prompt never reaches the child log.
        // The parent's redactor comes too when this child's set has none, as
        // after a reload that disabled its plugin.
        prepared.redaction.inherit_from(request.parent_redaction);
        // A child's events are written to its own log and nowhere else: what a
        // plugin sees of a child is the reply it asked for.
        let emitter = Emitter::new(open.sink(Arc::new(DiscardEvents)));
        let mut warnings = self.attach(&prepared, &emitter, &id);
        let logging_acknowledged = warnings
            .iter()
            .any(|(code, _)| *code == LOGGING_WARNING_CODE);
        let plan = SessionPlan::build(self.plan_input(
            &request,
            &prepared,
            Below {
                open: Arc::clone(&open),
                workspace: cwd,
                role: Role::Child {
                    base: spec.system_prompt.clone(),
                    scope: Scope::Spawned {
                        filter: spec.commands.clone(),
                        parent: request.parent_commands.to_vec(),
                    },
                    no_tools: spec.no_tools,
                    agent: None,
                },
                effort: None,
                emitter: emitter.clone(),
                host,
            },
        ))?;
        let redaction = plan.redaction.clone();
        for warning in &plan.warnings {
            warnings.push(("session", warning.clone()));
        }
        let session = plan.start();
        commit_startup_warnings(&emitter, &redaction, warnings);
        if logging_acknowledged {
            self.logging.acknowledge_warning();
        }
        Ok(session)
    }
}

/// What one session that another starts has of its own.
pub(crate) struct Below {
    pub(crate) open: Arc<OpenSession>,
    pub(crate) workspace: String,
    pub(crate) role: Role,
    pub(crate) effort: Option<ReasoningEffort>,
    pub(crate) emitter: Emitter,
    pub(crate) host: Arc<dyn ChildHost>,
}

/// A session that is new and works in `cwd`, as `prepared` has it begin.
pub(crate) fn new_session(prepared: &app::Prepared, cwd: String) -> NewSession {
    let config = &prepared.config;
    NewSession {
        cwd,
        model: config.model.id.clone(),
        provider: config.model.provider.clone(),
        api: config.endpoint.api.clone(),
        servo_version: SERVO_VERSION.to_owned(),
    }
}

/// Refuse a session that is `limited` in what it may spend when no enabled plugin
/// would hold it to that, so a limit is never passed over in silence.
pub(crate) fn check_limits_kept(plugins: &PluginSet, limited: bool) -> Result<(), Fail> {
    if limited && plugins.spend_cap().is_none() {
        return Err(Fail::new(
            "a spend limit applies to this session, and no enabled plugin would keep it",
            "enable the budgeting plugin, or start the session without limits",
        ));
    }
    Ok(())
}

/// What a resumed child reads back from the spec its parent recorded.
#[derive(Debug)]
pub(crate) struct Resumed {
    /// The sessions above it, which hold it to their permissions when somebody opens
    /// it directly.
    pub(crate) lineage: Lineage,
    /// The names it keeps: the ones its spawn allowed, less the ones this run's
    /// config no longer loads. External executables are named here too, so a
    /// filter cannot be widened by resuming a command the parent withheld.
    pub(crate) allowed: Vec<String>,
    /// The base prompt its spawn put in place of `core.base`, when it put one.
    pub(crate) base: Option<String>,
    /// Whether its spawn offered it no tool.
    pub(crate) no_tools: bool,
    /// Whether it, or a session above it, was started without write access to the
    /// project. An agent someone opens directly is held to that as well.
    pub(crate) read_only: bool,
    /// The spend limits it was started with, which hold when it is opened directly
    /// too. Those above it do not: the sessions they are on are not open.
    pub(crate) limits: SpendLimits,
}

/// What a resumed session was spawned with, when a plugin spawned it.
///
/// A filter narrows, and it has to go on narrowing once the session that applied it
/// has exited. A child's own log names the session that started it, and that
/// session's log holds the spec it asked for, so a resume reads the lineage back
/// instead of rebuilding the session from its own workspace config:
/// `only delegate` would otherwise come back with every command the config hosts,
/// which is the escalation the spawn path refuses, and a `system_prompt` would be
/// replaced by `core.base`, which changes the child's role after recovery.
///
/// The whole chain is read, not the one filter, because a spawn hands a child its
/// filter *intersected with what the parent hosts*: an `All` grandchild of an
/// `Only(["delegate"])` child was given `delegate` alone, and a resume that applied
/// its own filter to this run's config would hand it everything its grandparent
/// withheld.
///
/// The grant the spawn recorded is preferred to the filter it was asked for, because
/// what a spawner hosts depends on its own workspace config: an `All` child of a
/// session in a workspace that hosts nothing was given nothing, and recomputing that
/// from `All` in a resume that runs where the config hosts more would give it back.
///
/// `None` is a session nobody spawned: nothing was narrowed and nothing replaced,
/// so the caller keeps what its config loads. The two answers that would widen are
/// refusals instead: a parent log that cannot be read, or one that does not record
/// this spawn, says nothing about what the child was given, and `all` is not an
/// answer to that.
pub(crate) fn resumed_child(
    store: &SessionStore,
    meta: &SessionMeta,
    plugins: &PluginSet,
) -> Result<Option<Resumed>, Fail> {
    let mut claims: Vec<Claim> = Vec::new();
    let mut base = None;
    let mut no_tools = false;
    let mut read_only = false;
    let mut limits = SpendLimits::default();
    let mut lineage = Lineage::default();
    let mut child = meta.id.clone();
    let mut parent = meta.parent_id.clone();
    while let Some(parent_id) = parent {
        // Read, never open: the parent may be running, and its lock is not this
        // question's to wait on. `child.spawned` is committed before the child runs
        // its opening turn, so a child with any work behind it is already on disk.
        let events = store.committed(&parent_id).map_err(sessions::fail)?;
        let spec = events
            .iter()
            .rev()
            .find_map(|event| match &event.payload {
                EventPayload::ChildSpawned { child_id, spec, .. } if child_id == &child => {
                    Some(spec)
                }
                _ => None,
            })
            .ok_or_else(|| {
                Fail::new(
                    format!("{parent_id} does not record starting {child}"),
                    "start a new session, so the child is spawned again",
                )
            })?;
        // The grant is what the spawn settled on, so it is preferred over the ask:
        // an `all` filter in a workspace whose config hosts nothing granted nothing,
        // and the workspace this resume runs in may host more.
        let claim = match granted_from(spec) {
            Some(granted) => Claim::Granted(granted),
            None => Claim::Requested(commands_from(spec).ok_or_else(|| {
                Fail::new(
                    format!("{parent_id} does not record which commands {child} was given"),
                    "start a new session, so the child is spawned again",
                )
            })?),
        };
        read_only |= spec.read_only && !spec.unenforced;
        if child == meta.id {
            base = spec.system_prompt.clone();
            no_tools = spec.no_tools;
            limits = spec.limits;
        }
        claims.push(claim);
        lineage.add(&events);
        child = parent_id.clone();
        parent = spawned_by(&events);
    }
    if claims.is_empty() {
        return Ok(None);
    }
    // From the top down: what the root config loads, narrowed by each spawn on the
    // way here. A command the config no longer loads is gone; one an ancestor
    // withheld stays withheld.
    let names = plugins
        .commands()
        .iter()
        .map(|registered| registered.spec().name.clone())
        .chain(
            plugins
                .external_commands()
                .iter()
                .map(|registered| registered.item().spec.name.clone()),
        );
    let allowed = names
        .filter(|name| claims.iter().rev().all(|claim| claim.allows(name)))
        .collect();
    Ok(Some(Resumed {
        lineage,
        allowed,
        base,
        no_tools,
        read_only,
        limits,
    }))
}

/// One spawn's hold on what the session below it may run.
#[derive(Debug)]
enum Claim {
    /// The set the child came up with, recorded by the spawn.
    Granted(Vec<String>),
    /// The filter it was asked for, from a log written before grants were recorded.
    Requested(CommandFilter),
}

impl Claim {
    fn allows(&self, name: &str) -> bool {
        match self {
            Self::Granted(granted) => granted.iter().any(|held| held == name),
            Self::Requested(filter) => filter.allows(name),
        }
    }
}

/// The session that started `id`, from its own record.
///
/// The log is asked rather than the index: a child whose `meta.json` was lost
/// still knows who started it, and a session started before child sessions
/// existed holds no `parent_id` at all, which is the root of a lineage.
fn spawned_by(events: &[Event]) -> Option<SessionId> {
    events.iter().find_map(|event| match &event.payload {
        EventPayload::SessionCreated { parent_id, .. } => parent_id.clone(),
        _ => None,
    })
}

/// `path` with `.` and `..` taken out.
///
/// A directory that does not exist stays absent rather than failing the spawn, so
/// most of this is lexical. The exception is a `..` written after a symlink: that
/// names the parent of the directory the link points at, not the one the link is
/// written in, and only the filesystem can say which. Nothing else is canonicalized.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    // `link/..` is the target's parent. `pop` alone would leave the
                    // child in the directory the link is written in.
                    if is_symlink(&out) {
                        out = out.canonicalize().unwrap_or(out);
                    }
                    out.pop();
                }
                // `/..` is `/`, and a `..` a relative path starts with names the
                // directory above the one it is resolved against: neither moves.
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(component),
            },
            other => out.push(other),
        }
    }
    out
}

/// Whether `path` is a symlink, which is the one thing `..` cannot be read past.
fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
}

/// Put warnings from building a child into that child's own log, redacted the
/// same way as everything else stored in it. A child has no surface of its own,
/// so printing them would draw over the parent's.
pub(crate) fn commit_startup_warnings(
    emitter: &Emitter,
    redaction: &RedactionBoundary,
    warnings: Vec<(&'static str, Warning)>,
) {
    for (code, warning) in warnings {
        emitter.commit(CommittedPayload::Warning {
            code: code.to_owned(),
            message: redaction.redact_text(&warning.message),
            hint: Some(redaction.redact_text(&warning.hint)),
        });
    }
}

#[cfg(test)]
mod tests;
