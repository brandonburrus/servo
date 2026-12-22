//! The record of destinations the broker refused.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use servo_agent_sdk::{AuditSink, NetworkDenial, SessionId, TextRedactor};

#[cfg(target_os = "macos")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(target_os = "linux")]
const O_NOFOLLOW: i32 = 0o400_000;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
const O_NOFOLLOW: i32 = 0x0100;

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
        if let Some(sink) = &self.sink {
            sink.record(&NetworkDenial {
                session_id: self.session_id.clone(),
                command_id: redacted_command,
                host: redacted_host,
                port,
                reason: redacted_reason,
                timestamp_ms: u64::try_from(millis).unwrap_or(u64::MAX),
            });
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
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(O_NOFOLLOW)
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
