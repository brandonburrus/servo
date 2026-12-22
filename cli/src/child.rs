//! Child sessions: what a plugin's `spawn` builds.
//!
//! A child is an ordinary session in the store, one directory beside its parent's
//! and linked by `parent_id`, with its own log, its own command socket, its own
//! prompt and its own model. The only thing that makes it a child is that a plugin
//! asked for it and the parent's log says so.
//!
//! Nothing a child renders reaches this process's terminal: the plugin reads the
//! child's last reply, and the full account of what it did is in its own log.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value};
use servo_agent_core::{
    BlobStore, ChildHost, ChildRequest, Children, CurrentSession, DiscardEvents, Dispatcher,
    Emitter, HookFaults, Hosting, Identity, LOGGING_WARNING_CODE, ModelSelector, NewSession,
    PluginSet, ProjectConfigPolicy, ReasoningSelector, RedactionBoundary, RetryPolicy, Session,
    SessionSettings, SessionStore, SharedContext, TELEMETRY_WARNING_CODE, commands_from,
    granted_from,
};
use servo_agent_sdk::ApprovalReport;
use servo_agent_sdk::{
    ChildSpec, CommandFilter, Error, ReasoningInfo, RegisteredCommand, Result as PluginResult,
    SessionHandle,
};
use servo_agent_sdk::{CommittedPayload, Event, EventPayload, SessionId, SessionMeta};

use crate::app;
use crate::args::Fail;
use crate::assemble::{effective_hook_timeouts, store_prompt};
use crate::logging::LoggingCell;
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
    store: SessionStore,
    /// The children of this process, which outlive the handles on them so that
    /// their `session.end` hooks run before `servo` exits.
    children: Children,
    /// What every request this process makes carries besides its prompt, such as
    /// `--no-stream`. A child asks the same endpoint its parent asks, so a knob
    /// that governs how the parent asks has to reach the children too: a delegated
    /// request that streamed under `--no-stream` would answer in a shape the run
    /// was told not to expect.
    params: Map<String, Value>,
    /// The process's one OTLP handle, shared by every descendant.
    telemetry: TelemetryCell,
    /// The process's one local diagnostic log, shared by every descendant.
    logging: LoggingCell,
    /// How the parent treated project config, so a child in the same untrusted
    /// workspace skips it too instead of demanding a second trust decision.
    policy: ProjectConfigPolicy,
    /// The parent's headless policy. A child has nobody to ask, and its own
    /// directory's config must not answer for the person who started the run.
    headless: HeadlessPolicy,
}

/// The approval policy and scope of the run, shared with whatever reloads its
/// config so that children started afterwards follow it.
pub(crate) type HeadlessPolicy = Arc<Mutex<ApprovalReport>>;

impl ChildSessions {
    /// The factory every session in this process builds its children with.
    // Each argument is one thing the whole process shares; a bundle struct would
    // only rename them at the one call site.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        store: SessionStore,
        children: Children,
        params: Map<String, Value>,
        telemetry: TelemetryCell,
        logging: LoggingCell,
        policy: ProjectConfigPolicy,
        headless: HeadlessPolicy,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            children,
            params,
            telemetry,
            logging,
            policy,
            headless,
        })
    }
}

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
}

