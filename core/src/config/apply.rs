//! When a change to one key reaches a running `servo`.
//!
//! Each row follows where its key is read, so the answer a write prints is what
//! will actually happen:
//!
//! - **After `/reload`.** The reload refresher (`cli/src/assemble.rs`) loads the
//!   config again and rebuilds the provider and its endpoint, the executor
//!   (`sandbox`), the shell (`bash`), the prompt and its budget warning, every
//!   plugin with its settings and hook timeouts, the providers the model roles
//!   resolve through, and the headless approval policy.
//! - **Next session.** The session's own model is kept across a reload (`/model`
//!   changes it), the terminal surface reads its presentation keys when it opens
//!   or switches to a session, and logging and trace content follow the config
//!   each session is created or resumed with.
//! - **Restart.** The trace exporter is one per process, the trust question is
//!   asked once at startup, and `experimental` is opaque. A key no row names is
//!   placed here too, so the answer can be late but never early.
//!
//! The terminal frontend is the one plugin that owns a surface, so `tui.disabled`
//! takes effect in the next session, as `/plugin` reports it.

use servo_agent_sdk::ConfigApply;

use super::schema::is_reserved_root;

/// When a change to `key`, or to anything under it, reaches a running `servo`.
///
/// For a key that names a block, it is the latest of the keys the block holds:
/// setting `telemetry` can move the exporter, so it waits for a restart.
#[must_use]
pub fn applies(key: &[String]) -> ConfigApply {
    let segments: Vec<&str> = key.iter().map(String::as_str).collect();
    match segments.as_slice() {
        ["providers", ..] | ["sandbox", ..] | ["bash", ..] | ["budgets", ..] => ConfigApply::Reload,
        ["permissions", ..] => ConfigApply::Reload,
        ["model", "summarizer" | "decision", ..] => ConfigApply::Reload,
        ["model", ..] => ConfigApply::NextSession,
        ["tui", "hook_timeout_s", ..] => ConfigApply::Reload,
        ["tui", ..] => ConfigApply::NextSession,
        ["logging", ..] => ConfigApply::NextSession,
        ["session", ..] => ConfigApply::NextSession,
        ["telemetry", "otlp", "include_content", ..] => ConfigApply::NextSession,
        ["telemetry", ..] | ["trust", ..] | ["experimental", ..] => ConfigApply::Restart,
        [root, ..] if !is_reserved_root(root) => ConfigApply::Reload,
        _ => ConfigApply::Restart,
    }
}

#[cfg(test)]
mod tests {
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
            "model.summarizer",
            "model.decision",
            "tui.hook_timeout_s",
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
            "experimental.anything",
            "theme",
        ] {
            assert_eq!(at(key), ConfigApply::Restart, "{key}");
        }
        assert_eq!(applies(&[]), ConfigApply::Restart);
    }
}
