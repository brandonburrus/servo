//! Places for commands to run in that a plugin has, such as containers.
//!
//! The program gets one ready before the first command of a session or an agent, and says which
//! command line leads into it. Servo starts that for each command, so what a command prints does
//! not go through the plugin. What the plugin says it keeps from commands is not checked, so
//! they are asked about as if there were no sandbox.

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::helpers::program;
use servo_agent_plugin_sdk::protocol::plugins::{
    Ask as _, CANCEL, CloseSandbox, OfferedSandbox, OpenSandbox, RUN_ENV, SandboxAt, SandboxOpened,
    SandboxPath, StopInSandbox,
};
use servo_agent_plugin_sdk::{
    BIN_DIR, Error, ExecChild, Executor, ExecutorContext, ExecutorFactory, ExecutorInfo,
    ExitStatus, NetworkMode, NetworkPolicy, OUTPUTS_DIR, ProcessExecutor, ProcessSignal, RUN_DIR,
    Reaped, Registry, Result, SandboxPosture, Signal, SpawnSpec, display_safe, env_allowed,
};
use tokio::io::{AsyncRead, AsyncWrite};

use super::program::Running;
use super::{Held, locked};

/// The modes that Servo has on some system.
const OURS: [&str; 3] = ["none", "macos", "linux"];

/// What stands for the folder and for the variables of a command.
const CWD: &str = "{cwd}";
const ENV: &str = "{env}";

/// A sandbox, for everybody who asks for the same.
type Cell = tokio::sync::Mutex<Option<Arc<Place>>>;

/// One of them, which ends with the last executor that uses it.
pub(super) struct Shared {
    key: String,
    cell: Weak<Cell>,
}

/// Offer the sandboxes of `held`.
pub(super) fn register(
    registry: &mut Registry,
    held: &Arc<Held>,
    offered: &[OfferedSandbox],
) -> Result<()> {
    for offered in offered {
        let mode = &offered.mode;
        let is_name =
            |it: char| it.is_ascii_lowercase() || it.is_ascii_digit() || "-_".contains(it);
        if mode.is_empty() || !mode.chars().all(is_name) {
            return Err(held.fail(format!(
                "has a sandbox with the mode {mode:?}, and one has lower-case letters, digits, \
                 hyphens, and underscores"
            )));
        }
        if OURS.contains(&&**mode) {
            return Err(held.fail(format!(
                "cannot have a sandbox with the mode {mode}, which is one of Servo's"
            )));
        }
        registry.executor(Arc::new(Factory {
            held: Arc::downgrade(held),
            mode: mode.clone(),
            about: display_safe(offered.about.trim()).into_owned(),
        }));
    }
    Ok(())
}

struct Factory {
    held: Weak<Held>,
    mode: String,
    about: String,
}

impl ExecutorFactory for Factory {
    fn id(&self) -> &str {
        &self.mode
    }

    fn availability(&self) -> Result<()> {
        Ok(())
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        let held = self.held.upgrade().ok_or_else(|| gone(&self.mode))?;
        let at = at(context);
        let key = json!([self.mode, at]).to_string();
        let mut all = locked(&held.sandboxes);
        all.retain(|it| it.cell.strong_count() > 0);
        let shared = all.iter().find(|it| it.key == key);
        let cell = match shared.and_then(|it| it.cell.upgrade()) {
            Some(cell) => cell,
            None => {
                let cell = Arc::default();
                let weak = Arc::downgrade(&cell);
                all.push(Shared { key, cell: weak });
                cell
            }
        };
        drop(all);
        Ok(Arc::new(Inside {
            held: Weak::clone(&self.held),
            mode: self.mode.clone(),
            info: ExecutorInfo::new(false, self.about.clone()),
            workspace: context.workspace.clone(),
            at,
            cell,
            now: Mutex::new(Err("its sandbox is not open yet".to_owned())),
            inner: ProcessExecutor::new("plugin", ExecutorInfo::new(false, "")),
        }))
    }
}

fn gone(mode: &str) -> Error {
    Error::Other(format!("the plugin with the sandbox {mode} is gone"))
}

