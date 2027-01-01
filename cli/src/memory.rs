//! How much memory the running parts of Servo use.
//!
//! A session goes on in a process of its own, so what this one uses says little. The
//! numbers are the memory each process has resident, which the system tells of any process
//! of the same person.

use std::collections::BTreeSet;
use std::path::Path;

use servo_agent_core::host::HostFiles;

/// What the processes of the sessions that run now use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sessions {
    pub(crate) running: usize,
    /// All of them together, or `None` when one of them could not be measured.
    pub(crate) bytes: Option<u64>,
}

/// Measure the sessions that run under the Servo home `home`.
pub(crate) fn of_sessions(home: &Path) -> Sessions {
    let hosts = HostFiles::new(home).list().map(|found| found.hosts);
    let pids: BTreeSet<u32> = hosts
        .unwrap_or_default()
        .into_iter()
        .map(|host| host.pid)
        .collect();
    Sessions {
        running: pids.len(),
        bytes: pids.into_iter().map(of_process).sum(),
    }
}

/// What this process uses.
pub(crate) fn of_this() -> Option<u64> {
    of_process(std::process::id())
}

#[cfg(target_os = "linux")]
fn of_process(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    kib(line.trim().strip_suffix("kB")?)
}

#[cfg(not(target_os = "linux"))]
fn of_process(pid: u32) -> Option<u64> {
    let told = servo_agent_plugin_sdk::helpers::program::command("ps", Path::new("/"))
        .ok()?
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    kib(std::str::from_utf8(&told.stdout).ok()?)
}

/// What each of `pids` takes together with all that it started. One that has ended is left out.
pub(crate) fn with_children(pids: &[u32]) -> Vec<(u32, u64)> {
    let all = processes();
    let whole = pids.iter().filter_map(|pid| {
        let mut tree = vec![*pid];
        let mut bytes = all.iter().find(|process| process.0 == *pid)?.2;
        let mut at = 0;
        while let Some(parent) = tree.get(at).copied() {
            for (child, _, takes) in all.iter().filter(|process| process.1 == parent) {
                if !tree.contains(child) {
                    tree.push(*child);
                    bytes += takes;
                }
            }
            at += 1;
        }
        Some((*pid, bytes))
    });
    whole.collect()
}

/// Every process with its parent and the bytes that it takes.
#[cfg(target_os = "linux")]
fn processes() -> Vec<(u32, u32, u64)> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let pids = entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok());
    let read = pids.filter_map(|pid: u32| {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let field = |name| status.lines().find_map(|line| line.strip_prefix(name));
        let parent = field("PPid:")?.trim().parse().ok()?;
        let bytes = field("VmRSS:").and_then(|line| kib(line.trim().strip_suffix("kB")?));
        Some((pid, parent, bytes.unwrap_or(0)))
    });
    read.collect()
}

#[cfg(not(target_os = "linux"))]
fn processes() -> Vec<(u32, u32, u64)> {
    let told = servo_agent_plugin_sdk::helpers::program::command("ps", Path::new("/"))
        .ok()
        .and_then(|mut ps| ps.args(["-axo", "pid=,ppid=,rss="]).output().ok());
    let told = told.map(|told| told.stdout).unwrap_or_default();
    let told = String::from_utf8_lossy(&told);
    let read = told.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let mut next = || words.next();
        let (pid, parent) = (next()?.parse().ok()?, next()?.parse().ok()?);
        Some((pid, parent, kib(next()?)?))
    });
    read.collect()
}

/// The bytes that `said` KiB are.
fn kib(said: &str) -> Option<u64> {
    said.trim().parse::<u64>().ok()?.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_that_runs_is_measured() {
        let used = of_this().expect("this process runs");
        assert!((1024 * 1024..1 << 40).contains(&used), "{used}");
        assert_eq!(of_process(u32::MAX / 2), None);
    }

    #[test]
    fn a_process_counts_with_all_that_it_started() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 30 & sleep 30"])
            .spawn()
            .expect("it starts");
        let own = with_children(&[child.id()]);
        let whole = with_children(&[std::process::id(), u32::MAX / 2]);
        child.kill().expect("it ends");
        child.wait().expect("it ended");
        assert_eq!((own.len(), whole.len()), (1, 1));
        assert!(whole[0].1 >= own[0].1 + 1024 * 1024, "{own:?} {whole:?}");
    }

    #[test]
    fn a_home_where_nothing_runs_uses_nothing() {
        let home = tempfile::tempdir().expect("temp dir");
        let nothing = Sessions {
            running: 0,
            bytes: Some(0),
        };
        assert_eq!(of_sessions(home.path()), nothing);
    }
}
