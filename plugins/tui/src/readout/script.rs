//! The programs that print a line, or a piece of one.
//!
//! They run beside the loop, so a frame draws what each printed last and never waits. What
//! one prints is words on the screen and nothing else: it reaches neither the model nor the
//! log.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{ROW_ENV_PREFIX, Row, RowEntry, RowScript, RowValue, display_safe};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{Facts, Group, Said, Which, Word};
use crate::app::App;

/// The output that is read, and the rest of it is let go.
const OUTPUT: usize = 4 * 1024;
/// The most characters of a piece, and of a whole line.
const PIECE: usize = 200;
const WHOLE: usize = 500;
/// How many failures in a row turn a program off.
const PATIENCE: u8 = 3;

/// The only variables of Servo's own environment that a program is given, which are those
/// a hook handler gets: keys, proxies, and settings stay out.
const FORWARDED: [&str; 12] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "USER",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "SYSTEMROOT",
    "PATHEXT",
];

/// Where a program's line goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    which: Which,
    /// Its list and its place there, or none for one that has the whole line.
    entry: Option<(Group, usize)>,
}

impl Place {
    pub(super) fn whole(which: Which) -> Self {
        Self { which, entry: None }
    }

    pub(super) fn entry(which: Which, group: Group, at: usize) -> Self {
        Self {
            which,
            entry: Some((group, at)),
        }
    }

    /// The key that names it in config.
    fn key(self) -> String {
        let line = format!("tui.components.{}", self.which.name());
        match self.entry {
            None => line,
            Some((group, at)) => {
                let group = match group {
                    Group::Left => "left",
                    Group::Center => "center",
                    Group::Right => "right",
                };
                format!("{line}.{group}[{at}]")
            }
        }
    }
}

/// What each program printed last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Printed(BTreeMap<Place, Said>);

impl Printed {
    pub(super) fn line(&self, place: Place) -> Option<&Said> {
        self.0.get(&place)
    }

    #[cfg(test)]
    pub(crate) fn with(mut self, place: Place, said: Said) -> Self {
        self.0.insert(place, said);
        self
    }
}

/// A program of the config, and how it is doing.
struct Entry {
    place: Place,
    script: RowScript,
    /// What it read when it was last started.
    read: Vec<(String, String)>,
    started: Option<Instant>,
    running: bool,
    failures: u8,
    off: bool,
}

impl Entry {
    fn due(&self, reads: &[(String, String)]) -> bool {
        if self.off || self.running {
            return false;
        }
        let Some(started) = self.started else {
            return true;
        };
        let since = |seconds: u32| started.elapsed() >= Duration::from_secs(seconds.into());
        since(self.script.refresh_s)
            && (self.read != reads || self.script.every_s.is_some_and(since))
    }
}

/// Why a run printed nothing that can be drawn.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// Trying again would not help.
    Start(String),
    Run(String),
}

/// A run that ended.
pub(crate) struct Ended {
    settings: u64,
    at: usize,
    came: Result<Said, Failure>,
}

/// The programs, from the first frame of an open session on.
#[derive(Default)]
pub(crate) struct Scripts {
    /// Which reading of the config they are of.
    settings: Option<u64>,
    entries: Vec<Entry>,
    runs: JoinSet<Ended>,
}

impl Scripts {
    /// Start the ones that it is time for.
    pub(crate) fn follow(&mut self, app: &mut App) {
        if self.settings != Some(app.look.read) {
            self.settings = Some(app.look.read);
            // What runs for the old ones is stopped with its whole process group.
            self.runs.abort_all();
            self.entries = named(app);
            app.printed = Printed::default();
        }
        if self.entries.is_empty() || app.line_width == 0 {
            return;
        }
        let facts = Facts::of(app);
        for (at, entry) in self.entries.iter_mut().enumerate() {
            let reads = reads(&facts, entry.place.which, app.line_width);
            if !entry.due(&reads) {
                continue;
            }
            entry.started = Some(Instant::now());
            entry.running = true;
            let run = run(
                entry.script.clone(),
                reads.clone(),
                app.folder(),
                match entry.place.entry {
                    None => WHOLE,
                    Some(_) => PIECE,
                },
            );
            entry.read = reads;
            let settings = app.look.read;
            self.runs.spawn(async move {
                let came = run.await;
                Ended { settings, at, came }
            });
        }
    }

    /// The next run that ends. With none out this never resolves.
    pub(crate) async fn next(&mut self) -> Ended {
        loop {
            match self.runs.join_next().await {
                Some(Ok(ended)) => return ended,
                // It was stopped, because the config was read again.
                Some(Err(_)) => {}
                None => return std::future::pending().await,
            }
        }
    }

