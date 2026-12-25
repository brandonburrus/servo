//! Named shells: the folder and the exported variables one command leaves for the
//! next that names the same shell (ADR-0060).
//!
//! No process stays alive. Each command is a fresh `bash` that says, through a
//! named pipe, what it exported when it started and what it leaves when it exits.
//! What it said is held here, in memory only, because an exported variable can be
//! a secret the command fetched.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::AsyncReadExt as _;
use tokio::net::unix::pipe;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::CHUNK;
use crate::permissions::charset;

/// How many shells a session holds.
const MOST_SHELLS: usize = 8;

/// The names and values one shell may change, in bytes.
const MOST_BYTES: usize = 256 * 1024;

/// The longest `NAME=value` Linux starts a program with. A shell that held a longer
/// one could never run another command.
const LONGEST_VARIABLE: usize = if cfg!(target_os = "linux") {
    128 * 1024 - 1
} else {
    usize::MAX
};

/// How much of a report is read. Two copies of a full environment fit, quoted.
const LONGEST_REPORT: usize = 8 * 1024 * 1024;

/// The end of a report. A command that was cut off while it wrote one has none.
const END: &[u8] = b"end";

/// Variables no shell keeps. The first group can run code before the checked command or
/// change what it means; `bash` sets the second itself. A locale is kept only when its
/// [character set](charset) is the one the command was checked in.
const NEVER_KEPT: [&str; 11] = [
    "BASH_ENV",
    "ENV",
    "SHELLOPTS",
    "BASHOPTS",
    "BASH_COMPAT",
    "POSIXLY_CORRECT",
    "PS4",
    "CDPATH",
    "SHLVL",
    "_",
    // The folder says it.
    "PWD",
];
const NEVER_KEPT_PREFIXES: [&str; 4] = ["LD_", "DYLD_", "BASH_FUNC_", "SERVO_"];

/// The variables that cannot change what a command on the read-only list does.
/// `PATH` is one because the list looks the command up on it.
const HARMLESS: [&str; 5] = ["VIRTUAL_ENV", "VIRTUAL_ENV_PROMPT", "PS1", "OLDPWD", "PATH"];

/// What one named shell holds between commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellState {
    /// Where its next command starts. `None` is the workspace.
    pub(super) folder: Option<PathBuf>,
    /// Each variable that differs from what every command is given: its value, or
    /// `None` when it was removed. `PATH` leaves out the session's own `bin/`.
    changed: BTreeMap<String, Option<String>>,
}

impl ShellState {
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// What the shell's `HOME` makes of `home`. Without one, bash takes `~` from the
    /// account, as `home` does.
    pub(crate) fn home(&self, home: Option<&Path>) -> Option<PathBuf> {
        match self.changed.get("HOME") {
            Some(Some(own)) if own.is_empty() => Some(PathBuf::from("/")),
            Some(Some(own)) => Some(PathBuf::from(own)),
            _ => home.map(Path::to_path_buf),
        }
    }

    /// The names of the variables its commands changed or removed.
    pub(crate) fn changed(&self) -> Vec<String> {
        self.changed
            .keys()
            .filter(|name| *name != "OLDPWD")
            .cloned()
            .collect()
    }

    /// Whether a variable it changed could alter what a read-only command does.
    pub(crate) fn may_alter_commands(&self) -> bool {
        self.changed
            .keys()
            .any(|name| !HARMLESS.contains(&name.as_str()))
    }

    pub(crate) fn changes_path(&self) -> bool {
        self.changed.contains_key("PATH")
    }

    fn check_size(&self) -> Result<(), String> {
        let mut total = 0;
        for (name, value) in &self.changed {
            let size = name.len() + value.as_ref().map_or(0, String::len) + 1;
            if size > LONGEST_VARIABLE {
                return Err("one of its variables is over 128 KiB".to_owned());
            }
            total += size;
        }
        if total > MOST_BYTES {
            return Err("its variables are over 256 KiB".to_owned());
        }
        Ok(())
    }
}

/// The environment every command of a session is given, and which of it is Servo's
/// own to set.
#[derive(Clone, Debug)]
pub(super) struct Given<'a> {
    pub(super) env: &'a [(String, String)],
    /// What Servo adds itself, which always wins.
    pub(super) own: &'a BTreeSet<String>,
    /// What is withheld even when a command exported it.
    pub(super) strip: &'a [String],
    /// The session's `bin/`, which comes first on every `PATH`.
    pub(super) bin: Option<&'a str>,
}

