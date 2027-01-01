//! Starting `servo rpc` on another machine with `ssh`.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use servo_agent_plugin_sdk::helpers::program;
use servo_agent_plugin_sdk::protocol::connection::PROTOCOL as SESSION_PROTOCOL;
use servo_agent_plugin_sdk::protocol::rpc::{PROTOCOL, Welcome};
use tokio::io::AsyncReadExt as _;
use tokio::process::{Child, Command};

use super::link::Link;
use crate::args::Fail;
use crate::version::VERSION as SERVO_VERSION;

/// What the shell of the other machine exits with when it finds no program.
const NOT_FOUND: i32 = 127;

/// What `ssh` exits with when it is its own error.
const SSH_FAILED: i32 = 255;

/// What runs there. `ssh` starts no login shell, and without one a program that was installed
/// for one user, or a provider's key, is mostly not found. It is written so that every common
/// shell reads it alike.
const THERE: &str = "exec \"$SHELL\" -lc 'export PATH=\"$PATH:$HOME/.local/bin\"; \
                     command -v servo >/dev/null || exit 127; exec servo rpc'";

/// Starts a program that no `Ctrl+C` in this terminal ends, since most of those are for the
/// session on screen or for the owner's editor. `ssh` hears one all the same while it asks for
/// a passphrase.
const UNBROKEN: &str = "trap '' INT QUIT; exec \"$@\"";

/// How `ssh` tries by itself, beside what draws on the terminal: it asks for nothing, and does
/// not wait for long.
const BY_ITSELF: [&str; 2] = ["-oBatchMode=yes", "-oConnectTimeout=10"];

/// How long one such try may take, with the shell that starts there.
const TRIES: Duration = Duration::from_secs(30);

/// How long the first one may take. `ssh` can ask for a passphrase in it, and a server by itself
/// gives a person two minutes for that.
const GREETS: Duration = Duration::from_secs(3 * 60);

/// What `ssh` says when it could have gone on by asking.
const ASKS: [&str; 2] = ["Permission denied", "Host key verification failed"];

/// How much of what `ssh` said is looked at.
const SAID_MOST: usize = 16 * 1024;

/// What came of connecting again.
pub(super) enum Again {
    Connected(Link),
    /// The machine does not answer, and can later.
    NotYet,
    /// `ssh` has to ask the person something.
    Asks,
}

/// Why nobody answered.
struct Unanswered {
    fail: Fail,
    /// `ssh` did not get there.
    unreached: bool,
    /// What it said.
    said: String,
}

/// How `ssh` is called for `machine`. Its config says who connects, and how.
fn arguments(machine: &str) -> Vec<&str> {
    let options = [
        // No terminal there, whose settings would change what is sent.
        "-T",
        // A config that has these is for a shell of the owner's.
        "-oRemoteCommand=none",
        "-oClearAllForwardings=yes",
        // Otherwise a connection that is gone looks like one that has nothing to say.
        "-oServerAliveInterval=10",
        "-oServerAliveCountMax=3",
        // A name is a name, whatever it begins with.
        "--",
    ];
    options.into_iter().chain([machine, THERE]).collect()
}

/// Connect to `machine`. Until this answers, `ssh` may ask in the terminal for a passphrase, or
/// whether the machine is known.
pub(super) async fn connect(machine: &str) -> Result<(Link, Welcome), Fail> {
    let command = ssh(machine, &[])?;
    let greeted = tokio::select! {
        greeted = started(machine, command, true) => greeted.map_err(|why| why.fail)?,
        _ = tokio::signal::ctrl_c() => {
            let hint = format!("servo --on {machine} connects again");
            return Err(Fail::new("connecting was stopped", hint).exiting(130));
        }
    };
    speaks_as_we_do(machine, &greeted.1)?;
    Ok(greeted)
}

/// Connect to `machine` again. Only with `may_ask` is the terminal there for `ssh` to ask in.
pub(super) async fn connect_again(machine: &str, may_ask: bool) -> Result<Again, Fail> {
    let command = ssh(machine, if may_ask { &[] } else { &BY_ITSELF })?;
    let started = async {
        match may_ask {
            true => tokio::select! {
                started = started(machine, command, true) => Some(started),
                _ = tokio::signal::ctrl_c() => None,
            },
            false => {
                let tries = started(machine, command, false);
                tokio::time::timeout(TRIES, tries).await.ok()
            }
        }
    };
    match started.await {
        Some(Ok((link, welcome))) => {
            speaks_as_we_do(machine, &welcome)?;
            Ok(Again::Connected(link))
        }
        Some(Err(why)) => why.goes_on(),
        None if may_ask => Ok(Again::Asks),
        None => Ok(Again::NotYet),
    }
}

impl Unanswered {
    /// What to do about it when the machine answered before.
    fn goes_on(self) -> Result<Again, Fail> {
        match self.unreached {
            true if ASKS.iter().any(|asks| self.said.contains(asks)) => Ok(Again::Asks),
            true => Ok(Again::NotYet),
            false => Err(self.fail),
        }
    }
}

