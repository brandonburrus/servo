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
    let told = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    kib(std::str::from_utf8(&told.stdout).ok()?)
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
    fn a_home_where_nothing_runs_uses_nothing() {
        let home = tempfile::tempdir().expect("temp dir");
        let nothing = Sessions {
            running: 0,
            bytes: Some(0),
        };
        assert_eq!(of_sessions(home.path()), nothing);
    }
}
