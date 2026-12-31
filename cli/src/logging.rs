//! The process's one local diagnostic log handle.
//!
//! Built lazily from the first session config that enables local logging, then
//! shared by every session this process assembles, including children. The
//! directory and sink are process-wide; each session's config still decides its
//! level, content permission, and redaction values on reload.

use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_core::{
    LOGGING_WARNING_MESSAGE, LocalLog, LocalLogHandle, LogLevel, LoggingConfig,
};
use servo_agent_sdk::{SessionId, Warning};

const LOGGING_WARNING_HINT: &str =
    "check that the session directory is writable and has free space, then restart servo";

#[derive(Clone, Default)]
pub(crate) struct LoggingCell {
    inner: Arc<SharedLogCell>,
}

#[derive(Default)]
struct SharedLogCell {
    state: Mutex<LogState>,
}

#[derive(Default)]
enum LogState {
    #[default]
    Unconfigured,
    Ready(LocalLog),
    Failed(FailedLog),
}

#[derive(Default)]
struct FailedLog {
    /// Kept so its pending warning can still be claimed by a visible session or
    /// printed once at shutdown.
    log: Option<LocalLog>,
    /// A missing home has no `LocalLog` to carry the warning, so the cell keeps
    /// it until a caller says it reached a visible surface or the process ends.
    pending_missing_home: bool,
}

fn take_pending_warning(state: &mut LogState) -> Option<&'static str> {
    match state {
        LogState::Ready(log) => log.take_shutdown_warning(),
        LogState::Failed(failed) => {
            if let Some(log) = &failed.log {
                log.take_shutdown_warning()
            } else if failed.pending_missing_home {
                failed.pending_missing_home = false;
                Some(LOGGING_WARNING_MESSAGE)
            } else {
                None
            }
        }
        LogState::Unconfigured => None,
    }
}

impl Drop for SharedLogCell {
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(message) = take_pending_warning(state) {
            crate::style::say(crate::style::paths(&format!("warning: {message}")));
        }
    }
}

impl LoggingCell {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resolve a per-session local log handle. Returns no handle for `off` or a
    /// missing home. A failed initialization still returns a handle over the
    /// failed sink so a visible session can claim the one warning; the warning
    /// stays pending until that claim or process shutdown.
    #[cfg(test)]
    pub(crate) fn resolve(
        &self,
        home: Option<&Path>,
        config: &LoggingConfig,
        sensitive_values: &[String],
    ) -> (Option<LocalLogHandle>, Option<String>) {
        let (handle, warning) = self.resolve_with_boundary(home, config, sensitive_values, None);
        (handle, warning.map(|warning| warning.message))
    }

    pub(crate) fn resolve_with_boundary(
        &self,
        home: Option<&Path>,
        config: &LoggingConfig,
        sensitive_values: &[String],
        boundary: Option<&servo_agent_core::RedactionBoundary>,
    ) -> (Option<LocalLogHandle>, Option<Warning>) {
        if config.level == servo_agent_core::LogLevel::Off {
            return (None, None);
        }
        let policy = |log: &LocalLog| {
            Some(match boundary {
                Some(boundary) => log.session_with_boundary(
                    config.level,
                    config.include_content,
                    sensitive_values.to_vec(),
                    boundary,
                ),
                None => log.session(
                    config.level,
                    config.include_content,
                    sensitive_values.to_vec(),
                ),
            })
        };
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*state {
            LogState::Ready(log) => return (policy(log), None),
            LogState::Failed(failed) => {
                if let Some(log) = &failed.log {
                    return (policy(log), None);
                }
                return if failed.pending_missing_home {
                    (
                        None,
                        Some(Warning::new(LOGGING_WARNING_MESSAGE, LOGGING_WARNING_HINT)),
                    )
                } else {
                    (None, None)
                };
            }
            LogState::Unconfigured => {}
        }
        let Some(home) = home else {
            *state = LogState::Failed(FailedLog {
                log: None,
                pending_missing_home: true,
            });
            return (
                None,
                Some(Warning::new(LOGGING_WARNING_MESSAGE, LOGGING_WARNING_HINT)),
            );
        };
        let log = LocalLog::at(home);
        if log.initialize() {
            *state = LogState::Ready(log.clone());
            (policy(&log), None)
        } else {
            let handle = policy(&log);
            *state = LogState::Failed(FailedLog {
                log: Some(log),
                pending_missing_home: false,
            });
            (handle, None)
        }
    }

    /// Write down that `session` panicked, and where, unless this process keeps no log.
    pub(crate) fn panicked(&self, session: &SessionId, at: &str) {
        // The thread that panicked may be the one that holds it.
        let Ok(state) = self.inner.state.try_lock() else {
            return;
        };
        if let LogState::Ready(log) = &*state {
            log.session(LogLevel::Error, false, Vec::new())
                .panicked(session, at);
        }
    }

    /// Write down that the host of `session` told a `method` that this process could not
    /// read, unless it keeps no log.
    pub(crate) fn unread(&self, session: &SessionId, method: &str) {
        let Ok(state) = self.inner.state.try_lock() else {
            return;
        };
        if let LogState::Ready(log) = &*state {
            log.session(LogLevel::Warn, false, Vec::new())
                .unread(session, method);
        }
    }

    /// Mark the missing-home warning as delivered to a visible surface so later
    /// resolves and shutdown do not report it again. A failed `LocalLog` is
    /// acknowledged by its visible session's claim instead.
    pub(crate) fn acknowledge_warning(&self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let LogState::Failed(failed) = &mut *state {
            failed.pending_missing_home = false;
        }
    }

    /// Take any warning still owed at shutdown, for tests that must not print.
    #[cfg(test)]
    pub(crate) fn take_pending_warning(&self) -> Option<&'static str> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        take_pending_warning(&mut state)
    }

    /// Resolve against an explicit home, for tests that must not touch the
    /// process home.
    #[cfg(test)]
    pub(crate) fn resolve_at(
        &self,
        home: PathBuf,
        config: &LoggingConfig,
        sensitive_values: &[String],
    ) -> (Option<LocalLogHandle>, Option<String>) {
        self.resolve(Some(&home), config, sensitive_values)
    }
}

#[cfg(test)]
mod tests;