impl Given<'_> {
    /// Whether a shell may hold `name`.
    fn may_keep(&self, name: &str) -> bool {
        !NEVER_KEPT.contains(&name)
            && !NEVER_KEPT_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
            && !self.own.contains(name)
            && !self.strip.iter().any(|stripped| stripped == name)
    }

    /// `path` without the session's `bin/`.
    fn without_bin(&self, path: &str) -> String {
        match self.bin {
            Some(bin) => path
                .split(':')
                .filter(|folder| *folder != bin)
                .collect::<Vec<_>>()
                .join(":"),
            None => path.to_owned(),
        }
    }

    /// The environment a command in the shell `state` starts with, in `cwd`.
    pub(super) fn env_in(&self, state: &ShellState, cwd: &Path) -> Vec<(String, String)> {
        let mut env: BTreeMap<String, String> = self.env.iter().cloned().collect();
        for (name, value) in &state.changed {
            if !self.may_keep(name) {
                continue;
            }
            match (name.as_str(), value) {
                ("PATH", value) => {
                    let path = match (self.bin, value.as_deref()) {
                        (Some(bin), None | Some("")) => Some(bin.to_owned()),
                        (Some(bin), Some(path)) => Some(format!("{bin}:{path}")),
                        (None, path) => path.map(str::to_owned),
                    };
                    match path {
                        Some(path) => env.insert(name.clone(), path),
                        None => env.remove(name),
                    };
                }
                (_, Some(value)) => {
                    env.insert(name.clone(), value.clone());
                }
                (_, None) => {
                    env.remove(name);
                }
            }
        }
        // Bash checks it, and then calls the folder what the last command did even
        // where a link is on the way.
        env.insert("PWD".to_owned(), cwd.display().to_string());
        env.into_iter().collect()
    }

    /// What `report` leaves for the next command, given the environment `sent` with
    /// this one and the `before` it started from.
    ///
    /// A variable that `bash` did not start with as it was sent is the executor's
    /// own, such as the address of the sandbox's proxy, so it stays as it was.
    pub(super) fn state_after(
        &self,
        report: Report,
        sent: &[(String, String)],
        call: &[(String, String)],
        before: &ShellState,
    ) -> Result<ShellState, String> {
        let sent: BTreeMap<&str, &str> = sent
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let given: BTreeMap<&str, &str> = self
            .env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let names: BTreeSet<&str> = given
            .keys()
            .copied()
            .chain(report.end.keys().map(String::as_str))
            .chain(before.changed.keys().map(String::as_str))
            .collect();
        let mut changed = BTreeMap::new();
        for name in names {
            if !self.may_keep(name) {
                continue;
            }
            let executors = report.start.get(name).map(String::as_str) != sent.get(name).copied()
                && name != "OLDPWD";
            if executors || call.iter().any(|(own, _)| own == name) {
                if let Some(value) = before.changed.get(name) {
                    changed.insert(name.to_owned(), value.clone());
                }
                continue;
            }
            let (mut end, mut first) = (
                report.end.get(name).cloned(),
                given.get(name).map(|value| (*value).to_owned()),
            );
            if name == "PATH" {
                end = end.map(|path| self.without_bin(&path));
                first = first.map(|path| self.without_bin(&path));
            }
            if end != first && !charset::changes(name, end.as_deref().or(Some(""))) {
                changed.insert(name.to_owned(), end);
            }
        }
        let state = ShellState {
            folder: Some(report.folder),
            changed,
        };
        state.check_size()?;
        Ok(state)
    }
}

/// The shells a session holds, the one used longest ago first.
#[derive(Debug, Default)]
pub(crate) struct NamedShells {
    shells: Vec<(String, ShellState)>,
}

/// What became of a shell once a command in it was over.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    /// The session held nothing under this name.
    pub(crate) new: bool,
    /// The shell that was dropped for it.
    pub(crate) replaced: Option<String>,
}

impl NamedShells {
    /// What the shell `name` holds: nothing, for one that is not there.
    pub(crate) fn state(&self, name: &str) -> ShellState {
        self.shells
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, state)| state.clone())
            .unwrap_or_default()
    }

    /// Hold `state` for the shell `name`, which has just been used.
    pub(crate) fn keep(&mut self, name: &str, state: ShellState) -> Kept {
        let held = self.shells.iter().position(|(held, _)| held == name);
        if let Some(at) = held {
            self.shells.remove(at);
        }
        self.shells.push((name.to_owned(), state));
        let replaced = (self.shells.len() > MOST_SHELLS).then(|| self.shells.remove(0).0);
        Kept {
            new: held.is_none(),
            replaced,
        }
    }
}