/// The owner's own `ssh`, which a project cannot stand in for.
fn ssh(machine: &str, options: &[&str]) -> Result<Command, Fail> {
    let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let found = program::find("ssh", &here)
        .map_err(|missing| Fail::new(missing.to_string(), missing.hint()))?;
    let mut command = Command::new("/bin/sh");
    command.args(["-c", UNBROKEN, "sh"]).arg(found);
    command.args(options).args(arguments(machine));
    Ok(command)
}

/// Start `command` and greet the Servo it leads to. What it says is shown until then if it
/// `shows`.
async fn started(
    machine: &str,
    mut command: Command,
    shows: bool,
) -> Result<(Link, Welcome), Unanswered> {
    let broken = |fail| Unanswered {
        fail,
        unreached: false,
        said: String::new(),
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            broken(Fail::new(
                format!("ssh could not be started: {error}"),
                "install OpenSSH, then try again",
            ))
        })?;
    let missing = || broken(Fail::new("ssh could not be read", "this is a bug in servo"));
    let into = child.stdin.take().ok_or_else(missing)?;
    let from = child.stdout.take().ok_or_else(missing)?;
    let hides = Arc::new(AtomicBool::new(!shows));
    let says = tokio::spawn(relay(child.stderr.take(), Arc::clone(&hides)));
    let greeted = tokio::time::timeout(GREETS, Link::greet(machine, from, into)).await;
    let Ok(greeted) = greeted else {
        return Err(Unanswered {
            fail: Fail::new(
                format!(
                    "{machine} did not answer in {} minutes",
                    GREETS.as_secs() / 60
                ),
                format!("ssh {machine} shows what it waits for"),
            )
            .exiting(1),
            unreached: true,
            said: String::new(),
        });
    };
    match greeted {
        Some(greeted) => {
            // From here on the terminal is the surface's to draw on.
            hides.store(true, Ordering::Release);
            tokio::spawn(outlives(child));
            Ok(greeted)
        }
        None => {
            let ended = child.wait().await.ok();
            // What it said last comes before what is made of it.
            let said = says.await.unwrap_or_default();
            Err(Unanswered {
                fail: unreached(machine, ended),
                unreached: matches!(ended.and_then(|it| it.code()), Some(SSH_FAILED) | None),
                said,
            })
        }
    }
}

/// Wait for `ssh`, which goes by itself once the connection has ended.
async fn outlives(mut child: Child) {
    let _ = child.wait().await;
}

/// Show what `ssh` says for as long as nothing else draws on the terminal, and keep how it
/// begins.
async fn relay(from: Option<tokio::process::ChildStderr>, hides: Arc<AtomicBool>) -> String {
    let Some(mut from) = from else {
        return String::new();
    };
    let (mut read, mut said) = (vec![0; 4096], Vec::new());
    while let Ok(more @ 1..) = from.read(&mut read).await {
        let more = &read[..more];
        said.extend(more.iter().take(SAID_MOST - said.len()));
        if !hides.load(Ordering::Acquire) {
            let mut shown = std::io::stderr();
            let _ = shown.write_all(more);
            let _ = shown.flush();
        }
    }
    String::from_utf8_lossy(&said).into_owned()
}

/// Why nobody answered, as far as how `ssh` ended says it.
fn unreached(machine: &str, ended: Option<ExitStatus>) -> Fail {
    match ended.and_then(|ended| ended.code()) {
        Some(NOT_FOUND) => Fail::new(
            format!("Servo was not found on {machine}"),
            format!(
                "install it there: ssh {machine}, then curl -fsSL https://getservo.dev/install.sh | sh"
            ),
        ),
        Some(SSH_FAILED) | None => Fail::new(
            format!("{machine} could not be reached"),
            format!("ssh {machine} shows whether SSH works without Servo"),
        ),
        // One from before it had `servo rpc` says so in its own words.
        Some(_) => Fail::new(
            format!("Servo on {machine} did not answer"),
            format!("update it there: ssh {machine}, then servo update"),
        ),
    }
    .exiting(1)
}

/// Refuse a Servo whose messages this one cannot read, and say which of them to update.
fn speaks_as_we_do(machine: &str, welcome: &Welcome) -> Result<(), Fail> {
    if welcome.protocol == PROTOCOL && welcome.session_protocol == Some(SESSION_PROTOCOL) {
        return Ok(());
    }
    let theirs = servo_agent_plugin_sdk::display_safe(&welcome.version).into_owned();
    // The number of an older one is lower, or was not said at all.
    let is_newer = welcome.protocol > PROTOCOL
        || (welcome.protocol == PROTOCOL && welcome.session_protocol > Some(SESSION_PROTOCOL));
    let hint = match is_newer {
        true => "update this one: servo update".to_owned(),
        false => format!("update it there: ssh {machine}, then servo update"),
    };
    let problem =
        format!("{machine} has Servo {theirs}, which this Servo {SERVO_VERSION} cannot attach to");
    Err(Fail::new(problem, hint).exiting(1))
}

#[cfg(test)]
mod tests;
