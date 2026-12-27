//! Local diagnostic log file: `<servo_home>/logs/servo.log`.
//!
//! The file records the same committed events the telemetry pipeline observes,
//! filtered by a local level. It shares F16's redaction rules and never
//! serializes raw event JSON: each record is a fixed line shape built from an
//! allowlist of fields. A write failure disables the file for the process and
//! reports one warning rather than failing a turn or a tool.
//!
//! Every session runs on one thread, so a record is only formatted there. A
//! writer thread takes it from a bounded queue and does the file work.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use servo_agent_sdk::json::sorted;
use servo_agent_sdk::{EventPayload, HookPoint, SessionId, ToolCall};

use crate::clock::{local_date, next_local_midnight, rfc3339_millis};
use crate::config::LogLevel;
use crate::durable::lock_exclusive;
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
/// The most that one file may hold, and the most that all archives may hold together:
/// half of the 50 MiB that the log may take.
const FILE_LIMIT: u64 = 25 * 1024 * 1024;
const LOCK_WAIT: Duration = Duration::from_millis(100);
/// How long the sink waits after a failed write before it tries again, doubled
/// for each failure in a row up to [`RETRY_MAX`].
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// Records waiting for the writer. A file that falls this far behind loses the
/// newest ones rather than holding up the session.
const QUEUE_CAPACITY: usize = 1024;
/// How long the process waits at exit for queued records to reach the file.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(1);

/// A sink that failed and is not tried again before `delay` has passed.
#[derive(Clone, Copy, Debug)]
struct Pause {
    since: SystemTime,
    delay: Duration,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner")
            .field("logs_dir", &self.sink.logs_dir)
            .field("pause", &self.sink.pause)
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

/// One formatted record, and when it was made: the day it belongs to.
type Record = (SystemTime, String);

/// The file and the state of writing it, shared with the writer thread.
struct Sink {
    logs_dir: PathBuf,
    active: PathBuf,
    lock: PathBuf,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    pause: Mutex<Option<Pause>>,
    day: Mutex<Option<DayState>>,
    warning: Mutex<WarningState>,
    /// Records queued and not yet written, and the signal that there are none.
    queued: Mutex<usize>,
    drained: Condvar,
}

struct Inner {
    sink: Arc<Sink>,
    /// Started by the first record, so a process that writes none starts none.
    writer: OnceLock<Option<SyncSender<Record>>>,
}

/// The writer outlives no one who can flush it, so the last handle to go waits.
impl Drop for Inner {
    fn drop(&mut self) {
        self.sink.flush();
    }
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
        Self::with_clock(home, Arc::new(SystemTime::now))
    }

    /// The same sink with an injected clock, for rotation tests.
    pub(crate) fn with_clock(home: &Path, now: Arc<dyn Fn() -> SystemTime + Send + Sync>) -> Self {
        let logs_dir = home.join(LOG_DIR);
        Self {
            inner: Arc::new(Inner {
                sink: Arc::new(Sink {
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
                    queued: Mutex::new(0),
                    drained: Condvar::new(),
                }),
                writer: OnceLock::new(),
            }),
        }
    }

    pub fn initialize(&self) -> bool {
        let sink = &self.inner.sink;
        if sink.is_paused() {
            return false;
        }
        let result = (|| -> std::io::Result<()> {
            ensure_dir(&sink.logs_dir)?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            options.mode(0o600);
            let _ = options.open(&sink.lock)?;
            Ok(())
        })();
        if result.is_err() {
            sink.fail();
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
        let size_bytes = fs::metadata(&self.inner.sink.active)
            .ok()
            .filter(fs::Metadata::is_file)
            .map_or(0, |meta| meta.len());
        LogStatus {
            path: self.inner.sink.active.clone(),
            size_bytes,
            next_rotation_at: next_local_midnight(),
        }
    }

    fn is_paused(&self) -> bool {
        self.inner.sink.is_paused()
    }

    pub(crate) fn claim_warning(&self, session: &SessionId) -> bool {
        let mut warning = lock(&self.inner.sink.warning);
        if !warning.pending || warning.claimed.is_some() || warning.consumed {
            return false;
        }
        warning.claimed = Some(session.clone());
        true
    }

    pub(crate) fn warning_owned_by(&self, session: &SessionId) -> bool {
        let warning = lock(&self.inner.sink.warning);
        warning.claimed.as_ref() == Some(session)
    }

    pub(crate) fn consume_warning(&self) {
        let mut warning = lock(&self.inner.sink.warning);
        warning.pending = false;
        warning.claimed = None;
        warning.consumed = true;
    }

    pub(crate) fn release_warning(&self) {
        let mut warning = lock(&self.inner.sink.warning);
        warning.claimed = None;
    }

    /// Take an unclaimed warning at shutdown, so a process whose failure never
    /// reached a visible session still reports it once.
    pub fn take_shutdown_warning(&self) -> Option<&'static str> {
        self.flush();
        let mut warning = lock(&self.inner.sink.warning);
        if warning.pending && warning.claimed.is_none() && !warning.consumed {
            warning.pending = false;
            warning.consumed = true;
            Some(LOGGING_WARNING_MESSAGE)
        } else {
            None
        }
    }

    /// Hand one formatted line to the writer. Never blocks: a full queue drops
    /// the line, as no record is worth stalling a turn for.
    fn enqueue(&self, at: SystemTime, line: String) {
        let sink = &self.inner.sink;
        let writer = self
            .inner
            .writer
            .get_or_init(|| spawn_writer(Arc::clone(sink)));
        let Some(writer) = writer else {
            sink.fail();
            return;
        };
        *lock(&sink.queued) += 1;
        if writer.try_send((at, line)).is_err() {
            sink.settle();
        }
    }

