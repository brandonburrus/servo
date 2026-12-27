//! `logout`: whether sessions that run here end when the owner logs out.
//!
//! A host leaves its terminal but not the scope that systemd made for the login. With
//! `KillUserProcesses` logind ends everything in that scope at logout, and lingering changes
//! nothing for it.

use std::process::Command;

use serde_json::json;

use super::super::report::{CheckResult, Status, check};
use super::{ProbeOutcome, run_bounded};

/// Whether logind ends what runs in this login when it is over. `false` where there is no
/// systemd, or where it does not say.
pub(crate) fn logout_probe() -> bool {
    std::fs::read_to_string("/proc/self/cgroup")
        .is_ok_and(|cgroups| ends_at_logout(&cgroups, loginctl).unwrap_or_default())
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

/// `None` is an answer that `loginctl` did not give.
fn ends_at_logout(cgroups: &str, ask: impl Fn(&[&str]) -> Option<String>) -> Option<bool> {
    let Some(owner) = cgroups.lines().find_map(login_of) else {
        return Some(false);
    };
    // Without a user it tells of logind itself.
    let logind = ask(&[
        "show-user",
        "--property=KillUserProcesses",
        "--property=KillOnlyUsers",
        "--property=KillExcludeUsers",
    ])?;
    if property(&logind, "KillUserProcesses")? != "yes" {
        return Some(false);
    }
    let user = ask(&["show-user", owner, "--property=Name"])?;
    let user = property(&user, "Name")?;
    // A list that is empty is left out.
    let names = |key| {
        property(&logind, key)
            .unwrap_or_default()
            .split_whitespace()
    };
    let listed = |key| names(key).any(|name| name == user);
    let only = names("KillOnlyUsers").next().is_some();
    Some(!listed("KillExcludeUsers") && (!only || listed("KillOnlyUsers")))
}

/// The user in whose login a line of `/proc/self/cgroup` puts this process.
fn login_of(line: &str) -> Option<&str> {
    let (_, inside) = line.split_once(":/user.slice/user-")?;
    let (owner, inside) = inside.split_once(".slice/")?;
    let unit = inside.split('/').next()?;
    (unit.starts_with("session-") && unit.ends_with(".scope")).then_some(owner)
}

fn property<'a>(shown: &'a str, key: &str) -> Option<&'a str> {
    shown
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
}

/// A row only where there is something to warn about.
pub(crate) fn logout_check(ends_at_logout: bool) -> Option<CheckResult> {
    ends_at_logout.then(|| {
        check(
            "logout",
            Status::Warn,
            "logging out ends running sessions, because KillUserProcesses is on in logind.conf",
            Some("to keep them running, set KillUserProcesses=no in /etc/systemd/logind.conf and restart the computer"),
            json!({ "kill_user_processes": true }),
        )
    })
}

#[cfg(test)]
mod tests;
