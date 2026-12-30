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
pub(crate) mod door;
mod heard;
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
    AuditSink, Capabilities, Denial, Error, ExecChild, Executor, ExecutorContext, ExecutorFactory,
    ExecutorInfo, ExitStatus, Grant, HostPort, Listener, NetworkGrant, NetworkMode, NetworkPolicy,
    ProcessExecutor, ProcessSignal, Reaped, Result, SandboxPosture, Signal, SpawnSpec,
};

use crate::broker::Broker;
use crate::denials::REFUSALS_DROPPED;
use crate::grant::{Rules, narrow_grant};
use crate::layout::{Layout, normalized, resolved_servo_home};
use crate::{broker, check_listen, layout, validate_policy};
use door::{Door, Ports};
use heard::Heard;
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

/// Why no command can start under bubblewrap here, and what helps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    /// Without a period, such as `bubblewrap is not installed`.
    pub why: String,
    /// A sentence that says what to do.
    pub fix: String,
}

const INSTALL: &str = "Install your system's package `bubblewrap`.";
const PROFILE: &str = "Give /usr/bin/bwrap an AppArmor profile that allows `userns`: \
                       https://getservo.dev/docs/use/sandbox/#use-the-sandbox-on-linux";
const TRY: &str = "Run `bwrap --ro-bind / / true` to see what keeps it from starting.";

impl Missing {
    fn new(why: impl Into<String>, fix: &str) -> Self {
        Self {
            why: why.into(),
            fix: fix.to_owned(),
        }
    }
}

impl From<Missing> for Error {
    fn from(missing: Missing) -> Self {
        Self::Invalid(format!("{}. {}", missing.why, missing.fix))
    }
}

/// What keeps the sandbox from running here, if anything does.
pub(crate) fn missing() -> Option<Missing> {
    bubblewrap().err()
}

/// Bubblewrap, or why no command can start under it. Tried once, since nothing about it
/// changes while Servo runs that a new start would not find.
fn bubblewrap() -> std::result::Result<&'static Path, Missing> {
    static TRIED: OnceLock<std::result::Result<&'static Path, Missing>> = OnceLock::new();
    let tried = TRIED.get_or_init(|| {
        let program =
            installed().ok_or_else(|| Missing::new("bubblewrap is not installed", INSTALL))?;
        let mut args = view::always();
        args.extend(["--perms", "0111", "--tmpfs", "/tmp"].map(OsString::from));
        args.extend(["--", "/bin/sh", "-c", ":"].map(OsString::from));
        // As every command is, since one that is installed to run as root cannot be.
        let started = confine::apart(|| {
            let mut command = std::process::Command::new(program);
            Ok(command.args(args).stdin(Stdio::null()).output())
        });
        let started = started.map_err(|error| Missing::new(error.to_string(), TRY))?;
        match started {
            Ok(output) if output.status.success() => Ok(program),
            Ok(output) => Err(refused(&String::from_utf8_lossy(&output.stderr))),
            Err(error) => Err(Missing::new(
                format!("bubblewrap did not start: {error}"),
                TRY,
            )),
        }
    });
    tried.clone()
}

/// Why bubblewrap was refused, given what it `said`.
fn refused(said: &str) -> Missing {
    let said = said.lines().next().unwrap_or("it gave no reason").trim();
    let restricted = std::fs::read_to_string(RESTRICTED).is_ok_and(|value| value.trim() == "1");
    match restricted {
        true => Missing::new(
            format!("AppArmor does not let bubblewrap make a sandbox ({said})"),
            PROFILE,
        ),
        false => Missing::new(
            format!("this system does not let bubblewrap make a sandbox ({said})"),
            TRY,
        ),
    }
}

pub(crate) struct LinuxExecutorFactory;

impl ExecutorFactory for LinuxExecutorFactory {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn availability(&self) -> Result<()> {
        Ok(bubblewrap().map(|_| ())?)
    }

    fn enforces_read_only(&self) -> bool {
        true
    }

