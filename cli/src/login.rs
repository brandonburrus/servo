//! What systemd does with the programs of an owner who logs out of Linux.
//!
//! A terminal of a login over SSH or on a console is in the scope of that login. With
//! `KillUserProcesses` logind ends everything in there at logout, however far a program is from
//! its terminal. What is in the owner's service manager goes on until they are logged in
//! nowhere, and with lingering for as long as the computer runs. So a host moves there where its
//! login would take it along, and only there: without `KillUserProcesses` a login's scope is
//! where a program lasts longest.

use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::unistd::getuid;
use servo_agent_sdk::helpers::program;

use crate::doctor::{ProbeOutcome, run_bounded};

/// How long a move may take that systemd has agreed to.
const TO_MOVE: Duration = Duration::from_secs(1);
const NEXT_LOOK: Duration = Duration::from_millis(2);

/// The service manager of the owner, as `busctl` names it.
const MANAGER: [&str; 3] = [
    "org.freedesktop.systemd1",
    "/org/freedesktop/systemd1",
    "org.freedesktop.systemd1.Manager",
];

/// Why the sessions of a terminal end when its owner logs out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ends {
    /// With their login, because logind ends all that is in it and they cannot leave it.
    WithTheLogin,
    /// With the owner's last login, because their service manager ends then.
    WithTheLast,
}

/// Where systemd has a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place<'a> {
    /// In the scope of a login of this user.
    Login(&'a str),
    /// In the service manager of this user, as what a desktop starts is.
    Manager(&'a str),
}

/// Why a session that is started here ends at logout. Nothing where it goes on, where there is
/// no systemd, and where that does not say.
pub(crate) fn ends() -> Option<Ends> {
    ends_at_logout(&cgroups()?, &owner(), ask)
}

/// Leave the login that this process is in for the service manager of its owner, if the login
/// would take it along. Without one it stays where it is, which `servo doctor` tells of.
///
/// Children stay where they were started, so this has to be over before there are any.
pub(crate) fn leave() {
    let Some(cgroups) = cgroups() else { return };
    let asked = move_out(&cgroups, &owner(), std::process::id(), &scope(), ask);
    if !asked {
        return;
    }
    // It has only taken the order.
    let give_up = Instant::now() + TO_MOVE;
    while self::cgroups().is_some_and(|now| now == cgroups) && Instant::now() < give_up {
        sleep(NEXT_LOOK);
    }
}

fn cgroups() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::fs::read_to_string("/proc/self/cgroup").ok()
}

fn owner() -> String {
    getuid().to_string()
}

/// A name that no other scope has, one of an earlier process with this number included.
fn scope() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().as_millis();
    format!("servo-session-{}-{now}.scope", std::process::id())
}

/// The command that asks `program` of systemd's, when there is one that the commands of a
/// session in the folder that this process was started in cannot have put there.
fn asking(program: &str, args: &[&str]) -> Option<Command> {
    let work = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let mut command = program::command(program, &work).ok()?;
    command.args(args);
    Some(command)
}

/// What a program of systemd's answers, or nothing when it cannot.
fn ask(program: &str, args: &[&str]) -> Option<String> {
    match run_bounded(asking(program, args)?) {
        ProbeOutcome::Output {
            success: true,
            stdout,
            ..
        } => Some(stdout),
        _ => None,
    }
}

fn ends_at_logout(
    cgroups: &str,
    me: &str,
    ask: impl Fn(&str, &[&str]) -> Option<String>,
) -> Option<Ends> {
    let owner = match place(cgroups)? {
        Place::Manager(owner) => owner,
        Place::Login(owner) => {
            if !kills(owner, &ask)? {
                return None;
            }
            let [name, path, interface] = MANAGER;
            let version = ["--user", "get-property", name, path, interface, "Version"];
            if owner != me || ask("busctl", &version).is_none() {
                return Some(Ends::WithTheLogin);
            }
            owner
        }
    };
    let user = ask("loginctl", &["show-user", owner, "--property=Linger"])?;
    (property(&user, "Linger")? == "no").then_some(Ends::WithTheLast)
}

/// Ask for the process `pid` to be moved to a new `scope` in the service manager of `me`, if it
/// is in a login that would end it. Whether that was agreed to.
fn move_out(
    cgroups: &str,
    me: &str,
    pid: u32,
    scope: &str,
    ask: impl Fn(&str, &[&str]) -> Option<String>,
) -> bool {
    // In the login of somebody else, as after `su`, there is no manager to go to.
    if place(cgroups) != Some(Place::Login(me)) || kills(me, &ask) != Some(true) {
        return false;
    }
    let pid = pid.to_string();
    let start = |properties: &[&[&str]]| {
        let mut args = vec!["--user", "call"];
        args.extend(MANAGER);
        args.extend(["StartTransientUnit", "ssa(sv)a(sa(sv))", scope, "fail"]);
        let count = properties.len().to_string();
        args.push(&count);
        args.extend(properties.iter().copied().flatten());
        args.push("0");
        ask("busctl", &args).is_some()
    };
    let what = ["Description", "s", "Servo session"];
    let who = ["PIDs", "au", "1", &pid];
    let forget = ["CollectMode", "s", "inactive-or-failed"];
    // Otherwise a build that runs out of memory takes the session along. Before 253 systemd
    // does not know the word for a scope, and does no such thing.
    let spare = ["OOMPolicy", "s", "continue"];
    start(&[&what, &who, &forget, &spare]) || start(&[&what, &who, &forget])
}

/// Whether logind ends what a login of `owner` leaves behind. `None` is an answer that
/// `loginctl` did not give.
fn kills(owner: &str, ask: &impl Fn(&str, &[&str]) -> Option<String>) -> Option<bool> {
    // Without a user it tells of logind itself.
    let logind = ask(
        "loginctl",
        &[
            "show-user",
            "--property=KillUserProcesses",
            "--property=KillOnlyUsers",
            "--property=KillExcludeUsers",
        ],
    )?;
    if property(&logind, "KillUserProcesses")? != "yes" {
        return Some(false);
    }
    let user = ask("loginctl", &["show-user", owner, "--property=Name"])?;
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

/// Where `/proc/self/cgroup` says that a process is, when that has to do with a login.
fn place(cgroups: &str) -> Option<Place<'_>> {
    cgroups.lines().find_map(|line| {
        let (_, inside) = line.split_once(":/user.slice/user-")?;
        let (owner, inside) = inside.split_once(".slice/")?;
        let unit = inside.split('/').next()?;
        if unit.starts_with("session-") && unit.ends_with(".scope") {
            return Some(Place::Login(owner));
        }
        let manager = unit.strip_prefix("user@")?.strip_suffix(".service")?;
        (manager == owner).then_some(Place::Manager(owner))
    })
}

fn property<'a>(shown: &'a str, key: &str) -> Option<&'a str> {
    shown
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
}

#[cfg(test)]
mod tests;
