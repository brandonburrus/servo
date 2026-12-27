use super::*;

fn at(key: &str) -> ConfigApply {
    let path: Vec<String> = key.split('.').map(str::to_owned).collect();
    applies(&path)
}

#[test]
fn what_the_reload_refresher_rebuilds_applies_after_reload() {
    for key in [
        "providers.openai.base_url",
        "providers.openai.models.m.context_window",
        "providers",
        "sandbox.mode",
        "sandbox.network.allow",
        "sandbox.disabled",
        "bash.default_timeout_s",
        "budgets.system_prompt_warn_limit",
        "permissions.approval.headless",
        "permissions.mode",
        "permissions.commands.rm",
        "permissions.files.keys.read",
        "model.summarizer",
        "model.decision",
        "tui.hook_timeout_s",
        "session.on_disconnect",
        "session.on_ask_detached",
        "compaction.auto",
        "compaction.disabled",
        "secrets.hook_timeout_s",
        "compaction",
    ] {
        assert_eq!(at(key), ConfigApply::Reload, "{key}");
    }
}

#[test]
fn what_a_session_reads_when_it_opens_applies_to_the_next_session() {
    for key in [
        "model.default",
        "model",
        "tui.bash_verbosity",
        "tui.transcript_verbosity",
        "tui.disabled",
        "tui",
        "logging.level",
        "logging",
        "session.auto_title",
        "session",
        "telemetry.otlp.include_content",
    ] {
        assert_eq!(at(key), ConfigApply::NextSession, "{key}");
    }
}

#[test]
fn what_a_process_reads_once_needs_a_restart() {
    for key in [
        "telemetry.otlp.endpoint",
        "telemetry.otlp.protocol",
        "telemetry.otlp",
        "telemetry",
        "trust.deny_behavior",
        "trust",
        "experimental",
        "experimental.theme",
        "theme",
    ] {
        assert_eq!(at(key), ConfigApply::Restart, "{key}");
    }
    assert_eq!(applies(&[]), ConfigApply::Restart);
}

#[test]
fn a_setting_under_experimental_is_read_when_the_one_at_the_root_is() {
    assert_eq!(
        at("experimental.bash.default_timeout_s"),
        ConfigApply::Reload
    );
    assert_eq!(at("experimental.tui.start"), ConfigApply::NextSession);
}

#[test]
fn a_key_nothing_reads_takes_the_timing_of_the_block_above_it() {
    for (key, apply) in [
        ("model.nope", ConfigApply::NextSession),
        ("tui.nope", ConfigApply::NextSession),
        ("tui.hook_timeout_s.below", ConfigApply::Reload),
        ("providers.p.nope", ConfigApply::Reload),
        ("sandbox.nope", ConfigApply::Reload),
        ("telemetry.otlp.nope", ConfigApply::Restart),
        ("log.level", ConfigApply::Restart),
        ("plugins.jobs", ConfigApply::Restart),
    ] {
        assert_eq!(at(key), apply, "{key}");
    }
}