    /// Wait, within a bound, for the lines queued so far to reach the file.
    pub(crate) fn flush(&self) {
        self.inner.sink.flush();
    }
}

fn spawn_writer(sink: Arc<Sink>) -> Option<SyncSender<Record>> {
    let (sender, records) = mpsc::sync_channel::<Record>(QUEUE_CAPACITY);
    thread::Builder::new()
        .name("servo-log".to_owned())
        .spawn(move || {
            for (at, line) in records {
                sink.append(at, &line);
                sink.settle();
            }
        })
        .ok()?;
    Some(sender)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sink {
    /// One record left the queue, written or not.
    fn settle(&self) {
        let mut queued = lock(&self.queued);
        *queued = queued.saturating_sub(1);
        if *queued == 0 {
            self.drained.notify_all();
        }
    }

    fn flush(&self) {
        let queued = lock(&self.queued);
        let _ = self
            .drained
            .wait_timeout_while(queued, FLUSH_TIMEOUT, |queued| *queued > 0);
    }

    /// Latch a sink failure and arm the single warning.
    fn fail(&self) {
        {
            let mut pause = lock(&self.pause);
            let delay = pause.map_or(RETRY_FIRST, |last| (last.delay * 2).min(RETRY_MAX));
            *pause = Some(Pause {
                since: (self.now)(),
                delay,
            });
        }
        let mut warning = lock(&self.warning);
        if !warning.consumed && warning.claimed.is_none() {
            warning.pending = true;
        }
    }

    /// Whether the sink is still waiting out a failure. A clock set back to
    /// before the failure ends the wait rather than stretching it.
    fn is_paused(&self) -> bool {
        lock(&self.pause).is_some_and(|pause| {
            (self.now)()
                .duration_since(pause.since)
                .is_ok_and(|waited| waited < pause.delay)
        })
    }

    /// Append one already-formatted line, rotating and pruning under the
    /// advisory lock first. Returns false when the line was not written.
    fn append(&self, at: SystemTime, line: &str) -> bool {
        if self.is_paused() {
            return false;
        }
        let result = self.append_inner(at, line);
        if result.is_err() {
            self.fail();
            return false;
        }
        *lock(&self.pause) = None;
        true
    }

    fn append_inner(&self, at: SystemTime, line: &str) -> std::io::Result<()> {
        ensure_dir(&self.logs_dir)?;
        let mut lock_options = OpenOptions::new();
        lock_options
            .read(true)
            .write(true)
            .create(true)
            .truncate(false);
        lock_options.mode(0o600);
        let lock_file = lock_options.open(&self.lock)?;
        let _lock = lock_exclusive(lock_file, LOCK_WAIT)?;

        let today = local_date(at);
        let mut day = lock(&self.day);
        let mut full = false;
        let prior = match fs::metadata(&self.active) {
            Ok(meta) if !meta.is_file() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "local log active path is not a regular file",
                ));
            }
            Ok(meta) => {
                full = meta.len() >= FILE_LIMIT;
                match day.as_ref() {
                    Some(cached) if cached.inode == meta.ino() => Some(cached.day.clone()),
                    _ => meta.modified().ok().map(local_date),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if full || prior.as_deref().is_some_and(|old| old != today) {
            let old = prior.unwrap_or_else(|| today.clone());
            rotate(&self.active, &self.archive_for(&old))?;
        }
        self.prune_archives()?;

        let mut options = OpenOptions::new();
        options.append(true).create(true).mode(0o600);
        let mut file = options.open(&self.active)?;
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
        self.logs_dir.join(format!("{ARCHIVE_PREFIX}{day}"))
    }

    fn prune_archives(&self) -> std::io::Result<()> {
        let mut archives = Vec::new();
        for entry in fs::read_dir(&self.logs_dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(day) = name.strip_prefix(ARCHIVE_PREFIX)
                && valid_day(day)
            {
                archives.push((day.to_owned(), entry.path(), entry.metadata()?.len()));
            }
        }
        archives.sort_by(|a, b| b.0.cmp(&a.0));
        let mut bytes = 0;
        for (kept, (_, path, len)) in archives.into_iter().enumerate() {
            bytes += len;
            // The newest is as large as one file may be, and a line more.
            if kept >= KEPT_ARCHIVES || (kept > 0 && bytes > FILE_LIMIT) {
                fs::remove_file(path)?;
            }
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

    /// Write that the process of `session` panicked at `at`, a place in the code. What it
    /// said is left out, since that can quote anything.
    pub fn panicked(&self, session: &SessionId, at: &str) {
        self.emit(session, &Observation::panicked(at));
    }

    fn emit(&self, session: &SessionId, observed: &Observation<'_>) {
        if self.level == LogLevel::Off || !self.level.allows(observed.level) || self.log.is_paused()
        {
            return;
        }
        let at = (self.log.inner.sink.now)();
        let line = format!(
            "{} {} {} {}",
            rfc3339_millis(at),
            observed.level.as_str().to_ascii_uppercase(),
            observed.name,
            self.render(session, observed)
        );
        self.log.enqueue(at, line.trim_end().to_owned());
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

/// Move the file at `active` to `archive`, after what is there. When both together are
/// more than one file may hold, what was there goes.
fn rotate(active: &Path, archive: &Path) -> std::io::Result<()> {
    let there = match fs::metadata(archive) {
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error),
    };
    if there == 0 || there + fs::metadata(active)?.len() > FILE_LIMIT {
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
    Some(sorted(calls.into()).to_string())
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
