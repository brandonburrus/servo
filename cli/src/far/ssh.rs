//! Starting `servo rpc` on another machine with `ssh`.

use std::io::Write as _;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_sdk::protocol::connection::PROTOCOL as SESSION_PROTOCOL;
use servo_agent_sdk::protocol::rpc::{PROTOCOL, Welcome};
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
    let mut command = Command::new("sh");
    command.args(["-c", UNBROKEN, "sh", "ssh"]);
    command.args(arguments(machine));
    let greeted = tokio::select! {
        greeted = started(machine, command) => greeted?,
        _ = tokio::signal::ctrl_c() => {
            let hint = format!("servo --on {machine} connects again");
            return Err(Fail::new("connecting was stopped", hint).exiting(130));
        }
    };
    speaks_as_we_do(machine, &greeted.1)?;
    Ok(greeted)
}

/// Start `command` and greet the Servo it leads to.
async fn started(machine: &str, mut command: Command) -> Result<(Link, Welcome), Fail> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            Fail::new(
                format!("ssh could not be started: {error}"),
                "install OpenSSH, then try again",
            )
        })?;
    let missing = || Fail::new("ssh could not be read", "this is a bug in servo");
    let into = child.stdin.take().ok_or_else(missing)?;
    let from = child.stdout.take().ok_or_else(missing)?;
    let connected = Arc::new(AtomicBool::new(false));
    let says = tokio::spawn(relay(child.stderr.take(), Arc::clone(&connected)));
    match Link::greet(machine, from, into).await {
        Some(greeted) => {
            // From here on the terminal is the surface's to draw on.
            connected.store(true, Ordering::Release);
            tokio::spawn(outlives(child));
            Ok(greeted)
        }
        None => {
            let ended = child.wait().await.ok();
            // What it said last comes before what is made of it.
            let _ = says.await;
            Err(unreached(machine, ended))
        }
    }
}

/// Wait for `ssh`, which goes by itself once the connection has ended.
async fn outlives(mut child: Child) {
    let _ = child.wait().await;
}

/// Show what `ssh` says for as long as nothing else draws on the terminal.
async fn relay(from: Option<tokio::process::ChildStderr>, connected: Arc<AtomicBool>) {
    let Some(mut from) = from else { return };
    let mut said = vec![0; 4096];
    while let Ok(read @ 1..) = from.read(&mut said).await {
        if !connected.load(Ordering::Acquire) {
            let mut shown = std::io::stderr();
            let _ = shown.write_all(&said[..read]);
            let _ = shown.flush();
        }
    }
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
    let theirs = servo_agent_sdk::display_safe(&welcome.version).into_owned();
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
