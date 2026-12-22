//! Local diagnostic log file: `<servo_home>/logs/servo.log`.
//!
//! The file records the same committed events the telemetry pipeline observes,
//! filtered by a local level. It shares F16's redaction rules and never
//! serializes raw event JSON: each record is a fixed line shape built from an
//! allowlist of fields. A write failure disables the file for the process and
//! reports one warning rather than failing a turn or a tool.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_agent_sdk::{EventPayload, HookPoint, SessionId, ToolCall};

use crate::clock::{local_date, next_local_midnight, rfc3339_millis};
use crate::config::LogLevel;
use crate::observation::{FieldValue, Observation};
use crate::plugins::RedactionBoundary;
use crate::redact::Redactions;

/// The fixed text used for the one warning a failed local log reports.
pub const LOGGING_WARNING_CODE: &str = "logging.file";
/// Fixed operator-facing detail; it never carries a path or an OS message.
pub const LOGGING_WARNING_MESSAGE: &str =
    "local log file could not be written; lines are lost until a retry succeeds";

const LOG_DIR: &str = "logs";
const ACTIVE_LOG: &str = "servo.log";
const LOCK_FILE: &str = ".servo.log.lock";
const ARCHIVE_PREFIX: &str = "servo.log.";
const KEPT_ARCHIVES: usize = 6;
const LOCK_WAIT: Duration = Duration::from_millis(100);
const LOCK_POLL: Duration = Duration::from_millis(1);
/// How long the sink waits after a failed write before it tries again, doubled
/// for each failure in a row up to [`RETRY_MAX`].
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// A sink that failed and is not tried again before `delay` has passed.
#[derive(Clone, Copy, Debug)]
struct Pause {
    since: SystemTime,
    delay: Duration,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner")
            .field("logs_dir", &self.logs_dir)
            .field("pause", &self.pause)
            .finish()
    }
}

/// Snapshot of the local log's current on-disk state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogStatus {
    /// The active file path.
    pub path: PathBuf,
    /// Bytes in the active file, or zero when it does not exist.
    pub size_bytes: u64,
    /// Next local midnight as an RFC 3339 UTC timestamp.
    pub next_rotation_at: String,
}

struct WarningState {
    pending: bool,
    claimed: Option<SessionId>,
    consumed: bool,
}

#[derive(Clone)]
struct DayState {
    day: String,
    inode: u64,
}

struct Inner {
    logs_dir: PathBuf,
    active: PathBuf,
    lock: PathBuf,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    pause: Mutex<Option<Pause>>,
    /// The local date and file identity of the active file after this
    /// process's last write, so a rotation by another process invalidates it.
    day: Mutex<Option<DayState>>,
    warning: Mutex<WarningState>,
}

#[derive(Debug, Clone)]
pub struct LocalLog {
    inner: Arc<Inner>,
}