    fn enforces_read_scope(&self) -> bool {
        true
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        validate_policy(&context.policy)?;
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
            home: context.home.clone(),
            reads_denials: context.reads_denials,
            notices: Arc::new(Notices {
                sink: context.audit.clone(),
                said: Mutex::default(),
            }),
            grants: AtomicU32::new(0),
            broker: broker(context)?,
            servo_home: resolved_servo_home(context),
            helper: std::env::current_exe()
                .map_err(|error| Error::Process(format!("could not find servo: {error}")))?,
        }))
    }

    fn posture(&self, context: &ExecutorContext) -> Result<SandboxPosture> {
        validate_policy(&context.policy)?;
        bubblewrap()?;
        let layout = layout(context)?;
        let broker = (context.policy.mode == NetworkMode::Allowlist)
            .then(|| "per-session loopback".to_owned());
        Ok(posture(
            &layout,
            &context.policy,
            context.read_only,
            0,
            broker,
        ))
    }
}

fn posture(
    layout: &Layout,
    policy: &NetworkPolicy,
    read_only: bool,
    grants: u32,
    broker: Option<String>,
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
        broker,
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
    home: Option<PathBuf>,
    /// Whether anything asks for the refusals.
    reads_denials: bool,
    notices: Arc<Notices>,
    /// Spawns run without the sandbox.
    grants: AtomicU32,
    broker: Option<Arc<Broker>>,
    servo_home: Option<PathBuf>,
    /// This program, which is also the helper of a command that gets a [`Door`].
    helper: PathBuf,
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
        let broker = self.broker.as_ref();
        let broker = broker.map(|broker| format!("127.0.0.1:{}", broker.port));
        posture(&self.layout, &self.policy, self.read_only, grants, broker)
    }

    fn listening(&self, ports: &[u16]) -> Result<Vec<Listener>> {
        crate::listen::listened_on(ports)
    }

    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        if self.layout.only.is_some() {
            return None;
        }
        let grant = narrow_grant(
            &Rules::new(&self.layout, self.home.as_deref(), &self.policy),
            denials,
        )?;
        // Only what is there can be mounted.
        let is_there = grant.write.iter().all(|path| Path::new(path).exists());
        let folders: Vec<PathBuf> = grant.write.iter().map(PathBuf::from).collect();
        let is_guarded = || self.places.refuses(&self.layout, &folders, denials);
        (is_there && !is_guarded()).then_some(grant)
    }

    fn spawn(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        check_listen(&spec.listen)?;
        let granted = match spec.grant.take() {
            Some(Grant::Capabilities(granted)) => Some(granted),
            // Nobody can lift read-only.
            Some(Grant::Unsandboxed) if !self.read_only && self.layout.only.is_none() => {
                let child = self.inner.spawn(spec)?;
                self.grants.fetch_add(1, Ordering::Relaxed);
                return Ok(child);
            }
            // Any other grant leaves the command confined.
            _ => None,
        };
        let folders: Vec<PathBuf> = granted
            .iter()
            .flat_map(|granted| &granted.write)
            .map(|path| normalized(Path::new(path)))
            .filter(|path| self.layout.can_grant(path))
            .collect();
        let online = !spec.offline && self.policy.mode == NetworkMode::Open;
        let ports = self.ports(&spec, online);
        let door = (!ports.is_empty())
            .then(|| Door::open(&ports))
            .transpose()?;
        let own_state = spec.own_state.take();
        let own_state = own_state
            .as_deref()
            .map(|own| self.layout.plugin_state(own))
            .transpose()?;
        let (mut view, watched) = match &self.layout.only {
            Some(only) => (View::closed(&self.layout, only), Vec::new()),
            None => {
                let mut view =
                    View::new(&self.layout, &spec, own_state.as_deref(), online, &folders);
                let watched = self
                    .places
                    .add_to(&mut view, &self.layout, &spec, &folders)?;
                (view, watched)
            }
        };
        view.cover_sockets(&view::named_sockets());
        if !spec.offline {
            self.layout.caches.name_in(&mut spec.env);
        }
        if view::keeps_refs_packed(&self.layout.writable) {
            leave_refs_unpacked(&mut spec.env);
        }
        let filter = confine::handed_over(&self.filter)?;
        let mut shown = view.args(online);
        // Open until the command has started.
        let mut copies = Vec::new();
        for path in view::included_by_ssh() {
            if self.layout.only.is_none()
                && view.nearest(&path).is_none()
                && let Ok(text) = std::fs::read(&path)
            {
                let copy = confine::handed_over(&text)?;
                shown.extend(["--perms", "0444", "--ro-bind-data"].map(OsString::from));
                shown.extend([copy.as_raw_fd().to_string().into(), path.into()]);
                copies.push(copy);
            }
        }
        if let Some(door) = &door {
            shown.extend(door.shown(&self.helper));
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
        ];
        match &door {
            Some(door) => of_bwrap.extend(door.before(spec.program)),
            None => of_bwrap.push(spec.program),
        }
        let line = spec.args.last().cloned().unwrap_or_default();
        of_bwrap.append(&mut spec.args);
        spec.program = self.program.to_string_lossy().into_owned();
        spec.args = of_bwrap;
        let heard = self.reads_denials.then(|| Told {
            heard: Heard::from_line(&line, self.home.as_deref().unwrap_or(Path::new("/"))),
            view,
            cwd: spec.cwd.clone(),
            unsaid: self.layout.caches.unsaid().collect(),
        });
        let hosts = match granted
            .as_ref()
            .and_then(|granted| granted.network.as_ref())
        {
            Some(NetworkGrant::Hosts(hosts)) => hosts
                .iter()
                .filter_map(|host| HostPort::parse(host))
                .collect(),
            _ => Vec::new(),
        };
        // Last before the spawn, so that no credential outlives one that failed before.
        let credential = match self.broker.as_ref().filter(|_| !spec.offline) {
            Some(broker) => Some(Credential {
                token: broker.name_in(&mut spec.env, spec.command_id.as_deref(), hosts)?,
                broker: Arc::clone(broker),
            }),
            None => None,
        };
        let child = confine::apart(|| self.inner.spawn(spec))?;
        if granted.is_some() {
            self.grants.fetch_add(1, Ordering::Relaxed);
        }
        Ok(Box::new(ConfinedChild {
            inner: child,
            door,
            credential,
            told: heard,
            watched,
            notices: Arc::clone(&self.notices),
            sent: Arc::default(),
        }))
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }
}

