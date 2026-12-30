//! Host-process sandbox executors: macOS containment through `sandbox-exec`, and Linux
//! containment through bubblewrap.
//!
//! On macOS, commands run under a generated seatbelt profile that permits writes only to
//! the workspace, the session directory, and temporary storage, denies reads of
//! protected user paths, and enforces the session network policy. The process
//! group guard and reap machinery comes from the SDK, so a confined command is
//! stopped on timeout and reconciled on resume exactly like an unconfined one.

mod ahead;
mod audit;
mod broker;
mod caches;
mod denials;
mod file_rules;
#[cfg(feature = "fuzz")]
pub mod fuzz_api;
mod grant;
mod layout;
#[cfg(target_os = "linux")]
mod linux;
mod listen;
mod profile;

pub use ahead::follow_ahead;
pub use broker::upstream::reserved_address;
pub use listen::listening;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as URL64;
#[cfg(unix)]
use servo_agent_sdk::ProcessExecutor;
use servo_agent_sdk::{
    AuditSink, Capabilities, Denial, Error, ExecChild, Executor, ExecutorContext, ExecutorFactory,
    ExecutorInfo, ExitStatus, Grant, HostPort, Listener, Manifest, NetworkGrant, NetworkMode,
    NetworkPolicy, Plugin, PluginConfig, ProcessSignal, Registry, Result, SandboxPosture, Signal,
    SpawnSpec,
};

use crate::broker::Broker;
use crate::broker::upstream::Resolver;
use crate::denials::Watcher;
use crate::file_rules::FileRules;
use crate::grant::{Rules, narrow_grant};
use crate::layout::{Layout, normalized, resolved_servo_home};
use crate::profile::{Own, Profile, quote};

/// The manifest id.
pub const PLUGIN_ID: &str = "sandbox";
/// The `sandbox.mode` value this plugin implements.
pub const EXECUTOR_ID: &str = "macos";

const SUMMARY: &str = "macOS seatbelt: workspace, scratch, and linked history writes only";
const READ_ONLY_SUMMARY: &str = "macOS seatbelt: read-only project, scratch writes only";

fn summary(read_only: bool) -> &'static str {
    if read_only {
        READ_ONLY_SUMMARY
    } else {
        SUMMARY
    }
}

/// The base sandbox plugin, for the CLI composition root.
#[must_use]
pub fn sandbox_plugin() -> Arc<dyn Plugin> {
    Arc::new(Sandbox)
}

#[derive(Clone, Copy, Debug, Default)]
struct Sandbox;

#[async_trait::async_trait]
impl Plugin for Sandbox {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Limits what commands can touch on macOS and Linux.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.executor(Arc::new(MacosExecutorFactory));
        #[cfg(target_os = "linux")]
        registry.executor(Arc::new(linux::LinuxExecutorFactory));
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

struct MacosExecutorFactory;

impl ExecutorFactory for MacosExecutorFactory {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn availability(&self) -> Result<()> {
        if !cfg!(target_os = "macos") {
            return Err(Error::Invalid(
                "the macos executor runs only on macOS".to_owned(),
            ));
        }
        if !Path::new("/usr/bin/sandbox-exec").exists() {
            return Err(Error::Invalid(
                "/usr/bin/sandbox-exec is not installed".to_owned(),
            ));
        }
        Ok(())
    }

    fn enforces_read_only(&self) -> bool {
        true
    }

    fn enforces_read_scope(&self) -> bool {
        true
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        validate_policy(&context.policy)?;
        self.availability().map_err(|reason| {
            Error::Invalid(format!(
                "the macos executor is unavailable: {}",
                reason.message()
            ))
        })?;
        #[cfg(not(unix))]
        return Err(Error::Invalid(
            "the macos executor is unavailable: this build has no process executor".to_owned(),
        ));
        #[cfg(unix)]
        {
            let mut layout = layout(context)?;
            layout.caches.make();
            let files = FileRules::new(context, &layout)?;
            files.check(problem_with)?;
            let broker = if context.policy.mode == NetworkMode::Allowlist {
                let audit_path = context.audit_path.clone().or_else(|| {
                    resolved_servo_home(context)
                        .map(|home| servo_agent_sdk::network_denials_path(&home))
                });
                Some(Arc::new(Broker::start_with(
                    context.policy.clone(),
                    audit_path,
                    context.audit.clone(),
                    context.session_id.clone(),
                    context.redactor.clone(),
                    Resolver::without_web(resolved_servo_home(context)),
                )?))
            } else {
                None
            };
            let profile = Profile {
                layout,
                policy: context.policy.clone(),
                broker_port: broker.as_ref().map(|broker| broker.port),
            };
            let watcher = Arc::new(watcher(context.audit.clone())?);
            Ok(Arc::new(MacosExecutor {
                inner: ProcessExecutor::new(
                    EXECUTOR_ID,
                    ExecutorInfo::new(true, summary(context.read_only)),
                ),
                profile,
                files,
                read_only: context.read_only,
                home: context.home.as_deref().map(normalized),
                servo_home: resolved_servo_home(context),
                broker,
                watcher,
                reads_denials: context.reads_denials,
                grants: AtomicU32::new(0),
            }))
        }
    }

