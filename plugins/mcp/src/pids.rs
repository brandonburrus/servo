//! Records the stdio servers this process started so the next process can reap
//! any that outlive a killed `servo`.
//!
//! The record names both the child's process group and its process-start
//! identity. A record is only acted on after the owner is shown gone and the
//! group still belongs to the recorded child; a number that was reused by the
//! system for an unrelated process is never signaled.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

const EXTENSION: &str = "pid";
const VERSION: &str = "servo-mcp-pid-v1";
const GRACE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(20);
const MAX_RECORD_BYTES: u64 = 4096;

static NEXT_RECORD: AtomicU64 = AtomicU64::new(0);

/// A probe of one process's start identity.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Probe {
    Found(String),
    Absent,
    Unavailable,
}

/// Whether a recorded process group still belongs to the recorded child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Original,
    Gone,
    Reused,
    Unknown,
}

/// The values in one registry file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Record {
    owner_pid: u32,
    owner_start: String,
    pid: u32,
    pgid: u32,
    start: String,
}

/// Record a just-spawned child as the leader of `pgid` (its own process group).
///
/// Returns the record's path when the child's identity could be read. A child
/// that has already exited leaves nothing to reap and no record.
pub(crate) fn register(
    dir: Option<&Path>,
    server: &str,
    child_pid: Option<u32>,
) -> Option<PathBuf> {
    let (dir, pid) = (dir?, child_pid?);
    let owner_pid = std::process::id();
    let owner_start = match probe_identity(owner_pid) {
        Probe::Found(start) => start,
        _ => return None,
    };
    let start = match probe_identity(pid) {
        Probe::Found(start) => start,
        _ => return None,
    };
    match write_record(
        dir,
        server,
        &Record {
            owner_pid,
            owner_start: owner_start.clone(),
            pid,
            pgid: pid,
            start: start.clone(),
        },
    ) {
        Ok(path) => {
            prune_ended(dir, owner_pid, &owner_start, &path);
            Some(path)
        }
        Err(error) => {
            tracing::warn!(
                target: "servo_mcp",
                server,
                "could not record the server's process group: {error}"
            );
            None
        }
    }
}

fn write_record(dir: &Path, server: &str, record: &Record) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} is not a directory", dir.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Err(error) => return Err(error),
    }
    let _ = fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));

    let unique = NEXT_RECORD.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let path = dir.join(format!(
        "{}-{}-{nanos}-{unique}.{EXTENSION}",
        record.owner_pid, record.pid
    ));
    let body = record_text(server, record);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    use std::io::Write;
    let mut file = options.open(&path)?;
    file.write_all(body.as_bytes())?;
    Ok(path)
}

fn record_text(server: &str, record: &Record) -> String {
    format!(
        "version={VERSION}\nowner_pid={}\nowner_start={}\npid={}\npgid={}\nstart={}\nserver={}\n",
        record.owner_pid,
        record.owner_start,
        record.pid,
        record.pgid,
        record.start,
        server.escape_default()
    )
}

fn parse_record(text: &str) -> Option<Record> {
    let mut version = None;
    let mut owner_pid = None;
    let mut owner_start = None;
    let mut pid = None;
    let mut pgid = None;
    let mut start = None;
    for line in text.lines() {
        let (key, value) = line.split_once('=')?;
        match key {
            "version" => version = Some(value),
            "owner_pid" => owner_pid = value.parse::<u32>().ok(),
            "owner_start" => owner_start = Some(value.to_owned()),
            "pid" => pid = value.parse::<u32>().ok(),
            "pgid" => pgid = value.parse::<u32>().ok(),
            "start" => start = Some(value.to_owned()),
            "server" => {}
            _ => return None,
        }
    }
    if version != Some(VERSION) {
        return None;
    }
    let record = Record {
        owner_pid: owner_pid?,
        owner_start: owner_start.filter(|value| !value.is_empty())?,
        pid: pid?,
        pgid: pgid?,
        start: start.filter(|value| !value.is_empty())?,
    };
    (record.pid == record.pgid).then_some(record)
}