/// `text` as one word of a `bash` script.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `text` as one word on one line of a `bash` script. `bash` counts the lines a word
/// takes up before it runs what is in it, which would put errors on the wrong line.
fn one_line(text: &str) -> String {
    let text = text
        .replace('\\', r"\\")
        .replace('\'', r"\'")
        .replace('\n', r"\n");
    format!("$'{text}'")
}

/// The script that runs `command` and reports to `pipe`.
///
/// Only builtins are used, since the command may have emptied `PATH`. The pipe is
/// looked at first, because a redirection to one that is gone would make a file and
/// put the variables on the disk. All of it is one line, and the command is a word
/// of its own, so an error names the line the command has it on and a syntax error
/// does not keep the trap from running.
fn script(command: &str, pipe: &Path) -> String {
    let pipe = quoted(&pipe.display().to_string());
    let trap = format!(
        "{{ builtin trap - DEBUG ERR; builtin set +evxuf; [[ -p {pipe} ]] && {{ builtin pwd; \
         builtin printf '\\0'; builtin export -p; builtin printf '\\0end'; }} >|{pipe}; }} \
         2>/dev/null"
    );
    format!(
        "{{ [[ -p {pipe} ]] && {{ export -p; printf '\\0'; }} >|{pipe}; }} 2>/dev/null; \
         trap {} EXIT; eval {}",
        quoted(&trap),
        // A command that starts with a dash would be an option of `eval`.
        one_line(&format!(" {command}")),
    )
}

/// The pipe one command reports through.
pub(super) struct Channel {
    path: PathBuf,
    over: Option<oneshot::Sender<()>>,
    reading: JoinHandle<io::Result<Vec<u8>>>,
}