    fn posture(&self, context: &ExecutorContext) -> Result<SandboxPosture> {
        validate_policy(&context.policy)?;
        self.availability().map_err(|reason| {
            Error::Invalid(format!(
                "the macos executor is unavailable: {}",
                reason.message()
            ))
        })?;
        let layout = layout(context)?;
        Ok(SandboxPosture::new(
            EXECUTOR_ID.to_owned(),
            true,
            true,
            summary(context.read_only).to_owned(),
            None,
            layout.writable,
            layout.protected,
            context.policy.clone(),
            (context.policy.mode == NetworkMode::Allowlist)
                .then(|| "per-session loopback".to_owned()),
            true,
            0,
        )
        .with_keeps_read_only(true))
    }
}

/// The paths the session's profiles name, refused when its directory has become a
/// way to somewhere else.
fn layout(context: &ExecutorContext) -> Result<Layout> {
    let layout = Layout::from_context(context);
    match &layout.redirected {
        Some(target) => Err(Error::Invalid(format!(
            "{} now leads through a link to {}, where its commands would write. Remove the \
             link if you did not make it. If you moved the directory, start a new session \
             where it is now",
            context.workspace.display(),
            target.display(),
        ))),
        None => Ok(layout),
    }
}

/// Check the local ports a spawn names are ones a job could be allowed.
fn check_listen(ports: &[u16]) -> Result<()> {
    if ports.len() > servo_agent_sdk::MAX_LISTEN_PORTS {
        return Err(Error::Invalid(
            "a spawn may listen on at most four ports".to_owned(),
        ));
    }
    let mut seen = Vec::new();
    for port in ports {
        if *port < servo_agent_sdk::MIN_UNPRIVILEGED_PORT {
            return Err(Error::Invalid(format!(
                "port {port} is below 1024, which a job may not listen on"
            )));
        }
        if *port == servo_agent_sdk::DEFAULT_WEB_PORT {
            return Err(Error::Invalid(format!(
                "port {port} is Servo's own, which a job may not listen on"
            )));
        }
        if seen.contains(port) {
            return Err(Error::Invalid(format!("port {port} was named twice")));
        }
        seen.push(*port);
    }
    Ok(())
}

/// Reject a policy the seatbelt profile or broker cannot enforce.
fn validate_policy(policy: &NetworkPolicy) -> Result<()> {
    if policy.mode == NetworkMode::Open && !policy.deny.is_empty() {
        return Err(Error::Invalid(
            "sandbox.network.deny cannot be enforced with sandbox.network.mode open; \
             use allowlist to enforce deny rules, or remove the deny rules"
                .to_owned(),
        ));
    }
    Ok(())
}

/// The reader of this executor's refusals from the unified log.
#[cfg(unix)]
fn watcher(sink: Option<Arc<dyn AuditSink>>) -> Result<Watcher> {
    let mut bytes = [0_u8; 9];
    getrandom::fill(&mut bytes)
        .map_err(|error| Error::Process(format!("could not tag the sandbox: {error}")))?;
    let nonce = URL64.encode(bytes);
    let predicate = format!(
        // Only the kernel logs as process 0: a command can name its own
        // binary `Sandbox`, and can read the nonce from this process's arguments.
        "sender == \"Sandbox\" AND processID == 0 AND eventMessage CONTAINS \"{}\"",
        denials::tag_prefix(&nonce)
    );
    let stream = [
        "/usr/bin/log",
        "stream",
        "--style",
        "ndjson",
        "--predicate",
        &predicate,
    ]
    .map(str::to_owned)
    .to_vec();
    Ok(Watcher::new(
        nonce,
        stream,
        Box::new(emit_canary),
        Box::new(move |message| match &sink {
            Some(sink) => sink.warning(message),
            None => eprintln!("{message}"),
        }),
    ))
}

/// Cause one refusal carrying `tag`, by writing a file under a profile that
/// denies every write: this runs outside the sandbox, in a directory the sandbox
/// can plant links in.
#[cfg(unix)]
fn emit_canary(tag: &str) {
    let path = std::env::temp_dir().join(tag);
    let profile = format!(
        "(version 1)(allow default)(deny file-write* (with message {}))",
        quote(tag)
    );
    // A failure shows up as the canary never arriving, which is reported.
    let _ = std::process::Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, "/usr/bin/touch"])
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// What keeps a command from starting under `profile`, if anything does.
#[cfg(unix)]
fn problem_with(profile: &str) -> Option<String> {
    let started = std::process::Command::new("/usr/bin/sandbox-exec")
        .args(["-p", profile, "/usr/bin/true"])
        .stdin(std::process::Stdio::null())
        .output();
    match started {
        Ok(output) if output.status.success() => None,
        Ok(output) => {
            let said = String::from_utf8_lossy(&output.stderr);
            Some(said.lines().next().unwrap_or("no reason given").to_owned())
        }
        Err(error) => Some(error.to_string()),
    }
}

