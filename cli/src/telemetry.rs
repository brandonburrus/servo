//! The process's one OTLP telemetry handle.
//!
//! Built lazily from the first session config that enables it, then shared by
//! every session this process assembles, including children. A failed build is
//! reported once with fixed text and leaves tracing off; the endpoint is never
//! repeated because it may carry credentials.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use servo_agent_core::{Telemetry, TelemetryConfig};

/// Startup failure text, without endpoint or exporter detail.
pub(crate) const INIT_FAILED: &str = "telemetry export could not be initialized; tracing is off";

#[derive(Clone, Default)]
pub(crate) struct TelemetryCell {
    inner: Arc<SharedCell>,
}

#[derive(Default)]
struct SharedCell {
    state: Mutex<CellState>,
}

#[derive(Default)]
enum CellState {
    #[default]
    Unconfigured,
    Ready(Telemetry),
    Failed,
}

// The last handle leaving is the end of the process's normal shutdown path, so
// it gets the one bounded final flush. A session ending must never do this:
// other sessions in the process may still be emitting.
impl Drop for SharedCell {
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(|error| error.into_inner());
        if let CellState::Ready(telemetry) = state {
            telemetry.shutdown(Duration::from_millis(500));
        }
    }
}

impl TelemetryCell {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resolve the process telemetry handle for a session config. Returns the
    /// shared handle, or a one-time startup warning when construction failed.
    pub(crate) fn resolve(&self, config: &TelemetryConfig) -> (Option<Telemetry>, Option<String>) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*state {
            CellState::Ready(telemetry) => return (Some(telemetry.clone()), None),
            CellState::Failed => return (None, None),
            CellState::Unconfigured => {}
        }
        let Some(otlp) = config.otlp.as_ref() else {
            return (None, None);
        };
        match Telemetry::from_config(otlp) {
            Ok(telemetry) => {
                *state = CellState::Ready(telemetry.clone());
                (Some(telemetry), None)
            }
            Err(_) => {
                *state = CellState::Failed;
                (None, Some(INIT_FAILED.to_owned()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_core::{OtlpConfig, OtlpProtocol};

    #[test]
    fn no_otlp_config_means_no_trace_handle_and_no_warning() {
        let cell = TelemetryCell::new();
        let (telemetry, warning) = cell.resolve(&TelemetryConfig::default());
        assert!(telemetry.is_none());
        assert!(warning.is_none());
    }

    #[test]
    fn a_failed_build_warns_once_without_repeating_the_endpoint() {
        let cell = TelemetryCell::new();
        let config = TelemetryConfig {
            otlp: Some(OtlpConfig {
                endpoint: "http://[TOKEN_SECRET".into(),
                protocol: OtlpProtocol::Http,
                include_content: false,
            }),
        };
        let (telemetry, warning) = cell.resolve(&config);
        assert!(telemetry.is_none());
        let warning = warning.expect("first resolve reports the failed build");
        assert_eq!(warning, INIT_FAILED);
        assert!(!warning.contains("TOKEN_SECRET"));
        let (telemetry, warning) = cell.resolve(&config);
        assert!(telemetry.is_none());
        assert!(warning.is_none());
    }
}
