//! Programs that Servo runs by itself, outside the sandbox.
//!
//! `PATH` can name a folder of the project, such as that of an activated virtual environment,
//! and commands in the sandbox can write there. So a program is never started by its bare
//! name: [`find`] looks only in folders that no command could have changed.

use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Read, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

/// Where a system keeps its own programs, for a `PATH` that names none of them.
const SYSTEM: [&str; 6] = [
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
];

/// The most links that lead from the name of a program to its file.
const MOST_LINKS: usize = 40;

/// How long the output of a program that has ended is waited for, when something it started
/// still holds the pipe.
const DRAIN: Duration = Duration::from_millis(500);
const FIRST_PAUSE: Duration = Duration::from_millis(1);
const LONGEST_PAUSE: Duration = Duration::from_millis(20);

/// The folders that commands can write, as every session of this process said.
static WRITABLE: RwLock<BTreeSet<PathBuf>> = RwLock::new(BTreeSet::new());

type Key = (String, PathBuf, Option<OsString>);

/// What was found, until a session names another folder.
static FOUND: Mutex<Option<HashMap<Key, PathBuf>>> = Mutex::new(None);

/// Never take a program from one of `folders`, or from below them, in this process from now on.
///
/// The host says so for every session before anything runs for it.
pub fn keep_out(folders: impl IntoIterator<Item = PathBuf>) {
    let mut writable = WRITABLE.write().unwrap_or_else(PoisonError::into_inner);
    let before = writable.len();
    writable.extend(folders);
    if writable.len() != before {
        *FOUND.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Why there is no program to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    name: String,
    refused: Option<PathBuf>,
}

impl Missing {
    /// The one that was found and not taken, because commands can change it.
    #[must_use]
    pub fn refused(&self) -> Option<&Path> {
        self.refused.as_deref()
    }

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> String {
        match self.refused {
            Some(_) => format!("install {} outside the project", self.name),
            None => format!("install {} and put it on PATH", self.name),
        }
    }
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.refused {
            Some(file) => write!(
                f,
                "{} is only at {}, where the commands of a session can write",
                self.name,
                file.display()
            ),
            None => write!(f, "{} is not installed", self.name),
        }
    }
}

impl std::error::Error for Missing {}

impl From<Missing> for io::Error {
    fn from(missing: Missing) -> Self {
        Self::new(ErrorKind::NotFound, missing)
    }
}

/// The program `name` for work in the folder `work`: the first one on `PATH` that no command
/// of a session could have put there, else the system's own.
///
/// Passed over are entries of `PATH` that are not whole paths, and everything in `work`, in the
/// repository around it, and in the folders that [`keep_out`] was told of, also when a link
/// leads there.
///
/// # Errors
///
/// There is no such program.
pub fn find(name: &str, work: &Path) -> Result<PathBuf, Missing> {
    let path = std::env::var_os("PATH");
    let key = (name.to_owned(), work.to_path_buf(), path);
    let kept = |found: &Mutex<Option<HashMap<Key, PathBuf>>>| {
        let found = found.lock().unwrap_or_else(PoisonError::into_inner);
        found.as_ref()?.get(&key).cloned()
    };
    if let Some(file) = kept(&FOUND).filter(|file| is_program(file)) {
        return Ok(file);
    }
    let system = SYSTEM.map(PathBuf::from);
    let file = search(name, key.2.as_deref(), system, &closed(work))?;
    let mut found = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
    found.get_or_insert_default().insert(key, file.clone());
    Ok(file)
}

/// As [`find`], in the folders of `path` alone: for a program that the owner installed, which
/// is not the system's.
///
/// # Errors
///
/// As for [`find`].
pub fn find_on(name: &str, path: &OsStr, work: &Path) -> Result<PathBuf, Missing> {
    search(name, Some(path), [], &closed(work))
}

/// A command that runs the program `name` over the folder `work`, found as by [`find`].
///
/// It starts in `/`, reads nothing, and finds the programs that it starts itself only in the
/// folders that [`find`] looks in.
///
/// # Errors
///
/// As for [`find`].
pub fn command(name: &str, work: &Path) -> Result<Command, Missing> {
    let mut command = Command::new(find(name, work)?);
    command
        .current_dir("/")
        .env("PATH", search_path(work))
        .stdin(Stdio::null());
    Ok(command)
}

/// `PATH` without the folders that commands of a session can write, for a program that Servo
/// runs for work in `work`.
#[must_use]
pub fn search_path(work: &Path) -> OsString {
    search_path_of(&std::env::var_os("PATH").unwrap_or_default(), work)
}

