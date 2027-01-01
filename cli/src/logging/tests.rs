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
    use servo_agent_plugin_sdk::{CommittedPayload, Event, EventPayload, SessionId};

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
    emitter.commit(CommittedPayload::Warning {
        code: "test".to_owned(),
        message: "first".to_owned(),
        hint: None,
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