impl LocalLog {
    /// Open the local log under the resolved servo home, without creating
    /// anything yet.
    #[must_use]
    pub fn at(home: &Path) -> Self {
        let logs_dir = home.join(LOG_DIR);
        Self {
            inner: Arc::new(Inner {
                active: logs_dir.join(ACTIVE_LOG),
                lock: logs_dir.join(LOCK_FILE),
                logs_dir,
                now: Arc::new(SystemTime::now),
                pause: Mutex::new(None),
                day: Mutex::new(None),
                warning: Mutex::new(WarningState {
                    pending: false,
                    claimed: None,
                    consumed: false,
                }),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_clock(home: &Path, now: Arc<dyn Fn() -> SystemTime + Send + Sync>) -> Self {
        let logs_dir = home.join(LOG_DIR);
        Self {
            inner: Arc::new(Inner {
                active: logs_dir.join(ACTIVE_LOG),
                lock: logs_dir.join(LOCK_FILE),
                logs_dir,
                now,
                pause: Mutex::new(None),
                day: Mutex::new(None),
                warning: Mutex::new(WarningState {
                    pending: false,
                    claimed: None,
                    consumed: false,
                }),
            }),
        }
    }

    /// Create the log directory and prove the lock file can be opened. Called
    /// once when a process first resolves logging, so an unwritable location is
    /// reported before any event is written.
    pub fn initialize(&self) -> bool {
        if self.is_paused() {
            return false;
        }
        let result = (|| -> std::io::Result<()> {
            ensure_dir(&self.inner.logs_dir)?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            options.mode(0o600);
            let _ = options.open(&self.inner.lock)?;
            Ok(())
        })();
        if result.is_err() {
            self.fail();
            return false;
        }
        true
    }

    /// Build the per-session view carrying the effective level and redaction
    /// policy. The same process-wide sink is shared by every session.
    #[must_use]
    pub fn session(
        &self,
        level: LogLevel,
        include_content: bool,
        sensitive_values: Vec<String>,
    ) -> LocalLogHandle {
        self.session_with_redactions(level, include_content, Redactions::new(sensitive_values))
    }

    /// Build a per-session view whose redaction also observes values a live
    /// boundary learns later, such as a provider key resolved on first use.
    #[must_use]
    pub fn session_with_boundary(
        &self,
        level: LogLevel,
        include_content: bool,
        sensitive_values: Vec<String>,
        boundary: &RedactionBoundary,
    ) -> LocalLogHandle {
        self.session_with_redactions(
            level,
            include_content,
            Redactions::new(sensitive_values).with_boundary(boundary),
        )
    }

    fn session_with_redactions(
        &self,
        level: LogLevel,
        include_content: bool,
        redactions: Redactions,
    ) -> LocalLogHandle {
        LocalLogHandle {
            log: self.clone(),
            level,
            include_content,
            redactions: Arc::new(redactions),
        }
    }

    /// Current path, size, and next rotation point. Read-only and infallible.
    #[must_use]
    pub fn status(&self) -> LogStatus {
        let size_bytes = fs::metadata(&self.inner.active)
            .ok()
            .filter(fs::Metadata::is_file)
            .map_or(0, |meta| meta.len());
        LogStatus {
            path: self.inner.active.clone(),
            size_bytes,
            next_rotation_at: next_local_midnight(),
        }
    }

    /// Latch a sink failure and arm the single warning.
    fn fail(&self) {
        {
            let mut pause = self.pause();
            let delay = pause.map_or(RETRY_FIRST, |last| (last.delay * 2).min(RETRY_MAX));
            *pause = Some(Pause {
                since: (self.inner.now)(),
                delay,
            });
        }
        let mut warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !warning.consumed && warning.claimed.is_none() {
            warning.pending = true;
        }
    }

    fn pause(&self) -> std::sync::MutexGuard<'_, Option<Pause>> {
        self.inner
            .pause
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the sink is still waiting out a failure. A clock set back to
    /// before the failure ends the wait rather than stretching it.
    fn is_paused(&self) -> bool {
        self.pause().is_some_and(|pause| {
            (self.inner.now)()
                .duration_since(pause.since)
                .is_ok_and(|waited| waited < pause.delay)
        })
    }

    pub(crate) fn claim_warning(&self, session: &SessionId) -> bool {
        let mut warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !warning.pending || warning.claimed.is_some() || warning.consumed {
            return false;
        }
        warning.claimed = Some(session.clone());
        true
    }

    pub(crate) fn warning_owned_by(&self, session: &SessionId) -> bool {
        let warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        warning.claimed.as_ref() == Some(session)
    }

    pub(crate) fn consume_warning(&self) {
        let mut warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        warning.pending = false;
        warning.claimed = None;
        warning.consumed = true;
    }

    pub(crate) fn release_warning(&self) {
        let mut warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        warning.claimed = None;
    }

    /// Take an unclaimed warning at shutdown, so a process whose failure never
    /// reached a visible session still reports it once.
    pub fn take_shutdown_warning(&self) -> Option<&'static str> {
        let mut warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if warning.pending && warning.claimed.is_none() && !warning.consumed {
            warning.pending = false;
            warning.consumed = true;
            Some(LOGGING_WARNING_MESSAGE)
        } else {
            None
        }
    }

    /// Append one already-formatted line, rotating and pruning under the
    /// advisory lock first. Returns false when the line was not written.
    fn append(&self, line: &str) -> bool {
        if self.is_paused() {
            return false;
        }
        let result = self.append_inner(line);
        if result.is_err() {
            self.fail();
            return false;
        }
        *self.pause() = None;
        true
    }

    fn append_inner(&self, line: &str) -> std::io::Result<()> {
        ensure_dir(&self.inner.logs_dir)?;
        let mut lock_options = OpenOptions::new();
        lock_options
            .read(true)
            .write(true)
            .create(true)
            .truncate(false);
        lock_options.mode(0o600);
        let lock_file = lock_options.open(&self.inner.lock)?;
        let _lock = lock_exclusive(lock_file)?;

        let now = (self.inner.now)();
        let today = local_date(now);
        let mut day = self
            .inner
            .day
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let prior = match fs::metadata(&self.inner.active) {
            Ok(meta) if !meta.is_file() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "local log active path is not a regular file",
                ));
            }
            Ok(meta) => match day.as_ref() {
                Some(cached) if cached.inode == meta.ino() => Some(cached.day.clone()),
                _ => meta.modified().ok().map(local_date),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if prior.as_deref().is_some_and(|old| old != today) {
            let old = prior.unwrap_or_else(|| today.clone());
            rotate(&self.inner.active, &self.archive_for(&old))?;
        }
        self.prune_archives()?;

        let mut options = OpenOptions::new();
        options.append(true).create(true).mode(0o600);
        let mut file = options.open(&self.inner.active)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "local log active path is not a regular file",
            ));
        }
        let inode = meta.ino();
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()?;
        *day = Some(DayState { day: today, inode });
        Ok(())
    }

    fn archive_for(&self, day: &str) -> PathBuf {
        self.inner.logs_dir.join(format!("{ARCHIVE_PREFIX}{day}"))
    }

    fn prune_archives(&self) -> std::io::Result<()> {
        let mut archives = Vec::new();
        for entry in fs::read_dir(&self.inner.logs_dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(day) = name.strip_prefix(ARCHIVE_PREFIX)
                && valid_day(day)
            {
                archives.push((day.to_owned(), entry.path()));
            }
        }
        archives.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, path) in archives.into_iter().skip(KEPT_ARCHIVES) {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct LocalLogHandle {
    log: LocalLog,
    level: LogLevel,
    include_content: bool,
    redactions: Arc<Redactions>,
}

impl LocalLogHandle {
    #[must_use]
    pub fn level(&self) -> LogLevel {
        self.level
    }

    #[must_use]
    pub fn include_content(&self) -> bool {
        self.include_content
    }

    pub(crate) fn claim_warning(&self, session: &SessionId) -> bool {
        self.log.claim_warning(session)
    }

    pub(crate) fn consume_warning(&self, session: &SessionId) {
        if self.log.warning_owned_by(session) {
            self.log.consume_warning();
        }
    }

    pub(crate) fn release_warning(&self, session: &SessionId) {
        if self.log.warning_owned_by(session) {
            self.log.release_warning();
        }
    }

    /// Write one record for a committed event, if the level accepts it.
    pub(crate) fn observe(&self, session: &SessionId, payload: &EventPayload) {
        if self.level == LogLevel::Off || self.log.is_paused() {
            return;
        }
        if let Some(observed) = Observation::of(payload, self.include_content) {
            self.emit(session, &observed);
        }
    }

    pub(crate) fn hook_started(&self, session: &SessionId, point: HookPoint, plugin: &str) {
        self.emit(session, &Observation::hook_started(point, plugin));
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hook_finished(
        &self,
        session: &SessionId,
        point: HookPoint,
        plugin: &str,
        outcome: &str,
        failed: bool,
        reason: Option<&str>,
    ) {
        let observed = Observation::hook_finished(
            Some((point, plugin)),
            outcome,
            failed,
            reason,
            self.include_content,
        );
        self.emit(session, &observed);
    }

    fn emit(&self, session: &SessionId, observed: &Observation<'_>) {
        if self.level == LogLevel::Off || !self.level.allows(observed.level) || self.log.is_paused()
        {
            return;
        }
        let line = format!(
            "{} {} {} {}",
            rfc3339_millis((self.log.inner.now)()),
            observed.level.as_str().to_ascii_uppercase(),
            observed.name,
            self.render(session, observed)
        );
        let _ = self.log.append(line.trim_end());
    }

    /// The `key=value` pairs of one record. Every line ends with the session
    /// that wrote it, unless the event already names it.
    fn render(&self, session: &SessionId, observed: &Observation<'_>) -> String {
        let mut pairs: Vec<String> = observed
            .fields()
            .filter_map(|field| {
                let key = field.log?;
                let value = match &field.value {
                    FieldValue::Text(text) => self.quoted(text),
                    FieldValue::List(text) => self.quoted(text),
                    FieldValue::Uint(number) => number.to_string(),
                    FieldValue::Int(number) => number.to_string(),
                    FieldValue::Bool(flag) => flag.to_string(),
                    FieldValue::Argv(argv) => {
                        let argv: Vec<String> = argv
                            .iter()
                            .map(|arg| self.redactions.sanitize(arg))
                            .collect();
                        self.quoted(&serde_json::to_string(&argv).ok()?)
                    }
                    FieldValue::ToolCalls(calls) => {
                        self.quoted(&sanitize_tool_calls(calls, &self.redactions)?)
                    }
                };
                Some(format!("{key}={value}"))
            })
            .collect();
        if !observed
            .fields()
            .any(|field| field.log == Some("session_id"))
        {
            pairs.push(format!("session_id={}", self.quoted(session.as_str())));
        }
        pairs.join(" ")
    }

    /// Redacted, escaped, and quoted, so a value stays on its own line.
    fn quoted(&self, value: &str) -> String {
        format!("\"{}\"", escape(&self.redactions.sanitize(value)))
    }
}

fn ensure_dir(path: &Path) -> std::io::Result<()> {
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !fs::metadata(path)?.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "local log directory path is not a directory",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn lock_exclusive(mut file: File) -> std::io::Result<Flock<File>> {
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(lock),
            Err((returned, error)) if error == Errno::EWOULDBLOCK => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "timed out waiting for the local log lock",
                    ));
                }
                file = returned;
                std::thread::sleep(LOCK_POLL.min(remaining));
            }
            Err((_, error)) => return Err(std::io::Error::from(error)),
        }
    }
}

