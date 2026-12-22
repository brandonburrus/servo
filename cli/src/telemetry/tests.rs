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