/// Reap children recorded by owners that are gone. Returns how many process
/// groups were signaled.
pub(crate) fn reap_stale(dir: &Path) -> usize {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(error) => {
            tracing::warn!(target: "servo_mcp", "could not read {}: {error}", dir.display());
            return 0;
        }
    };
    let mut pending: Vec<(PathBuf, Record)> = Vec::new();
    let mut reaped = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some(EXTENSION) {
            continue;
        }
        let Some(record) = read_record(&path) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        match probe_identity(record.owner_pid) {
            Probe::Found(start) if start == record.owner_start => continue,
            Probe::Unavailable => continue,
            _ => {}
        }
        match group_state(record.pgid, &record.start) {
            Group::Gone | Group::Reused => {
                let _ = fs::remove_file(&path);
            }
            Group::Original => {
                if signal_group(record.pgid, Signal::SIGTERM) {
                    reaped += 1;
                    pending.push((path, record));
                }
            }
            Group::Unknown => {}
        }
    }
    if pending.is_empty() {
        return 0;
    }

    let deadline = std::time::Instant::now() + GRACE;
    loop {
        pending.retain(
            |(path, record)| match group_state(record.pgid, &record.start) {
                Group::Original => {
                    if std::time::Instant::now() < deadline {
                        true
                    } else {
                        signal_group(record.pgid, Signal::SIGKILL);
                        let _ = fs::remove_file(path);
                        false
                    }
                }
                Group::Gone | Group::Reused => {
                    let _ = fs::remove_file(path);
                    false
                }
                Group::Unknown => {
                    let _ = fs::remove_file(path);
                    false
                }
            },
        );
        if pending.is_empty() {
            break;
        }
        std::thread::sleep(POLL);
    }
    reaped
}

/// Drop records of this owner whose groups have ended, so normal reconnects do
/// not accumulate files between starts.
fn prune_ended(dir: &Path, owner_pid: u32, owner_start: &str, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep
            || path.extension().and_then(|extension| extension.to_str()) != Some(EXTENSION)
        {
            continue;
        }
        let Some(record) = read_record(&path) else {
            continue;
        };
        if record.owner_pid != owner_pid || record.owner_start != owner_start {
            continue;
        }
        match group_state(record.pgid, &record.start) {
            Group::Gone | Group::Reused => {
                let _ = fs::remove_file(&path);
            }
            Group::Original | Group::Unknown => {}
        }
    }
}

fn read_record(path: &Path) -> Option<Record> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_RECORD_BYTES {
        return None;
    }
    parse_record(&fs::read_to_string(path).ok()?)
}

fn group_exists(pgid: u32) -> Result<bool, Errno> {
    match killpg(Pid::from_raw(pgid as i32), None) {
        Ok(()) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(error) => Err(error),
    }
}

fn group_state(pgid: u32, start: &str) -> Group {
    match group_exists(pgid) {
        Ok(false) => return Group::Gone,
        Ok(true) => {}
        Err(_) => return Group::Unknown,
    }
    match probe_identity(pgid) {
        Probe::Found(current) if current != start => Group::Reused,
        Probe::Found(_) | Probe::Absent => Group::Original,
        Probe::Unavailable => Group::Unknown,
    }
}

fn signal_group(pgid: u32, signal: Signal) -> bool {
    match killpg(Pid::from_raw(pgid as i32), signal) {
        Ok(()) => true,
        Err(Errno::ESRCH) => false,
        Err(error) => {
            tracing::warn!(
                target: "servo_mcp",
                "could not reap stale MCP process group {pgid}: {error}"
            );
            false
        }
    }
}

fn probe_identity(pid: u32) -> Probe {
    if let Some(probe) = linux_probe(pid) {
        return probe;
    }
    ps_probe(pid)
}

