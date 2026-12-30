//! Linux containment, through the system's bubblewrap.
//!
//! Bubblewrap gives a command a view of the files in which only some can be written and the
//! protected ones are covered, and processes of its own. Landlock and a system call filter
//! close what a view of files cannot. It is the same policy as on macOS, but a mount covers a
//! file that is there and not a name, so what a command makes anew is reported instead.
//!
//! Servo uses the bubblewrap that the system installed and brings none: a Linux that limits
//! namespaces, as Ubuntu does, allows them to programs that it knows by their path.

mod confine;
mod places;
mod view;

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use nix::sys::signal::{Signal as Sent, kill};
use nix::unistd::Pid;
use servo_agent_sdk::{
    AuditSink, Denial, Error, ExecChild, Executor, ExecutorContext, ExecutorFactory, ExecutorInfo,
    ExitStatus, Grant, Listener, NetworkMode, NetworkPolicy, ProcessExecutor, ProcessSignal,
    ReadScope, Reaped, Result, SandboxPosture, Signal, SpawnSpec,
};

use crate::layout::Layout;
use crate::{check_listen, layout, validate_policy};
use places::Places;
use view::View;

/// The `sandbox.mode` value of this executor.
pub(crate) const EXECUTOR_ID: &str = "linux";

const SUMMARY: &str = "Linux bubblewrap: workspace, scratch, and linked history writes only";
const READ_ONLY_SUMMARY: &str = "Linux bubblewrap: read-only project, scratch writes only";

/// Where a system installs bubblewrap. Not looked up on `PATH`, where a project can put a
/// program of its own.
const BWRAP: [&str; 4] = [
    "/usr/bin/bwrap",
    "/bin/bwrap",
    "/usr/local/bin/bwrap",
    "/run/current-system/sw/bin/bwrap",
];

/// Set to 1 where only programs with an AppArmor profile get a namespace of use.
const RESTRICTED: &str = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";

fn summary(read_only: bool) -> &'static str {
    if read_only {
        READ_ONLY_SUMMARY
    } else {
        SUMMARY
    }
}

fn installed() -> Option<&'static Path> {
    BWRAP.iter().map(Path::new).find(|path| path.exists())
}

/// Bubblewrap, or why no command can start under it. Tried once, since nothing about it
/// changes while Servo runs that a new start would not find.
fn bubblewrap() -> Result<&'static Path> {
    static TRIED: OnceLock<std::result::Result<&'static Path, String>> = OnceLock::new();
    let tried = TRIED.get_or_init(|| {
        let program = installed()
            .ok_or("bubblewrap is not installed. Install your system's package `bubblewrap`")?;
        let mut args = view::ALWAYS.map(str::to_owned).to_vec();
        args.extend(["--perms", "0111", "--tmpfs", "/tmp"].map(str::to_owned));
        args.extend(["--", "/bin/sh", "-c", ":"].map(str::to_owned));
        // As every command is, since one that is installed to run as root cannot be.
        let started = confine::apart(|| {
            let mut command = std::process::Command::new(program);
            Ok(command.args(args).stdin(Stdio::null()).output())
        });
        let started = started.map_err(|error| error.to_string())?;
        match started {
            Ok(output) if output.status.success() => Ok(program),
            Ok(output) => Err(refused(&String::from_utf8_lossy(&output.stderr))),
            Err(error) => Err(format!("bubblewrap did not start: {error}")),
        }
    });
    tried.clone().map_err(Error::Invalid)
}

/// Why bubblewrap was refused, given what it `said`.
fn refused(said: &str) -> String {
    let said = said.lines().next().unwrap_or("it gave no reason").trim();
    let restricted = std::fs::read_to_string(RESTRICTED).is_ok_and(|value| value.trim() == "1");
    if restricted {
        return format!(
            "AppArmor does not let bubblewrap make a sandbox ({said}). Give /usr/bin/bwrap a \
             profile that allows `userns`"
        );
    }
    format!("this system does not let bubblewrap make a sandbox ({said})")
}

