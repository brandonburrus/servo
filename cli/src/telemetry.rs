//! The process's one OTLP telemetry handle.
//!
//! Built lazily from the first session config that enables it, then shared by
//! every session this process assembles, including children. A failed build is
//! reported once with fixed text and leaves tracing off; the endpoint is never
//! repeated because it may carry credentials.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::style;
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
            // This waits across a full export window, so a collector that is
            // slow to fail still latches before the process's last chance to
            // say so.
            telemetry.shutdown(Duration::from_secs(2));
            // A failure can latch during that final flush, after the session
            // that would have recorded it has already released its log. Without
            // a destination here it would be the one warning the process owes
            // and never writes; stderr is the visible surface that remains.
            if let Some(message) = telemetry.take_pending_warning() {
                eprintln!("{}", style::stderr(format_args!("warning: {message}")));
            }
        }
    }
}

impl TelemetryCell {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resolve the process telemetry handle for a session config.
    ///
    /// Configuration is reloaded for every create and resume, so the opt-in,
    /// content permission, and sensitive values are answered from *this*
    /// session's config even after the process exporter exists. The exporter,
    /// queue, and failure latch stay shared; deriving a handle only changes
    /// which spans carry content and what is redacted from it.
    #[cfg(test)]
    pub(crate) fn resolve(
        &self,
        config: &TelemetryConfig,
        sensitive_values: &[String],
    ) -> (Option<Telemetry>, Option<String>) {
        self.resolve_with_boundary(config, sensitive_values, None)
    }

    pub(crate) fn resolve_with_boundary(
        &self,
        config: &TelemetryConfig,
        sensitive_values: &[String],
        boundary: Option<&servo_agent_core::RedactionBoundary>,
    ) -> (Option<Telemetry>, Option<String>) {
        let Some(otlp) = config.otlp.as_ref() else {
            return (None, None);
        };
        let policy = |telemetry: &Telemetry| {
            let telemetry = telemetry
                .with_include_content(otlp.include_content)
                .with_sensitive_values(sensitive_values.iter().cloned());
            match boundary {
                Some(boundary) => telemetry.with_redaction_boundary(boundary),
                None => telemetry,
            }
        };
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*state {
            CellState::Ready(telemetry) => return (Some(policy(telemetry)), None),
            CellState::Failed => return (None, None),
            CellState::Unconfigured => {}
        }
        match Telemetry::from_config(otlp) {
            Ok(telemetry) => {
                *state = CellState::Ready(telemetry.clone());
                (Some(policy(&telemetry)), None)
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
        let (telemetry, warning) = cell.resolve(&TelemetryConfig::default(), &[]);
        assert!(telemetry.is_none());
        assert!(warning.is_none());
    }

    #[test]
    fn each_session_config_rechecks_opt_in_and_content_permission() {
        let cell = TelemetryCell::new();
        let enabled = TelemetryConfig {
            otlp: Some(OtlpConfig {
                endpoint: "http://127.0.0.1:1/v1/traces".into(),
                protocol: OtlpProtocol::Http,
                include_content: true,
            }),
        };
        let (telemetry, warning) = cell.resolve(&enabled, &[]);
        let telemetry = telemetry.expect("the first enabled config builds the exporter");
        assert!(warning.is_none());
        assert!(telemetry.includes_content());

        let (disabled, warning) = cell.resolve(&TelemetryConfig::default(), &[]);
        assert!(
            disabled.is_none() && warning.is_none(),
            "removing telemetry.otlp on reload must stop attaching tracing"
        );

        let mut content_off = enabled.clone();
        if let Some(otlp) = content_off.otlp.as_mut() {
            otlp.include_content = false;
        }
        let (changed, warning) = cell.resolve(&content_off, &[]);
        let changed = changed.expect("the shared exporter still serves the session");
        assert!(warning.is_none());
        assert!(
            !changed.includes_content(),
            "a reloaded include_content=false must not inherit the first handle's policy"
        );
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
        let (telemetry, warning) = cell.resolve(&config, &[]);
        assert!(telemetry.is_none());
        let warning = warning.expect("first resolve reports the failed build");
        assert_eq!(warning, INIT_FAILED);
        assert!(!warning.contains("TOKEN_SECRET"));
        let (telemetry, warning) = cell.resolve(&config, &[]);
        assert!(telemetry.is_none());
        assert!(warning.is_none());
    }
}
