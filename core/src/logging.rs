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
use servo_agent_sdk::{
    ChildKind, ContentPart, ContextEdit, EventPayload, HookPoint, Message, ReapOutcome, SessionId,
    ToolCall, TurnReason,
};

use crate::clock::{local_date, next_local_midnight, rfc3339_millis};
use crate::config::LogLevel;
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
        let Some((level, name, fields)) = self.render(payload) else {
            return;
        };
        if !self.level.allows(level) {
            return;
        }
        let fields = fields.with_session_id(session);
        let line = format!(
            "{} {} {} {}",
            rfc3339_millis((self.log.inner.now)()),
            level.as_str().to_ascii_uppercase(),
            name,
            fields.render(&self.redactions)
        );
        let _ = self.log.append(line.trim_end());
    }

    pub(crate) fn hook_started(&self, session: &SessionId, point: HookPoint, plugin: &str) {
        if !self.level.allows(LogLevel::Debug) {
            return;
        }
        let fields = fields()
            .string("hook.point", point.as_str())
            .string("plugin", plugin)
            .string("session_id", session.as_str());
        self.emit(LogLevel::Debug, "hook.started", fields);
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
        let level = if failed {
            LogLevel::Error
        } else {
            LogLevel::Debug
        };
        if !self.level.allows(level) {
            return;
        }
        let mut fields = fields()
            .string("hook.point", point.as_str())
            .string("plugin", plugin)
            .string("outcome", outcome);
        if failed {
            fields = fields.bool("failed", true);
        }
        if let Some(reason) = reason {
            if self.include_content {
                fields = fields.string("reason", reason);
            } else {
                let _ = reason;
            }
        }
        let fields = fields.string("session_id", session.as_str());
        self.emit(level, "hook.finished", fields);
    }

    fn emit(&self, level: LogLevel, name: &str, fields: Fields) {
        if self.level == LogLevel::Off || !self.level.allows(level) || self.log.is_paused() {
            return;
        }
        let line = format!(
            "{} {} {} {}",
            rfc3339_millis((self.log.inner.now)()),
            level.as_str().to_ascii_uppercase(),
            name,
            fields.render(&self.redactions)
        );
        let _ = self.log.append(line.trim_end());
    }

    fn render(&self, payload: &EventPayload) -> Option<(LogLevel, &'static str, Fields)> {
        let (level, name, fields) = match payload {
            EventPayload::SessionCreated {
                session_id,
                parent_id,
                depth,
                model,
                provider,
                api,
                executor,
                servo_version,
                reasoning_effort,
                ..
            } => (
                LogLevel::Info,
                "session.created",
                fields()
                    .string("session_id", session_id.as_str())
                    .opt_string("parent_id", parent_id.as_ref().map(SessionId::as_str))
                    .uint("depth", u64::from(*depth))
                    .string("model", model)
                    .string("provider", provider)
                    .string("api", api)
                    .string("executor", executor)
                    .string("version", servo_version)
                    .opt_string(
                        "reasoning_effort",
                        reasoning_effort.as_ref().map(|effort| effort.as_str()),
                    ),
            ),
            EventPayload::SessionResumed {
                recovered_events,
                dropped_bytes,
                model,
                provider,
                reasoning_effort,
                ..
            } => (
                LogLevel::Info,
                "session.resumed",
                fields()
                    .uint("recovered_events", *recovered_events)
                    .uint("dropped_bytes", *dropped_bytes)
                    .opt_string("model", model.as_deref())
                    .opt_string("provider", provider.as_deref())
                    .opt_string(
                        "reasoning_effort",
                        reasoning_effort.as_ref().map(|effort| effort.as_str()),
                    ),
            ),
            EventPayload::SessionReloaded {
                system_prompt_sha256,
                plugins,
                reasoning_effort_cleared,
                ..
            } => {
                let mut fields = fields()
                    .string("system_prompt_sha256", system_prompt_sha256.as_str())
                    .uint("plugins", plugins.len() as u64);
                if *reasoning_effort_cleared {
                    fields = fields.bool("reasoning_effort_cleared", true);
                }
                (LogLevel::Info, "session.reloaded", fields)
            }
            EventPayload::ModelChanged {
                provider,
                model,
                api,
            } => (
                LogLevel::Info,
                "model.changed",
                fields()
                    .string("provider", provider)
                    .string("model", model)
                    .string("api", api),
            ),
            EventPayload::ReasoningChanged { reasoning_effort } => (
                LogLevel::Info,
                "reasoning.changed",
                fields().opt_string(
                    "reasoning_effort",
                    reasoning_effort.as_ref().map(|effort| effort.as_str()),
                ),
            ),
            EventPayload::UserMessage {
                msg_id, content, ..
            } => {
                let parts = content.len();
                let mut fields = fields()
                    .string("msg_id", msg_id.as_str())
                    .uint("parts", parts as u64);
                if self.include_content {
                    let text: Vec<&str> = content
                        .iter()
                        .filter_map(|part| match part {
                            ContentPart::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    fields = fields.string("content", &text.join("\n"));
                }
                (LogLevel::Info, "user.message", fields)
            }
            EventPayload::DeveloperMessage {
                msg_id, content, ..
            } => {
                let mut fields = fields()
                    .string("msg_id", msg_id.as_str())
                    .uint("chars", content.chars().count() as u64);
                if self.include_content {
                    fields = fields.string("content", content);
                }
                (LogLevel::Info, "developer.message", fields)
            }
            // A name is something a person typed, so it is a count unless content
            // is allowed, as a user message is.
            EventPayload::SessionRenamed { title, .. } => {
                let mut fields = fields().uint("chars", title.chars().count() as u64);
                if self.include_content {
                    fields = fields.string("title", title);
                }
                (LogLevel::Info, "session.renamed", fields)
            }
            EventPayload::ContextEdit {
                edit: ContextEdit { op, msg_ids, .. },
                ..
            } => (
                LogLevel::Info,
                "context.edit",
                fields()
                    .string("op", op.as_str())
                    .uint("message_count", msg_ids.len() as u64),
            ),
            EventPayload::TurnStarted { turn_id } => (
                LogLevel::Info,
                "turn.started",
                fields().string("turn_id", turn_id.as_str()),
            ),
            EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
            } => {
                let (level, outcome) = match reason {
                    TurnReason::Completed => (LogLevel::Info, "completed"),
                    TurnReason::Interrupted => (LogLevel::Warn, "interrupted"),
                    TurnReason::Stopped => (LogLevel::Warn, "stopped"),
                    TurnReason::Error => (LogLevel::Error, "error"),
                    _ => (LogLevel::Warn, "unknown"),
                };
                let mut fields = fields()
                    .string("turn_id", turn_id.as_str())
                    .string("outcome", outcome);
                if let Some(stopped_by) = stopped_by {
                    fields = fields.string("plugin", &stopped_by.plugin);
                    if self.include_content {
                        fields = fields.string("reason", &stopped_by.reason);
                    }
                }
                (level, "turn.finished", fields)
            }
            EventPayload::ModelRequest {
                turn_id,
                req_id,
                attempt,
                provider,
                api,
                encoder_version,
                model,
                reasoning_effort,
                message_ids,
                body_len,
                ..
            } => (
                LogLevel::Info,
                "model.request",
                fields()
                    .string("turn_id", turn_id.as_str())
                    .string("req_id", req_id.as_str())
                    .uint("attempt", u64::from(*attempt))
                    .string("provider", provider)
                    .string("api", api)
                    .string("model", model)
                    .uint("encoder_version", u64::from(*encoder_version))
                    .opt_string(
                        "reasoning_effort",
                        reasoning_effort.as_ref().map(|effort| effort.as_str()),
                    )
                    .uint("message_count", message_ids.len() as u64)
                    .uint("body_len", *body_len),
            ),
            EventPayload::ModelResponse {
                req_id,
                msg_id,
                blocks,
                finish_reason,
                usage,
                latency_ms,
                interrupted,
                thought_ms,
                ..
            } => {
                let message = Message::assistant_blocks(blocks.clone());
                let tool_calls = message.tool_calls();
                let mut fields = fields()
                    .string("req_id", req_id.as_str())
                    .string("msg_id", msg_id.as_str())
                    .string("finish_reason", finish_reason.as_str())
                    .uint("input_tokens", usage.input_tokens)
                    .uint("output_tokens", usage.output_tokens)
                    .uint("latency_ms", *latency_ms)
                    .bool("interrupted", *interrupted)
                    .uint("tool_call_count", tool_calls.len() as u64);
                if let Some(cached) = usage.cached_tokens {
                    fields = fields.uint("cached_tokens", cached);
                }
                if let Some(reasoning_tokens) = usage.reasoning_tokens {
                    fields = fields.uint("reasoning_tokens", reasoning_tokens);
                }
                if let Some(thought_ms) = thought_ms {
                    fields = fields.uint("thought_ms", *thought_ms);
                }
                if self.include_content {
                    let text = message.text();
                    fields = fields.string("text", &text);
                    if let Some(reasoning) = message.reasoning() {
                        fields = fields.string("reasoning", &reasoning);
                    }
                    if let Some(calls) = sanitize_tool_calls(&tool_calls, &self.redactions) {
                        fields = fields.string("calls", &calls);
                    }
                }
                let level = if finish_reason.as_str() == "error" {
                    LogLevel::Error
                } else if *interrupted {
                    LogLevel::Warn
                } else {
                    LogLevel::Info
                };
                (level, "model.response", fields)
            }
            EventPayload::ModelError {
                req_id,
                error_kind,
                status,
                message,
            } => {
                let mut fields = fields()
                    .string("req_id", req_id.as_str())
                    .string("error_kind", error_kind.as_str());
                if let Some(status) = status {
                    fields = fields.uint("status", u64::from(*status));
                }
                if self.include_content {
                    fields = fields.string("message", message);
                }
                (LogLevel::Error, "model.error", fields)
            }
            EventPayload::ModelRetry {
                req_id,
                attempt,
                error_kind,
                status,
                retry_in_ms,
            } => {
                let mut fields = fields()
                    .string("req_id", req_id.as_str())
                    .uint("attempt", u64::from(*attempt))
                    .string("error_kind", error_kind.as_str())
                    .uint("retry_in_ms", *retry_in_ms);
                if let Some(status) = status {
                    fields = fields.uint("status", u64::from(*status));
                }
                (LogLevel::Warn, "model.retry", fields)
            }
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                timeout_s,
                shell,
            } => {
                let mut fields = fields()
                    .string("call_id", call_id.as_str())
                    .uint("timeout_s", *timeout_s);
                if let Some(shell) = shell {
                    fields = fields.string("shell", shell);
                }
                if self.include_content {
                    fields = fields
                        .string("description", description)
                        .string("command", command);
                }
                (LogLevel::Info, "tool.started", fields)
            }
            EventPayload::ToolFinished {
                call_id,
                shell_reset,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        duration_ms,
                        output_inline,
                        output_bytes,
                        output_lines,
                        binary,
                        ..
                    },
                ..
            } => {
                let mut fields = fields()
                    .string("call_id", call_id.as_str())
                    .opt_int("exit_code", *exit_code)
                    .opt_int("signal", *signal)
                    .bool("timed_out", *timed_out)
                    .bool("interrupted", *interrupted)
                    .bool("shell_reset", *shell_reset)
                    .uint("duration_ms", *duration_ms)
                    .uint("output_bytes", *output_bytes)
                    .uint("output_lines", *output_lines)
                    .bool("binary", *binary);
                if self.include_content {
                    fields = fields.string("output", output_inline);
                }
                let level = if *timed_out
                    || *interrupted
                    || exit_code.is_none_or(|code| code != 0)
                    || signal.is_some()
                {
                    LogLevel::Error
                } else {
                    LogLevel::Info
                };
                (level, "tool.finished", fields)
            }
            EventPayload::ShellStarted {
                shell_id,
                command,
                timeout_s,
            } => {
                let mut fields = fields()
                    .string("shell_id", shell_id.as_str())
                    .uint("timeout_s", *timeout_s);
                if self.include_content {
                    fields = fields.string("command", command);
                }
                (LogLevel::Info, "shell.started", fields)
            }
            EventPayload::ShellFinished {
                shell_id,
                command,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        duration_ms,
                        output_inline,
                        output_bytes,
                        output_lines,
                        binary,
                        ..
                    },
                ..
            } => {
                let mut fields = fields()
                    .string("shell_id", shell_id.as_str())
                    .opt_int("exit_code", *exit_code)
                    .opt_int("signal", *signal)
                    .bool("timed_out", *timed_out)
                    .bool("interrupted", *interrupted)
                    .uint("duration_ms", *duration_ms)
                    .uint("output_bytes", *output_bytes)
                    .uint("output_lines", *output_lines)
                    .bool("binary", *binary);
                if self.include_content {
                    fields = fields
                        .string("command", command)
                        .string("output", output_inline);
                }
                let level = if *timed_out
                    || *interrupted
                    || exit_code.is_none_or(|code| code != 0)
                    || signal.is_some()
                {
                    LogLevel::Error
                } else {
                    LogLevel::Info
                };
                (level, "shell.finished", fields)
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
            } => {
                let mut fields = fields()
                    .string("call_id", call_id.as_str())
                    .string("plugin", plugin);
                if self.include_content {
                    fields = fields.string("reason", reason);
                }
                (LogLevel::Warn, "tool.vetoed", fields)
            }
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => {
                let mut fields = fields()
                    .string("plugin", plugin)
                    .string("point", point.as_str());
                if self.include_content {
                    fields = fields.string("message", message);
                }
                (LogLevel::Error, "plugin.error", fields)
            }
            EventPayload::ChildSpawned {
                child_id,
                kind,
                spec,
            } => {
                let _ = spec;
                let kind = match kind {
                    ChildKind::Child => "child",
                    ChildKind::Fork => "fork",
                    _ => "unknown",
                };
                (
                    LogLevel::Info,
                    "child.spawned",
                    fields()
                        .string("child_id", child_id.as_str())
                        .string("kind", kind),
                )
            }
            EventPayload::CommandInvoked {
                call_id,
                invocation_id,
                name,
                argv,
            } => {
                let mut fields = fields()
                    .opt_string("call_id", call_id.as_ref().map(|id| id.as_str()))
                    .string("invocation_id", invocation_id.as_str())
                    .string("name", name);
                if self.include_content {
                    let argv: Vec<String> = argv
                        .iter()
                        .map(|arg| self.redactions.sanitize(arg))
                        .collect();
                    if let Ok(argv) = serde_json::to_string(&argv) {
                        fields = fields.string("argv", &argv);
                    }
                }
                (LogLevel::Info, "command.invoked", fields)
            }
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                duration_ms,
            } => {
                let level = if *exit_code == 0 {
                    LogLevel::Info
                } else {
                    LogLevel::Error
                };
                (
                    level,
                    "command.finished",
                    fields()
                        .string("invocation_id", invocation_id.as_str())
                        .int("exit_code", i64::from(*exit_code))
                        .uint("duration_ms", *duration_ms),
                )
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => {
                let (level, outcome) = match outcome {
                    ReapOutcome::Stopped => (LogLevel::Debug, "stopped"),
                    ReapOutcome::Unverified => (LogLevel::Warn, "unverified"),
                    _ => (LogLevel::Warn, "unknown"),
                };
                // Not `session_id`: that key on every line is the session that
                // wrote it, and a field of the same name would stand in for it.
                let mut fields = fields()
                    .int("pid", i64::from(*pid))
                    .string("outcome", outcome)
                    .opt_string("descendant_id", session_id.as_ref().map(SessionId::as_str));
                if self.include_content {
                    fields = fields.opt_string("reason", reason.as_deref());
                }
                (level, "command.reaped", fields)
            }
            EventPayload::PluginEvent { plugin, kind, .. } => (
                LogLevel::Info,
                "plugin.event",
                fields().string("plugin", plugin).string("kind", kind),
            ),
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                detail,
            } => {
                let mut fields = fields()
                    .string("approval_id", approval_id.as_str())
                    .string("call_id", call_id.as_str())
                    .string("kind", servo_agent_sdk::ESCALATION_KIND);
                if self.include_content
                    && let Ok(detail) = serde_json::to_string(detail)
                {
                    fields = fields.string("detail", &detail);
                }
                (LogLevel::Info, "approval.requested", fields)
            }
            EventPayload::ApprovalResolved {
                approval_id,
                decision,
                by,
            } => (
                LogLevel::Info,
                "approval.resolved",
                fields()
                    .string("approval_id", approval_id.as_str())
                    .string("decision", decision.as_str())
                    .string("by", by.as_str()),
            ),
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                question,
                title,
                choices,
                multiple,
                ..
            } => {
                let mut fields = fields()
                    .string("question_id", question_id.as_str())
                    .string("call_id", call_id.as_str());
                if *multiple {
                    fields = fields.bool("multiple", true);
                }
                if self.include_content {
                    fields = fields.string("question", question);
                    if let Some(title) = title {
                        fields = fields.string("title", title);
                    }
                    if !choices.is_empty() {
                        fields = fields.string("choices", &choices.join("\n"));
                    }
                }
                (LogLevel::Info, "question.requested", fields)
            }
            EventPayload::QuestionResolved {
                question_id,
                outcome,
            } => (
                LogLevel::Info,
                "question.resolved",
                fields()
                    .string("question_id", question_id.as_str())
                    .string("outcome", outcome.as_str()),
            ),
            EventPayload::SteerRefused { turn_id } => (
                LogLevel::Info,
                "steer.refused",
                fields().string("turn_id", turn_id.as_str()),
            ),
            EventPayload::HookCompleted {
                event,
                handler,
                outcome,
                duration_ms,
                reason,
            } => {
                let mut fields = fields()
                    .string("event", event.as_str())
                    .string("handler", handler)
                    .string("outcome", outcome)
                    .uint("duration_ms", *duration_ms);
                if self.include_content
                    && let Some(reason) = reason
                {
                    fields = fields.string("reason", reason);
                }
                (LogLevel::Info, "hook.completed", fields)
            }
            EventPayload::McpElicitationRequested {
                server,
                request_id,
                mode,
                message,
            } => {
                let mut fields = fields()
                    .string("server", server)
                    .string("request_id", request_id)
                    .string("mode", mode);
                if self.include_content {
                    fields = fields.string("message", message);
                }
                (LogLevel::Info, "mcp.elicitation.requested", fields)
            }
            EventPayload::McpElicitationResolved {
                server,
                request_id,
                mode,
                action,
                source,
                reason,
            } => {
                let mut fields = fields()
                    .string("server", server)
                    .string("request_id", request_id)
                    .string("mode", mode)
                    .string("action", action)
                    .string("source", source);
                if self.include_content
                    && let Some(reason) = reason
                {
                    fields = fields.string("reason", reason);
                }
                (LogLevel::Info, "mcp.elicitation.resolved", fields)
            }
            EventPayload::Warning { code, message } => {
                let mut fields = fields().string("code", code);
                if self.include_content {
                    fields = fields.string("message", message);
                }
                (LogLevel::Warn, "warning", fields)
            }
            EventPayload::Transient(_) | EventPayload::Unknown { .. } => return None,
            _ => return None,
        };
        Some((level, name, fields))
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

