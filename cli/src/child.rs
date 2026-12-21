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
use servo_agent_sdk::{Event, EventPayload, SessionId, SessionMeta};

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
                prepared = if same_provider {
                    app::prepare_with_policy(Some(&role), None, Some(&dir), self.policy)?
                } else {
                    app::prepare_role_with_policy(&role, Some(&dir), self.policy)?
                };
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
            base = spec
                .get("system_prompt")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            no_tools = spec.get("tools").and_then(serde_json::Value::as_bool) == Some(false);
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
                .map(|registered| registered.command.spec.name.clone()),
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
        emitter.commit(EventPayload::Warning {
            code: code.to_owned(),
            message: redaction.redact_text(&warning),
        });
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_core::{EventSink, PluginSettings, SCHEMA_VERSION};
    use servo_agent_sdk::{BlobRef, SessionId, Sha256Hex};
    use servo_agent_sdk::{
        Command, CommandFilter, CommandIo, CommandSpec, Invocation, Manifest, PluginConfig,
        Registry,
    };

    use super::*;

    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<Event>>);

    struct TestRedactor;

    impl servo_agent_sdk::Redactor for TestRedactor {
        fn id(&self) -> &'static str {
            "test-redactor"
        }

        fn redact(&self, text: &str, known: &[String]) -> servo_agent_sdk::Redaction {
            let mut output = text.to_owned();
            let mut count = 0;
            for needle in known.iter().map(String::as_str) {
                if needle.is_empty() {
                    continue;
                }
                let hits = output.matches(needle).count();
                if hits > 0 {
                    count += hits;
                    output = output.replace(needle, "[redacted]");
                }
            }
            servo_agent_sdk::Redaction {
                text: output,
                count,
            }
        }
    }

    impl EventSink for RecordingSink {
        fn write(&self, event: Event) -> std::io::Result<()> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(event);
            Ok(())
        }
    }

    #[test]
    fn child_startup_warnings_are_redacted_warning_events() {
        let sink = Arc::new(RecordingSink::default());
        let emitter = Emitter::new(sink.clone());
        let redaction = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None)
            .with_seeds(["sk-child-startup-secret"]);
        commit_startup_warnings(
            &emitter,
            &redaction,
            vec![
                ("plugin", "plugin said sk-child-startup-secret".to_owned()),
                (
                    TELEMETRY_WARNING_CODE,
                    "export sk-child-startup-secret".to_owned(),
                ),
                (
                    LOGGING_WARNING_CODE,
                    "log sk-child-startup-secret".to_owned(),
                ),
            ],
        );

        let events = sink
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let warnings: Vec<_> = events
            .iter()
            .map(|event| match &event.payload {
                EventPayload::Warning { code, message } => (code.as_str(), message.as_str()),
                other => panic!("expected a warning, got {other:?}"),
            })
            .collect();
        assert_eq!(
            warnings.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
            ["plugin", TELEMETRY_WARNING_CODE, LOGGING_WARNING_CODE]
        );
        for (_, message) in warnings {
            assert!(!message.contains("sk-child-startup-secret"), "{message}");
            assert!(message.contains("[redacted]"), "{message}");
        }
    }

    /// A plugin that hosts two commands, so a filter has something to leave out.
    #[derive(Debug)]
    struct Hosts;

    #[async_trait]
    impl servo_agent_sdk::Plugin for Hosts {
        fn manifest(&self) -> Manifest {
            Manifest::new("hosts", "0.0.0", "hosts two commands, for a filter test")
        }

        fn register(&self, registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
            config.expect_no_settings()?;
            registry.command(Arc::new(Delegate));
            registry.command(Arc::new(Hello));
            Ok(())
        }
    }

    #[derive(Debug)]
    struct Delegate;

    #[async_trait]
    impl Command for Delegate {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("delegate", "starts a child session", "delegate <task>")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> PluginResult<i32> {
            Ok(0)
        }
    }

    #[derive(Debug)]
    struct Hello;

    #[async_trait]
    impl Command for Hello {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("hello", "greets", "hello")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> PluginResult<i32> {
            Ok(0)
        }
    }

    fn hosting() -> PluginSet {
        PluginSet::load(&[Arc::new(Hosts)], &PluginSettings::default(), &[], "servo")
            .expect("registers")
    }

    /// What a session whose config loads `plugins` would host.
    fn offered(plugins: PluginSet) -> Vec<RegisteredCommand> {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut prepared = crate::assemble::tests::prepared(dir.path());
        prepared.plugins = plugins;
        prepared.hosted_commands(
            Arc::new(servo_agent_core::LocalExecutor::new()),
            None,
            false,
        )
    }

    fn names(commands: &[RegisteredCommand]) -> Vec<&str> {
        commands
            .iter()
            .map(|registered| registered.spec().name.as_str())
            .collect()
    }

    fn resumed_names(resumed: &Resumed) -> Vec<&str> {
        resumed.allowed.iter().map(String::as_str).collect()
    }

    #[test]
    fn a_child_is_given_no_command_its_parent_does_not_host() {
        // `All` is a filter like any other: it cannot hand over `delegate` from a
        // session that does not host it, which is what keeps a grandchild from
        // regaining what its own parent was stripped of.
        let plugins = offered(hosting());
        let parent: [String; 0] = [];
        assert!(allowed_commands(plugins.clone(), &ChildSpec::new("go"), &parent).is_empty());

        let parent = ["delegate".to_owned()];
        assert_eq!(
            names(&allowed_commands(plugins, &ChildSpec::new("go"), &parent)),
            ["delegate"]
        );
    }

    #[test]
    fn a_childs_filter_can_only_narrow_what_its_parent_hosts() {
        let plugins = offered(hosting());
        let parent = ["delegate".to_owned()];

        let narrowed =
            ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["delegate".to_owned()]));
        assert_eq!(
            names(&allowed_commands(plugins.clone(), &narrowed, &parent)),
            ["delegate"]
        );

        let elsewhere =
            ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["hello".to_owned()]));
        assert!(allowed_commands(plugins, &elsewhere, &parent).is_empty());
    }

    /// A plugin that hosts an external executable beside the fixture commands.
    #[derive(Debug)]
    struct External;

    impl servo_agent_sdk::Plugin for External {
        fn manifest(&self) -> Manifest {
            Manifest::new("external", "0.0.0", "hosts one external command")
        }

        fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> PluginResult<()> {
            registry.external_command(CommandSpec::new("ext", "external", "ext"), "/bin/sh".into());
            Ok(())
        }
    }

    fn with_external() -> PluginSet {
        PluginSet::load(
            &[Arc::new(Hosts), Arc::new(External)],
            &PluginSettings::default(),
            &[],
            "servo",
        )
        .expect("registers")
    }

    #[test]
    fn a_child_is_given_the_external_commands_its_parent_hosts() {
        let parent = ["delegate".to_owned(), "ext".to_owned()];
        assert_eq!(
            names(&allowed_commands(
                offered(with_external()),
                &ChildSpec::new("go"),
                &parent
            )),
            ["delegate", "ext"]
        );
        let only = ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["ext".to_owned()]));
        assert_eq!(
            names(&allowed_commands(offered(with_external()), &only, &parent)),
            ["ext"]
        );
    }

    #[test]
    fn a_child_is_given_no_external_command_its_parent_or_filter_leaves_out() {
        let parent = ["delegate".to_owned()];
        assert_eq!(
            names(&allowed_commands(
                offered(with_external()),
                &ChildSpec::new("go"),
                &parent
            )),
            ["delegate"],
            "the parent does not host `ext`"
        );
        let parent = ["delegate".to_owned(), "ext".to_owned()];
        let without =
            ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["delegate".to_owned()]));
        assert_eq!(
            names(&allowed_commands(
                offered(with_external()),
                &without,
                &parent
            )),
            ["delegate"],
            "the filter does not name `ext`"
        );
    }

    #[test]
    fn a_path_is_resolved_without_touching_the_filesystem() {
        assert_eq!(
            resolved(Path::new("/work/repo/sub/../..")),
            Path::new("/work")
        );
        assert_eq!(resolved(Path::new("/../work")), Path::new("/work"));
        assert_eq!(resolved(Path::new("./a/./b")), Path::new("a/b"));
        // A `..` a relative path starts with names the directory above the one it
        // is resolved against, so it has to survive.
        assert_eq!(resolved(Path::new("../a")), Path::new("../a"));
        // Nothing is canonicalized, so a symlink stays the name it was written as.
        assert_eq!(resolved(Path::new("/link/../a")), Path::new("/a"));
    }

    /// A `session.created` record, so a log a test writes by hand is one the store
    /// will open.
    fn created(id: &SessionId, parent_id: Option<SessionId>, depth: u8) -> EventPayload {
        EventPayload::SessionCreated {
            schema_version: SCHEMA_VERSION,
            session_id: id.clone(),
            parent_id,
            depth,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "a".to_owned(),
            executor: "local".to_owned(),
            servo_version: SERVO_VERSION.to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("00"),
            system_prompt_blob: BlobRef::new("sha256:00"),
            reasoning_effort: None,
            forked_from: None,
        }
    }

    fn new_session(cwd: &str) -> NewSession {
        NewSession {
            cwd: cwd.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "a".to_owned(),
            servo_version: SERVO_VERSION.to_owned(),
        }
    }

    /// A store holding a session, and a child of it spawned under `filter`.
    ///
    /// Both logs are written by hand the way the two paths write them, so a test
    /// can leave out the record it wants to be missing: the parent's log gets the
    /// `session.created` a resume of it needs, and the argument is the `spec` its
    /// `child.spawned` carries (or `None` for a spawn it never recorded).
    /// A store holding one root session and a chain of spawns under it.
    ///
    /// The root comes back still open, and it holds its lock for as long as the
    /// value is alive: that is the state a running servo leaves behind, and what a
    /// read that opened the root instead of reading its log would trip over. Each
    /// spec is recorded by the session that spawned the one below it, `None`
    /// recording no spawn at all.
    fn lineage(
        specs: Vec<Option<serde_json::Value>>,
    ) -> (
        tempfile::TempDir,
        SessionStore,
        SessionMeta,
        Arc<servo_agent_core::OpenSession>,
    ) {
        let root = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::at(root.path());
        let open = Arc::new(store.create(new_session("/work")).expect("parent"));
        let mut parent = open.meta().id.clone();
        let mut spawner = Emitter::new(open.sink(Arc::new(DiscardEvents)));
        spawner.commit(created(&parent, None, 0));
        let mut meta = open.meta();
        for (depth, spec) in specs.into_iter().enumerate() {
            let depth = depth as u8 + 1;
            let child = store
                .create_child(&parent, depth, new_session(&format!("/work/{depth}")))
                .expect("child");
            let id = child.meta().id.clone();
            meta = child.meta();
            if let Some(spec) = spec {
                spawner.commit(EventPayload::ChildSpawned {
                    child_id: id.clone(),
                    kind: servo_agent_sdk::ChildKind::Child,
                    spec,
                });
            }
            spawner = Emitter::new(Arc::new(child).sink(Arc::new(DiscardEvents)));
            spawner.commit(created(&id, Some(parent), depth));
            parent = id;
        }
        (root, store, meta, open)
    }

    fn spawned(spec: Option<serde_json::Value>) -> (tempfile::TempDir, SessionStore, SessionMeta) {
        let (root, store, meta, open) = lineage(vec![spec]);
        drop(open);
        (root, store, meta)
    }

    #[test]
    fn a_resumed_child_keeps_the_filter_it_was_spawned_under() {
        let (_root, store, child) = spawned(Some(
            serde_json::json!({"task": "go", "commands": {"only": ["delegate"]}}),
        ));
        assert_eq!(
            resumed_names(
                &resumed_child(&store, &child, &hosting())
                    .expect("the parent's log records the spawn")
                    .expect("a spawned session was narrowed")
            ),
            ["delegate"],
            "the child comes back with what it was spawned with, not what the config hosts now"
        );
    }

    #[test]
    fn a_resumed_grandchild_keeps_what_its_ancestors_withheld() {
        // `all` here is what the grandchild asked for. What it was *given* is that
        // asked-for set narrowed by the `only delegate` its parent was spawned
        // under, so restoring the one filter would hand it back `hello`.
        let (_root, store, grandchild, _open) = lineage(vec![
            Some(serde_json::json!({"task": "go", "commands": {"only": ["delegate"]}})),
            Some(serde_json::json!({"task": "go", "commands": "all"})),
        ]);
        assert_eq!(
            resumed_names(
                &resumed_child(&store, &grandchild, &hosting())
                    .expect("the lineage records every spawn")
                    .expect("a spawned session was narrowed")
            ),
            ["delegate"],
            "a resume reaches no further than the narrowest spawn above it"
        );
    }

    #[test]
    fn a_resumed_child_keeps_the_grant_its_spawn_settled_on() {
        // The spawner ran where the config hosts nothing, so an `all` filter handed
        // the child nothing and the spawn recorded that. This resume runs where the
        // config hosts both, and reading the filter instead of the grant would give
        // the child everything the workspace it was started in refused it.
        let (_root, store, child) = spawned(Some(serde_json::json!({
            "task": "go",
            "commands": "all",
            "granted": [],
        })));
        assert_eq!(
            resumed_names(
                &resumed_child(&store, &child, &hosting())
                    .expect("the parent's log records the spawn")
                    .expect("a spawned session was narrowed")
            ),
            Vec::<&str>::new(),
            "the grant, not the filter, is what the child was given"
        );

        let (_root, store, child) = spawned(Some(serde_json::json!({
            "task": "go",
            "commands": "all",
            "granted": ["delegate"],
        })));
        assert_eq!(
            resumed_names(
                &resumed_child(&store, &child, &hosting())
                    .expect("the parent's log records the spawn")
                    .expect("a spawned session was narrowed")
            ),
            ["delegate"],
            "an `all` that a narrower config settled on comes back narrow"
        );
    }

    #[test]
    fn a_resumed_child_is_read_while_the_session_that_spawned_it_is_running() {
        // The root is still open, so it holds the lock a running servo holds. Its
        // log is the only thing the resume needs, and reading it must not go
        // through that lock: a child resuming on its own, with its parent up, is
        // the ordinary case, not a race to win.
        let (_root, store, child, open) = lineage(vec![Some(
            serde_json::json!({"task": "go", "commands": {"only": ["delegate"]}}),
        )]);
        assert!(
            store.open(&open.meta().id).is_err(),
            "the parent is held, so anything that opens it has to wait"
        );
        assert_eq!(
            resumed_names(
                &resumed_child(&store, &child, &hosting())
                    .expect("the parent's log is readable without its lock")
                    .expect("a spawned session was narrowed")
            ),
            ["delegate"],
        );
    }

    #[test]
    fn a_resumed_child_keeps_the_base_prompt_it_was_spawned_with() {
        let (_root, store, child) = spawned(Some(serde_json::json!({
            "task": "go",
            "commands": {"only": ["delegate"]},
            "system_prompt": "be brief",
        })));
        let resumed = resumed_child(&store, &child, &hosting())
            .expect("the parent's log records the spawn")
            .expect("a spawned session keeps its base");
        assert_eq!(
            resumed.base.as_deref(),
            Some("be brief"),
            "the role the child was started with is not replaced by `core.base`"
        );
    }

    /// A child spawned without tools is resumed without them: the resume reads the
    /// spec back, so it cannot widen what the spawn withheld.
    #[test]
    fn a_resumed_child_spawned_without_tools_comes_back_without_them() {
        let (_root, store, child) = spawned(Some(serde_json::json!({
            "task": "go",
            "commands": {"only": []},
            "tools": false,
        })));
        let resumed = resumed_child(&store, &child, &hosting())
            .expect("the parent's log records the spawn")
            .expect("a spawned session was narrowed");
        assert!(resumed.no_tools);

        let (_root, store, child) = spawned(Some(
            serde_json::json!({"task": "go", "commands": {"only": ["delegate"]}}),
        ));
        let resumed = resumed_child(&store, &child, &hosting()).unwrap().unwrap();
        assert!(!resumed.no_tools, "tools stay on unless the spawn said no");
    }

    #[test]
    fn a_resumed_child_spawned_without_a_base_prompt_takes_the_registered_one() {
        let (_root, store, child) = spawned(Some(
            serde_json::json!({"task": "go", "commands": {"only": ["delegate"]}}),
        ));
        let resumed = resumed_child(&store, &child, &hosting())
            .expect("the parent's log records the spawn")
            .expect("a spawned session was narrowed");
        assert_eq!(resumed.base, None, "nothing replaced `core.base`");
    }

    /// A fork is nobody's child, so it would run on whatever its config hosts.
    /// That is safe only because a child, which runs on the narrower grant its
    /// spawn recorded, is never forked: the fork of a root session comes back
    /// with exactly what its source comes back with, and a child is refused.
    #[test]
    fn a_fork_resumes_on_its_sources_commands_and_a_child_is_not_forked() {
        let (_root, store, child, open) = lineage(vec![Some(
            serde_json::json!({"task": "go", "commands": {"only": ["delegate"]}}),
        )]);
        let source = open.meta();
        let blob = open.write_blob(b"the prompt").expect("a prompt blob");
        let root = Emitter::resume_from(open.sink(Arc::new(DiscardEvents)), 2);
        let turn = servo_agent_sdk::TurnId::from("turn_1");
        root.commit(EventPayload::UserMessage {
            msg_id: servo_agent_sdk::MsgId::from("msg_1"),
            content: vec![servo_agent_sdk::ContentPart::Text {
                text: "hello".to_owned(),
            }],
            steered: false,
        });
        root.commit(EventPayload::TurnStarted {
            turn_id: turn.clone(),
        });
        root.commit(EventPayload::TurnFinished {
            turn_id: turn,
            reason: servo_agent_sdk::TurnReason::Completed,
            stopped_by: None,
        });
        drop(root);
        // The hand-written `session.created` cites a name no blob has; point it
        // at the one just stored so the fork has every file its log cites.
        let path = store.dir(&source.id).expect("dir").join("events.jsonl");
        let text = std::fs::read_to_string(&path).expect("the root log");
        std::fs::write(&path, text.replace("sha256:00", blob.as_str())).expect("rewrite");

        let forked = store.fork(&source.id, None).expect("the root forks");
        let fork = store
            .list(None)
            .expect("a listing")
            .entries
            .into_iter()
            .find(|meta| meta.id == forked.id)
            .expect("the fork is listed");
        assert_eq!((fork.parent_id.clone(), fork.depth), (None, 0));
        assert!(
            resumed_child(&store, &fork, &hosting())
                .expect("nothing to read")
                .is_none(),
            "the fork is narrowed exactly as its source is: not at all"
        );
        assert!(
            resumed_child(&store, &source, &hosting())
                .expect("nothing to read")
                .is_none()
        );
        assert!(
            matches!(
                store.fork(&child.id, None),
                Err(servo_agent_core::StoreError::Fork {
                    refusal: servo_agent_core::ForkRefusal::Child,
                    ..
                })
            ),
            "a child, which runs on a narrower grant, is never forked"
        );
        drop(open);
    }

    #[test]
    fn a_resumed_session_nobody_spawned_keeps_every_command() {
        let root = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::at(root.path());
        let open = Arc::new(store.create(new_session("/work")).expect("session"));
        Emitter::new(open.sink(Arc::new(DiscardEvents))).commit(created(&open.meta().id, None, 0));
        let meta = open.meta();
        drop(open);
        assert!(
            resumed_child(&store, &meta, &hosting())
                .expect("nothing to read")
                .is_none(),
            "a session nobody spawned was not narrowed"
        );
    }

    #[test]
    fn a_resumed_child_whose_spawn_is_not_recorded_refuses_to_widen() {
        // A parent that died before it logged the spawn leaves a child it cannot
        // vouch for. Reading that as `all` is the escalation this read prevents.
        let (_root, store, child) = spawned(None);
        let error =
            resumed_child(&store, &child, &hosting()).expect_err("an unrecorded spawn refuses");
        assert!(
            error.message().contains("does not record starting"),
            "{}",
            error.message()
        );
    }

    #[test]
    fn a_resumed_child_whose_spec_names_no_filter_refuses() {
        let (_root, store, child) = spawned(Some(
            serde_json::json!({"task": "go", "commands": {"only": "delegate"}}),
        ));
        assert!(
            resumed_child(&store, &child, &hosting()).is_err(),
            "a filter this build does not read is not read as `all`"
        );
    }

    #[test]
    fn a_dot_dot_after_a_symlink_names_its_targets_parent() {
        let root = tempfile::tempdir().expect("temp dir");
        let repo = root.path().join("repo");
        let nested = root.path().join("outside/nested");
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::create_dir_all(&nested).expect("nested");
        std::os::unix::fs::symlink(&nested, repo.join("link")).expect("symlink");

        // `link/..` is where the link points, and up from there: `/outside`, not
        // the directory the link is written in.
        assert_eq!(
            resolved(&repo.join("link/..")),
            root.path().join("outside").canonicalize().expect("outside")
        );
        // A name that is not a symlink is still only text.
        assert_eq!(resolved(&repo.join("sub/..")), repo);
    }
}
