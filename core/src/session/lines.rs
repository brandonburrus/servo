//! Running a line for a plugin, and asking whether its work may begin.
//!
//! A line of the model goes through the session, which waits for it. One of a plugin runs
//! beside the session's turns, so what holds a line is kept here, where the handle of a
//! command finds it: the owner's rules, the hooks, and the shell with its sandbox.

use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use servo_agent_plugin_sdk::paths::{CACHE_DIR, PLUGIN_STATE_DIR};
use servo_agent_plugin_sdk::{
    BashArgs, BashCall, CallId, Error, Executor, ExitStatus, HookPayload, HookPoint,
    LINE_OUTPUT_MAX, LineFile, LineOutcome, LineRan, LineTap, PermissionCause, PermissionItem,
    PermissionVerdict, PluginLine, Result, SpawnSpec, StartRequest,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::before_tool::{RefusedByHook, show_to_hooks};
use super::permission::{
    Asked, Gate, Permitted, Settled, Subject, checkout_of, command_env, file_access, shown,
};
use crate::child::LinePlace;
use crate::dispatch::{Caller, Dispatcher, Origin, Pass};
use crate::exec::Offline;
use crate::permissions::{Examined, Surroundings, hardened_git_env};
use crate::plugins::RedactionBoundary;
use crate::shell::{BASH_ENV, DEFAULT_GRACE, DRAIN, SESSION_ENV};
use crate::supervisor::Supervisor;

/// The most a line may print to standard error before it is stopped. It is a file on the
/// owner's disk while the line runs, which nothing else limits.
const ERRORS_MAX: u64 = 50 * 1024 * 1024;

/// How often what a line prints is shown to whoever listens.
const TAP_EVERY: Duration = Duration::from_millis(250);

/// The end of each output that a listener is shown.
const TAIL: usize = 8 * 1024;

/// The file in the folder of a line that its standard error goes to. The pipe of the
/// process has its standard output, so that a result is not mixed with messages.
const ERRORS_FILE: &str = ".stderr";

/// Runs the line `$2` with its standard error in the file `$1`.
const WRAPPER: &str = r#"exec 2>>"$1" && exec "$0" -c "$2" bash"#;

/// The same with the file `$3` as its standard input.
const WRAPPER_WITH_INPUT: &str = r#"exec 2>>"$1" <"$3" && exec "$0" -c "$2" bash"#;

/// The file in the folder of a line that has its standard input.
const INPUT_FILE: &str = ".stdin";

/// What a line of a plugin runs with, as the session set it up last.
///
/// The session owns it. Whoever else finds it holds it weakly, since it holds what
/// writes the session's log.
#[derive(Clone)]
pub(crate) struct LineHost {
    pub(crate) gate: Gate,
    pub(crate) executor: Arc<dyn Executor>,
    /// The environment of the session's commands.
    pub(crate) env: Vec<(String, String)>,
    /// The `bash` of the session.
    pub(crate) program: String,
    pub(crate) guard_dir: Option<PathBuf>,
    /// Whether the run at work gets no network, which the executor knows for itself.
    pub(crate) offline: Arc<AtomicBool>,
    /// What answers the session's own commands.
    pub(crate) dispatcher: Weak<Dispatcher>,
}

impl std::fmt::Debug for LineHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LineHost").finish_non_exhaustive()
    }
}

/// How a line that started came to its end.
enum End {
    Exited,
    Stopped(String),
    Cancelled,
}

impl LineHost {
    fn redaction(&self) -> &RedactionBoundary {
        &self.gate.desk.redaction
    }

