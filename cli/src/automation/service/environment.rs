//! The owner's environment, as their login shell makes it.
//!
//! What launchd and systemd start has little of it: no `PATH` of the owner's, and none of the
//! keys that a shell profile exports.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long the profile of a shell may take.
const PATIENCE: Duration = Duration::from_secs(10);

/// What stands before and after the variables. A profile can print things of its own.
const EDGE: &[u8] = b"\0servo-environment\0";

/// Variables that are of the shell that was asked, or of a process of Servo's.
const NOT_THEIRS: [&str; 7] = [
    super::PART,
    "_",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "SERVO_HOME",
    "SERVO_SESSION_ID",
];

/// Every variable that a shell has, by name.
pub(super) type Environment = BTreeMap<OsString, OsString>;

/// Print this process's environment for [`of_shell`].
pub(super) fn print() -> std::io::Result<()> {
    let mut all = EDGE.to_vec();
    for (name, value) in std::env::vars_os() {
        all.extend_from_slice(name.as_bytes());
        all.push(b'=');
        all.extend_from_slice(value.as_bytes());
        all.push(0);
    }
    all.extend_from_slice(EDGE);
    let mut out = std::io::stdout().lock();
    out.write_all(&all)?;
    out.flush()
}

/// The shell that the owner logs in with.
pub(super) fn shell() -> PathBuf {
    let named = std::env::var_os("SHELL").filter(|shell| !shell.is_empty());
    let account = || {
        let user = nix::unistd::User::from_uid(nix::unistd::getuid());
        user.ok().flatten().map(|user| user.shell)
    };
    let shell = named.map(PathBuf::from).or_else(account);
    shell.unwrap_or_else(|| "/bin/sh".into())
}

/// What `shell` exports once it has read its profile, or nothing when it does not say. It is
/// asked by having it run `servo`, which prints it.
pub(super) fn of_shell(shell: &Path, servo: &Path) -> Option<Environment> {
    asked(shell, servo, PATIENCE)
}

fn asked(shell: &Path, servo: &Path, patience: Duration) -> Option<Environment> {
    let servo = servo.to_str().filter(|path| !path.contains(['\'', '\\']))?;
    // Every shell reads single quotes in the same way.
    let command = format!("'{servo}' automation serve");
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", &command])
        .env(super::PART, super::ENVIRONMENT)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let found = read(&mut child, patience);
    let _ = child.kill();
    let _ = child.wait();
    found
}

fn read(child: &mut Child, patience: Duration) -> Option<Environment> {
    let mut out = child.stdout.take()?;
    let (told, said) = mpsc::channel();
    // It is left behind when something the profile started keeps the pipe open.
    std::thread::spawn(move || {
        let mut piece = [0; 8192];
        while let Ok(size @ 1..) = out.read(&mut piece) {
            if told.send(piece[..size].to_vec()).is_err() {
                return;
            }
        }
    });
    let give_up = Instant::now() + patience;
    let mut all = Vec::new();
    loop {
        let left = give_up.saturating_duration_since(Instant::now());
        all.extend(said.recv_timeout(left).ok()?);
        if let Some(found) = parse(&all) {
            return Some(found);
        }
    }
}

/// The variables between the two edges in `said`, once both are there.
fn parse(said: &[u8]) -> Option<Environment> {
    let edge = |from: &[u8]| from.windows(EDGE.len()).position(|part| part == EDGE);
    let said = &said[edge(said)? + EDGE.len()..];
    // The byte that ends the last variable is not the one that the edge begins with.
    let said = &said[..edge(said)?];
    let pairs = said.split(|byte| *byte == 0).filter_map(|pair| {
        let at = pair.iter().position(|byte| *byte == b'=')?;
        let name = OsString::from_vec(pair[..at].to_vec());
        let value = OsString::from_vec(pair[at + 1..].to_vec());
        let theirs = !NOT_THEIRS.iter().any(|not| name == OsStr::new(not));
        theirs.then_some((name, value))
    });
    Some(pairs.collect())
}

#[cfg(test)]
mod tests;