    /// Take in how a run ended. Says whether the screen changes.
    pub(crate) fn heard(&mut self, app: &mut App, ended: Ended) -> bool {
        let Ended { settings, at, came } = ended;
        if self.settings != Some(settings) {
            return false;
        }
        let Some(entry) = self.entries.get_mut(at) else {
            return false;
        };
        entry.running = false;
        let why = match came {
            Ok(said) => {
                entry.failures = 0;
                let old = app.printed.0.insert(entry.place, said);
                return old.as_ref() != app.printed.0.get(&entry.place);
            }
            Err(Failure::Start(why)) => {
                entry.failures = PATIENCE;
                why
            }
            Err(Failure::Run(why)) => {
                entry.failures += 1;
                why
            }
        };
        if entry.failures < PATIENCE {
            return false;
        }
        entry.off = true;
        app.printed.0.remove(&entry.place);
        app.warning(
            format!("{} {why}", entry.script.command.display()),
            format!("{} is off until /reload", entry.place.key()),
        );
        true
    }
}

/// The programs that `app`'s config names.
fn named(app: &App) -> Vec<Entry> {
    let rows = &app.look.rows;
    let mut found: Vec<(Place, &RowScript)> = Vec::new();
    for which in Which::BOTH {
        match which.of(rows) {
            Row::Script(script) => found.push((Place::whole(which), script)),
            Row::Parts {
                left,
                center,
                right,
            } => {
                for (group, entries) in [
                    (Group::Left, left),
                    (Group::Center, center),
                    (Group::Right, right),
                ] {
                    found.extend(entries.iter().enumerate().filter_map(
                        |(at, entry)| match entry {
                            RowEntry::Script(script) => {
                                Some((Place::entry(which, group, at), script))
                            }
                            _ => None,
                        },
                    ));
                }
            }
            _ => {}
        }
    }
    found
        .into_iter()
        .map(|(place, script)| Entry {
            place,
            script: script.clone(),
            read: Vec::new(),
            started: None,
            running: false,
            failures: 0,
            off: false,
        })
        .collect()
}

/// What a program reads of `facts` from its environment.
fn reads(facts: &Facts, which: Which, columns: u16) -> Vec<(String, String)> {
    let own = [
        ("ROW", which.name().to_owned()),
        ("COLUMNS", columns.to_string()),
        ("BUSY", u8::from(facts.busy).to_string()),
    ];
    own.into_iter()
        .map(|(name, value)| (format!("{ROW_ENV_PREFIX}{name}"), value))
        .chain(RowValue::ALL.iter().filter_map(|value| {
            // A variable cannot hold a NUL, and a name in it may come from a repository.
            let text = display_safe(&facts.raw(*value)).replace('\0', "");
            Some((value.env()?, text))
        }))
        .collect()
}

/// Stops everything a run started, however the run ends.
#[cfg(unix)]
struct ProcessGroup(nix::unistd::Pid);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = nix::sys::signal::killpg(self.0, nix::sys::signal::Signal::SIGKILL);
    }
}

