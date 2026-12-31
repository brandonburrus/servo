//! `servo secret`: list, store, show, and remove keychain-backed secrets.
//!
//! Only the plugin set is loaded, never a model or a provider credential, so
//! managing secrets works before a key exists. Values are read from stdin and
//! printed only by `get`; no value reaches an error message.

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::Command as Process;
use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;
#[cfg(unix)]
use std::thread::JoinHandle;

use servo_agent_core::{ConfigOverride, PluginSet};
use servo_agent_sdk::signals::SignalWatcher;
use servo_agent_sdk::{
    EmptyResult, Error as SdkError, METHOD_SECRET_RESOLVED, SecretName, SecretOwner,
    SecretResolvedParams, SecretStore, SecretValue,
};

use crate::args::{Fail, SecretArgs};
use crate::shim;
use crate::style;
use crate::verbs::Verb;
use crate::waits::Waits;

/// Run one `servo secret` form. Usage, configuration, and keychain failures
/// use the CLI's two-line error and exit 2; a missing secret on `get` exits 1
/// after printing the same two-line error shape.
pub(crate) fn run(args: SecretArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = crate::app::sources_for(verb.needs, overrides)?;
    let (_, plugins) = crate::app::load(verb, &sources)?;
    let store = store_of(&plugins)?;
    let _waits = Waits::say(crate::plugins::statuses(&plugins));
    let mut stdout = io::stdout().lock();
    match args {
        SecretArgs::Ls { json } => ls(store.as_ref(), json, &mut stdout),
        SecretArgs::Set { name } => set(store.as_ref(), &name, read_value, &mut stdout),
        SecretArgs::Get { name } => get(store.as_ref(), &name, &mut stdout, tell_session),
        SecretArgs::Rm { name } => rm(store.as_ref(), &name, &mut stdout),
    }
}

/// The registered store, or a two-line error for a build that links none. A
/// disabled plugin is refused before this, by the loader.
pub(crate) fn store_of(set: &PluginSet) -> Result<Arc<dyn SecretStore>, Fail> {
    set.secret_store().ok_or_else(|| {
        Fail::new(
            "this build has no secrets plugin, so no secret store is available",
            "build with the secrets plugin linked",
        )
    })
}

pub(crate) fn store_error(error: SdkError) -> Fail {
    match servo_agent_sdk::SecretError::try_from(error) {
        Ok(secret) => Fail::new(secret.problem, secret.hint),
        Err(other) => Fail::new(
            format!("the secret store failed: {other}"),
            "check that the system keychain is available",
        ),
    }
}

fn ls(store: &dyn SecretStore, json: bool, out: &mut dyn Write) -> Result<u8, Fail> {
    ls_at(store, json, out, jiff::Timestamp::now())
}