struct MacosExecutor {
    #[cfg(unix)]
    inner: ProcessExecutor,
    profile: Profile,
    files: FileRules,
    read_only: bool,
    home: Option<PathBuf>,
    servo_home: Option<PathBuf>,
    broker: Option<Arc<Broker>>,
    watcher: Arc<Watcher>,
    /// Whether anything asks for the refusals, which the watcher takes a while to start for.
    reads_denials: bool,
    /// Spawns given more than the policy allows.
    grants: AtomicU32,
}

/// A confined child, which can say what it was refused.
struct SandboxedChild {
    inner: Box<dyn ExecChild>,
    tag: String,
    /// `None` when nothing asks what was refused.
    watcher: Option<Arc<Watcher>>,
    broker: Option<Arc<Broker>>,
    token: Option<String>,
}

#[async_trait::async_trait]
impl ExecChild for SandboxedChild {
    fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        self.inner.stdin()
    }

    fn output(&mut self) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
        self.inner.output()
    }

    fn errors(&mut self) -> Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>> {
        self.inner.errors()
    }

    fn process_id(&self) -> Option<u32> {
        self.inner.process_id()
    }

    fn signal_group(&self, sig: Signal) -> Result<()> {
        self.inner.signal_group(sig)
    }

    fn signal_handle(&self) -> Option<std::sync::Arc<dyn ProcessSignal>> {
        self.inner.signal_handle()
    }

    fn guard(&self, path: &Path) -> Result<()> {
        self.inner.guard(path)
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        self.inner.wait().await
    }

    async fn denials(&mut self) -> Vec<Denial> {
        let mut denials = self
            .broker
            .as_ref()
            .zip(self.token.as_deref())
            .map(|(broker, token)| broker.refusals(token))
            .unwrap_or_default();
        let Some(watcher) = self.watcher.clone() else {
            return denials;
        };
        let tag = self.tag.clone();
        // Reading the log blocks until the canary arrives.
        let logged = tokio::task::spawn_blocking(move || watcher.collect(&tag)).await;
        denials.extend(logged.unwrap_or_default());
        denials
    }
}

impl Drop for SandboxedChild {
    fn drop(&mut self) {
        // A credential must not outlive its spawn: a child left in the
        // background would keep the allowlist or its extra hosts.
        if let Some(broker) = &self.broker
            && let Some(token) = &self.token
        {
            broker.revoke(token);
        }
    }
}

impl std::fmt::Debug for MacosExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacosExecutor")
            .field("profile", &self.profile)
            .finish()
    }
}

impl Drop for MacosExecutor {
    fn drop(&mut self) {
        if let Some(broker) = &self.broker {
            broker.stop();
        }
    }
}

