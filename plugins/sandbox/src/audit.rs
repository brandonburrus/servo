//! The record of destinations the broker refused.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use servo_agent_plugin_sdk::{AuditSink, NetworkDenial, SessionId, TextRedactor, lock_beside};

#[derive(Clone)]
pub(crate) struct Audit {
    pub(crate) path: Option<PathBuf>,
    pub(crate) sink: Option<Arc<dyn AuditSink>>,
    pub(crate) session_id: Option<SessionId>,
    pub(crate) redactor: Option<Arc<dyn TextRedactor>>,
}

impl Audit {
    pub(crate) fn record(&self, host: &str, port: u16, reason: &str, command_id: Option<&str>) {
        let redact = |value: &str| match &self.redactor {
            Some(redactor) => redactor.redact(value),
            None => value.to_owned(),
        };
        let redacted_host = redact(host);
        let redacted_reason = redact(reason);
        let redacted_command = command_id.map(redact);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        let mut line = format!("{{\"event\":\"sandbox.network.denied\",\"ts_ms\":{millis}");
        if let Some(session_id) = &self.session_id {
            line.push_str(&format!(
                ",\"session_id\":{}",
                json_string(&session_id.to_string())
            ));
        }
        if let Some(command_id) = &redacted_command {
            line.push_str(&format!(",\"command_id\":{}", json_string(command_id)));
        }
        line.push_str(&format!(
            ",\"host\":{},\"port\":{port},\"reason\":{}}}\n",
            json_string(&redacted_host),
            json_string(&redacted_reason)
        ));
        // The session hears of it first, whatever becomes of the file.
        if let Some(sink) = &self.sink {
            sink.record(
                &NetworkDenial::new(
                    redacted_host,
                    port,
                    redacted_reason,
                    u64::try_from(millis).unwrap_or(u64::MAX),
                )
                .with_session_id(self.session_id.clone())
                .with_command_id(redacted_command),
            );
        }
        if let Some(path) = &self.path
            && let Err(error) = append_audit_line(path, line.as_bytes())
        {
            let message = redact(&format!("could not write sandbox network audit: {error}"));
            if let Some(sink) = &self.sink {
                sink.warning(&message);
            } else {
                eprintln!("{message}");
            }
        }
    }
}

/// Half of what the record may take. A file that holds more is kept as the earlier part,
/// in place of the one before it.
pub(crate) const FILE_LIMIT: u64 = 5 * 1024 * 1024;

/// Where the earlier part of the record at `path` is.
pub(crate) fn earlier(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// How long a line waits for the other sessions that write one. The program that was refused
/// waits as long for its answer.
const PATIENCE: Duration = Duration::from_secs(1);

/// The lock that every session on this computer writes under. It is a file of its own, which
/// no command can read: the record itself can be read, and whoever reads a file can lock it.
#[cfg(unix)]
fn locked(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(lock_beside(path))?;
    let give_up = Instant::now() + PATIENCE;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < give_up => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "another Servo holds its lock",
                ));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

fn append_audit_line(path: &Path, line: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            let metadata = std::fs::symlink_metadata(parent)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "audit log parent must be a real directory",
                ));
            }
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        let _lock = locked(path)?;
        if std::fs::symlink_metadata(path).is_ok_and(|there| there.len() >= FILE_LIMIT) {
            std::fs::rename(path, earlier(path))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(line)
    }
    #[cfg(not(unix))]
    {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        file.write_all(line)
    }
}

pub(crate) fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