/// [`search_path`], of the `PATH` that is `path`.
#[must_use]
pub fn search_path_of(path: &OsStr, work: &Path) -> OsString {
    let closed = closed(work);
    let folders = std::env::split_paths(path).filter(|folder| is_open(folder, &closed));
    // None of them has the character that divides them, because they were divided by it.
    let path = std::env::join_paths(folders).unwrap_or_default();
    match path.is_empty() {
        true => SYSTEM.join(":").into(),
        false => path,
    }
}

/// The program `name` in the folders of `path`, else in those of `system`.
fn search(
    name: &str,
    path: Option<&OsStr>,
    system: impl IntoIterator<Item = PathBuf>,
    closed: &[PathBuf],
) -> Result<PathBuf, Missing> {
    let mut refused = None;
    let named = path.map(std::env::split_paths).into_iter().flatten();
    for folder in named.chain(system) {
        let file = folder.join(name);
        if !folder.is_absolute() || !is_program(&file) {
            continue;
        }
        if is_open(&folder, closed) && leads_nowhere_closed(&file, closed) {
            return Ok(file);
        }
        refused.get_or_insert(file);
    }
    Err(Missing {
        name: name.to_owned(),
        refused,
    })
}

fn is_program(file: &Path) -> bool {
    fs::metadata(file).is_ok_and(|at| at.is_file() && at.permissions().mode() & 0o111 != 0)
}

/// The folders that commands can write when there is work in `work`, each as it is named and as
/// it really is.
fn closed(work: &Path) -> Vec<PathBuf> {
    let around = work.ancestors().find(|at| at.join(".git").exists());
    let mut folders: BTreeSet<PathBuf> = WRITABLE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    folders.insert(work.to_path_buf());
    folders.extend(around.map(Path::to_path_buf));
    let real: Vec<PathBuf> = folders
        .iter()
        .filter_map(|at| at.canonicalize().ok())
        .collect();
    folders.extend(real);
    // Nothing would be left of a system that is a workspace as a whole.
    let some = |at: &PathBuf| at.is_absolute() && at.parent().is_some();
    folders.into_iter().filter(some).collect()
}

fn is_open(folder: &Path, closed: &[PathBuf]) -> bool {
    let inside = |at: &Path| closed.iter().any(|closed| at.starts_with(closed));
    folder.is_absolute()
        && !inside(folder)
        && !folder.canonicalize().is_ok_and(|real| inside(&real))
}

/// Whether the program `file` is one that commands cannot replace, wherever its links lead.
fn leads_nowhere_closed(file: &Path, closed: &[PathBuf]) -> bool {
    let mut at = file.to_path_buf();
    for _ in 0..MOST_LINKS {
        let (Some(folder), Some(name)) = (at.parent(), at.file_name()) else {
            return false;
        };
        let Ok(folder) = folder.canonicalize() else {
            return false;
        };
        let here = folder.join(name);
        if closed.iter().any(|closed| here.starts_with(closed)) {
            return false;
        }
        match fs::read_link(&here) {
            // A whole path takes the place of the folder.
            Ok(target) => at = folder.join(target),
            Err(_) => return true,
        }
    }
    false
}

/// How much a program may take.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Limits {
    pub time: Duration,
    /// The bytes that are kept of what it prints. One that prints more is ended.
    pub stdout: usize,
    /// The bytes that are kept of its errors. The rest is read and dropped.
    pub stderr: usize,
}

impl Limits {
    /// `time`, 16 MiB of output, and 64 KiB of errors.
    #[must_use]
    pub fn new(time: Duration) -> Self {
        Self {
            time,
            stdout: 16 * 1024 * 1024,
            stderr: 64 * 1024,
        }
    }

    #[must_use]
    pub fn with_stdout(mut self, bytes: usize) -> Self {
        self.stdout = bytes;
        self
    }
}

/// How a program came to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum End {
    Exited(ExitStatus),
    /// It took too long and was ended, with everything it had started.
    OutOfTime,
    /// It printed more than it may and was ended. What it printed first is there.
    TooMuch,
}

/// What [`run`] got from a program.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Ran {
    pub end: End,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Ran {
    /// Whether it ended by itself and well.
    #[must_use]
    pub fn success(&self) -> bool {
        matches!(self.end, End::Exited(status) if status.success())
    }

    /// What it printed, when it ended well and that is text.
    #[must_use]
    pub fn text(self) -> Option<String> {
        self.success()
            .then(|| String::from_utf8(self.stdout).ok())
            .flatten()
    }
}