/// What the commands of a session with `context` work with.
fn at(context: &ExecutorContext) -> SandboxAt {
    let mut all: Vec<(PathBuf, bool)> = vec![
        (context.workspace.clone(), !context.read_only),
        (context.temp_dir.clone(), true),
    ];
    all.extend(
        git_folders(&context.workspace)
            .into_iter()
            .map(|path| (path, !context.read_only)),
    );
    let opened = context.read_only_except.iter().flatten();
    all.extend(opened.map(|path| (path.clone(), true)));
    // Servo's own commands: their names, the program behind them, and how they reach it.
    let session = context.session_dir.iter();
    all.extend(session.flat_map(|dir| [BIN_DIR, OUTPUTS_DIR].map(|name| (dir.join(name), false))));
    let home = context.servo_home.iter();
    all.extend(home.map(|home| {
        (
            home.join(RUN_DIR)
                .join(format!("servo-{}", nix::unistd::getuid())),
            true,
        )
    }));
    all.extend(
        servo_agent_plugin_sdk::paths::this_program()
            .ok()
            .map(|it| (it, false)),
    );
    let mut paths: Vec<SandboxPath> = Vec::new();
    for (path, writes) in all {
        let path = shown(&path);
        if !paths.iter().any(|it| it.path == path) {
            let mut one = SandboxPath::default();
            (one.path, one.writes) = (path, writes);
            paths.push(one);
        }
    }
    let mut at = SandboxAt::default();
    at.workspace = shown(&context.workspace);
    at.temp = shown(&context.temp_dir);
    at.paths = paths;
    at.closed = context.read_deny.iter().map(|path| shown(path)).collect();
    at.network = match context.policy.mode {
        NetworkMode::Off => "off",
        NetworkMode::Open => "open",
        _ => "allowlist",
    }
    .to_owned();
    at.hosts = context
        .policy
        .allow
        .iter()
        .map(ToString::to_string)
        .collect();
    at
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The folder of the repository that `workspace` is a linked worktree of.
fn git_folders(workspace: &Path) -> Option<PathBuf> {
    let pointer = std::fs::read_to_string(workspace.join(".git")).ok()?;
    let own = workspace.join(pointer.strip_prefix("gitdir:")?.trim());
    let common = std::fs::read_to_string(own.join("commondir")).ok()?;
    // The repository has to know this worktree: what the file says alone could name any folder.
    let back = std::fs::read_to_string(own.join("gitdir")).ok()?;
    let same = |path: &Path| std::fs::canonicalize(path).ok();
    let known = same(&own.join(back.trim()))? == same(&workspace.join(".git"))?;
    let common = same(&own.join(common.trim()))?;
    (known && same(&own)?.starts_with(common.join("worktrees"))).then_some(common)
}

/// A sandbox that the program got ready.
struct Place {
    running: Weak<Running>,
    number: u64,
    opened: SandboxOpened,
    /// The program that leads into it.
    program: PathBuf,
}

impl Place {
    /// Say something about it that nobody waits for an answer to.
    fn tell(&self, method: &str, params: &serde_json::Value) {
        if let Some(running) = self.running.upgrade() {
            running.tell(method, params);
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut close = CloseSandbox::default();
        close.sandbox = self.number;
        self.tell(CloseSandbox::METHOD, &json!(close));
    }
}

/// Runs the commands of one session in a sandbox.
struct Inside {
    held: Weak<Held>,
    mode: String,
    info: ExecutorInfo,
    workspace: PathBuf,
    at: SandboxAt,
    cell: Arc<Cell>,
    /// What [`Executor::prepare`] came to last.
    now: Mutex<std::result::Result<Arc<Place>, String>>,
    inner: ProcessExecutor,
}

/// Takes back a question that nobody waits for any more.
struct Asked {
    running: Arc<Running>,
    call: u64,
    is_over: bool,
}

impl Drop for Asked {
    fn drop(&mut self) {
        if !self.is_over {
            self.running.tell(CANCEL, &json!({"call": self.call}));
        }
    }
}

impl Inside {
    /// The sandbox, which is opened unless the program that runs now has it open.
    async fn place(&self) -> Result<Arc<Place>> {
        let held = self.held.upgrade().ok_or_else(|| gone(&self.mode))?;
        let running = held.running().ok_or_else(|| held.fail("is not running"))?;
        let mut cell = self.cell.lock().await;
        if let Some(place) = &*cell
            && std::ptr::eq(place.running.as_ptr(), Arc::as_ptr(&running))
        {
            return Ok(Arc::clone(place));
        }
        let mut asked = Asked {
            call: held.link.number(),
            running,
            is_over: false,
        };
        let mut ask = OpenSandbox::default();
        ask.call = asked.call;
        ask.sandbox = asked.call;
        ask.mode.clone_from(&self.mode);
        ask.at = self.at.clone();
        let opened = asked.running.call(&ask).await;
        asked.is_over = true;
        let opened = opened.map_err(|error| {
            held.fail(format!(
                "could not open the sandbox {}: {}",
                self.mode,
                error.message()
            ))
        })?;
        let mut place = Place {
            running: Arc::downgrade(&asked.running),
            number: ask.sandbox,
            opened,
            program: PathBuf::new(),
        };
        let first = place.opened.command.first().ok_or_else(|| {
            held.fail(format!(
                "does not say which command leads into its sandbox {}",
                self.mode
            ))
        })?;
        // Not one that a command could have put there.
        place.program = match Path::new(first).is_absolute() {
            true => PathBuf::from(first),
            false => program::find(first, &self.workspace).map_err(|missing| {
                held.fail(format!("needs {first} for its sandbox: {}", missing.hint()))
            })?,
        };
        let place = Arc::new(place);
        *cell = Some(Arc::clone(&place));
        Ok(place)
    }
}

impl Executor for Inside {
    fn id(&self) -> &str {
        &self.mode
    }

    fn info(&self) -> ExecutorInfo {
        self.info.clone()
    }

    fn posture(&self) -> SandboxPosture {
        SandboxPosture::new(
            self.mode.clone(),
            true,
            false,
            self.info.summary.clone(),
            Some(self.workspace.clone()),
            Vec::new(),
            Vec::new(),
            NetworkPolicy::open(),
            None,
            false,
            0,
        )
    }

    fn prepare(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let place = self.place().await;
            *locked(&self.now) = place.map_err(|error| error.message().to_owned());
        })
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let place = locked(&self.now).clone().map_err(Error::Process)?;
        let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        let run = format!("{}-{number}", std::process::id());
        let own = |name: &str| std::env::var(name).ok();
        let spec = into(&place.opened, &place.program, &run, &own, spec);
        let inner = self.inner.spawn(spec)?;
        Ok(Box::new(InsideChild {
            sends: Arc::new(Sends {
                place,
                run,
                group: inner.signal_handle(),
            }),
            inner,
        }))
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }
}

