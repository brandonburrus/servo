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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_agent_sdk::{
    ChildKind, ContentPart, EventPayload, HookPoint, ReapOutcome, SessionId, ToolCall, TurnReason,
};

use crate::clock::{local_date, next_local_midnight, rfc3339_millis};
use crate::config::LogLevel;
use crate::plugins::RedactionBoundary;
use crate::redact::Redactions;

/// The fixed text used for the one warning a failed local log reports.
pub const LOGGING_WARNING_CODE: &str = "logging.file";
/// Fixed operator-facing detail; it never carries a path or an OS message.
pub const LOGGING_WARNING_MESSAGE: &str =
    "local log file could not be written; file logging is off for this process";

const LOG_DIR: &str = "logs";
const ACTIVE_LOG: &str = "servo.log";
const LOCK_FILE: &str = ".servo.log.lock";
const ARCHIVE_PREFIX: &str = "servo.log.";
const KEPT_ARCHIVES: usize = 6;
const LOCK_WAIT: Duration = Duration::from_millis(100);
const LOCK_POLL: Duration = Duration::from_millis(1);

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner")
            .field("logs_dir", &self.logs_dir)
            .field("failed", &self.failed)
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
    failed: AtomicBool,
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
                failed: AtomicBool::new(false),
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
                failed: AtomicBool::new(false),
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
        if self.inner.failed.load(Ordering::Acquire) {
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
        self.inner.failed.store(true, Ordering::Release);
        let mut warning = self
            .inner
            .warning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !warning.consumed && warning.claimed.is_none() {
            warning.pending = true;
        }
    }

    fn is_failed(&self) -> bool {
        self.inner.failed.load(Ordering::Acquire)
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
    /// advisory lock first. Returns false when the sink has failed.
    fn append(&self, line: &str) -> bool {
        if self.is_failed() {
            return false;
        }
        let result = self.append_inner(line);
        if result.is_err() {
            self.fail();
            return false;
        }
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
        if self.level == LogLevel::Off || self.log.is_failed() {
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
        if self.level == LogLevel::Off || !self.level.allows(level) || self.log.is_failed() {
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
            EventPayload::ContextEdit { op, msg_ids, .. } => (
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
                text,
                tool_calls,
                reasoning,
                finish_reason,
                usage,
                latency_ms,
                interrupted,
                thought_ms,
                ..
            } => {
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
                if let Some(thought_ms) = thought_ms {
                    fields = fields.uint("thought_ms", *thought_ms);
                }
                if self.include_content {
                    fields = fields.string("text", text);
                    if let Some(reasoning) = reasoning {
                        fields = fields.string("reasoning", reasoning);
                    }
                    if let Some(calls) = sanitize_tool_calls(tool_calls, &self.redactions) {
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
                exit_code,
                signal,
                timed_out,
                interrupted,
                shell_reset,
                duration_ms,
                output_inline,
                output_bytes,
                output_lines,
                binary,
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
                exit_code,
                signal,
                timed_out,
                interrupted,
                duration_ms,
                output_inline,
                output_bytes,
                output_lines,
                binary,
                command,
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
                kind,
                detail,
            } => {
                let mut fields = fields()
                    .string("approval_id", approval_id.as_str())
                    .string("call_id", call_id.as_str())
                    .string("kind", kind);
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
            EventPayload::ModelDelta { .. }
            | EventPayload::ToolOutput { .. }
            | EventPayload::ShellOutput { .. } => return None,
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
mod tests {
    use super::*;
    use crate::config::LogLevel;
    use servo_agent_sdk::{
        BlobRef, CallId, ContentPart, EventPayload, HookPoint, InvocationId, MsgId, ReapOutcome,
        ReqId, SessionId, Sha256Hex, StoppedBy, ToolCall, TurnId, TurnReason, Usage,
    };
    use std::sync::Mutex as StdMutex;
    use std::time::{Duration, UNIX_EPOCH};

    #[derive(Clone)]
    struct FakeClock(Arc<StdMutex<SystemTime>>);

    impl FakeClock {
        fn new(secs: u64) -> Self {
            Self(Arc::new(StdMutex::new(
                UNIX_EPOCH + Duration::from_secs(secs),
            )))
        }

        fn advance(&self, secs: u64) {
            let mut now = self.0.lock().expect("clock");
            *now += Duration::from_secs(secs);
        }

        fn current(&self) -> SystemTime {
            *self.0.lock().expect("clock")
        }

        fn set(&self, secs: u64) {
            *self.0.lock().expect("clock") = UNIX_EPOCH + Duration::from_secs(secs);
        }

        fn getter(&self) -> Arc<dyn Fn() -> SystemTime + Send + Sync> {
            let now = self.0.clone();
            Arc::new(move || *now.lock().expect("clock"))
        }
    }

    #[test]
    fn late_boundary_values_are_redacted_from_local_logs() {
        let dir = tempfile::tempdir().expect("temp");
        let log = LocalLog::at(dir.path());
        let boundary = RedactionBoundary::new(None, None);
        let handle = log.session_with_boundary(LogLevel::Info, true, Vec::new(), &boundary);

        boundary.add_seeds(["sk-late-secret"]);
        assert_eq!(
            handle.redactions.sanitize("value sk-late-secret here"),
            "value [redacted] here"
        );
    }

    fn setup(
        level: LogLevel,
        include_content: bool,
        secs: u64,
    ) -> (tempfile::TempDir, FakeClock, LocalLog, LocalLogHandle) {
        let dir = tempfile::tempdir().expect("temp");
        let clock = FakeClock::new(secs);
        let log = LocalLog::with_clock(dir.path(), clock.getter());
        let handle = log.session(level, include_content, Vec::new());
        (dir, clock, log, handle)
    }

    fn session() -> SessionId {
        SessionId::from("ses_test")
    }

    fn warning(message: &str) -> EventPayload {
        EventPayload::Warning {
            code: "w".to_owned(),
            message: message.to_owned(),
        }
    }

    fn tool_started(description: &str, command: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: CallId::from("call_1"),
            description: description.to_owned(),
            command: command.to_owned(),
            timeout_s: 30,
            shell: None,
        }
    }

    fn stopped_reap() -> EventPayload {
        EventPayload::CommandReaped {
            pid: 42,
            outcome: ReapOutcome::Stopped,
            reason: None,
            session_id: None,
        }
    }

    fn plugin_error() -> EventPayload {
        EventPayload::PluginError {
            plugin: "guard".to_owned(),
            point: HookPoint::ToolBefore,
            message: "boom".to_owned(),
        }
    }

    fn model_response(
        tool_calls: Vec<ToolCall>,
        finish_reason: &str,
        interrupted: bool,
    ) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from("req_test"),
            msg_id: MsgId::from("msg_test"),
            text: String::new(),
            tool_calls,
            reasoning: None,
            thought_ms: None,
            finish_reason: servo_agent_sdk::FinishReason::new(finish_reason),
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                cached_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
            },
            latency_ms: 5,
            raw_blob: BlobRef::new("blob_test"),
            interrupted,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        }
    }

    fn tool_finished(
        exit_code: Option<i32>,
        signal: Option<i32>,
        timed_out: bool,
        interrupted: bool,
    ) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from("call_1"),
            exit_code,
            signal,
            timed_out,
            interrupted,
            shell_reset: false,
            cwd: None,
            duration_ms: 10,
            output_inline: String::new(),
            output_path: None,
            output_bytes: 0,
            output_lines: 0,
            binary: false,
        }
    }

    #[test]
    fn approvals_are_logged_without_their_paths_unless_content_is_wanted() {
        for include_content in [false, true] {
            let (dir, _clock, _log, handle) = setup(LogLevel::Info, include_content, 0);
            handle.observe(
                &session(),
                &EventPayload::ApprovalRequested {
                    approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
                    call_id: CallId::from("call_1"),
                    kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
                    detail: servo_agent_sdk::Escalation {
                        exit_code: Some(1),
                        denials: vec![servo_agent_sdk::Denial::new(
                            "file-write-create",
                            "/opt/private/a",
                        )],
                        grant: None,
                    },
                },
            );
            handle.observe(
                &session(),
                &EventPayload::ApprovalResolved {
                    approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
                    decision: servo_agent_sdk::ApprovalDecision::Deny,
                    by: servo_agent_sdk::ApprovalBy::Policy,
                },
            );

            let text = fs::read_to_string(log_path(&dir)).expect("log");
            assert!(text.contains("approval.requested"), "{text}");
            assert!(text.contains(r#"kind="sandbox.escalation""#), "{text}");
            assert!(text.contains("approval.resolved"), "{text}");
            assert!(text.contains(r#"decision="deny""#), "{text}");
            assert!(text.contains(r#"by="policy""#), "{text}");
            assert_eq!(text.contains("/opt/private/a"), include_content, "{text}");
        }
    }

    #[test]
    fn questions_are_logged_with_their_text_optional_and_never_an_answer() {
        for include_content in [false, true] {
            let (dir, _clock, _log, handle) = setup(LogLevel::Info, include_content, 0);
            handle.observe(
                &session(),
                &EventPayload::QuestionRequested {
                    question_id: servo_agent_sdk::QuestionId::from("q_1"),
                    call_id: CallId::from("call_1"),
                    question: "which environment?".to_owned(),
                    title: Some("Environment".to_owned()),
                    choices: vec!["Staging".to_owned(), "Production".to_owned()],
                    multiple: true,
                    allow_blank: false,
                },
            );
            handle.observe(
                &session(),
                &EventPayload::QuestionResolved {
                    question_id: servo_agent_sdk::QuestionId::from("q_1"),
                    outcome: servo_agent_sdk::QuestionOutcome::Answered,
                },
            );

            let text = fs::read_to_string(log_path(&dir)).expect("log");
            assert!(text.contains("question.requested"), "{text}");
            assert!(text.contains(r#"question_id="q_1""#), "{text}");
            assert!(text.contains("question.resolved"), "{text}");
            assert!(text.contains(r#"outcome="answered""#), "{text}");
            assert!(text.contains("multiple=true"), "{text}");
            for content in ["which environment?", "Environment", "Staging", "Production"] {
                assert_eq!(text.contains(content), include_content, "{content}: {text}");
            }
            assert!(!text.contains("answer="), "{text}");
        }
    }

    /// A command a person ran is logged like a model's: that it started and how it
    /// ended always, what was typed and what it printed only when content is
    /// wanted, and the live output never.
    #[test]
    fn a_persons_command_is_logged_without_its_text_unless_content_is_wanted() {
        for include_content in [false, true] {
            let (dir, _clock, _log, handle) = setup(LogLevel::Info, include_content, 0);
            handle.observe(
                &session(),
                &EventPayload::ShellStarted {
                    shell_id: CallId::from("shell_1"),
                    command: "cat private.txt".to_owned(),
                    timeout_s: 120,
                },
            );
            handle.observe(
                &session(),
                &EventPayload::ShellOutput {
                    shell_id: CallId::from("shell_1"),
                    data: "live chunk".to_owned(),
                },
            );
            handle.observe(
                &session(),
                &EventPayload::ShellFinished {
                    shell_id: CallId::from("shell_1"),
                    msg_id: MsgId::from("msg_2"),
                    command: "cat private.txt".to_owned(),
                    exit_code: Some(2),
                    signal: None,
                    timed_out: false,
                    interrupted: false,
                    duration_ms: 9,
                    output_inline: "secret contents".to_owned(),
                    output_path: None,
                    output_bytes: 15,
                    output_lines: 1,
                    binary: false,
                },
            );

            let text = fs::read_to_string(log_path(&dir)).expect("log");
            assert!(text.contains("shell.started"), "{text}");
            assert!(text.contains(r#"shell_id="shell_1""#), "{text}");
            assert!(text.contains("shell.finished"), "{text}");
            assert!(text.contains("exit_code=2"), "{text}");
            assert!(
                !text.contains("live chunk"),
                "live output is not logged: {text}"
            );
            assert_eq!(text.contains("cat private.txt"), include_content, "{text}");
            assert_eq!(text.contains("secret contents"), include_content, "{text}");
        }
    }

    /// A command a person ran that failed is an error line, the way a model's is.
    #[test]
    fn a_persons_command_that_failed_is_logged_as_an_error() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Error, false, 0);
        for (exit_code, interrupted) in [(Some(0), false), (Some(1), false), (None, true)] {
            handle.observe(
                &session(),
                &EventPayload::ShellFinished {
                    shell_id: CallId::from("shell_1"),
                    msg_id: MsgId::from("msg_2"),
                    command: "x".to_owned(),
                    exit_code,
                    signal: None,
                    timed_out: false,
                    interrupted,
                    duration_ms: 1,
                    output_inline: String::new(),
                    output_path: None,
                    output_bytes: 0,
                    output_lines: 0,
                    binary: false,
                },
            );
        }
        let text = fs::read_to_string(log_path(&dir)).expect("log");
        assert_eq!(
            text.matches("shell.finished").count(),
            2,
            "a clean exit is below the error level and the other two are not: {text}"
        );
    }

    fn log_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("logs").join("servo.log")
    }

    fn read_log(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(log_path(dir)).unwrap_or_default()
    }

    fn lines(dir: &tempfile::TempDir) -> Vec<String> {
        read_log(dir).lines().map(str::to_owned).collect()
    }

    /// A resumed session settling a descendant's group names the descendant in its
    /// own log line, under a key of its own: `session_id` on every line is the
    /// session that wrote it, and a second one would hide or repeat that.
    #[test]
    fn a_descendants_reaped_command_names_the_descendant_beside_the_writer() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::CommandReaped {
                pid: 42,
                outcome: ReapOutcome::Stopped,
                reason: None,
                session_id: Some(SessionId::from("ses_child")),
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("command.reaped"), "{text}");
        assert!(text.contains("descendant_id=\"ses_child\""), "{text}");
        assert_eq!(text.matches("session_id=").count(), 1, "{text}");
        assert!(text.contains("session_id=\"ses_test\""), "{text}");
    }

    /// The session's own command logs as it did before the record could name a
    /// session: no attribute for a descendant that is not there.
    #[test]
    fn a_sessions_own_reaped_command_logs_no_descendant() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        handle.observe(&session(), &stopped_reap());
        let text = read_log(&dir);
        assert!(text.contains("command.reaped"), "{text}");
        assert!(!text.contains("descendant_id"), "{text}");
    }

    #[test]
    fn level_threshold_filters_each_event_class() {
        for (level, expected) in [
            (LogLevel::Error, vec!["plugin.error"]),
            (LogLevel::Warn, vec!["warning", "plugin.error"]),
            (
                LogLevel::Info,
                vec!["tool.started", "warning", "plugin.error"],
            ),
            (
                LogLevel::Debug,
                vec!["tool.started", "warning", "command.reaped", "plugin.error"],
            ),
            (
                LogLevel::Trace,
                vec!["tool.started", "warning", "command.reaped", "plugin.error"],
            ),
        ] {
            let (dir, _clock, _log, handle) = setup(level, false, 1_780_000_000);
            handle.observe(&session(), &tool_started("list", "ls"));
            handle.observe(&session(), &warning("slow"));
            handle.observe(&session(), &stopped_reap());
            handle.observe(&session(), &plugin_error());
            let records = lines(&dir);
            let names: Vec<&str> = records
                .iter()
                .map(|line| line.split(' ').nth(2).expect("name"))
                .collect();
            assert_eq!(names, expected, "at {level:?}");
        }
    }

    #[test]
    fn off_writes_nothing_and_creates_no_directory() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Off, true, 1_780_000_000);
        handle.observe(&session(), &plugin_error());
        handle.hook_started(&session(), HookPoint::ToolBefore, "guard");
        handle.hook_finished(
            &session(),
            HookPoint::ToolBefore,
            "guard",
            "continue",
            true,
            Some("bad"),
        );
        assert!(!dir.path().join("logs").exists());
        assert_eq!(handle.level(), LogLevel::Off);
        assert!(handle.include_content());
    }

    #[test]
    fn every_record_is_one_escaped_redacted_line() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, true, 1_780_000_000);
        let secret = "token-123-secret";
        let handle = handle.log.session(
            handle.level(),
            handle.include_content(),
            vec![secret.to_owned()],
        );
        handle.observe(
            &session(),
            &tool_started(
                "quote \" backslash \\ newline \n tab \t bell \u{7}",
                &format!("curl https://example.test/?key={secret}"),
            ),
        );
        handle.observe(&session(), &warning("line one\nline two"));
        let lines = lines(&dir);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("tool.started"))
                .count(),
            1
        );
        assert_eq!(
            lines.iter().filter(|line| line.contains("warning")).count(),
            1
        );
        assert!(
            lines[0]
                .contains(r#"description="quote \" backslash \\ newline \n tab \t bell \u{7}""#),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].contains("command=\"curl [redacted-url]\""),
            "{}",
            lines[0]
        );
        assert!(!read_log(&dir).contains(secret));
        assert!(
            lines[1].contains(r#"message="line one\nline two""#),
            "{}",
            lines[1]
        );
        assert!(!lines[0].contains('\u{7}'));
        assert!(
            lines[0].starts_with("2026-05-28T20:26:40.000Z"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn content_fields_stay_out_without_opt_in() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        let handle = handle
            .log
            .session(LogLevel::Debug, false, vec!["top-secret".to_owned()]);
        handle.observe(
            &session(),
            &tool_started("sensitive description", "echo top-secret"),
        );
        handle.observe(&session(), &warning("sensitive warning"));
        handle.observe(
            &session(),
            &EventPayload::TurnFinished {
                turn_id: TurnId::from("turn_1"),
                reason: TurnReason::Stopped,
                stopped_by: Some(StoppedBy {
                    plugin: "guard".to_owned(),
                    reason: "because".to_owned(),
                }),
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("tool.started"), "{text}");
        assert!(text.contains("plugin=\"guard\""), "{text}");
        assert!(
            !text.contains("reason="),
            "turn reason should be absent: {text}"
        );
        for hidden in [
            "sensitive description",
            "top-secret",
            "sensitive warning",
            "because",
        ] {
            assert!(!text.contains(hidden), "leaked {hidden}: {text}");
        }
    }

    #[test]
    fn transient_deltas_and_tool_output_are_ignored() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Trace, true, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::ModelDelta {
                req_id: ReqId::from("req_1"),
                reasoning: Some("think".to_owned()),
                text: Some("hello".to_owned()),
                tool_call_delta: None,
            },
        );
        handle.observe(
            &session(),
            &EventPayload::ToolOutput {
                call_id: CallId::from("call_1"),
                data: "chunk".to_owned(),
            },
        );
        assert!(!log_path(&dir).exists());
        assert!(lines(&dir).is_empty());
    }

    #[test]
    fn model_response_and_user_message_respect_content_opt_in() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        let response = EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            text: "private answer".to_owned(),
            tool_calls: vec![ToolCall {
                call_id: CallId::from("call_1"),
                name: "bash".to_owned(),
                arguments_raw: "{}".to_owned(),
            }],
            reasoning: Some("private thought".to_owned()),
            thought_ms: Some(12),
            finish_reason: servo_agent_sdk::FinishReason::new("stop"),
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: Some(2),
                cache_write_tokens: None,
                reasoning_tokens: None,
            },
            latency_ms: 20,
            raw_blob: BlobRef::new("blob_1"),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        };
        let user = EventPayload::UserMessage {
            msg_id: MsgId::from("msg_0"),
            content: vec![ContentPart::Text {
                text: "private prompt".to_owned(),
            }],
            steered: false,
        };
        let developer = EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg_2"),
            content: "private wake".to_owned(),
            trigger: Some(servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
        };
        handle.observe(&session(), &response);
        handle.observe(&session(), &user);
        handle.observe(&session(), &developer);
        let text = read_log(&dir);
        assert!(text.contains("tool_call_count=1"), "{text}");
        assert!(text.contains("parts=1"), "{text}");
        assert!(text.contains("cached_tokens=2"), "{text}");
        assert!(text.contains("thought_ms=12"), "{text}");
        for hidden in [
            "private answer",
            "private thought",
            "private prompt",
            "private wake",
            "tool_calls=",
        ] {
            assert!(!text.contains(hidden), "leaked {hidden}: {text}");
        }

        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        let developer = EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg_2"),
            content: "private wake".to_owned(),
            trigger: Some(servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
        };
        handle.observe(&session(), &response);
        handle.observe(&session(), &user);
        handle.observe(&session(), &developer);
        let text = read_log(&dir);
        assert!(text.contains("text=\"private answer\""), "{text}");
        assert!(text.contains("content=\"private wake\""), "{text}");
        assert!(text.contains("reasoning=\"private thought\""), "{text}");
        assert!(text.contains("content=\"private prompt\""), "{text}");
        assert!(text.contains("calls="), "{text}");
    }

    #[test]
    fn a_rename_is_logged_as_a_length_unless_content_is_allowed() {
        let renamed = EventPayload::SessionRenamed {
            title: "private name".to_owned(),
            generated: false,
        };
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        handle.observe(&session(), &renamed);
        let text = read_log(&dir);
        assert!(text.contains("session.renamed"), "{text}");
        assert!(text.contains("chars=12"), "{text}");
        assert!(!text.contains("private name"), "leaked the name: {text}");

        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        handle.observe(&session(), &renamed);
        assert!(read_log(&dir).contains("title=\"private name\""));
    }

    #[test]
    fn session_event_never_records_cwd_or_prompt_blobs() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::SessionCreated {
                schema_version: 1,
                session_id: SessionId::from("ses_1"),
                parent_id: None,
                depth: 0,
                cwd: "/private/workspace".to_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "openai".to_owned(),
                executor: "local".to_owned(),
                servo_version: "0.1.0".to_owned(),
                plugins: Vec::new(),
                system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
                system_prompt_blob: BlobRef::new("blob_prompt"),
                reasoning_effort: None,
                forked_from: None,
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("session.created"), "{text}");
        assert!(text.contains("session_id=\"ses_1\""), "{text}");
        assert_eq!(text.matches("session_id=").count(), 1, "{text}");
        assert!(!text.contains("/private/workspace"), "{text}");
        assert!(!text.contains("blob_prompt"), "{text}");
    }

    #[test]
    fn reasoning_events_record_the_effort_they_use() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        let high = servo_agent_sdk::ReasoningEffort::parse("high").unwrap();
        let low = servo_agent_sdk::ReasoningEffort::parse("low").unwrap();
        handle.observe(
            &session(),
            &EventPayload::SessionCreated {
                schema_version: 1,
                session_id: SessionId::from("ses_1"),
                parent_id: None,
                depth: 0,
                cwd: "/work".to_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "chat_completions".to_owned(),
                executor: "local".to_owned(),
                servo_version: "0.1.0".to_owned(),
                plugins: Vec::new(),
                system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                reasoning_effort: Some(high.clone()),
                forked_from: None,
            },
        );
        handle.observe(
            &session(),
            &EventPayload::SessionResumed {
                recovered_events: 1,
                dropped_bytes: 0,
                servo_version: "0.1.0".to_owned(),
                system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                model: None,
                provider: None,
                reasoning_effort: Some(low.clone()),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::ModelRequest {
                turn_id: TurnId::from("turn_1"),
                req_id: ReqId::from("req_1"),
                attempt: 1,
                provider: "openai".to_owned(),
                api: "chat_completions".to_owned(),
                encoder_version: 4,
                model: "gpt-5".to_owned(),
                reasoning_effort: Some(low.clone()),
                message_ids: vec![MsgId::from("msg_1")],
                messages_blob: None,
                tools_blob: None,
                params: serde_json::Map::new(),
                system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
                body_sha256: Sha256Hex::new("b".repeat(64)),
                body_len: 12,
                cache_markers: false,
                dialect: Default::default(),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::ReasoningChanged {
                reasoning_effort: Some(high),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::ReasoningChanged {
                reasoning_effort: None,
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("session.created"), "{text}");
        assert!(text.contains("session.resumed"), "{text}");
        assert!(text.contains("model.request"), "{text}");
        assert!(text.contains("reasoning.changed"), "{text}");
        assert!(
            text.matches("reasoning_effort=\"high\"").count() >= 2,
            "{text}"
        );
        assert_eq!(
            text.matches("reasoning_effort=\"low\"").count(),
            2,
            "{text}"
        );
    }

    /// An edit is logged by what it did and how many messages it named: the
    /// summary text is conversation content and stays out of the diagnostic log.
    #[test]
    fn a_context_edit_is_logged_without_its_summary() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::ContextEdit {
                op: servo_agent_sdk::ContextOp::Summarize,
                msg_ids: vec![MsgId::from("msg_1"), MsgId::from("msg_2")],
                text: Some("the password is hunter2".to_owned()),
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("context.edit"), "{text}");
        assert!(text.contains("op=\"summarize\""), "{text}");
        assert!(text.contains("message_count=2"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[test]
    fn a_reload_that_withdraws_the_effort_says_so_in_the_log() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::SessionReloaded {
                system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                plugins: Vec::new(),
                api: None,
                executor: None,
                reasoning_effort_cleared: true,
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("reasoning_effort_cleared=true"), "{text}");
    }

    #[test]
    fn local_date_rotation_moves_the_active_file_to_an_archive() {
        let (dir, clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        let first_day = local_date((clock.0.lock().expect("clock")).to_owned());
        handle.observe(&session(), &warning("first"));
        clock.advance(86_400);
        let second_day = local_date((clock.0.lock().expect("clock")).to_owned());
        assert_ne!(first_day, second_day);
        handle.observe(&session(), &warning("second"));
        let archive = dir
            .path()
            .join("logs")
            .join(format!("servo.log.{first_day}"));
        assert!(archive.exists(), "missing archive {archive:?}");
        let archived = fs::read_to_string(&archive).expect("archive");
        assert!(
            archived.starts_with("2026-05-28T20:26:40.000Z"),
            "{archived:?}"
        );
        assert_eq!(lines(&dir).len(), 1);
        assert!(
            read_log(&dir).starts_with("2026-05-29T20:26:40.000Z"),
            "{:?}",
            read_log(&dir)
        );
    }

    #[test]
    fn rotation_appends_into_an_existing_archive_of_the_same_day() {
        let (dir, clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        let first_day = local_date((clock.0.lock().expect("clock")).to_owned());
        handle.observe(&session(), &warning("one"));
        clock.advance(86_400);
        let archive = dir
            .path()
            .join("logs")
            .join(format!("servo.log.{first_day}"));
        fs::write(&archive, "earlier\n").expect("seed archive");
        handle.observe(&session(), &warning("two"));
        let archived = fs::read_to_string(&archive).expect("archive");
        assert!(archived.starts_with("earlier\n"), "{archived:?}");
        assert!(
            archived.contains("2026-05-28T20:26:40.000Z"),
            "{archived:?}"
        );
        assert!(
            read_log(&dir).starts_with("2026-05-29T20:26:40.000Z"),
            "{:?}",
            read_log(&dir)
        );
    }

    #[test]
    fn retention_keeps_six_newest_archives_and_ignores_other_files() {
        let dir = tempfile::tempdir().expect("temp");
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).expect("mkdir");
        for day in 1..=8 {
            fs::write(logs.join(format!("servo.log.2026-01-{day:02}")), "old\n").expect("seed");
        }
        fs::write(logs.join("servo.log.keep-me"), "keep\n").expect("unrelated archive");
        fs::write(logs.join("other.log"), "keep\n").expect("unrelated file");
        let clock = FakeClock::new(1_780_000_000);
        let log = LocalLog::with_clock(dir.path(), clock.getter());
        let handle = log.session(LogLevel::Info, false, Vec::new());
        handle.observe(&session(), &warning("now"));
        let mut archives: Vec<String> = fs::read_dir(&logs)
            .expect("read")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name != "servo.log"
                    && name != ".servo.log.lock"
                    && name != "servo.log.keep-me"
                    && name != "other.log"
            })
            .collect();
        archives.sort();
        assert_eq!(archives.len(), KEPT_ARCHIVES, "{archives:?}");
        assert!(logs.join("servo.log.2026-01-08").exists());
        assert!(!logs.join("servo.log.2026-01-01").exists());
        assert!(!logs.join("servo.log.2026-01-02").exists());
        assert!(logs.join("servo.log.keep-me").exists());
        assert!(logs.join("other.log").exists());
    }

    #[test]
    fn status_reports_active_path_size_and_next_midnight() {
        let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        let before = log.status();
        assert_eq!(before.path, log_path(&dir));
        assert_eq!(before.size_bytes, 0);
        assert!(
            before.next_rotation_at.ends_with('Z'),
            "{}",
            before.next_rotation_at
        );
        assert!(before.next_rotation_at.contains('T'));
        handle.observe(&session(), &warning("one"));
        let after = log.status();
        assert_eq!(after.size_bytes as usize, read_log(&dir).len());
    }

    #[test]
    fn directory_and_lock_are_private() {
        let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        assert!(log.initialize());
        handle.observe(&session(), &warning("one"));
        let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode(&dir.path().join("logs")), 0o700);
        assert_eq!(
            mode(&dir.path().join("logs").join(".servo.log.lock")),
            0o600
        );
        assert_eq!(mode(&log_path(&dir)), 0o600);
    }

    #[test]
    fn failed_initialization_reports_one_shutdown_warning_for_the_process() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("not-a-directory");
        fs::write(&home, "file").expect("write blocker");
        let log = LocalLog::at(&home);
        assert!(!log.initialize());
        let session_a = SessionId::from("ses_a");
        let session_b = SessionId::from("ses_b");
        let handle = log.session(LogLevel::Info, true, Vec::new());
        assert!(handle.claim_warning(&session_a));
        assert!(!handle.claim_warning(&session_b));
        assert_eq!(
            log.take_shutdown_warning(),
            None,
            "a claimed warning must not also print at shutdown"
        );
        handle.consume_warning(&session_a);
        assert_eq!(log.take_shutdown_warning(), None);
        assert!(!handle.claim_warning(&session_b));
    }

    #[test]
    fn mid_run_write_failure_latches_off_and_warns_once() {
        let (dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        assert!(log.initialize());
        let logs = dir.path().join("logs");
        fs::remove_dir_all(&logs).expect("rm logs");
        fs::write(&logs, "blocker").expect("block logs dir");
        handle.observe(&session(), &warning("one"));
        assert!(logs.is_file(), "a file replaced the directory");
        assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
        assert_eq!(log.take_shutdown_warning(), None);
        let status = log.status();
        assert_eq!(status.size_bytes, 0);
        assert!(!log.initialize());
    }

    #[test]
    fn a_rotation_by_another_process_does_not_rotate_the_new_active_file() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path();
        let now = SystemTime::now();
        let day_one = now.duration_since(UNIX_EPOCH).expect("epoch").as_secs();
        let clock_a = FakeClock::new(day_one);
        let clock_b = FakeClock::new(day_one);
        let log_a = LocalLog::with_clock(home, clock_a.getter());
        let log_b = LocalLog::with_clock(home, clock_b.getter());
        assert!(log_a.initialize());
        assert!(log_b.initialize());
        assert!(log_a.append("a day one"));
        assert!(log_b.append("b day one"));
        let first_day = local_date(clock_a.current());
        let second_day_time = now + Duration::from_secs(86_400);
        assert_ne!(local_date(now), local_date(second_day_time));
        clock_a.set(day_one + 86_400);
        clock_b.set(day_one + 86_400);
        assert!(log_a.append("a day two"));
        let active = home.join("logs").join("servo.log");
        fs::File::options()
            .write(true)
            .open(&active)
            .expect("active")
            .set_modified(second_day_time)
            .expect("mtime");
        assert!(log_b.append("b day two"));
        let archive = fs::read_to_string(home.join("logs").join(format!("servo.log.{first_day}")))
            .expect("archive");
        assert_eq!(archive.lines().count(), 2, "{archive}");
        assert!(!archive.contains("day two"), "{archive}");
        let current = fs::read_to_string(&active).expect("active");
        assert_eq!(current.lines().count(), 2, "{current}");
        assert!(current.contains("a day two"), "{current}");
        assert!(current.contains("b day two"), "{current}");
    }

    #[test]
    fn an_active_file_that_cannot_be_opened_latches_off_and_warns_once() {
        let (dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        assert!(log.initialize());
        let active = dir.path().join("logs").join("servo.log");
        fs::create_dir_all(&active).expect("block active file");
        handle.observe(&session(), &warning("one"));
        assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
        assert_eq!(log.take_shutdown_warning(), None);
        assert_eq!(log.status().size_bytes, 0);
        handle.observe(&session(), &warning("two"));
        assert_eq!(log.take_shutdown_warning(), None);
    }

    #[test]
    fn concurrent_writers_append_every_line_once() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path();
        assert!(LocalLog::at(home).initialize());
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let home = home.to_path_buf();
                scope.spawn(move || {
                    let log = LocalLog::at(&home);
                    for seq in 0..40 {
                        assert!(log.append(&format!("thread={thread} seq={seq}")));
                    }
                });
            }
        });
        let text = fs::read_to_string(home.join("logs").join("servo.log")).expect("log");
        let lines: std::collections::BTreeSet<&str> = text.lines().collect();
        assert_eq!(lines.len(), 160, "every line is present once");
        assert_eq!(text.lines().count(), 160, "no line is duplicated");
    }

    #[test]
    fn hook_spans_write_boundaries_and_gate_their_reason() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        handle.hook_started(&session(), HookPoint::ToolBefore, "guard");
        handle.hook_finished(
            &session(),
            HookPoint::ToolBefore,
            "guard",
            "continue",
            false,
            Some("secret reason"),
        );
        handle.hook_finished(
            &session(),
            HookPoint::ToolAfter,
            "guard",
            "panic",
            true,
            Some("secret failure"),
        );
        let text = read_log(&dir);
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(
            text.contains("hook.started hook.point=\"tool_before\" plugin=\"guard\""),
            "{text}"
        );
        assert!(
            text.lines().any(|line| line.contains("DEBUG hook.finished")
                && line.contains("outcome=\"continue\"")),
            "{text}"
        );
        assert!(
            text.lines()
                .any(|line| line.contains("ERROR hook.finished") && line.contains("failed=true")),
            "{text}"
        );
        assert!(!text.contains("secret"), "{text}");

        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, true, 1_780_000_000);
        handle.hook_finished(
            &session(),
            HookPoint::ToolBefore,
            "guard",
            "continue",
            false,
            Some("because"),
        );
        let text = read_log(&dir);
        assert!(text.contains("reason=\"because\""), "{text}");
        assert!(!text.contains("failed=true"));
    }

    #[test]
    fn every_event_and_hook_line_carries_the_session_id() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        let first = SessionId::from("ses_first");
        let second = SessionId::from("ses_second");
        handle.observe(&first, &warning("one"));
        handle.observe(&second, &warning("two"));
        handle.hook_started(&first, HookPoint::ToolBefore, "guard");
        handle.hook_finished(
            &first,
            HookPoint::ToolBefore,
            "guard",
            "continue",
            false,
            None,
        );
        let records = lines(&dir);
        assert_eq!(records.len(), 4, "{records:?}");
        assert!(
            records[0].contains("session_id=\"ses_first\""),
            "{records:?}"
        );
        assert!(
            records[1].contains("session_id=\"ses_second\""),
            "{records:?}"
        );
        assert!(
            records[2].contains("session_id=\"ses_first\""),
            "{records:?}"
        );
        assert!(
            records[3].contains("session_id=\"ses_first\""),
            "{records:?}"
        );
        assert!(
            records
                .iter()
                .all(|line| line.matches("session_id=").count() == 1),
            "{records:?}"
        );
    }

    #[test]
    fn tool_call_arguments_are_redacted_before_json_encoding() {
        let secret = "quote\"slash\\secret";
        let redactions = Redactions::new([secret]);
        let arguments = serde_json::json!({
            "outer": {
                "inner": format!("before {secret} after"),
                "count": 1,
            },
            "items": [format!("{secret}")],
        });
        let valid = ToolCall {
            call_id: CallId::from("call_1"),
            name: "bash".to_owned(),
            arguments_raw: arguments.to_string(),
        };
        let malformed = ToolCall {
            call_id: CallId::from("call_2"),
            name: format!("tool-{secret}"),
            arguments_raw: format!("not-json {{\"value\": \"{secret}\""),
        };
        let encoded = sanitize_tool_calls(&[valid, malformed], &redactions).expect("encoded");
        assert!(!encoded.contains("secret"), "{encoded}");
        assert!(!encoded.contains("quote\\\""), "{encoded}");
        let parsed: serde_json::Value = serde_json::from_str(&encoded).expect("valid json");
        let calls = parsed.as_array().expect("calls array");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["name"], "bash");
        let inner: serde_json::Value = serde_json::from_str(
            calls[0]["arguments_raw"]
                .as_str()
                .expect("arguments string"),
        )
        .expect("inner json");
        assert_eq!(inner["outer"]["inner"], "before [redacted] after");
        assert_eq!(inner["outer"]["count"], 1);
        assert_eq!(inner["items"][0], "[redacted]");
        assert_eq!(calls[1]["name"], "tool-[redacted]");
        assert_eq!(
            calls[1]["arguments_raw"]
                .as_str()
                .expect("fallback is a string"),
            "[unparseable]"
        );
    }

    #[test]
    fn model_response_arguments_do_not_leak_escaped_secrets() {
        let secret = "arg\"quote\\slash-secret";
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        let handle = handle
            .log
            .session(LogLevel::Info, true, vec![secret.to_owned()]);
        let arguments = serde_json::json!({"nested": {"value": format!("x={secret}")}}).to_string();
        let response = model_response(
            vec![ToolCall {
                call_id: CallId::from("call_1"),
                name: "bash".to_owned(),
                arguments_raw: arguments,
            }],
            "tool_calls",
            false,
        );
        handle.observe(&session(), &response);
        let text = read_log(&dir);
        assert!(text.contains("calls="), "{text}");
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("slash"), "{text}");
    }

    #[test]
    fn tool_call_arguments_redact_unconfigured_named_credentials() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        let response = model_response(
            vec![ToolCall {
                call_id: CallId::from("call_1"),
                name: "bash".to_owned(),
                arguments_raw: r#"{"command":"true","password":"strawberry-747"}"#.to_owned(),
            }],
            "tool_calls",
            false,
        );
        handle.observe(&session(), &response);
        let text = read_log(&dir);
        assert!(text.contains("[redacted]"), "{text}");
        assert!(!text.contains("strawberry-747"), "{text}");
    }

    #[test]
    fn command_argv_is_redacted_before_json_encoding() {
        let secret = "arg\"quote\\slash-secret";
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        let handle = handle
            .log
            .session(LogLevel::Info, true, vec![secret.to_owned()]);
        handle.observe(
            &session(),
            &EventPayload::CommandInvoked {
                call_id: Some(CallId::from("call_1")),
                invocation_id: InvocationId::from("inv_1"),
                name: "run".to_owned(),
                argv: vec![
                    "echo".to_owned(),
                    format!("prefix={secret}"),
                    "plain".to_owned(),
                ],
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("argv="), "{text}");
        assert!(text.contains("[redacted]"), "{text}");
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("slash"), "{text}");
    }

    #[test]
    fn failure_responses_are_logged_at_error_or_warn() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Warn, false, 1_780_000_000);
        let interrupted = model_response(Vec::new(), "stop", true);
        let error = model_response(Vec::new(), "error", false);
        handle.observe(&session(), &interrupted);
        handle.observe(&session(), &error);
        let records = lines(&dir);
        assert_eq!(records.len(), 2, "{records:?}");
        assert!(records[0].contains("WARN model.response"), "{records:?}");
        assert!(records[1].contains("ERROR model.response"), "{records:?}");

        let (dir, _clock, _log, handle) = setup(LogLevel::Error, false, 1_780_000_000);
        handle.observe(&session(), &interrupted);
        handle.observe(&session(), &error);
        let records = lines(&dir);
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(records[0].contains("ERROR model.response"), "{records:?}");
    }

    #[test]
    fn failed_tool_and_command_outcomes_are_logged_as_errors() {
        let ok = tool_finished(Some(0), None, false, false);
        let (dir, _clock, _log, handle) = setup(LogLevel::Error, false, 1_780_000_000);
        for payload in [
            ok.clone(),
            tool_finished(Some(1), None, false, false),
            tool_finished(None, None, true, false),
            tool_finished(None, Some(9), false, false),
            tool_finished(None, None, false, true),
        ] {
            handle.observe(&session(), &payload);
        }
        let records = lines(&dir);
        assert_eq!(records.len(), 4, "{records:?}");
        assert!(
            records
                .iter()
                .all(|line| line.contains("ERROR tool.finished")),
            "{records:?}"
        );

        let (dir, _clock, _log, handle) = setup(LogLevel::Error, false, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 0,
                duration_ms: 3,
            },
        );
        handle.observe(
            &session(),
            &EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_2"),
                exit_code: 2,
                duration_ms: 3,
            },
        );
        let records = lines(&dir);
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(records[0].contains("ERROR command.finished"), "{records:?}");
        assert!(
            records[0].contains("invocation_id=\"inv_2\""),
            "{records:?}"
        );

        let (dir, _clock, _log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        handle.observe(&session(), &ok);
        handle.observe(
            &session(),
            &EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_3"),
                exit_code: 0,
                duration_ms: 3,
            },
        );
        let records = lines(&dir);
        assert_eq!(records.len(), 2, "{records:?}");
        assert!(records[0].contains("INFO tool.finished"), "{records:?}");
        assert!(records[1].contains("INFO command.finished"), "{records:?}");
    }

    #[test]
    fn existing_directory_and_active_file_are_made_private() {
        let (dir, clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        let logs = dir.path().join("logs");
        fs::create_dir(&logs).expect("logs dir");
        fs::set_permissions(&logs, fs::Permissions::from_mode(0o755)).expect("chmod logs");
        let active = log_path(&dir);
        fs::write(&active, "").expect("seed active");
        fs::set_permissions(&active, fs::Permissions::from_mode(0o644)).expect("chmod active");
        fs::File::options()
            .write(true)
            .open(&active)
            .expect("active")
            .set_modified(clock.current())
            .expect("mtime");
        handle.observe(&session(), &warning("one"));
        let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode(&logs), 0o700);
        assert_eq!(mode(&active), 0o600);
        assert!(read_log(&dir).contains("warning"), "{}", read_log(&dir));
    }

    #[test]
    fn rotation_hardens_active_and_existing_archive_permissions() {
        let (dir, clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        let first_day = local_date(clock.current());
        handle.observe(&session(), &warning("before"));
        let active = log_path(&dir);
        fs::set_permissions(&active, fs::Permissions::from_mode(0o644)).expect("chmod active");
        clock.advance(86_400);
        handle.observe(&session(), &warning("after"));
        let archive = dir
            .path()
            .join("logs")
            .join(format!("servo.log.{first_day}"));
        let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode(&archive), 0o600);
        assert_eq!(mode(&active), 0o600);

        let (dir, clock, _log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
        let first_day = local_date(clock.current());
        handle.observe(&session(), &warning("one"));
        let archive = dir
            .path()
            .join("logs")
            .join(format!("servo.log.{first_day}"));
        fs::write(&archive, "earlier\n").expect("seed archive");
        fs::set_permissions(&archive, fs::Permissions::from_mode(0o644)).expect("chmod archive");
        clock.advance(86_400);
        handle.observe(&session(), &warning("two"));
        assert_eq!(mode(&archive), 0o600);
        assert_eq!(mode(&log_path(&dir)), 0o600);
        let archived = fs::read_to_string(&archive).expect("archive");
        assert!(archived.contains("warning code=\"w\""), "{archived:?}");
    }

    #[test]
    fn a_held_lock_fails_the_sink_without_blocking_and_warns_once() {
        let (dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        assert!(log.initialize());
        let lock_path = dir.path().join("logs").join(".servo.log.lock");
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .expect("lock file");
        let _held =
            nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusive).expect("hold lock");
        let started = std::time::Instant::now();
        handle.observe(&session(), &warning("blocked"));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "lock wait must be bounded"
        );
        assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
        handle.observe(&session(), &warning("after"));
        assert_eq!(log.take_shutdown_warning(), None);
        assert!(!log_path(&dir).exists());
    }
    /// Hook outcomes, a hook-made approval, and MCP elicitation have fixed
    /// log lines: the event, the actor, and the optional reason or message.
    #[test]
    fn hook_approval_and_elicitation_log_lines_are_pinned() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::HookCompleted {
                event: servo_agent_sdk::HookPoint::ToolBefore,
                handler: "command#0".to_owned(),
                outcome: "denied".to_owned(),
                duration_ms: 12,
                reason: Some("not this command".to_owned()),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::ApprovalResolved {
                approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
                decision: servo_agent_sdk::ApprovalDecision::Deny,
                by: servo_agent_sdk::ApprovalBy::Hook,
            },
        );
        handle.observe(
            &session(),
            &EventPayload::McpElicitationRequested {
                server: "fixture".to_owned(),
                request_id: "answer".to_owned(),
                mode: "form".to_owned(),
                message: "Need your name".to_owned(),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::McpElicitationResolved {
                server: "fixture".to_owned(),
                request_id: "answer".to_owned(),
                mode: "form".to_owned(),
                action: "decline".to_owned(),
                source: "policy".to_owned(),
                reason: Some("no_owner".to_owned()),
            },
        );
        insta::assert_snapshot!(read_log(&dir));
    }

    /// Without content the log keeps the shape and drops the handler's reason
    /// and the server's message.
    #[test]
    fn hook_and_elicitation_content_is_omitted_unless_wanted() {
        let (dir, _clock, _log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
        handle.observe(
            &session(),
            &EventPayload::HookCompleted {
                event: servo_agent_sdk::HookPoint::ToolBefore,
                handler: "command#0".to_owned(),
                outcome: "denied".to_owned(),
                duration_ms: 12,
                reason: Some("not this command".to_owned()),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::McpElicitationRequested {
                server: "fixture".to_owned(),
                request_id: "answer".to_owned(),
                mode: "form".to_owned(),
                message: "Need your name".to_owned(),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::McpElicitationResolved {
                server: "fixture".to_owned(),
                request_id: "answer".to_owned(),
                mode: "form".to_owned(),
                action: "decline".to_owned(),
                source: "policy".to_owned(),
                reason: Some("no_owner".to_owned()),
            },
        );
        let text = read_log(&dir);
        assert!(text.contains("hook.completed"), "{text}");
        assert!(text.contains("mcp.elicitation.requested"), "{text}");
        assert!(text.contains("mcp.elicitation.resolved"), "{text}");
        assert!(!text.contains("not this command"), "{text}");
        assert!(!text.contains("Need your name"), "{text}");
        assert!(!text.contains("no_owner"), "{text}");
    }
}
