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
use servo_agent_sdk::Warning;

/// Startup failure text, without endpoint or exporter detail.
pub(crate) const INIT_FAILED: &str = "telemetry export could not be initialized; tracing is off";
const INIT_FAILED_HINT: &str =
    "check the otlp endpoint configuration and that the collector is reachable";

fn init_failed() -> Warning {
    Warning::new(INIT_FAILED, INIT_FAILED_HINT)
}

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
                let warning = Warning::new(message, INIT_FAILED_HINT);
                eprintln!(
                    "{}",
                    style::stderr(format_args!("warning: {}", warning.message))
                );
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
        let (telemetry, warning) = self.resolve_with_boundary(config, sensitive_values, None);
        (telemetry, warning.map(|warning| warning.message))
    }

    pub(crate) fn resolve_with_boundary(
        &self,
        config: &TelemetryConfig,
        sensitive_values: &[String],
        boundary: Option<&servo_agent_core::RedactionBoundary>,
    ) -> (Option<Telemetry>, Option<Warning>) {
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
                (None, Some(init_failed()))
            }
        }
    }
}

#[cfg(test)]
mod tests;
