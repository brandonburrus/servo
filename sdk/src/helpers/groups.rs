//! Records of the programs that a process started and that outlive it, so that a later one can
//! end what a killed `servo` left running.
//!
//! The record names both the child's process group and its process-start
//! identity. A record is only acted on after the owner is shown gone and the
//! group still belongs to the recorded child; a number that was reused by the
//! system for an unrelated process is never signaled.

use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use super::files::{create_private, private_dir, read_text};
use super::program::{self, End, Limits};

const EXTENSION: &str = "pid";
const VERSION: &str = "servo-mcp-pid-v1";
const GRACE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(20);
const MAX_RECORD_BYTES: u64 = 4096;

/// How long `ps` may take to answer. It needs some milliseconds, and one that is stuck must
/// hold up nobody.
const PS_LIMIT: Duration = Duration::from_secs(1);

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
    /// The child, whose number is that of its group too.
    pid: u32,
    start: String,
}

/// Record in `dir` that this process started `child` as the leader of a process group of its
/// own, for `label`, so that [`reap_stale`] finds the group once this process is gone.
///
/// Answers with the file, or `None` when the child has ended or cannot be told apart from
/// another one, which leaves nothing to record. This can block for a few seconds.
///
/// # Errors
///
/// The record cannot be written.
pub fn record(dir: &Path, label: &str, child: u32) -> io::Result<Option<PathBuf>> {
    let owner_pid = std::process::id();
    let (Probe::Found(owner_start), Probe::Found(start)) =
        (probe_identity(owner_pid), probe_identity(child))
    else {
        return Ok(None);
    };
    let record = Record {
        owner_pid,
        owner_start,
        pid: child,
        start,
    };
    let path = write_record(dir, label, &record)?;
    prune_ended(dir, &record, &path);
    Ok(Some(path))
}

fn write_record(dir: &Path, label: &str, record: &Record) -> io::Result<PathBuf> {
    private_dir(dir)?;
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(ErrorKind::NotADirectory.into());
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let unique = NEXT_RECORD.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let path = dir.join(format!(
        "{}-{}-{nanos}-{unique}.{EXTENSION}",
        record.owner_pid, record.pid
    ));
    create_private(&path)?.write_all(record_text(label, record).as_bytes())?;
    Ok(path)
}

fn record_text(label: &str, record: &Record) -> String {
    format!(
        "version={VERSION}\nowner_pid={}\nowner_start={}\npid={}\npgid={}\nstart={}\nserver={}\n",
        record.owner_pid,
        record.owner_start,
        record.pid,
        record.pid,
        record.start,
        label.escape_default()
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
        start: start.filter(|value| !value.is_empty())?,
    };
    // To a signal, 0 and 1 are other things than a group, and a larger number is a negative one.
    let is_group = (2..=i32::MAX.unsigned_abs()).contains(&record.pid);
    (is_group && pgid == Some(record.pid)).then_some(record)
}

/// End the groups that `dir` has records of and whose owners are gone. Answers with how many
/// were told to end. This can block for a few seconds.
///
/// # Errors
///
/// The folder is there and cannot be read.
pub fn reap_stale(dir: &Path) -> io::Result<usize> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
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
        match group_state(record.pid, &record.start) {
            Group::Gone | Group::Reused => {
                let _ = fs::remove_file(&path);
            }
            Group::Original => {
                if signal_group(record.pid, Signal::SIGTERM) {
                    reaped += 1;
                    pending.push((path, record));
                }
            }
            Group::Unknown => {}
        }
    }
    if pending.is_empty() {
        return Ok(0);
    }

    let deadline = std::time::Instant::now() + GRACE;
    loop {
        pending.retain(
            |(path, record)| match group_state(record.pid, &record.start) {
                Group::Original => {
                    if std::time::Instant::now() < deadline {
                        true
                    } else {
                        signal_group(record.pid, Signal::SIGKILL);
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
    Ok(reaped)
}

/// Drop records of this owner whose groups have ended, so normal reconnects do
/// not accumulate files between starts.
fn prune_ended(dir: &Path, own: &Record, keep: &Path) {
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
        if record.owner_pid != own.owner_pid || record.owner_start != own.owner_start {
            continue;
        }
        match group_state(record.pid, &record.start) {
            Group::Gone | Group::Reused => {
                let _ = fs::remove_file(&path);
            }
            Group::Original | Group::Unknown => {}
        }
    }
}

fn read_record(path: &Path) -> Option<Record> {
    parse_record(&read_text(path, MAX_RECORD_BYTES).ok()??)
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

/// Whether there was a group to signal, and it may be signalled.
fn signal_group(pgid: u32, signal: Signal) -> bool {
    killpg(Pid::from_raw(pgid as i32), signal).is_ok()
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
    let Ok(mut ps) = program::command("ps", Path::new("/")) else {
        return Probe::Unavailable;
    };
    ps.env("LC_ALL", "C")
        .args(["-o", "lstart=", "-p", &pid.to_string()]);
    let Ok(ran) = program::run(ps, b"", Limits::new(PS_LIMIT)) else {
        return Probe::Unavailable;
    };
    match ran.end {
        End::Exited(status) if status.success() => {
            match String::from_utf8_lossy(&ran.stdout).trim() {
                "" => Probe::Absent,
                start => Probe::Found(format!("ps:{start}")),
            }
        }
        End::Exited(status) if status.code() == Some(1) => Probe::Absent,
        _ => Probe::Unavailable,
    }
}

#[cfg(test)]
mod tests;