impl Channel {
    /// Make a pipe in `dir`, which the command can write to.
    pub(super) fn open(dir: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = loop {
            let path = dir.join(format!(
                ".shell-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let owner = nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR;
            match nix::unistd::mkfifo(&path, owner) {
                Ok(()) => break path,
                Err(nix::errno::Errno::EEXIST) => {}
                Err(error) => return Err(error.into()),
            }
        };
        let opened = pipe::OpenOptions::new()
            .open_receiver(&path)
            // Held so that the pipe never looks finished between two writers.
            .and_then(|receiver| Ok((receiver, pipe::OpenOptions::new().open_sender(&path)?)));
        let (receiver, held) = match opened {
            Ok(ends) => ends,
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                return Err(error);
            }
        };
        let (over, ended) = oneshot::channel();
        Ok(Self {
            path,
            over: Some(over),
            reading: tokio::spawn(read(receiver, held, ended)),
        })
    }

    /// The script that runs `command` and reports here.
    pub(super) fn script(&self, command: &str) -> String {
        script(command, &self.path)
    }

    /// What the command reported, now that it is over. `None` when it said nothing
    /// that is whole.
    pub(super) async fn report(mut self) -> Result<Option<Report>, String> {
        if let Some(over) = self.over.take() {
            let _ = over.send(());
        }
        let said = match (&mut self.reading).await {
            Ok(Ok(said)) => said,
            Ok(Err(error)) => return Err(format!("its report could not be read: {error}")),
            Err(_) => return Err("its report could not be read".to_owned()),
        };
        if said.len() >= LONGEST_REPORT {
            return Err("its variables are over 256 KiB".to_owned());
        }
        Ok(Report::parse(&said))
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.reading.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Read what is written until the command is over, then what is already there.
///
/// Nothing waits for the pipe to close, since a process the command left behind
/// could hold it open. Past the longest report, what comes is read and dropped, so
/// that the command is not stopped by a full pipe.
async fn read(
    mut receiver: pipe::Receiver,
    held: pipe::Sender,
    mut over: oneshot::Receiver<()>,
) -> io::Result<Vec<u8>> {
    let mut said = Vec::new();
    let mut chunk = vec![0_u8; CHUNK];
    let keep = |said: &mut Vec<u8>, piece: &[u8]| {
        let room = LONGEST_REPORT - said.len();
        said.extend_from_slice(&piece[..piece.len().min(room)]);
    };
    loop {
        tokio::select! {
            biased;
            _ = &mut over => break,
            read = receiver.read(&mut chunk) => match read? {
                0 => break,
                count => keep(&mut said, &chunk[..count]),
            },
        }
    }
    // Read past the runtime, which may not have been told yet that there is more.
    let mut rest = std::fs::File::from(receiver.into_nonblocking_fd()?);
    while said.len() < LONGEST_REPORT {
        match rest.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => keep(&mut said, &chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    drop(held);
    Ok(said)
}

/// What a command said about itself.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Report {
    /// What it exported when it started.
    start: BTreeMap<String, String>,
    folder: PathBuf,
    /// What it exported when it was over.
    end: BTreeMap<String, String>,
}

impl Report {
    fn parse(said: &[u8]) -> Option<Self> {
        use std::os::unix::ffi::OsStringExt as _;

        let mut parts = said.split(|byte| *byte == 0);
        let (start, folder, end, last) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if last != END || parts.next().is_some() {
            return None;
        }
        let folder = PathBuf::from(OsString::from_vec(folder.strip_suffix(b"\n")?.to_vec()));
        folder.is_absolute().then_some(())?;
        Some(Self {
            start: exports(start)?,
            folder,
            end: exports(end)?,
        })
    }
}

/// Read what `export -p` prints: `declare -x NAME="value"`, or `export NAME="value"`
/// in POSIX mode. `None` when it is anything else.
///
/// One without a value is not in a program's environment, and neither is an array.
fn exports(text: &[u8]) -> Option<BTreeMap<String, String>> {
    let mut variables = BTreeMap::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut array = false;
        if let Some(declared) = rest.strip_prefix(b"declare -") {
            let end = declared.iter().position(|byte| *byte == b' ')?;
            array = declared[..end]
                .iter()
                .any(|flag| matches!(flag, b'a' | b'A' | b'n'));
            rest = &declared[end + 1..];
        } else {
            rest = rest.strip_prefix(b"export ")?;
        }
        let end = rest.iter().position(|byte| matches!(byte, b'=' | b'\n'))?;
        let name = std::str::from_utf8(&rest[..end]).ok()?.to_owned();
        let valued = rest[end] == b'=';
        rest = &rest[end + 1..];
        if valued {
            let (value, after) = word(rest)?;
            rest = after;
            if !array {
                variables.insert(name, String::from_utf8_lossy(&value).into_owned());
            }
        }
    }
    Some(variables)
}

/// Read one word up to the end of its line, and take its quotes away.
fn word(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut value = Vec::new();
    let mut at = 0;
    loop {
        match text.get(at)? {
            b'\n' => return Some((value, &text[at + 1..])),
            b'"' => {
                at += 1;
                while *text.get(at)? != b'"' {
                    if text[at] == b'\\' {
                        at += 1;
                    }
                    value.push(*text.get(at)?);
                    at += 1;
                }
                at += 1;
            }
            b'$' if text.get(at + 1) == Some(&b'\'') => {
                at = ansi(text, at + 2, &mut value)?;
            }
            b'\'' => {
                let end = text[at + 1..].iter().position(|byte| *byte == b'\'')?;
                value.extend_from_slice(&text[at + 1..at + 1 + end]);
                at += end + 2;
            }
            b'\\' => {
                value.push(*text.get(at + 1)?);
                at += 2;
            }
            byte => {
                value.push(*byte);
                at += 1;
            }
        }
    }
}

/// Read the rest of a `$'...'` from `at`, and answer where it ends.
fn ansi(text: &[u8], mut at: usize, value: &mut Vec<u8>) -> Option<usize> {
    loop {
        let byte = *text.get(at)?;
        at += 1;
        match byte {
            b'\'' => return Some(at),
            b'\\' => {
                let escaped = *text.get(at)?;
                at += 1;
                value.push(match escaped {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'e' | b'E' => 0x1b,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'0'..=b'7' => {
                        let mut code = u32::from(escaped - b'0');
                        for _ in 0..2 {
                            match text.get(at) {
                                Some(digit @ b'0'..=b'7') => {
                                    code = code * 8 + u32::from(digit - b'0');
                                    at += 1;
                                }
                                _ => break,
                            }
                        }
                        u8::try_from(code).ok()?
                    }
                    other => other,
                });
            }
            other => value.push(other),
        }
    }
}

#[cfg(test)]
mod tests;