struct Fields(Vec<(&'static str, Value)>);

enum Value {
    String(String),
    Raw(String),
}

fn fields() -> Fields {
    Fields(Vec::new())
}

impl Fields {
    fn push(mut self, key: &'static str, value: Value) -> Self {
        self.0.push((key, value));
        self
    }

    fn string(self, key: &'static str, value: &str) -> Self {
        self.push(key, Value::String(value.to_owned()))
    }

    fn opt_string(self, key: &'static str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.string(key, value),
            None => self,
        }
    }

    fn uint(self, key: &'static str, value: u64) -> Self {
        self.push(key, Value::Raw(value.to_string()))
    }

    fn int(self, key: &'static str, value: i64) -> Self {
        self.push(key, Value::Raw(value.to_string()))
    }

    fn opt_int(self, key: &'static str, value: Option<i32>) -> Self {
        match value {
            Some(value) => self.int(key, i64::from(value)),
            None => self,
        }
    }

    fn bool(self, key: &'static str, value: bool) -> Self {
        self.push(key, Value::Raw(value.to_string()))
    }

    fn with_session_id(mut self, session: &SessionId) -> Self {
        if !self.0.iter().any(|(key, _)| *key == "session_id") {
            self.0
                .push(("session_id", Value::String(session.as_str().to_owned())));
        }
        self
    }

    fn render(&self, redactions: &Redactions) -> String {
        self.0
            .iter()
            .map(|(key, value)| match value {
                Value::String(value) => {
                    let clean = redactions.sanitize(value);
                    format!("{key}=\"{}\"", escape(&clean))
                }
                Value::Raw(value) => format!("{key}={value}"),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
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