/// Linux exposes an exact start tick; elsewhere `ps` prints a start time to the
/// second.
fn linux_probe(pid: u32) -> Option<Probe> {
    #[cfg(target_os = "linux")]
    {
        if !Path::new("/proc/self/stat").exists() {
            return None;
        }
        let path = format!("/proc/{pid}/stat");
        match fs::read_to_string(path) {
            Ok(raw) => {
                let close = raw.rfind(')')?;
                let rest = raw.get(close + 2..)?;
                let ticks = rest.split_whitespace().nth(19)?;
                Some(Probe::Found(format!("linux:{ticks}")))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Probe::Absent),
            Err(_) => Some(Probe::Unavailable),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

fn ps_probe(pid: u32) -> Probe {
    let output = std::process::Command::new("ps")
        .env("LC_ALL", "C")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let start = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if start.is_empty() {
                Probe::Absent
            } else {
                Probe::Found(format!("ps:{start}"))
            }
        }
        Ok(output) if output.status.code() == Some(1) => Probe::Absent,
        _ => Probe::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    fn spawn_group() -> (u32, std::process::Child) {
        use std::os::unix::process::CommandExt;
        let child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("spawns sleep");
        (child.id(), child)
    }

    fn wait_gone(pid: u32) {
        for _ in 0..50 {
            if probe_identity(pid) == Probe::Absent {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("process {pid} did not end");
    }

    fn write_test_record(
        dir: &Path,
        server: &str,
        child: u32,
        owner_pid: u32,
        owner_start: &str,
    ) -> PathBuf {
        let start = match probe_identity(child) {
            Probe::Found(start) => start,
            other => panic!("child identity unavailable: {other:?}"),
        };
        write_record(
            dir,
            server,
            &Record {
                owner_pid,
                owner_start: owner_start.to_owned(),
                pid: child,
                pgid: child,
                start,
            },
        )
        .expect("writes record")
    }

    #[test]
    fn a_record_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let (pid, mut child) = spawn_group();
        let record = Record {
            owner_pid: 123,
            owner_start: "owner".to_owned(),
            pid,
            pgid: pid,
            start: "child".to_owned(),
        };
        let path = write_record(dir.path(), "demo", &record).unwrap();
        assert_eq!(read_record(&path), Some(record));
        assert_eq!(parse_record("version=other\n"), None);
        assert_eq!(
            parse_record("version=servo-mcp-pid-v1\npid=1\npgid=2\n"),
            None
        );
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn an_absent_owner_makes_the_record_stale_and_reaping_stops_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let owner = 4_194_305;
        assert_eq!(probe_identity(owner), Probe::Absent);
        let (pid, mut child) = spawn_group();
        let path = write_test_record(dir.path(), "demo", pid, owner, "dead-owner");

        assert_eq!(reap_stale(dir.path()), 1);
        child.wait().unwrap();
        wait_gone(pid);
        assert!(!path.exists());
    }

    #[test]
    fn an_owner_number_reused_by_another_process_does_not_keep_a_stale_group_alive() {
        let dir = tempfile::tempdir().unwrap();
        let (pid, mut child) = spawn_group();
        let owner = std::process::id();
        let path = write_test_record(dir.path(), "demo", pid, owner, "a previous servo process");

        assert_eq!(reap_stale(dir.path()), 1);
        child.wait().unwrap();
        wait_gone(pid);
        assert!(!path.exists());
    }

    #[test]
    fn a_live_owner_keeps_its_server_running() {
        let dir = tempfile::tempdir().unwrap();
        let (pid, mut child) = spawn_group();
        let owner = std::process::id();
        let owner_start = match probe_identity(owner) {
            Probe::Found(start) => start,
            other => panic!("owner identity unavailable: {other:?}"),
        };
        let path = write_test_record(dir.path(), "demo", pid, owner, &owner_start);

        assert_eq!(reap_stale(dir.path()), 0);
        assert!(path.exists());
        match probe_identity(pid) {
            Probe::Found(_) => {}
            other => panic!("child should still run: {other:?}"),
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let _ = fs::remove_file(path);
    }

    #[test]
    fn a_reused_child_number_is_never_signaled_and_its_record_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (pid, mut child) = spawn_group();
        let owner = std::process::id();
        let owner_start = match probe_identity(owner) {
            Probe::Found(start) => start,
            other => panic!("owner identity unavailable: {other:?}"),
        };
        let record = Record {
            owner_pid: owner,
            owner_start: owner_start.clone(),
            pid,
            pgid: pid,
            start: "a previous incarnation".to_owned(),
        };
        let path = write_record(dir.path(), "demo", &record).unwrap();
        // Simulate a dead owner so only the child's identity protects the group.
        let dead = Command::new("true").spawn().unwrap();
        let dead_pid = dead.id();
        let mut dead = dead;
        dead.wait().unwrap();
        wait_gone(dead_pid);
        let path_dead = write_record(
            dir.path(),
            "demo",
            &Record {
                owner_pid: dead_pid,
                owner_start: "gone".to_owned(),
                ..record.clone()
            },
        )
        .unwrap();
        assert_eq!(reap_stale(dir.path()), 0);
        assert!(!path_dead.exists());
        assert!(!path.exists() || read_record(&path).is_some());
        match probe_identity(pid) {
            Probe::Found(_) => {}
            other => panic!("unrelated group was signaled: {other:?}"),
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let _ = fs::remove_file(path);
    }

    #[test]
    fn registering_prunes_ended_groups_for_the_same_owner() {
        let dir = tempfile::tempdir().unwrap();
        let (dead, mut dead_child) = spawn_group();
        let owner = std::process::id();
        let owner_start = match probe_identity(owner) {
            Probe::Found(start) => start,
            other => panic!("owner identity unavailable: {other:?}"),
        };
        let old = write_test_record(dir.path(), "old", dead, owner, &owner_start);
        dead_child.kill().unwrap();
        dead_child.wait().unwrap();
        wait_gone(dead);

        let (live, mut live_child) = spawn_group();
        let new = register(Some(dir.path()), "new", Some(live)).expect("records the live child");
        assert!(!old.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(read_record(&new).unwrap().pid, live);

        live_child.kill().unwrap();
        live_child.wait().unwrap();
        fs::remove_file(new).unwrap();
    }
}