fn rotate(active: &Path, archive: &Path) -> std::io::Result<()> {
    if !archive.exists() {
        let source = File::open(active)?;
        source.set_permissions(fs::Permissions::from_mode(0o600))?;
        drop(source);
        return fs::rename(active, archive);
    }
    let mut source = File::open(active)?;
    source.set_permissions(fs::Permissions::from_mode(0o600))?;
    let mut target = OpenOptions::new().append(true).open(archive)?;
    target.set_permissions(fs::Permissions::from_mode(0o600))?;
    std::io::copy(&mut source, &mut target)?;
    target.flush()?;
    drop(source);
    drop(target);
    fs::remove_file(active)
}

fn sanitize_tool_calls(tool_calls: &[ToolCall], redactions: &Redactions) -> Option<String> {
    let calls: Vec<serde_json::Value> = tool_calls
        .iter()
        .map(|call| {
            let arguments_raw = match serde_json::from_str::<serde_json::Value>(&call.arguments_raw)
            {
                Ok(value) => {
                    redactions.sanitize(&sanitize_json_value(value, redactions).to_string())
                }
                Err(_) => "[unparseable]".to_owned(),
            };
            serde_json::json!({
                "call_id": redactions.sanitize(call.call_id.as_str()),
                "name": redactions.sanitize(&call.name),
                "arguments_raw": arguments_raw,
            })
        })
        .collect();
    serde_json::to_string(&calls).ok()
}

fn sanitize_json_value(value: serde_json::Value, redactions: &Redactions) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) => serde_json::Value::String(redactions.sanitize(&text)),
        serde_json::Value::Array(values) => serde_json::Value::Array(
            values
                .into_iter()
                .map(|value| sanitize_json_value(value, redactions))
                .collect(),
        ),
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    (
                        redactions.sanitize(&key),
                        sanitize_json_value(value, redactions),
                    )
                })
                .collect(),
        ),
        other => other,
    }
}

fn valid_day(value: &str) -> bool {
    value.len() == 10
        && value.as_bytes()[4] == b'-'
        && value.as_bytes()[7] == b'-'
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                let _ =
                    std::fmt::Write::write_fmt(&mut out, format_args!("\\u{{{:x}}}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests;