fn ls_at(
    store: &dyn SecretStore,
    json: bool,
    out: &mut dyn Write,
    now: jiff::Timestamp,
) -> Result<u8, Fail> {
    let entries = store.list().map_err(store_error)?;
    if json {
        for entry in &entries {
            let line = serde_json::to_string(entry).map_err(|error| {
                Fail::new(
                    format!("a secret could not be serialized: {error}"),
                    "this is a bug in servo",
                )
            })?;
            writeln!(out, "{line}").map_err(write_error)?;
        }
    } else {
        let rows = entries
            .iter()
            .map(|entry| {
                vec![
                    updated_cell(entry.updated_at.as_deref(), now),
                    entry.name.clone(),
                ]
            })
            .collect();
        let text = crate::table::render(vec!["LAST UPDATED".to_owned(), "NAME".to_owned()], rows);
        write!(out, "{text}").map_err(write_error)?;
    }
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// The date and time of a write in UTC, followed by how many whole days ago it
/// was. A store without a recorded write time shows `unknown`.
fn updated_cell(updated_at: Option<&str>, now: jiff::Timestamp) -> String {
    let Some(raw) = updated_at else {
        return "unknown".to_owned();
    };
    let Ok(updated) = raw.parse::<jiff::Timestamp>() else {
        return raw.to_owned();
    };
    let stamp = updated.strftime("%Y-%m-%d %H:%M UTC");
    let days = now.duration_since(updated).as_secs().max(0) / 86_400;
    let age = match days {
        1 => "1 day ago".to_owned(),
        days => format!("{days} days ago"),
    };
    format!("{stamp} ({age})")
}

/// `mcp/` holds the MCP plugin's OAuth logins, and `github/` the GitHub plugin's sign-in. The
/// plugins write them through this same store, so the refusal belongs to `set` here and not to the store.
/// `get` and `rm` take these names: they inspect and drop a login.
fn refuse_reserved(name: &str) -> Result<(), Fail> {
    let Some(name) = SecretName::parse(name) else {
        return Ok(());
    };
    let whose = match name.owner() {
        SecretOwner::McpLogin => "MCP logins",
        SecretOwner::GitHub => "the GitHub sign-in",
        _ => return Ok(()),
    };
    let logical = name.as_str();
    let prefix = logical.split_inclusive('/').next().unwrap_or(logical);
    Err(Fail::new(
        format!("{logical} is a reserved secret name"),
        format!("the {prefix} prefix is reserved for {whose}; store the value under another name"),
    ))
}

/// Store what `read` returns for `name`. A reserved name is refused first, so
/// nobody is asked for a value that cannot be stored. The guard `read` hands
/// back is held until the write is done.
fn set<G>(
    store: &dyn SecretStore,
    name: &str,
    read: impl FnOnce(&str) -> Result<(String, G), Fail>,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    refuse_reserved(name)?;
    let (raw, _guard) = read(name)?;
    let value = SecretValue::new(trim_value(raw)?);
    store.set(name, &value).map_err(store_error)?;
    writeln!(
        out,
        "{}",
        style::stdout(format_args!("Stored secret {name}."))
    )
    .map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// Print the value of `name`, once `announce` has let whatever captures the
/// output learn it. `announce` says whether anything was told.
fn get(
    store: &dyn SecretStore,
    name: &str,
    out: &mut dyn Write,
    announce: impl FnOnce(&str) -> Result<bool, Fail>,
) -> Result<u8, Fail> {
    match store.get(name).map_err(store_error)? {
        Some(value) => {
            // Whoever was told read the secret for itself, so a value replaced
            // since the read above is one it did not learn.
            if announce(name)? && store.get(name).map_err(store_error)?.as_ref() != Some(&value) {
                return Err(Fail::new(
                    "the secret was not printed: it changed while it was being read",
                    "run the command again",
                ));
            }
            out.write_all(value.expose_secret().as_bytes())
                .map_err(write_error)?;
            out.flush().map_err(write_error)?;
            Ok(0)
        }
        None => {
            let fail = Fail::new(
                format!("the secret {name} is not in the keychain"),
                format!("store it with servo secret set {name}"),
            );
            fail.print();
            Ok(1)
        }
    }
}

/// Inside a session, have it read the secret too before a byte of the value is
/// printed, so what it records of this output shows the redaction marker
/// (ADR-0074). The name is all that is sent. `false` is outside any session.
///
/// A session that cannot be reached is not one that stopped listening: a live
/// socket can be unlinked, so nothing is printed then either.
fn tell_session(name: &str) -> Result<bool, Fail> {
    if std::env::var_os("SERVO_SOCKET").is_none_or(|socket| socket.is_empty()) {
        return Ok(false);
    }
    let unheard = |why: &str| {
        Fail::new(
            format!("the secret was not printed: {why}"),
            "run it as a `!` command, or in a terminal of your own",
        )
    };
    shim::Client::from_env()
        .and_then(|client| {
            let params = SecretResolvedParams::new(client.token(), name);
            client.ask::<_, EmptyResult>(METHOD_SECRET_RESOLVED, params)
        })
        .map_err(|error| unheard(error.problem()))?
        .map(|_| true)
        .ok_or_else(|| unheard("the session at SERVO_SOCKET is gone"))
}

fn rm(store: &dyn SecretStore, name: &str, out: &mut dyn Write) -> Result<u8, Fail> {
    let line = if store.remove(name).map_err(store_error)? {
        format!("Removed secret {name}.")
    } else {
        format!("No secret named {name}.")
    };
    writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

fn write_error(error: io::Error) -> Fail {
    Fail::new(
        format!("the output could not be written: {error}"),
        "redirect stdout to a file or pipe",
    )
}

/// Read a value from stdin to keep under `name`, unseen on a terminal.
pub(crate) fn read_secret(name: &str) -> Result<SecretValue, Fail> {
    let (raw, _guard) = read_value(name)?;
    trim_value(raw).map(SecretValue::new)
}

/// Read a line that a person types without seeing it, after `prompt`, or all of stdin when that
/// is no terminal.
#[cfg(feature = "web")]
pub(crate) fn read_unseen(prompt: &str) -> Result<SecretValue, Fail> {
    let (raw, _guard) = read_after(prompt)?;
    trim_value(raw).map(SecretValue::new)
}

fn read_value(name: &str) -> Result<(String, EchoGuard), Fail> {
    read_after(&format!("Enter secret value for {name}: "))
}

/// Read the value from stdin. On a terminal the prompt goes to stderr and echo
/// is off. The raw input reaches `set`, which normalizes it once.
fn read_after(prompt: &str) -> Result<(String, EchoGuard), Fail> {
    let tty = io::stdin().is_terminal();
    let mut echo = EchoGuard::quiet(tty);
    // What is typed would show and stay in the scrollback.
    if tty && echo.shows() {
        return Err(Fail::new(
            "the value cannot be typed unseen here, because stty could not turn echo off",
            "pass it on stdin, such as servo secret set NAME < file",
        ));
    }
    let mut stdin = io::stdin().lock();
    let mut stderr = io::stderr();
    let result = read_value_from(prompt, &mut stdin, tty, &mut stderr)?;
    echo.restore_echo();
    Ok((result, echo))
}

fn read_value_from(
    asks: &str,
    reader: &mut dyn BufRead,
    tty: bool,
    prompt: &mut dyn Write,
) -> Result<String, Fail> {
    if tty {
        write!(prompt, "{}", style::stderr(asks)).map_err(write_error)?;
        prompt.flush().map_err(write_error)?;
    }
    let mut raw = String::new();
    let read = if tty {
        reader.read_line(&mut raw)
    } else {
        reader.read_to_string(&mut raw)
    };
    read.map_err(|error| {
        Fail::new(
            format!("the secret value could not be read from stdin: {error}"),
            "pass the value on stdin",
        )
    })?;
    if tty {
        writeln!(prompt).map_err(write_error)?;
        prompt.flush().map_err(write_error)?;
    }
    Ok(raw)
}

/// Remove one trailing line ending and refuse an empty value.
fn trim_value(mut raw: String) -> Result<String, Fail> {
    if let Some(stripped) = raw.strip_suffix('\n') {
        raw = stripped.strip_suffix('\r').unwrap_or(stripped).to_owned();
    }
    if raw.is_empty() {
        return Err(Fail::new(
            "the secret value is empty",
            "pass the value on stdin, without a trailing newline if you like",
        ));
    }
    Ok(raw)
}

/// Restore terminal settings however the read ends, including on a termination
/// signal.
struct EchoGuard {
    #[cfg(unix)]
    active: Option<ActiveEcho>,
}

impl EchoGuard {
    #[cfg(unix)]
    fn quiet(tty: bool) -> Self {
        Self {
            active: if tty { ActiveEcho::start() } else { None },
        }
    }

    #[cfg(not(unix))]
    fn quiet(tty: bool) -> Self {
        let _ = tty;
        Self {}
    }
}

impl EchoGuard {
    /// Whether what is typed shows.
    fn shows(&self) -> bool {
        #[cfg(unix)]
        return self.active.is_none();
        #[cfg(not(unix))]
        false
    }

    fn restore_echo(&mut self) {
        #[cfg(unix)]
        if let Some(active) = self.active.as_mut() {
            active.restore.restore();
        }
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        drop(self.active.take());
    }
}

#[cfg(unix)]
struct ActiveEcho {
    restore: TerminalRestore,
    watcher: InterruptWatcher,
}

#[cfg(unix)]
impl ActiveEcho {
    fn start() -> Option<Self> {
        let restore = TerminalRestore::save()?;
        let watcher = InterruptWatcher::install(restore.clone())?;
        let quiet = stty()?
            .arg("-echo")
            .status()
            .is_ok_and(|status| status.success());
        if !quiet {
            restore.restore();
            return None;
        }
        Some(Self { restore, watcher })
    }
}

#[cfg(unix)]
impl Drop for ActiveEcho {
    fn drop(&mut self) {
        self.watcher.stop();
        self.restore.restore();
    }
}

/// `stty`, which keeps this process's terminal as its standard input.
#[cfg(unix)]
fn stty() -> Option<Process> {
    servo_agent_sdk::helpers::program::find("stty", std::path::Path::new("/"))
        .ok()
        .map(Process::new)
}

#[cfg(unix)]
#[derive(Clone)]
struct TerminalRestore {
    saved: Arc<Mutex<Option<String>>>,
}

#[cfg(unix)]
impl TerminalRestore {
    fn save() -> Option<Self> {
        let output = stty()?
            .arg("-g")
            .stdin(std::process::Stdio::inherit())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let saved = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if saved.is_empty() {
            return None;
        }
        Some(Self {
            saved: Arc::new(Mutex::new(Some(saved))),
        })
    }

    fn take(&self) -> Option<String> {
        self.saved.lock().ok().and_then(|mut saved| saved.take())
    }

    fn restore(&self) {
        if let Some(saved) = self.take() {
            if let Some(mut stty) = stty() {
                let _ = stty.arg(saved).status();
            }
        }
    }
}

#[cfg(unix)]
struct InterruptWatcher {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

#[cfg(unix)]
impl InterruptWatcher {
    fn install(restore: TerminalRestore) -> Option<Self> {
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::Builder::new()
            .name("servo-secret-prompt".to_owned())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    let Some(mut signals) = SignalWatcher::install() else {
                        return;
                    };
                    let _ = ready.send(());
                    tokio::select! {
                        arrived = signals.recv() => {
                            if arrived.is_none() {
                                return;
                            }
                            restore.restore();
                            let mut stderr = io::stderr();
                            let _ = writeln!(stderr);
                            std::process::exit(130);
                        }
                        _ = &mut stopped => {}
                    }
                });
            })
            .ok()?;
        if ready_rx.recv().is_err() {
            let _ = handle.join();
            return None;
        }
        Some(Self {
            stop: Some(stop),
            handle: Some(handle),
        })
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(unix)]
impl Drop for InterruptWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