impl Executor for MacosExecutor {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, summary(self.read_only))
    }

    fn posture(&self) -> SandboxPosture {
        SandboxPosture::new(
            EXECUTOR_ID.to_owned(),
            true,
            true,
            summary(self.read_only).to_owned(),
            None,
            self.profile.layout.writable.clone(),
            self.profile.layout.protected.clone(),
            self.profile.policy.clone(),
            self.broker
                .as_ref()
                .map(|broker| format!("127.0.0.1:{}", broker.port)),
            true,
            self.grants.load(Ordering::Relaxed),
        )
        .with_keeps_read_only(true)
    }

    fn prepare(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        // The handshake with the log waits on the kernel and on a child
        // process, so it runs where waiting is allowed.
        let watcher = self.reads_denials.then(|| Arc::clone(&self.watcher));
        Box::pin(async move {
            if let Some(watcher) = watcher {
                let _ = tokio::task::spawn_blocking(move || watcher.start()).await;
            }
        })
    }

    fn listening(&self, ports: &[u16]) -> Result<Vec<Listener>> {
        listen::listening(ports)
    }

    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        if self.profile.layout.only.is_some() {
            return None;
        }
        let grant = narrow_grant(
            &Rules {
                writable: &self.profile.layout.writable,
                protected: &self.profile.layout.protected,
                write_denied: &self.profile.layout.write_denied,
                write_denied_entries: &self.profile.layout.write_denied_entries,
                read_deny: &self.profile.layout.read_deny,
                home: self.home.as_deref(),
                caches: &self.profile.layout.caches,
                policy: &self.profile.policy,
            },
            denials,
        )?;
        (!self.files.refuse(denials, &grant.write)).then_some(grant)
    }

    #[cfg(unix)]
    fn spawn(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        check_listen(&spec.listen)?;
        let capabilities = match spec.grant.take() {
            None => None,
            Some(Grant::Capabilities(capabilities)) => Some(capabilities),
            // Nobody can lift read-only, so a session held to it stays confined.
            Some(Grant::Unsandboxed) if !self.read_only && self.profile.layout.only.is_none() => {
                let child = self.inner.spawn(spec)?;
                self.grants.fetch_add(1, Ordering::Relaxed);
                return Ok(child);
            }
            // A grant this executor does not know leaves the command confined.
            Some(_) => None,
        };
        // Started before the command, so that none of its refusals are missed.
        if self.reads_denials {
            self.watcher.start();
        }
        let tag = self.watcher.tag();
        // Before a credential is made, which would outlive a spawn that fails here.
        let granted = capabilities.as_ref().map_or(&[][..], |grant| &grant.write);
        let file_denies = self.files.render(&spec, granted, &tag)?;
        let mut token = None;
        if let Some(broker) = self.broker.as_ref().filter(|_| !spec.offline) {
            let hosts = match capabilities.as_ref().and_then(|c| c.network.as_ref()) {
                Some(NetworkGrant::Hosts(hosts)) => hosts
                    .iter()
                    .filter_map(|host| HostPort::parse(host))
                    .collect(),
                _ => Vec::new(),
            };
            let minted = broker.credential(spec.command_id.as_deref(), hosts)?;
            let address = format!("servo:{minted}@127.0.0.1:{}", broker.port);
            token = Some(minted);
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                spec.env.retain(|(key, _)| key != name);
                spec.env
                    .push((name.to_owned(), format!("http://{address}")));
            }
            spec.env
                .retain(|(key, _)| !key.eq_ignore_ascii_case("no_proxy"));
        }
        let socket = spec
            .env
            .iter()
            .find(|(key, _)| key == "SERVO_SOCKET")
            .map(|(_, value)| {
                std::fs::canonicalize(value)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| value.clone())
            });
        let own_state = spec.own_state.take();
        let own_state = own_state
            .as_deref()
            .map(|own| self.profile.layout.plugin_state(own))
            .transpose()?;
        let listen = spec.listen.clone();
        let mut profile = self.profile.render(
            socket.as_deref(),
            &tag,
            capabilities.as_ref(),
            Own {
                state: own_state.as_deref(),
                listen: &listen,
                web: &servo_agent_sdk::web_ports(self.servo_home.as_deref()),
                offline: spec.offline,
            },
        );
        if !spec.offline {
            self.profile.layout.caches.name_in(&mut spec.env);
        }
        // Last, because a later rule wins and two of the rules before it are
        // allows. These only deny, so being last cannot loosen anything.
        profile.push_str(&file_denies);
        let mut args = vec!["-p".to_owned(), profile, "--".to_owned(), spec.program];
        args.extend(spec.args);
        spec.program = "/usr/bin/sandbox-exec".to_owned();
        spec.args = args;
        let child = match self.inner.spawn(spec) {
            Ok(child) => child,
            Err(error) => {
                if let Some(broker) = &self.broker
                    && let Some(token) = &token
                {
                    broker.revoke(token);
                }
                return Err(error);
            }
        };
        if capabilities.is_some() {
            self.grants.fetch_add(1, Ordering::Relaxed);
        }
        Ok(Box::new(SandboxedChild {
            inner: child,
            tag,
            watcher: self.reads_denials.then(|| Arc::clone(&self.watcher)),
            broker: self.broker.clone(),
            token,
        }))
    }

    #[cfg(unix)]
    fn reap(&self, guard: &Path) -> Result<servo_agent_sdk::Reaped> {
        self.inner.reap(guard)
    }

    #[cfg(not(unix))]
    fn spawn(&self, _spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Invalid(
            "the macos executor is unavailable: this build has no process executor".to_owned(),
        ))
    }
}

#[cfg(test)]
mod profile_snapshots;
#[cfg(test)]
mod tests;