/// What this executor cannot hold, before anything runs under it.
fn check(context: &ExecutorContext) -> Result<()> {
    let policy = &context.policy;
    validate_policy(policy)?;
    if policy.mode == NetworkMode::Allowlist {
        return Err(Error::Invalid(
            "the linux sandbox cannot hold rules for hosts. Set sandbox.network.mode to open or \
             off, and remove sandbox.network.allow and deny"
                .to_owned(),
        ));
    }
    if policy.mode == NetworkMode::Off && !policy.connect_ports().is_empty() {
        return Err(Error::Invalid(
            "the linux sandbox cannot open sandbox.network.connect while the network is off"
                .to_owned(),
        ));
    }
    if context.reads != ReadScope::Open {
        return Err(Error::Invalid(
            "the linux sandbox cannot limit reads to a list".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) struct LinuxExecutorFactory;

impl ExecutorFactory for LinuxExecutorFactory {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn availability(&self) -> Result<()> {
        bubblewrap().map(|_| ())
    }

    fn enforces_read_only(&self) -> bool {
        true
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        check(context)?;
        let program = bubblewrap()?;
        let mut layout = layout(context)?;
        layout.caches.make();
        let places = Places::new(context, &layout)?;
        Ok(Arc::new(LinuxExecutor {
            inner: ProcessExecutor::new(
                EXECUTOR_ID,
                ExecutorInfo::new(true, summary(context.read_only)),
            ),
            program,
            filter: confine::filter()?,
            layout,
            places,
            policy: context.policy.clone(),
            read_only: context.read_only,
            notices: Arc::new(Notices {
                sink: context.audit.clone(),
                said: Mutex::default(),
            }),
            grants: AtomicU32::new(0),
        }))
    }

    fn posture(&self, context: &ExecutorContext) -> Result<SandboxPosture> {
        check(context)?;
        bubblewrap()?;
        let layout = layout(context)?;
        Ok(posture(&layout, &context.policy, context.read_only, 0))
    }
}

fn posture(
    layout: &Layout,
    policy: &NetworkPolicy,
    read_only: bool,
    grants: u32,
) -> SandboxPosture {
    SandboxPosture::new(
        EXECUTOR_ID.to_owned(),
        true,
        true,
        summary(read_only).to_owned(),
        None,
        layout.writable.clone(),
        layout.protected.clone(),
        policy.clone(),
        None,
        true,
        grants,
    )
    .with_keeps_read_only(true)
}

struct LinuxExecutor {
    inner: ProcessExecutor,
    program: &'static Path,
    /// The system call filter, as bubblewrap reads it.
    filter: Vec<u8>,
    layout: Layout,
    places: Places,
    policy: NetworkPolicy,
    read_only: bool,
    notices: Arc<Notices>,
    /// Spawns run without the sandbox.
    grants: AtomicU32,
}

/// Says once for each path that a command made something the sandbox could not refuse.
struct Notices {
    sink: Option<Arc<dyn AuditSink>>,
    said: Mutex<HashSet<PathBuf>>,
}

impl Notices {
    fn made(&self, path: &Path) {
        let Some(sink) = &self.sink else { return };
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if said.insert(path.to_path_buf()) {
            sink.warning(&format!(
                "a command made {}, which can start programs outside the sandbox. Remove it if \
                 you did not want it",
                path.display()
            ));
        }
    }
}

impl std::fmt::Debug for LinuxExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxExecutor")
            .field("layout", &self.layout)
            .field("policy", &self.policy)
            .finish()
    }
}

impl Executor for LinuxExecutor {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, summary(self.read_only))
    }

    fn posture(&self) -> SandboxPosture {
        let grants = self.grants.load(Ordering::Relaxed);
        posture(&self.layout, &self.policy, self.read_only, grants)
    }

    fn listening(&self, ports: &[u16]) -> Result<Vec<Listener>> {
        crate::listen::listening(ports)
    }

    fn spawn(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        check_listen(&spec.listen)?;
        // Nobody can lift read-only, and any other grant leaves the command confined.
        if let Some(Grant::Unsandboxed) = spec.grant.take()
            && !self.read_only
        {
            let child = self.inner.spawn(spec)?;
            self.grants.fetch_add(1, Ordering::Relaxed);
            return Ok(child);
        }
        let online = !spec.offline && self.policy.mode == NetworkMode::Open;
        if !online && !spec.listen.is_empty() {
            return Err(Error::Invalid(
                "a job cannot listen on a port in the linux sandbox while the network is off"
                    .to_owned(),
            ));
        }
        let own_state = spec.own_state.take();
        let own_state = own_state
            .as_deref()
            .map(|own| self.layout.plugin_state(own))
            .transpose()?;
        let mut view = View::new(&self.layout, &spec, own_state.as_deref(), online);
        let watched = self.places.add_to(&mut view, &self.layout, &spec)?;
        view.cover_sockets(&view::named_sockets());
        if !spec.offline {
            self.layout.caches.name_in(&mut spec.env);
        }
        let filter = confine::handed_over(&self.filter)?;
        let mut shown = view.args(online);
        // Open until the command has started.
        let mut copies = Vec::new();
        for path in view::included_by_ssh() {
            if view.nearest(&path).is_none()
                && let Ok(text) = std::fs::read(&path)
            {
                let copy = confine::handed_over(&text)?;
                shown.extend(["--perms", "0444", "--ro-bind-data"].map(OsString::from));
                shown.extend([copy.as_raw_fd().to_string().into(), path.into()]);
                copies.push(copy);
            }
        }
        let mut args = Vec::new();
        let cwd = ["--chdir".into(), spec.cwd.clone().into_os_string()];
        for arg in shown.into_iter().chain(cwd) {
            args.extend(arg.as_encoded_bytes());
            args.push(0);
        }
        // Not on the command line, which other users can read, and which holds text alone.
        let args = confine::handed_over(&args)?;
        let mut of_bwrap = vec![
            "--args".to_owned(),
            args.as_raw_fd().to_string(),
            "--seccomp".to_owned(),
            filter.as_raw_fd().to_string(),
            "--".to_owned(),
            spec.program,
        ];
        of_bwrap.append(&mut spec.args);
        spec.program = self.program.to_string_lossy().into_owned();
        spec.args = of_bwrap;
        let child = confine::apart(|| self.inner.spawn(spec))?;
        Ok(Box::new(ConfinedChild {
            inner: child,
            watched,
            notices: Arc::clone(&self.notices),
        }))
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }
}

