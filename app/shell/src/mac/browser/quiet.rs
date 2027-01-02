//! What Chromium would ask Google for by itself, switched off. The proxy refuses what is left, and a test
//! holds that nothing is.

use serde_json::{Value, json};

pub const SWITCHES: &[&str] = &[
    "disable-background-networking",
    "disable-breakpad",
    "disable-client-side-phishing-detection",
    "disable-component-update",
    "disable-default-apps",
    "disable-domain-reliability",
    "disable-field-trial-config",
    "disable-sync",
    "metrics-recording-only",
    "no-default-browser-check",
    "no-first-run",
    "no-pings",
    "optimization-guide-disable-installer",
];

/// Switches with a value.
pub const VALUES: &[(&str, &str)] = &[
    // Three minutes after its start Chromium runs a process that measures whether the computer is fast
    // enough for a model of its own, and would then fetch one. 8 is the answer "the graphics can't",
    // so it measures nothing. No feature that is switched off below stops that.
    ("optimization-guide-performance-class", "8"),
];

pub const FEATURES: &[&str] = &[
    "AsyncDns",
    "AutofillServerCommunication",
    "DialMediaRouteProvider",
    "MediaRouter",
    "NetworkTimeServiceQuerying",
    "OptimizationHints",
    "PushMessaging",
    "SegmentationPlatform",
    "Translate",
    "TranslateRankerEnforcement",
    "TranslateRankerQuery",
    "WebRtcHideLocalIpsWithMdns",
    // Whether its AI search is offered here.
    "AimEnabled",
    "AimServerEligibilityEnabled",
    "AimServerRequestOnIdentityChangeEnabled",
    "AimServerRequestOnStartupEnabled",
    "AimUrlNavigationFetchEnabled",
    // A model on this computer.
    "AIPromptAPI",
    "AIProofreadingAPI",
    "AIRewriterAPI",
    "AISummarizationAPI",
    "AIWriterAPI",
    "LogOnDeviceMetricsOnStartup",
    "OnDeviceAiDefaultEnabled",
    "OnDeviceModelBackgroundDownload",
    "OnDeviceModelFetchPerformanceClassEveryStartup",
    "OnDeviceModelPerformanceParams",
    "OptimizationGuideManifestBroker",
    "OptimizationGuideModelExecution",
    "TranslationAPI",
    "cOptGuideOnDeviceModel",
];

/// What holds for all of Chromium.
pub fn of_all() -> Vec<(&'static str, Value)> {
    vec![
        ("dns_over_https.mode", json!("off")),
        // 1 is "not allowed", as an administrator would set it.
        (
            "optimization_guide.gen_ai_local_foundational_model_settings",
            json!(1),
        ),
        (
            "optimization_guide.on_device_foundational_model_user_settings",
            json!(false),
        ),
    ]
}

/// What holds for each profile.
pub fn of_profile() -> Vec<(&'static str, Value)> {
    let off = [
        "alternate_error_pages.enabled",
        "autofill.credit_card_enabled",
        "autofill.profile_enabled",
        "browser.enable_spellchecking",
        "credentials_enable_service",
        "privacy_sandbox.m1.ad_measurement_enabled",
        "privacy_sandbox.m1.fledge_enabled",
        "privacy_sandbox.m1.topics_enabled",
        "profile.password_manager_leak_detection",
        "safebrowsing.enabled",
        "safebrowsing.enhanced",
        "safebrowsing.scout_reporting_enabled",
        "search.suggest_enabled",
        "signin.allowed",
        "signin.allowed_on_next_startup",
        "spellcheck.use_spelling_service",
        "translate.enabled",
    ];
    let mut all: Vec<_> = off.into_iter().map(|name| (name, json!(false))).collect();
    all.push(("net.network_prediction_options", json!(2)));
    all.push((
        "webrtc.ip_handling_policy",
        json!("disable_non_proxied_udp"),
    ));
    all
}
