//! `logout`: whether sessions that run here end when the owner logs out.
//!
//! On Linux systemd decides that, and by what depends on where the terminal put its
//! programs. Those in the scope of the login, as over SSH, go by `KillUserProcesses`, and
//! lingering changes nothing for them. Those that a desktop started through the owner's
//! service manager end with it, which lingering keeps.

use std::process::Command;

use serde_json::json;

use super::super::report::{CheckResult, Status, check};
use super::{ProbeOutcome, run_bounded};

/// The setting that ends the owner's programs at logout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndsBy {
    KillUserProcesses,
    Linger,
}

/// What would end a session of this terminal, or `None` when nothing does, there is no
/// systemd, or it cannot be asked.
pub(crate) fn logout_probe() -> Option<EndsBy> {
    ends_by(
        &std::fs::read_to_string("/proc/self/cgroup").ok()?,
        loginctl,
    )
}

fn loginctl(args: &[&str]) -> Option<String> {
    let mut command = Command::new("loginctl");
    // No program is to be found by a relative entry of `PATH` in the project.
    command.args(args).current_dir("/");
    match run_bounded(command) {
        ProbeOutcome::Output {
            success: true,
            stdout,
            ..
        } => Some(stdout),
        _ => None,
    }
}

fn ends_by(cgroups: &str, ask: impl Fn(&[&str]) -> Option<String>) -> Option<EndsBy> {
    let (uid, unit) = cgroups.lines().find_map(place)?;
    if unit.starts_with("user@") {
        let user = ask(&["show-user", uid, "--property=Linger"])?;
        return (property(&user, "Linger") == "no").then_some(EndsBy::Linger);
    }
    if !(unit.starts_with("session-") && unit.ends_with(".scope")) {
        return None;
    }
    // Without a user it tells of logind itself.
    let logind = ask(&[
        "show-user",
        "--property=KillUserProcesses",
        "--property=KillOnlyUsers",
        "--property=KillExcludeUsers",
    ])?;
    if property(&logind, "KillUserProcesses") != "yes" {
        return None;
    }
    let user = ask(&["show-user", uid, "--property=Name"])?;
    let names = |key| property(&logind, key).split_whitespace();
    let listed = |key| names(key).any(|name| name == property(&user, "Name"));
    let spared = listed("KillExcludeUsers")
        || (names("KillOnlyUsers").next().is_some() && !listed("KillOnlyUsers"));
    (!spared).then_some(EndsBy::KillUserProcesses)
}

/// The user and the unit that a line of `/proc/self/cgroup` puts this process in.
fn place(line: &str) -> Option<(&str, &str)> {
    let (_, inside) = line.split_once(":/user.slice/user-")?;
    let (uid, inside) = inside.split_once(".slice/")?;
    Some((uid, inside.split('/').next()?))
}

/// The value of `key`, which is left out when it is empty.
fn property<'a>(shown: &'a str, key: &str) -> &'a str {
    shown
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        .unwrap_or_default()
}

/// A row only where there is something to warn about.
pub(crate) fn logout_check(ends_by: Option<EndsBy>) -> Option<CheckResult> {
    let (setting, why, hint) = match ends_by? {
        EndsBy::KillUserProcesses => (
            "KillUserProcesses",
            "KillUserProcesses is on in logind.conf",
            "to keep them running, set KillUserProcesses=no in /etc/systemd/logind.conf and restart the computer",
        ),
        EndsBy::Linger => (
            "Linger",
            "lingering is off for your user",
            "to keep them running, run loginctl enable-linger",
        ),
    };
    Some(check(
        "logout",
        Status::Warn,
        format!("running sessions end when you log out, because {why}"),
        Some(hint),
        json!({ "setting": setting }),
    ))
}

#[cfg(test)]
mod tests;
