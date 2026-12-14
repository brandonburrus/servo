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
    Failed,
}

impl Drop for SharedLogCell {
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(|error| error.into_inner());
        if let LogState::Ready(log) = state
            && let Some(message) = log.take_shutdown_warning()
        {
            eprintln!("warning: {message}");
        }
    }
}

impl LoggingCell {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resolve a per-session local log handle. Returns no handle for `off`, a
    /// disabled sink, or a failed initialization; the fixed warning is reported
    /// once, on the first failure.
    pub(crate) fn resolve(
        &self,
        home: Option<&Path>,
        config: &LoggingConfig,
        sensitive_values: &[String],
    ) -> (Option<LocalLogHandle>, Option<String>) {
        if config.level == servo_agent_core::LogLevel::Off {
            return (None, None);
        }
        let policy = |log: &LocalLog| {
            Some(log.session(
                config.level,
                config.include_content,
                sensitive_values.to_vec(),
            ))
        };
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*state {
            LogState::Ready(log) => return (policy(log), None),
            LogState::Failed => return (None, None),
            LogState::Unconfigured => {}
        }
        let Some(home) = home else {
            *state = LogState::Failed;
            return (None, Some(LOGGING_WARNING_MESSAGE.to_owned()));
        };
        let log = LocalLog::at(home);
        if log.initialize() {
            *state = LogState::Ready(log.clone());
            (policy(&log), None)
        } else {
            *state = LogState::Failed;
            let warning = log
                .take_shutdown_warning()
                .unwrap_or(LOGGING_WARNING_MESSAGE);
            (None, Some(warning.to_owned()))
        }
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
    fn a_failed_initialization_warns_once_and_never_retries() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home-is-a-file");
        std::fs::write(&home, "blocker").expect("blocker");
        let cell = LoggingCell::new();
        let config = LoggingConfig {
            level: LogLevel::Info,
            include_content: false,
        };
        let (handle, warning) = cell.resolve_at(home.clone(), &config, &[]);
        assert!(handle.is_none());
        assert_eq!(warning.as_deref(), Some(LOGGING_WARNING_MESSAGE));
        let (handle, warning) = cell.resolve_at(home, &config, &[]);
        assert!(
            handle.is_none(),
            "a failed log stays failed for the process"
        );
        assert!(warning.is_none(), "the warning is reported once");
    }

    #[test]
    fn a_missing_home_warns_once_without_a_handle() {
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
        assert!(warning.is_none());
    }
}