impl LinuxExecutor {
    /// What a command without the network of the computer reaches there all the same.
    fn ports(&self, spec: &SpawnSpec, online: bool) -> Ports {
        if online {
            return Ports::default();
        }
        let web = servo_agent_sdk::web_ports(self.servo_home.as_deref());
        let mut out = Vec::new();
        if !spec.offline {
            out = self.policy.connect_ports();
            out.retain(|port| !web.contains(port));
            out.extend(self.broker.as_ref().map(|broker| broker.port));
        }
        let mut into = spec.listen.clone();
        into.retain(|port| !web.contains(port));
        // A job listens there itself, in its own network, where the helper would have the port.
        out.retain(|port| !into.contains(port));
        Ports { out, into }
    }
}

impl Drop for LinuxExecutor {
    fn drop(&mut self) {
        if let Some(broker) = &self.broker {
            broker.stop();
        }
    }
}

/// What a command shows the broker. It ends with the command's child, or something left in the
/// background would keep it.
struct Credential {
    broker: Arc<Broker>,
    token: String,
}

impl Drop for Credential {
    fn drop(&mut self) {
        self.broker.revoke(&self.token);
    }
}

/// What a command says it was refused, and what its view says to that.
struct Told {
    heard: Heard,
    view: View,
    cwd: PathBuf,
    /// What nobody has to hear of.
    unsaid: Vec<PathBuf>,
}

impl Told {
    /// What the sandbox did refuse of what the command named.
    fn denials(&self) -> Vec<Denial> {
        let mut denials: Vec<Denial> = Vec::new();
        for told in self.heard.take() {
            let path = normalized(&heard::place(&told, &self.cwd));
            let refused = match told.is_write {
                true => self.view.keeps_from_writing(&path),
                false => self.view.nearest(&path) == Some(view::Kind::Closed) && path.exists(),
            };
            if !refused || self.unsaid.contains(&path) {
                continue;
            }
            let operation = match (told.is_write, path.exists()) {
                (true, true) => "file-write-data",
                (true, false) => "file-write-create",
                (false, _) => "file-read-data",
            };
            let denial = Denial::new(operation, path.to_string_lossy());
            if denials.len() == MOST_DENIALS {
                denials.push(Denial::new(REFUSALS_DROPPED, ""));
                break;
            }
            if !denials.contains(&denial) {
                denials.push(denial);
            }
        }
        denials
    }
}