impl ChildSessions {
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
        let dir = resolved(&spec.cwd.clone().map_or_else(
            || request.parent_cwd.to_path_buf(),
            |cwd| request.parent_cwd.join(cwd),
        ));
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
                    "give `ChildSpec::cwd` a path that is valid UTF-8",
                )
            })?
            .to_owned();
        // The child's own config layers: its directory is its workspace, and a
        // model override is resolved the way `run -m` resolves one. A child that
        // names no model asks the one its parent asked.
        let mut prepared = app::prepare_with_policy(
            spec.model.as_deref(),
            Some(request.parent_model),
            Some(&dir),
            self.policy,
        )?;
        // A spec that names a role and no model asks that role's model, read from
        // the child's own config. A role that resolves to the model it already
        // has needs no second load.
        if spec.model.is_none() {
            let role = prepared.config.role_selector(spec.model_role);
            if role != prepared.config.model_selector() {
                // On the provider the child already runs on, the endpoint is the
                // one the parent's overrides gave it. On another provider the
                // overrides are not its own, and neither is the parent's key.
                let same_provider = role.split_once('/').map(|(provider, _)| provider)
                    == Some(prepared.config.model.provider.as_str());
                let plugins = prepared.plugins;
                prepared = app::prepare_with_policy_reusing_plugins(
                    Some(&role),
                    None,
                    Some(&dir),
                    self.policy,
                    !same_provider,
                    plugins,
                )?;
            }
        }
        let mut warnings: Vec<(&str, String)> = prepared
            .plugins
            .warnings()
            .iter()
            .map(|warning| ("plugin", warning.clone()))
            .collect();

        let open = Arc::new(
            self.store
                .create_child(
                    &request.parent,
                    request.depth,
                    NewSession {
                        cwd: cwd.clone(),
                        model: prepared.config.model.id.clone(),
                        provider: prepared.config.model.provider.clone(),
                        api: prepared.config.endpoint.api.clone(),
                        servo_version: SERVO_VERSION.to_owned(),
                    },
                )
                .map_err(sessions::fail)?,
        );
        let id = open.meta().id;
        let sensitive = prepared.sensitive_values();
        let (telemetry, telemetry_warning) = self
            .telemetry
            .resolve(&prepared.config.telemetry, &sensitive);
        if let Some(warning) = telemetry_warning {
            warnings.push((TELEMETRY_WARNING_CODE, warning));
        }
        let (local_log, logging_warning) = self.logging.resolve(
            prepared.home.as_deref(),
            &prepared.config.logging,
            &sensitive,
        );
        let logging_acknowledged = logging_warning.is_some();
        if let Some(warning) = logging_warning {
            warnings.push((LOGGING_WARNING_CODE, warning));
        }
        // Redact before storing and hashing, the same way the top-level session
        // does, so a secret in the spawned prompt never reaches the child log.
        // The parent's redactor comes too when this child's set has none, as
        // after a reload that disabled its plugin.
        let redaction = prepared.redaction();
        redaction.inherit_from(request.parent_redaction);
        // Keep the parent's handle in step with what this child resolved, so a
        // grandchild started through that handle still inherits the values.
        request.parent_redaction.add_known_values_from(&redaction);
        // A child's events are written to its own log and nowhere else: what a
        // plugin sees of a child is the reply it asked for.
        let emitter = Emitter::new(open.sink(Arc::new(DiscardEvents)));
        if let Some(telemetry) = &telemetry {
            emitter.attach_telemetry_with_warning(telemetry, &id, false);
        }
        if let Some(local_log) = &local_log {
            emitter.attach_logging_with_warning(local_log, &id, false);
        }

        // One executor serves the child's shell and its external commands, so
        // both are recorded under the child's own guard directory.
        let executor = prepared.create_executor_with_redaction(
            &dir,
            Some(open.as_ref()),
            Some(&emitter),
            &redaction,
        )?;
        // What the child is given comes before what it is told it has: its index is
        // rendered from the commands its socket will actually host.
        let commands = allowed_commands(
            prepared.hosted_commands(executor.clone(), Some(&open.run_dir()), false),
            spec,
            request.parent_commands,
        );
        let hosted: Vec<String> = commands
            .iter()
            .map(|registered| registered.spec().name.clone())
            .collect();
        let prompt = prepared.child_prompt(&cwd, &hosted, spec.system_prompt.as_deref());
        let prompt = redaction.redact_prompt(&prompt);

        // Everything that can fail without a socket is done before one exists.
        store_prompt(&open, prompt.text())?;
        let provider = prepared.provider()?;
        let blobs: Arc<dyn BlobStore> = open.clone();

        // A child with no commands of its own gets no socket: there would be
        // nothing to find and nothing to talk to.
        // Shared with the session below: a grandchild started after a model switch
        // inherits the model this child asks now.
        let selector = ModelSelector::new(prepared.config.model_selector());
        // Children resolve their own reasoning profile and default; a parent's
        // explicit effort is not inherited.
        let reasoning = prepared.config.reasoning_profile(&prepared.config.model);
        let reasoning_selector = ReasoningSelector::new(ReasoningInfo {
            effort: reasoning
                .default
                .as_ref()
                .map(|effort| effort.as_str().to_owned()),
            supported: reasoning
                .supported
                .iter()
                .map(|effort| effort.as_str().to_owned())
                .collect(),
        });
        // Made before the session is, and installed on it below: a child this
        // child starts before its first turn ends writes its identity first.
        let identity = Identity::pending();
        let context = SharedContext::default();
        let faults = HookFaults::default();
        let hosting = Hosting::new(id.clone(), request.depth, &dir)
            .with_dir(open.dir())
            .with_faults(faults.clone())
            .with_commands(hosted)
            .with_model(selector.clone())
            .with_reasoning(reasoning_selector.clone())
            .with_identity(identity.clone())
            .with_context(context.clone())
            .with_redaction(redaction.clone());
        // The child's own handle, so a command it runs can start a grandchild and a
        // hook can reach the child's background service: at its depth, in its
        // directory, and recorded in its log.
        let handle: Arc<dyn SessionHandle> = CurrentSession::handle(
            hosting.clone(),
            host,
            emitter.clone(),
            self.children.clone(),
        );
        let dispatcher = if commands.is_empty() {
            None
        } else {
            // The child's accepting task goes back to the runtime this process's
            // sessions live on: this build is running inside a command, and a
            // socket read by a worker that command holds would never be read.
            let dispatcher = Dispatcher::start_on(
                self.children.runtime(),
                Some(id.clone()),
                Some(open.bin_dir()),
                &commands,
                emitter.clone(),
                Some(handle.clone()),
            )
            .map_err(|error| Fail::new(error.problem(), error.hint()))?;
            Some(Arc::new(dispatcher))
        };
        let extra_env = dispatcher
            .as_ref()
            .map_or_else(Vec::new, |dispatcher| dispatcher.shell_env());
        let shell = prepared.shell_over(executor, &dir, Some(open.as_ref()), &extra_env);
        if let Some(background) = shell.background() {
            hosting.set_background(background);
        }
        let settings = SessionSettings {
            session_id: id,
            parent_id: Some(request.parent.clone()),
            depth: request.depth,
            cwd,
            model: prepared.config.model.id.clone(),
            provider: prepared.config.model.provider.clone(),
            api: prepared.config.endpoint.api.clone(),
            executor: prepared.config.sandbox.mode.clone(),
            servo_version: SERVO_VERSION.to_owned(),
            plugins: prepared.plugins.refs(),
            params: self.params.clone(),
            reasoning,
            reasoning_effort: None,
            providers: Some(Arc::new(prepared.providers())),
            retry: RetryPolicy::default(),
            blobs: Some(blobs),
            dispatcher,
            hooks: prepared.plugins.hooks().to_vec(),
            hook_timeouts: effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins),
            session_dir: Some(open.dir().to_path_buf()),
        };
        let mut session = Session::start(settings, prompt, provider, shell, emitter.clone());
        session.set_session_handle(handle);
        if spec.no_tools {
            session.disable_tools();
        }
        session.set_redaction(redaction.clone());
        session.share_faults(&faults);
        let mut approval = self
            .headless
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        approval.asks = false;
        session.set_approvals(approval);
        session.share_model(&selector);
        session.share_reasoning(&reasoning_selector);
        session.share_context(&context);
        session.share_identity(&identity);
        identity.ensure_created(&emitter);
        commit_startup_warnings(&emitter, &redaction, warnings);
        if logging_acknowledged {
            self.logging.acknowledge_warning();
        }
        session.set_context_policy(prepared.plugins.context_policy());
        Ok(session)
    }
}

