//! `servo inspect --system-prompt`: the prompt as the model reads it.
//!
//! Sizes are reported per contribution and for the tool schema separately,
//! because the schema is not in the prompt's budget: it travels beside the
//! prompt on every request, and it is the largest single thing a session sends.

use std::fmt::Write as _;

use servo_agent_sdk::ToolDefinition;
use servo_agent_core::{BASE_PROMPT_MAX_TOKENS, IndexEntry, Prompt, estimate_tokens};

/// What `--json` prints. Stable from M0: the evals and `task verify` read it.
pub(crate) fn report(
    prompt: &Prompt,
    tools: &[ToolDefinition],
    commands: &[IndexEntry],
) -> serde_json::Value {
    let contributions: Vec<serde_json::Value> = prompt
        .sizes()
        .iter()
        .map(|size| {
            serde_json::json!({
                "id": size.id,
                "bytes": size.bytes,
                "tokens": size.tokens,
            })
        })
        .collect();
    let tools_json: Vec<serde_json::Value> = tools
        .iter()
        .map(|tool| {
            let bytes = serde_json::to_vec(tool).map(|json| json.len()).unwrap_or(0);
            serde_json::json!({
                "name": tool.function.name,
                "bytes": bytes,
                "tokens": estimate_tokens(bytes),
            })
        })
        .collect();
    let commands_json: Vec<serde_json::Value> = commands
        .iter()
        .map(|entry| {
            serde_json::json!({
                "name": entry.name,
                "summary": entry.summary,
            })
        })
        .collect();
    serde_json::json!({
        "schema_version": 1,
        "soft_budget_tokens": prompt.soft_budget_tokens(),
        "base_budget_tokens": BASE_PROMPT_MAX_TOKENS,
        "base_tokens": prompt.base_tokens(),
        "total_tokens": prompt.total_tokens(),
        "over_soft_budget": prompt.over_soft_budget(),
        "contributions": contributions,
        "commands": commands_json,
        "tools": tools_json,
        "prompt": prompt.text(),
        "tool_schema": tools,
    })
}

/// The same report for a person: the prompt, then what each piece cost.
pub(crate) fn human(prompt: &Prompt, tools: &[ToolDefinition]) -> String {
    let mut out = String::new();
    out.push_str(prompt.text());
    if !out.ends_with('\n') {
        out.push('\n');
    }

    out.push_str("\ntools:\n");
    for tool in tools {
        let bytes = serde_json::to_vec(tool).map(|json| json.len()).unwrap_or(0);
        let _ = writeln!(
            out,
            "  {:<12} {:>6} B {:>6} tok",
            tool.function.name,
            bytes,
            estimate_tokens(bytes)
        );
    }

    out.push_str("\ncontributions:\n");
    for size in prompt.sizes() {
        let _ = writeln!(
            out,
            "  {:<12} {:>6} B {:>6} tok",
            size.id, size.bytes, size.tokens
        );
    }
    let _ = writeln!(
        out,
        "\nprompt total: {} tok (base budget {}, soft budget {})",
        prompt.total_tokens(),
        BASE_PROMPT_MAX_TOKENS,
        prompt.soft_budget_tokens()
    );
    if let Some(warning) = prompt.budget_warning() {
        let _ = writeln!(out, "warning: {warning}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::{PromptEnv, bash_tool_schema};
    use servo_agent_core::{PluginSet, PluginSettings, render};

    use crate::plugins;

    /// The plugins a build with no optional ones has, which is what `inspect` runs.
    fn plugins() -> PluginSet {
        PluginSet::load(
            &plugins::builtins(),
            &PluginSettings::default(),
            plugins::REQUIRED,
        )
        .expect("the built-in plugins load with no settings")
    }

    fn sample() -> (Prompt, Vec<ToolDefinition>, Vec<IndexEntry>) {
        let plugins = plugins();
        let env = PromptEnv::new("macos", "aarch64", "/repo", "2026-12-09");
        let commands = plugins.index();
        let prompt = render(&env, plugins.contributions(), &commands, 2000);
        (prompt, vec![bash_tool_schema()], commands)
    }

    #[test]
    fn the_json_report_carries_the_budget_numbers_the_check_reads() {
        let (prompt, tools, commands) = sample();
        let report = report(&prompt, &tools, &commands);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["base_budget_tokens"], BASE_PROMPT_MAX_TOKENS);
        assert_eq!(report["base_tokens"], prompt.base_tokens());
        assert_eq!(report["total_tokens"], prompt.total_tokens());
        assert_eq!(report["over_soft_budget"], false);
        assert_eq!(report["contributions"][0]["id"], "core.base");
        assert_eq!(report["tools"][0]["name"], "bash");
        assert_eq!(report["prompt"], prompt.text());
        assert_eq!(report["tool_schema"][0]["function"]["name"], "bash");
    }

    #[test]
    fn the_human_report_prints_the_prompt_then_its_sizes() {
        let (prompt, tools, _) = sample();
        let text = human(&prompt, &tools);
        assert!(text.starts_with("You are servo"), "{text}");
        assert!(text.contains("tools:"));
        assert!(text.contains("bash"));
        assert!(text.contains("contributions:"));
        assert!(text.contains("prompt total:"));
    }

    /// What the model reads in a build with the fixture installed: the base
    /// prompt, the plugin's block between it and the index, and the index line.
    #[cfg(feature = "fixtures")]
    #[test]
    fn the_fixture_plugin_reaches_the_prompt_and_the_index() {
        let plugins = plugins();
        let env = PromptEnv::new("macos", "aarch64", "/repo", "2026-12-09");
        let commands = plugins.index();
        let prompt = render(&env, plugins.contributions(), &commands, 2000);
        insta::assert_snapshot!(prompt.text());
    }

    #[test]
    fn a_command_index_shows_up_as_its_own_contribution() {
        let plugins = plugins();
        let env = PromptEnv::new("linux", "x86_64", "/repo", "2026-12-09");
        let entries = [IndexEntry::new("job", "Background jobs")];
        let prompt = render(&env, plugins.contributions(), &entries, 2000);
        let text = human(&prompt, &[]);
        assert!(text.contains("job"), "{text}");
        let report = report(&prompt, &[], &entries);
        let ids: Vec<&str> = report["contributions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|size| size["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.first(), Some(&"core.base"), "{ids:?}");
        assert_eq!(ids.last(), Some(&"core.index"), "{ids:?}");
        assert_eq!(report["commands"][0]["name"], "job");
        assert_eq!(report["commands"][0]["summary"], "Background jobs");
    }
}