struct ConfinedChild {
    inner: Box<dyn ExecChild>,
    /// Names that the sandbox protects and that nothing had when the command started.
    watched: Vec<PathBuf>,
    notices: Arc<Notices>,
}

#[async_trait::async_trait]
impl ExecChild for ConfinedChild {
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

    fn signal_group(&self, signal: Signal) -> Result<()> {
        match self.inner.process_id() {
            Some(leader) if signal_command(leader, signal) => Ok(()),
            _ => self.inner.signal_group(signal),
        }
    }

    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        let leader = self.inner.process_id()?;
        let group = self.inner.signal_handle()?;
        Some(Arc::new(CommandSignal { leader, group }))
    }

    fn guard(&self, path: &Path) -> Result<()> {
        self.inner.guard(path)
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        let status = self.inner.wait().await;
        for path in self.watched.drain(..) {
            if path.symlink_metadata().is_ok() {
                self.notices.made(&path);
            }
        }
        status
    }

    async fn denials(&mut self) -> Vec<Denial> {
        Vec::new()
    }
}

struct CommandSignal {
    leader: u32,
    group: Arc<dyn ProcessSignal>,
}

impl ProcessSignal for CommandSignal {
    fn signal_group(&self, signal: Signal) -> Result<()> {
        if signal_command(self.leader, signal) {
            return Ok(());
        }
        self.group.signal_group(signal)
    }
}

/// Send `signal` to every process of the group but its leader, and say whether there was one.
///
/// The leader is bubblewrap, which reports how the command ended. It would end at once by a
/// signal that the command answers by cleaning up, and nobody would wait for that. A kill goes
/// to the whole group, as it does without a sandbox.
fn signal_command(leader: u32, signal: Signal) -> bool {
    let sent = match signal {
        Signal::Int => Sent::SIGINT,
        Signal::Term => Sent::SIGTERM,
        _ => return false,
    };
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return false;
    };
    let mut reached = false;
    for process in processes.flatten() {
        let name = process.file_name();
        let Some(pid) = name.to_str().and_then(|name| name.parse::<i32>().ok()) else {
            continue;
        };
        if u32::try_from(pid).ok() != Some(leader) && group_of(&process.path()) == Some(leader) {
            reached |= kill(Pid::from_raw(pid), sent).is_ok();
        }
    }
    reached
}

/// The process group of the process with this folder in `/proc`.
fn group_of(process: &Path) -> Option<u32> {
    let stat = std::fs::read_to_string(process.join("stat")).ok()?;
    // The name is in parentheses and can hold any character. The state, the parent, and the
    // group come after it.
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(2)?.parse().ok()
}

#[cfg(test)]
mod tests;