/// `spec` as `program` starts it in the sandbox `opened`, where `own` is a variable of Servo's.
///
/// A command can change the variables of the next, such as `HOME`, and the program reads its
/// settings outside. So it has each as Servo has it, and another value goes on its command line.
fn into(
    opened: &SandboxOpened,
    program: &Path,
    run: &str,
    own: &dyn Fn(&str) -> Option<String>,
    mut spec: SpawnSpec,
) -> SpawnSpec {
    let cwd = shown(&spec.cwd);
    spec.env.push((RUN_ENV.to_owned(), run.to_owned()));
    let lines = opened.command.iter().skip(1);
    let mut args = Vec::new();
    if opened.command.iter().any(|word| word == ENV) {
        let mut flags = Vec::new();
        let mut env: Vec<(String, String)> = Vec::new();
        for (name, value) in std::mem::take(&mut spec.env) {
            let is_out = env_allowed(&name, &opened.without);
            let theirs = own(&name);
            // Servo's own have no meaning to the program, and one of them is a secret.
            let is_same = name.starts_with("SERVO_") || theirs.as_ref() == Some(&value);
            if !is_out {
                flags.push("--env".to_owned());
                flags.push(match is_same {
                    true => name.clone(),
                    false => format!("{name}={value}"),
                });
            }
            match is_same {
                true => env.push((name, value)),
                false => env.extend(theirs.map(|theirs| (name, theirs))),
            }
        }
        spec.env = env;
        for word in lines {
            match word == ENV {
                true => args.append(&mut flags.clone()),
                false => args.push(word.replace(CWD, &cwd)),
            }
        }
    } else {
        spec.env
            .retain(|(name, _)| !env_allowed(name, &opened.without));
        args.extend(lines.map(|word| word.replace(CWD, &cwd)));
    }
    for (name, value) in &opened.variables {
        spec.env.retain(|(known, _)| known != name);
        spec.env.push((name.clone(), value.clone()));
    }
    // The shell of this computer is at another place there.
    let inside = Path::new(&spec.program);
    args.push(match inside.file_name() == Some(OsStr::new("bash")) {
        true => "bash".to_owned(),
        false => spec.program.clone(),
    });
    args.append(&mut spec.args);
    spec.args = args;
    spec.program = shown(program);
    spec
}

/// Ends a command in a sandbox.
struct Sends {
    place: Arc<Place>,
    run: String,
    /// The program that brought it there.
    group: Option<Arc<dyn ProcessSignal>>,
}

impl ProcessSignal for Sends {
    fn signal_group(&self, signal: Signal) -> Result<()> {
        if self.place.opened.stops {
            let mut stop = StopInSandbox::default();
            stop.sandbox = self.place.number;
            stop.run.clone_from(&self.run);
            signal.name().clone_into(&mut stop.signal);
            self.place.tell(StopInSandbox::METHOD, &json!(stop));
            // What the command still says on its way out comes through the program.
            if signal != Signal::Kill {
                return Ok(());
            }
        }
        match &self.group {
            Some(group) => group.signal_group(signal),
            None => Ok(()),
        }
    }
}

struct InsideChild {
    inner: Box<dyn ExecChild>,
    sends: Arc<Sends>,
}

#[async_trait]
impl ExecChild for InsideChild {
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>> {
        self.inner.stdin()
    }

    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
        self.inner.output()
    }

    fn errors(&mut self) -> Option<Box<dyn AsyncRead + Send + Unpin>> {
        self.inner.errors()
    }

    fn signal_group(&self, signal: Signal) -> Result<()> {
        self.sends.signal_group(signal)
    }

    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        Some(Arc::clone(&self.sends) as Arc<dyn ProcessSignal>)
    }

    fn guard(&self, path: &Path) -> Result<()> {
        self.inner.guard(path)
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        self.inner.wait().await
    }
}

#[cfg(test)]
mod tests;
