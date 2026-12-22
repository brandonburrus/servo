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

use servo_agent_core::{LOGGING_WARNING_MESSAGE, LocalLog, LocalLogHandle, LoggingConfig};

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
            eprintln!("warning: {message}");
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
        self.resolve_with_boundary(home, config, sensitive_values, None)
    }

    pub(crate) fn resolve_with_boundary(
        &self,
        home: Option<&Path>,
        config: &LoggingConfig,
        sensitive_values: &[String],
        boundary: Option<&servo_agent_core::RedactionBoundary>,
    ) -> (Option<LocalLogHandle>, Option<String>) {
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
                    (None, Some(LOGGING_WARNING_MESSAGE.to_owned()))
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
            return (None, Some(LOGGING_WARNING_MESSAGE.to_owned()));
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
mod tests {
    use super::*;
    use servo_agent_core::LogLevel;

    #[test]
    fn off_never_creates_a_log_directory() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home");
        let cell = LoggingCell::new();
        let config = LoggingConfig {
            level: LogLevel::Off,
            include_content: true,
        };
        let (handle, warning) = cell.resolve_at(home.clone(), &config, &[]);
        assert!(handle.is_none());
        assert!(warning.is_none());
        assert!(!home.exists());
    }

    #[test]
    fn one_initialized_log_serves_every_session_with_its_own_policy() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home");
        let cell = LoggingCell::new();
        let info = LoggingConfig {
            level: LogLevel::Info,
            include_content: false,
        };
        let debug = LoggingConfig {
            level: LogLevel::Debug,
            include_content: true,
        };
        let (first, warning) = cell.resolve_at(home.clone(), &info, &[]);
        assert!(warning.is_none());
        let first = first.expect("a handle");
        assert_eq!(first.level(), LogLevel::Info);
        assert!(!first.include_content());
        let (second, warning) = cell.resolve_at(home.clone(), &debug, &["secret".into()]);
        assert!(warning.is_none());
        let second = second.expect("a shared handle");
        assert_eq!(second.level(), LogLevel::Debug);
        assert!(second.include_content());
        assert!(home.join("logs").is_dir());
    }

    #[test]
    fn a_failed_initialization_keeps_its_warning_for_claim_or_shutdown() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home-is-a-file");
        std::fs::write(&home, "blocker").expect("blocker");
        let cell = LoggingCell::new();
        let config = LoggingConfig {
            level: LogLevel::Info,
            include_content: false,
        };
        let (handle, warning) = cell.resolve_at(home.clone(), &config, &[]);
        assert!(
            handle.is_some(),
            "a failed sink still carries the process warning"
        );
        assert!(warning.is_none(), "resolve must not consume the warning");
        let (handle, warning) = cell.resolve_at(home, &config, &[]);
        assert!(
            handle.is_some(),
            "a failed log stays failed for the process"
        );
        assert!(warning.is_none());
        assert_eq!(
            cell.take_pending_warning(),
            Some(LOGGING_WARNING_MESSAGE),
            "shutdown still owes the warning"
        );
        assert_eq!(
            cell.take_pending_warning(),
            None,
            "shutdown reports the warning once"
        );
    }

    #[test]
    fn a_visible_session_claim_consumes_the_failed_log_warning() {
        use std::sync::Mutex;

        use servo_agent_core::{Emitter, EventSink};
        use servo_agent_sdk::{Event, EventPayload, SessionId};

        #[derive(Default)]
        struct Recorder(Mutex<Vec<Event>>);

        impl EventSink for Recorder {
            fn write(&self, event: Event) -> std::io::Result<()> {
                self.0.lock().expect("lock").push(event);
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home-is-a-file");
        std::fs::write(&home, "blocker").expect("blocker");
        let cell = LoggingCell::new();
        let config = LoggingConfig {
            level: LogLevel::Info,
            include_content: false,
        };
        let (handle, warning) = cell.resolve_at(home, &config, &[]);
        assert!(warning.is_none());
        let handle = handle.expect("a failed handle");
        let recorder = Arc::new(Recorder::default());
        let emitter = Emitter::new(recorder.clone());
        emitter.attach_logging(&handle, &SessionId::from("ses_visible"));
        emitter.commit(EventPayload::Warning {
            code: "test".to_owned(),
            message: "first".to_owned(),
        });
        let events = recorder.0.lock().expect("lock");
        assert_eq!(events.len(), 2, "the event and its logging warning");
        assert!(matches!(
            &events[1].payload,
            EventPayload::Warning { code, .. }
                if code == servo_agent_core::LOGGING_WARNING_CODE
        ));
        drop(events);
        assert_eq!(
            cell.take_pending_warning(),
            None,
            "the visible session consumed the warning"
        );
    }

    #[test]
    fn a_missing_home_warning_stays_pending_until_acknowledged() {
        let cell = LoggingCell::new();
        let config = LoggingConfig {
            level: LogLevel::Info,
            include_content: false,
        };
        let (handle, warning) = cell.resolve(None, &config, &[]);
        assert!(handle.is_none());
        assert_eq!(warning.as_deref(), Some(LOGGING_WARNING_MESSAGE));
        let (handle, warning) = cell.resolve(None, &config, &[]);
        assert!(handle.is_none());
        assert_eq!(
            warning.as_deref(),
            Some(LOGGING_WARNING_MESSAGE),
            "an unacknowledged warning is not lost"
        );
        cell.acknowledge_warning();
        let (handle, warning) = cell.resolve(None, &config, &[]);
        assert!(handle.is_none());
        assert!(warning.is_none(), "acknowledged warnings are not repeated");
        assert_eq!(cell.take_pending_warning(), None);
    }

    #[test]
    fn an_unclaimed_missing_home_warning_prints_at_shutdown() {
        let cell = LoggingCell::new();
        let config = LoggingConfig {
            level: LogLevel::Info,
            include_content: false,
        };
        let (_, warning) = cell.resolve(None, &config, &[]);
        assert_eq!(warning.as_deref(), Some(LOGGING_WARNING_MESSAGE));
        assert_eq!(cell.take_pending_warning(), Some(LOGGING_WARNING_MESSAGE));
        assert_eq!(cell.take_pending_warning(), None);
    }
}