/// Keep git from tidying the repository after a commit.
///
/// In a linked worktree it cannot: it replaces `packed-refs` through a new file in the folder
/// of the repository, which stays closed. It would print an error after each commit.
fn leave_refs_unpacked(env: &mut Vec<(String, String)>) {
    const COUNT: &str = "GIT_CONFIG_COUNT";
    let given = env.iter().find(|(name, _)| name == COUNT);
    let count: usize = given
        .and_then(|(_, count)| count.parse().ok())
        .unwrap_or_default();
    env.retain(|(name, _)| name != COUNT);
    env.extend([
        (
            format!("GIT_CONFIG_KEY_{count}"),
            "maintenance.auto".to_owned(),
        ),
        (format!("GIT_CONFIG_VALUE_{count}"), "false".to_owned()),
        (COUNT.to_owned(), (count + 1).to_string()),
    ]);
}

/// The refusals reported of one command, at most.
const MOST_DENIALS: usize = 64;

struct ConfinedChild {
    inner: Box<dyn ExecChild>,
    door: Option<Door>,
    credential: Option<Credential>,
    /// `None` when nothing asks what was refused.
    told: Option<Told>,
    /// Names that the sandbox protects and that nothing had when the command started.
    watched: Vec<PathBuf>,
    notices: Arc<Notices>,
    sent: Arc<SentSignals>,
}

#[async_trait::async_trait]
impl ExecChild for ConfinedChild {
    fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        self.inner.stdin()
    }

    fn output(&mut self) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
        let output = self.inner.output();
        match &self.told {
            Some(told) => Box::new(told.heard.of(output)),
            None => output,
        }
    }

    fn errors(&mut self) -> Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>> {
        let errors = self.inner.errors()?;
        Some(match &self.told {
            Some(told) => Box::new(told.heard.of(errors)),
            None => errors,
        })
    }

    fn process_id(&self) -> Option<u32> {
        self.inner.process_id()
    }

    fn signal_group(&self, signal: Signal) -> Result<()> {
        self.sent.add(signal);
        match self.inner.process_id() {
            Some(leader) if signal_command(leader, signal) => Ok(()),
            _ => self.inner.signal_group(signal),
        }
    }

    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        let leader = self.inner.process_id()?;
        let group = self.inner.signal_handle()?;
        Some(Arc::new(CommandSignal {
            leader,
            group,
            sent: Arc::clone(&self.sent),
        }))
    }

    fn guard(&self, path: &Path) -> Result<()> {
        self.inner.guard(path)
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        let status = self.inner.wait().await;
        // Or its helper would keep the command's output open.
        self.door = None;
        for path in self.watched.drain(..) {
            if path.symlink_metadata().is_ok() {
                self.notices.made(&path);
            }
        }
        Ok(self.sent.seen_through(status?))
    }

    async fn denials(&mut self) -> Vec<Denial> {
        let mut denials = self
            .credential
            .as_ref()
            .map(|shown| shown.broker.refusals(&shown.token))
            .unwrap_or_default();
        if let Some(told) = &self.told {
            denials.extend(told.denials());
        }
        denials
    }
}

/// The signals a command was sent, one bit for the number of each.
///
/// Bubblewrap ends with a code of 128 and more when a signal ended the command, which only this
/// tells from a command that ended with that code.
#[derive(Default)]
struct SentSignals(AtomicU32);

impl SentSignals {
    fn add(&self, signal: Signal) {
        let number = match signal {
            Signal::Int => Sent::SIGINT,
            Signal::Term => Sent::SIGTERM,
            Signal::Kill => Sent::SIGKILL,
            _ => return,
        };
        self.0.fetch_or(1 << number as i32, Ordering::Relaxed);
    }

    /// How the command itself ended, from how bubblewrap did.
    fn seen_through(&self, status: ExitStatus) -> ExitStatus {
        let number = status.code.and_then(|code| code.checked_sub(128));
        match number.filter(|number| (1..32).contains(number)) {
            Some(number) if self.0.load(Ordering::Relaxed) & (1 << number) != 0 => {
                ExitStatus::new(None, Some(number))
            }
            _ => status,
        }
    }
}

struct CommandSignal {
    leader: u32,
    group: Arc<dyn ProcessSignal>,
    sent: Arc<SentSignals>,
}

impl ProcessSignal for CommandSignal {
    fn signal_group(&self, signal: Signal) -> Result<()> {
        self.sent.add(signal);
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