async fn run(
    script: RowScript,
    reads: Vec<(String, String)>,
    folder: Option<PathBuf>,
    most: usize,
) -> Result<Said, Failure> {
    let mut command = Command::new(&script.command);
    command
        .args(&script.args)
        .env_clear()
        .envs(
            std::env::vars_os()
                .filter(|(name, _)| name.to_str().is_some_and(|name| FORWARDED.contains(&name))),
        )
        .envs(reads)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(folder) = folder {
        command.current_dir(folder);
    }
    #[cfg(unix)]
    command.process_group(0);
    let failed = |error: io::Error| Failure::Start(format!("could not be started: {error}"));
    let mut child = command.spawn().map_err(failed)?;
    #[cfg(unix)]
    let _group = child
        .id()
        .map(|pid| ProcessGroup(nix::unistd::Pid::from_raw(pid as i32)));
    let stdout = child.stdout.take();
    let ended = async { tokio::join!(first_of(stdout), child.wait()) };
    let limit = Duration::from_secs(script.timeout_s.into());
    let Ok((output, status)) = tokio::time::timeout(limit, ended).await else {
        return Err(Failure::Run(format!(
            "timed out after {}s",
            script.timeout_s
        )));
    };
    let lost = |error: io::Error| Failure::Run(format!("could not be read: {error}"));
    let (output, status) = (output.map_err(lost)?, status.map_err(lost)?);
    if !status.success() {
        return Err(Failure::Run(match status.code() {
            Some(code) => format!("exited with {code}"),
            None => "was stopped by a signal".to_owned(),
        }));
    }
    let line = output.split(|byte| *byte == b'\n').next().unwrap_or(&[]);
    // One cut in the middle of a character is still text.
    let text = match std::str::from_utf8(line) {
        Ok(text) => text,
        Err(error) if line.len() == OUTPUT && error.error_len().is_none() => {
            std::str::from_utf8(&line[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return Err(Failure::Run("printed text that is not UTF-8".to_owned())),
    };
    Ok(read(text, most))
}

/// The start of what `from` gives, read to its end so that nothing blocks on writing it.
async fn first_of(from: Option<impl AsyncRead + Unpin>) -> io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let Some(mut from) = from else {
        return Ok(kept);
    };
    let mut buffer = [0; 1024];
    loop {
        let count = from.read(&mut buffer).await?;
        if count == 0 {
            return Ok(kept);
        }
        let room = OUTPUT - kept.len();
        kept.extend_from_slice(&buffer[..count.min(room)]);
    }
}

/// `line` as words in the roles its color codes name, at most `most` characters of it.
///
/// A code stands for a role, so that a program follows the theme. One that names no role,
/// such as an exact color, changes nothing.
fn read(line: &str, most: usize) -> Said {
    let mut said: Said = Vec::new();
    let (mut role, mut bold) = (Role::Dim, false);
    let mut left = most;
    let mut rest = line;
    while !rest.is_empty() && left > 0 {
        let (text, after) = match rest.find('\u{1b}') {
            Some(at) => rest.split_at(at),
            None => (rest, ""),
        };
        let text = display_safe(&text.replace('\t', " ")).into_owned();
        let text: String = text
            .chars()
            .filter(|ch| !ch.is_control())
            .take(left)
            .collect();
        left -= text.chars().count();
        if !text.is_empty() {
            match said
                .last_mut()
                .filter(|it| (it.role, it.bold) == (role, bold))
            {
                Some(word) => word.text.push_str(&text),
                None => said.push(Word { text, role, bold }),
            }
        }
        let (codes, after) = sequence(after);
        if let Some(codes) = codes {
            (role, bold) = set(codes, role, bold);
        }
        rest = after;
    }
    if said.iter().all(|word| word.text.trim().is_empty()) {
        return Vec::new();
    }
    said
}

/// The color codes of the escape sequence `text` starts with, when it is one that sets
/// them, and what follows it.
fn sequence(text: &str) -> (Option<&str>, &str) {
    let Some(rest) = text.strip_prefix('\u{1b}') else {
        return (None, text);
    };
    if let Some(body) = rest.strip_prefix('[') {
        return match body.find(|ch: char| ('\u{40}'..='\u{7e}').contains(&ch)) {
            Some(end) => {
                let codes = body[end..].starts_with('m').then_some(&body[..end]);
                (codes, &body[end + 1..])
            }
            None => (None, ""),
        };
    }
    // A string the terminal would act on, such as a window title or a link.
    if rest.starts_with([']', 'P', 'X', '^', '_']) {
        let body = &rest[1..];
        let bell = body.find('\u{7}').map(|at| (at, 1));
        let end = body.find("\u{1b}\\").map(|at| (at, 2));
        return match bell.into_iter().chain(end).min() {
            Some((at, len)) => (None, &body[at + len..]),
            None => (None, ""),
        };
    }
    let mut chars = rest.chars();
    chars.next();
    (None, chars.as_str())
}

fn set(codes: &str, mut role: Role, mut bold: bool) -> (Role, bool) {
    let mut codes = codes.split([';', ':']).map(|code| {
        if code.is_empty() {
            Some(0)
        } else {
            code.parse::<u16>().ok()
        }
    });
    while let Some(code) = codes.next() {
        match code {
            Some(0) => (role, bold) = (Role::Dim, false),
            Some(1) => bold = true,
            Some(22) => bold = false,
            Some(39) => role = Role::Dim,
            Some(code @ (38 | 48 | 58)) => match codes.next().flatten() {
                Some(5) => {
                    let named = match codes.next().flatten() {
                        Some(color @ 0..=7) => tone(30 + color),
                        Some(color @ 8..=15) => tone(82 + color),
                        _ => None,
                    };
                    if code == 38 {
                        role = named.unwrap_or(role);
                    }
                }
                Some(2) => {
                    codes.nth(2);
                }
                _ => {}
            },
            Some(code) => role = tone(code).unwrap_or(role),
            None => {}
        }
    }
    (role, bold)
}

/// The role a foreground color stands for.
fn tone(code: u16) -> Option<Role> {
    Some(match code {
        30 => Role::Faint,
        90 => Role::Dim,
        31 | 91 => Role::Alert,
        32 | 92 => Role::User,
        33 | 93 => Role::Warn,
        34 | 94 => Role::Steer,
        35 | 95 => Role::Agent,
        36 | 96 => Role::Accent,
        37 | 97 => Role::Prose,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