/// The commands a child is given out of everything its own config hosts: what its
/// own filter keeps, and only where the session that started it hosts that command
/// too.
///
/// A filter narrows; it never grants. `Only(["delegate"])` on a child would
/// otherwise hand it `delegate` and, through the grandchild it could start with an
/// `All` filter, everything this process knows how to host.
fn allowed_commands(
    hosted: Vec<RegisteredCommand>,
    spec: &ChildSpec,
    parent_commands: &[String],
) -> Vec<RegisteredCommand> {
    hosted
        .into_iter()
        .filter(|registered| {
            let name = &registered.spec().name;
            spec.commands.allows(name) && parent_commands.iter().any(|held| held == name)
        })
        .collect()
}

/// What a resumed child reads back from the spec its parent recorded.
#[derive(Debug)]
pub(crate) struct Resumed {
    /// The names it keeps: the ones its spawn allowed, less the ones this run's
    /// config no longer loads. External executables are named here too, so a
    /// filter cannot be widened by resuming a command the parent withheld.
    pub(crate) allowed: Vec<String>,
    /// The base prompt its spawn put in place of `core.base`, when it put one.
    pub(crate) base: Option<String>,
    /// Whether its spawn offered it no tool.
    pub(crate) no_tools: bool,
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
        if child == meta.id {
            base = spec.system_prompt.clone();
            no_tools = spec.no_tools;
        }
        claims.push(claim);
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
        allowed,
        base,
        no_tools,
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
fn resolved(path: &Path) -> PathBuf {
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
fn commit_startup_warnings(
    emitter: &Emitter,
    redaction: &RedactionBoundary,
    warnings: Vec<(&'static str, String)>,
) {
    for (code, warning) in warnings {
        emitter.commit(CommittedPayload::Warning {
            code: code.to_owned(),
            message: redaction.redact_text(&warning),
        });
    }
}

#[cfg(test)]
mod tests;