    /// Hold `line` to the owner's hooks and rules, and run it when they let it.
    pub(crate) async fn run(
        &self,
        mut line: PluginLine,
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Result<LineOutcome> {
        self.check_own(&line)?;
        if let Some(reason) = self.ask_hooks(&mut line, &around, cancel).await {
            return Ok(LineOutcome::Refused(self.redaction().redact_text(&reason)));
        }
        let dir = line.dir.clone().unwrap_or_else(|| around.dir.clone());
        let mut writable = around.writable.clone();
        writable.push(line.own.clone());
        let around = Surroundings {
            checkout: checkout_of(&dir, &around.checkout),
            dir: dir.clone(),
            writable,
            ..around
        };
        let answers = self.gate.permissions.follow_answers();
        let examined = self
            .gate
            .examine(&line.line, around.clone(), cancel)
            .await
            .unwrap_or_else(Examined::clear);
        let asked = Asked {
            line: &line.line,
            call_id: None,
            examined,
            rerun: false,
            around,
            subject: Subject::Line,
            answers,
            view: line.view.clone(),
        };
        match self.gate.settle(asked, cancel).await {
            Settled::Runs(_) if cancel.is_cancelled() => Ok(LineOutcome::Cancelled),
            Settled::Runs(permitted) => self.start(&line, dir, &permitted, cancel).await,
            Settled::Refused(refusal) => Ok(LineOutcome::Refused(refusal.reason)),
            Settled::Cancelled => Ok(LineOutcome::Cancelled),
        }
    }

    /// [`run`](Self::run) it at `place`, in the sandbox there. The rules and the hooks are
    /// those of this session.
    pub(crate) async fn run_in(
        &self,
        place: LinePlace,
        line: PluginLine,
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Result<LineOutcome> {
        let there = Self {
            // The host made it for the folder, and does not know what holds this session.
            executor: Arc::new(Offline::new(place.executor, Arc::clone(&self.offline))),
            ..self.clone()
        };
        let checkout = checkout_of(&place.dir, &place.dir);
        let around = Surroundings {
            workspace: checkout.clone(),
            checkout,
            dir: place.dir,
            ..around
        };
        there.run(line, around, cancel).await
    }

    /// Have the owner say yes to `start`, unless their rules or an earlier answer do.
    pub(crate) async fn allow_start(
        &self,
        start: StartRequest,
        call_id: Option<&CallId>,
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let answers = self.gate.permissions.follow_answers();
        let shown = shown(&start.argv);
        let verdict = match self.gate.permissions.policy().start(&start.argv) {
            PermissionVerdict::Allow if start.keeps && !start.asks => return Ok(()),
            PermissionVerdict::Deny => {
                return Err(Error::Invalid(format!(
                    "`{}` is refused by the user's permission rules",
                    self.redaction().redact_text(&shown)
                )));
            }
            _ => PermissionVerdict::Ask,
        };
        let words = start.argv.iter().cloned().map(Some).collect();
        let cause = PermissionCause::start_workflow(start.question, start.about, start.workflow);
        let mut item = PermissionItem::command(words, verdict, cause);
        // A name with a space or a wildcard in it would be read as something else.
        item.suggested = Some(start.argv.join(" "))
            .filter(|spelled| start.keeps && *spelled == shown && !spelled.contains('*'));
        let mut examined = Examined::clear();
        examined.items.push(item);
        let asked = Asked {
            line: &shown,
            call_id,
            examined,
            rerun: false,
            around,
            subject: if start.keeps && !start.asks {
                Subject::Start(start.argv)
            } else {
                Subject::Once
            },
            answers,
            view: None,
        };
        match self.gate.settle(asked, cancel).await {
            Settled::Runs(_) => Ok(()),
            Settled::Refused(refusal) => {
                let reason = refusal.reason.clone();
                self.gate.permissions.note_unanswered(refusal);
                Err(Error::Invalid(reason))
            }
            Settled::Cancelled => Err(Error::Invalid("the call was interrupted".to_owned())),
        }
    }

    /// The folder of a line has to be the plugin's: the sandbox opens it, whatever it
    /// protects otherwise.
    fn check_own(&self, line: &PluginLine) -> Result<()> {
        let state = self.gate.reviews.session_dir.as_ref();
        let state = state.map(|dir| dir.join(PLUGIN_STATE_DIR).join(&line.plugin));
        let state = state.and_then(|dir| dir.canonicalize().ok());
        let cache = self.gate.permissions.servo_home();
        let cache = cache.map(|home| home.join(CACHE_DIR).join(&line.plugin));
        let cache = cache.and_then(|dir| dir.canonicalize().ok());
        let own = &line.own;
        // Through no link, which could lead to a folder that is not the plugin's.
        let inside = own.canonicalize().is_ok_and(|real| {
            real == *own
                && real.is_dir()
                && (state.is_some_and(|dir| real != dir && real.starts_with(dir))
                    || cache.is_some_and(|dir| real.parent() == Some(&dir)))
        });
        if inside {
            return Ok(());
        }
        Err(Error::Invalid(format!(
            "{} is not a folder in the state of the {} plugin",
            own.display(),
            line.plugin
        )))
    }

    /// Show the line to the `tool_before` hooks, which can change it, and say why it does
    /// not run when one of them refuses it.
    async fn ask_hooks(
        &self,
        line: &mut PluginLine,
        around: &Surroundings,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let dir = line.dir.as_ref().map(|dir| dir.display().to_string());
        let args = BashArgs::new(
            line.line.clone(),
            line.description.clone(),
            dir.clone(),
            Some(line.limit.as_secs()),
        );
        let call_id = CallId::new(self.gate.desk.ids.next("line"));
        let mut payload = HookPayload::new(HookPoint::ToolBefore);
        payload.session_id = Some(self.gate.reviews.session.to_string());
        payload.cwd = Some(around.dir.display().to_string());
        let call = BashCall::new(args, call_id);
        let (call, refused) =
            show_to_hooks(&self.gate.hooks, self.redaction(), payload, call, cancel).await;
        if let Some(RefusedByHook { plugin, reason }) = refused {
            return Some(format!("{plugin} refused it: {reason}"));
        }
        let args = call.args;
        if args.dir != dir {
            line.dir = args.dir.map(|dir| around.dir.join(dir));
        }
        if let Some(limit) = args.timeout {
            line.limit = Duration::from_secs(limit);
        }
        line.line = args.command;
        None
    }

    /// What lets `line` call the commands of the session, when it may.
    ///
    /// It belongs to no call of the model, so it may ask the owner nothing but for permission.
    fn pass_for(&self, line: &PluginLine, permitted: &Permitted) -> Option<Pass> {
        let dispatcher = self.dispatcher.upgrade().filter(|_| line.commands)?;
        let mut caller = Caller::new(Origin::Plugin, None, CancellationToken::new());
        caller.settled = Arc::new(permitted.commands.clone());
        caller.approved = Arc::new(permitted.approved.clone());
        caller.model_only = Arc::new(Mutex::new(permitted.model_only.clone()));
        Some(dispatcher.issue(caller))
    }

    /// The variables of a line: those of the session's commands, without what lets one
    /// reach the session unless it has a `pass`.
    fn env_for(
        &self,
        line: &PluginLine,
        permitted: &Permitted,
        pass: Option<&Pass>,
    ) -> Vec<(String, String)> {
        let gate = &self.gate;
        let pass_env = pass.map_or(&[][..], |pass| &pass.env);
        let mut own = command_env(&gate.permissions, gate.read_only.is_on(), pass_env);
        own.push(("TMPDIR".to_owned(), line.own.display().to_string()));
        if permitted.hardened_git {
            own.extend(hardened_git_env());
        }
        own.extend(line.env.iter().cloned());
        let kept = self.env.iter().filter(|(name, _)| {
            (pass.is_some() || !name.starts_with("SERVO_") || name == BASH_ENV)
                && name != SESSION_ENV
                && !own.iter().any(|(replaced, _)| replaced == name)
        });
        kept.cloned().chain(own.iter().cloned()).collect()
    }

    async fn start(
        &self,
        line: &PluginLine,
        dir: PathBuf,
        permitted: &Permitted,
        cancel: &CancellationToken,
    ) -> Result<LineOutcome> {
        let into = line.file.as_ref().map(Sink::create).transpose()?;
        let path = line.own.join(ERRORS_FILE);
        let errors = Errors::create(&path)?;
        let input = line.input.as_ref().map(|text| {
            let input = line.own.join(INPUT_FILE);
            let mut file = Errors::create(&input)?;
            file.0.write_all(text.as_bytes()).map_err(|error| {
                Error::Process(format!("{} could not be written: {error}", input.display()))
            })?;
            Ok::<_, Error>(input.display().to_string())
        });
        let input = input.transpose()?;
        let wrapper = match &input {
            Some(_) => WRAPPER_WITH_INPUT,
            None => WRAPPER,
        };
        let mut args = vec![
            "-c".to_owned(),
            wrapper.to_owned(),
            self.program.clone(),
            path.display().to_string(),
            line.line.clone(),
        ];
        args.extend(input);
        let policy = self.gate.permissions.policy();
        // It is worth nothing once the line has ended.
        let pass = self.pass_for(line, permitted);
        let spec = SpawnSpec::new(&self.program, dir)
            .with_args(args)
            .with_env(self.env_for(line, permitted, pass.as_ref()))
            .with_files(file_access(&policy, &permitted.approved))
            .with_own_state(Some(line.own.clone()));
        self.executor.prepare().await;
        if let Some(pass) = &pass {
            pass.root.starting();
        }
        let child = self.executor.spawn(spec)?;
        if let Some(pass) = &pass {
            pass.root.started(child.process_id());
        }
        let mut child = Supervisor::start(child, self.guard_dir.as_deref())
            .await
            .map_err(|failure| {
                Error::Process(format!(
                    "its process could not be recorded in {}",
                    failure.path.display()
                ))
            })?;
        let mut stdout = Printed::new(child.output(), into);
        let end = self
            .follow(&mut child, &mut stdout, &errors, line, cancel)
            .await;
        let status = match &end {
            End::Exited => child.wait().await,
            _ => child.stop(DEFAULT_GRACE).await,
        };
        // Nothing that it left running outlives the step it was for.
        let _ = child.signal_group(servo_agent_plugin_sdk::Signal::Kill);
        stdout.rest().await;
        let end = match (end, stdout.lost()) {
            (End::Exited, Some(why)) => End::Stopped(why),
            (end, _) => end,
        };
        child.disarm();
        let _ = std::fs::remove_file(&path);
        if line.input.is_some() {
            let _ = std::fs::remove_file(line.own.join(INPUT_FILE));
        }
        let status = status?;
        Ok(match end {
            End::Cancelled => LineOutcome::Cancelled,
            End::Exited => LineOutcome::Ran(self.ran(status, stdout, &errors)),
            End::Stopped(why) => {
                LineOutcome::Ran(self.ran(status, stdout, &errors).with_stopped(Some(why)))
            }
        })
    }

    /// Read what the line prints until it ends or has to be stopped.
    async fn follow(
        &self,
        child: &mut Supervisor,
        stdout: &mut Printed,
        errors: &Errors,
        line: &PluginLine,
        cancel: &CancellationToken,
    ) -> End {
        let over = tokio::time::sleep_until(Instant::now() + line.limit);
        tokio::pin!(over);
        let mut look = tokio::time::interval(TAP_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut told = String::new();
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return End::Cancelled,
                // Waiting again after this gives the same status.
                _ = child.wait() => return End::Exited,
                () = &mut over => {
                    return End::Stopped(format!("it ran for {}", spoken(line.limit)));
                }
                _ = look.tick() => {
                    if errors.len() > ERRORS_MAX {
                        return End::Stopped(
                            "it printed more than 50 MB to standard error".to_owned(),
                        );
                    }
                    if let Some(tap) = &line.tap {
                        self.show(tap, stdout, errors, &mut told);
                    }
                }
                () = stdout.read(), if stdout.open => {
                    if let Some(why) = stdout.lost() {
                        return End::Stopped(why);
                    }
                }
            }
        }
    }

    /// Show `tap` the end of the output, unless it is what it was shown last.
    fn show(&self, tap: &LineTap, stdout: &Printed, errors: &Errors, told: &mut String) {
        let mut tail = whole_lines(&stdout.tail).to_owned();
        tail.push_str(whole_lines(&errors.end(TAIL).0));
        if tail != *told {
            tap(&self.redaction().redact_text(&tail));
            *told = tail;
        }
    }

    fn ran(&self, status: ExitStatus, stdout: Printed, errors: &Errors) -> LineRan {
        let (stderr, cut) = errors.end(LINE_OUTPUT_MAX);
        let text = |bytes: &[u8]| {
            self.redaction()
                .redact_text(&String::from_utf8_lossy(bytes))
        };
        LineRan::new(status, text(&stdout.kept), text(stderr.as_bytes()))
            .with_cut(stdout.cut || cut)
    }
}

/// The lines of `tail` that are whole. A secret cut in two would not be recognized.
fn whole_lines(tail: &(impl AsRef<[u8]> + ?Sized)) -> &str {
    let bytes = tail.as_ref();
    let from_start = bytes.len() < TAIL;
    let last = bytes.iter().rposition(|byte| matches!(byte, b'\n' | b'\r'));
    let bytes = &bytes[..last.map_or(0, |at| at + 1)];
    let first = if from_start {
        0
    } else {
        let start = bytes.iter().position(|byte| *byte == b'\n');
        start.map_or(bytes.len(), |at| at + 1)
    };
    std::str::from_utf8(&bytes[first..]).unwrap_or_default()
}

/// A limit as a sentence says it.
fn spoken(limit: Duration) -> String {
    let (count, unit) = match limit.as_secs() {
        seconds if seconds >= 60 && seconds % 60 == 0 => (seconds / 60, "minute"),
        seconds => (seconds, "second"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}, which is its limit")
}

/// The standard output of a line, as far as it was read.
struct Printed {
    pipe: Box<dyn AsyncRead + Send + Unpin>,
    /// False once the pipe has reached its end.
    open: bool,
    /// Its start, up to [`LINE_OUTPUT_MAX`]. The end of a list is missed less than its
    /// start.
    kept: Vec<u8>,
    tail: Vec<u8>,
    cut: bool,
    buf: Box<[u8]>,
    /// Takes everything in place of `kept`.
    into: Option<Sink>,
}

/// The file that a line's standard output goes to.
struct Sink {
    file: File,
    /// How many bytes it still takes.
    left: u64,
    most: u64,
    failed: Option<std::io::Error>,
}

impl Sink {
    fn create(to: &LineFile) -> Result<Self> {
        let made = File::options().write(true).create_new(true).open(&to.path);
        let file = made.map_err(|error| {
            Error::Process(format!(
                "{} could not be written: {error}",
                to.path.display()
            ))
        })?;
        Ok(Self {
            file,
            left: to.most,
            most: to.most,
            failed: None,
        })
    }

    /// Whether all of `read` fits. What does not is left out.
    fn write(&mut self, read: &[u8]) -> bool {
        let fits = read
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        self.left -= fits as u64;
        if self.failed.is_none() {
            self.failed = self.file.write_all(&read[..fits]).err();
        }
        fits == read.len()
    }
}

impl Printed {
    fn new(pipe: Box<dyn AsyncRead + Send + Unpin>, into: Option<Sink>) -> Self {
        Self {
            pipe,
            open: true,
            kept: Vec::new(),
            tail: Vec::new(),
            cut: false,
            buf: vec![0; TAIL].into_boxed_slice(),
            into,
        }
    }

    async fn read(&mut self) {
        let count = self.pipe.read(&mut self.buf).await.unwrap_or(0);
        self.open = count > 0;
        let read = &self.buf[..count];
        if let Some(into) = &mut self.into {
            self.cut |= !into.write(read);
            return;
        }
        let room = LINE_OUTPUT_MAX - self.kept.len();
        self.kept.extend_from_slice(&read[..count.min(room)]);
        self.cut |= count > room;
        self.tail.extend_from_slice(read);
        let over = self.tail.len().saturating_sub(TAIL);
        self.tail.drain(..over);
    }

    /// Why the file that takes it does not have all of it.
    fn lost(&self) -> Option<String> {
        let into = self.into.as_ref()?;
        match &into.failed {
            Some(error) => Some(format!("what it printed could not be written: {error}")),
            None => self
                .cut
                .then(|| format!("it printed more than {} bytes", into.most)),
        }
    }

    /// Read what an ended line left in the pipe. Something that got away from it may
    /// hold the pipe open, so this is not waited for long.
    async fn rest(&mut self) {
        let _ = tokio::time::timeout(DRAIN, async {
            while self.open {
                self.read().await;
            }
        })
        .await;
    }
}

/// The file with the standard error of a line. It is read through the handle it was made
/// with: the line can put something else, such as a link, in its place.
struct Errors(File);

impl Errors {
    fn create(path: &Path) -> Result<Self> {
        let made = || {
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(path)
        };
        let file = match made() {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                std::fs::remove_file(path).and_then(|()| made())
            }
            made => made,
        };
        file.map(Self).map_err(|error| {
            Error::Process(format!("{} could not be written: {error}", path.display()))
        })
    }

    fn len(&self) -> u64 {
        self.0.metadata().map_or(0, |metadata| metadata.len())
    }

    /// The last `most` bytes, and whether there were more.
    fn end(&self, most: usize) -> (String, bool) {
        let len = self.len();
        let from = len.saturating_sub(most as u64);
        let mut bytes = vec![0; (len - from) as usize];
        let mut read = 0;
        while read < bytes.len() {
            match self.0.read_at(&mut bytes[read..], from + read as u64) {
                Ok(0) => break,
                Ok(count) => read += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        bytes.truncate(read);
        (String::from_utf8_lossy(&bytes).into_owned(), from > 0)
    }
}

#[cfg(test)]
mod tests;