/// Run `command` to its end with `stdin` as its input. This blocks the thread for at most the
/// time of `limits` and a moment.
///
/// It gets a process group of its own, so all of it ends when the time is over. A process that
/// it leaves behind and that holds its output open does not hold this up.
///
/// # Errors
///
/// It cannot be started.
pub fn run(command: Command, stdin: &[u8], limits: Limits) -> io::Result<Ran> {
    run_until(command, stdin.to_vec(), limits, &AtomicBool::new(false))
}

/// [`run`], for async code. The program is ended when the future is dropped.
///
/// # Errors
///
/// As for [`run`].
pub async fn run_async(command: Command, stdin: Vec<u8>, limits: Limits) -> io::Result<Ran> {
    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let dropped = Dropped(Arc::default());
    let stop = Arc::clone(&dropped.0);
    let (sender, ran) = tokio::sync::oneshot::channel();
    thread::Builder::new().spawn(move || {
        let _ = sender.send(run_until(command, stdin, limits, &stop));
    })?;
    ran.await
        .unwrap_or_else(|_| Err(ErrorKind::Interrupted.into()))
}

fn run_until(
    mut command: Command,
    stdin: Vec<u8>,
    limits: Limits,
    stop: &AtomicBool,
) -> io::Result<Ran> {
    let input = match stdin.is_empty() {
        true => Stdio::null(),
        false => Stdio::piped(),
    };
    let mut child = command
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        // A program can answer while it still reads. A write that fails is one that ended early.
        thread::spawn(move || pipe.write_all(&stdin));
    }
    let stdout = Kept::reading(child.stdout.take(), limits.stdout, false);
    let stderr = Kept::reading(child.stderr.take(), limits.stderr, true);
    let deadline = Instant::now() + limits.time;
    let mut pause = FIRST_PAUSE;
    let mut end = loop {
        if let Some(status) = child.try_wait().inspect_err(|_| kill(&mut child))? {
            break End::Exited(status);
        }
        if stdout.is_over() {
            kill(&mut child);
            break End::TooMuch;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stop.load(Ordering::Relaxed) {
            kill(&mut child);
            break End::OutOfTime;
        }
        thread::sleep(left.min(pause));
        pause = (pause * 2).min(LONGEST_PAUSE);
    };
    let until = Instant::now() + DRAIN;
    let (stdout, more) = stdout.taken(until);
    let (stderr, _) = stderr.taken(until);
    if more && matches!(end, End::Exited(_)) {
        end = End::TooMuch;
    }
    Ok(Ran {
        end,
        stdout,
        stderr,
    })
}

/// End `child` and what it started. It was not waited for yet, so the number is still its own.
fn kill(child: &mut Child) {
    if let Ok(group) = i32::try_from(child.id()) {
        let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The start of what comes out of a pipe, read on a thread of its own.
struct Kept {
    bytes: Arc<Mutex<Vec<u8>>>,
    over: Arc<AtomicBool>,
    done: Receiver<()>,
}

impl Kept {
    /// Keep `most` bytes, and read on to the end only when `drops_rest`.
    fn reading(pipe: Option<impl Read + Send + 'static>, most: usize, drops_rest: bool) -> Self {
        let (sender, done) = channel();
        let kept = Self {
            bytes: Arc::default(),
            over: Arc::default(),
            done,
        };
        let (bytes, over) = (Arc::clone(&kept.bytes), Arc::clone(&kept.over));
        if let Some(mut pipe) = pipe {
            thread::spawn(move || {
                let mut chunk = [0_u8; 16 * 1024];
                loop {
                    let read = match pipe.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(read) => read,
                        Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let mut bytes = bytes.lock().unwrap_or_else(PoisonError::into_inner);
                    let room = (most - bytes.len()).min(read);
                    bytes.extend_from_slice(&chunk[..room]);
                    if room < read {
                        over.store(true, Ordering::Relaxed);
                        if !drops_rest {
                            break;
                        }
                    }
                }
                let _ = sender.send(());
            });
        }
        kept
    }

    fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// What there is at the end of the pipe, or at `until`, and whether there was more.
    fn taken(self, until: Instant) -> (Vec<u8>, bool) {
        let _ = self
            .done
            .recv_timeout(until.saturating_duration_since(Instant::now()));
        let mut bytes = self.bytes.lock().unwrap_or_else(PoisonError::into_inner);
        (std::mem::take(&mut *bytes), self.is_over())
    }
}

#[cfg(test)]
mod tests;
