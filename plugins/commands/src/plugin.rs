use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, Error, FrontendServices, PluginApply, PluginContributionsListing, PluginListing,
    PluginToggle, Result, SessionHandle, SlashCommand,
};

mod page;

/// `/plugin`: list installed plugins and enable or disable one.
pub(super) struct Plugin;

#[async_trait]
impl SlashCommand for Plugin {
    fn name(&self) -> &str {
        "plugin"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "List installed plugins, or enable or disable one"
    }

    fn details(&self) -> &str {
        "Lists plugins, or turns one on or off.\n\n\
         - No argument, `ls`, or `list`: every installed plugin, its state, and what it contributes\n\
         - `enable` and `disable` write the user config and report the plugin's contributions\n\
         - Refused for a required plugin, the active frontend, or one providing the selected provider, executor, or context policy\n\
         - A change applies after `/reload`, or in the next session for a frontend"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List installed plugins")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, /plugin does the same."),
            CommandDoc::new("enable", "Enable an installed plugin")
                .with_usage("<name>")
                .with_details(
                    "Writes the user config for the named plugin and reports its rebuilt \
                     contributions. Refused for a required plugin, the active frontend plugin, \
                     or a plugin providing the selected provider, executor, or context policy. \
                     Changes to its own contributions arrive after `/reload`; a plugin that \
                     owns a frontend takes effect in the next session.",
                ),
            CommandDoc::new("disable", "Disable an installed plugin")
                .with_usage("<name>")
                .with_details(
                    "Writes the user config for the named plugin and reports its rebuilt \
                     contributions. Refused for a required plugin, the active frontend plugin, \
                     or a plugin providing the selected provider, executor, or context policy. \
                     Changes to its own contributions arrive after `/reload`; a plugin that \
                     owns a frontend takes effect in the next session.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let Some(plugins) = services.plugins() else {
            return Err(Error::Invalid(
                "This surface cannot manage plugins".to_owned(),
            ));
        };
        match words.as_slice() {
            [] | ["ls" | "list"] => {
                let rows = plugins.plugins().await?;
                services.print(&plugins_markdown(&rows));
                Ok(())
            }
            ["enable", name] => {
                let toggle = plugins
                    .set_plugin_enabled_for_session(&_session, name, true)
                    .await?;
                services.print(&toggle_markdown(&toggle));
                Ok(())
            }
            ["disable", name] => {
                let toggle = plugins
                    .set_plugin_enabled_for_session(&_session, name, false)
                    .await?;
                services.print(&toggle_markdown(&toggle));
                Ok(())
            }
            _ => Err(Error::Invalid(
                "usage: /plugin, /plugin ls (or list), /plugin enable <name>, or \
                 /plugin disable <name>"
                    .to_owned(),
            )),
        }
    }
}

/// The installed plugins as `/plugin ls` reads them.
fn plugins_markdown(rows: &[PluginListing]) -> String {
    if rows.is_empty() {
        return "No plugins are installed.".to_owned();
    }
    let mut text =
        String::from("| Plugin | State | Contributions | Applies |\n| - | - | - | - |\n");
    for row in rows {
        let state = match (row.enabled, row.required) {
            (true, true) => "enabled (required)",
            (true, false) => "enabled",
            (false, _) => "disabled",
        };
        let _ = writeln!(
            text,
            "| `{}` {} | {state} | {} | {} |",
            row.id,
            row.version,
            contributions_markdown(&row.contributions),
            apply_markdown(row)
        );
    }
    text.push_str(
        "\nEnable or disable with `/plugin enable <name>` or `/plugin disable <name>`. \
         A plugin's own contributions apply after `/reload`; a frontend plugin applies \
         in the next session.",
    );
    text
}

/// Whether a plugin's change reaches this session through `/reload` or a new session.
fn apply_markdown(row: &PluginListing) -> String {
    if row.needs_new_surface() {
        "next session".to_owned()
    } else {
        PluginApply::Reload.as_str().to_string()
    }
}

/// What one plugin contributes, compact enough for a table row.
fn contributions_markdown(contributions: &PluginContributionsListing) -> String {
    let mut parts = Vec::new();
    let mut add = |label: &str, items: Vec<String>| {
        if !items.is_empty() {
            parts.push(format!("{label}: {}", items.join(", ")));
        }
    };
    add("commands", code_list(&contributions.commands));
    add(
        "hooks",
        contributions
            .hooks
            .iter()
            .map(|hook| format!("{} ({})", hook.point, hook.phase))
            .collect(),
    );
    add(
        "prompts",
        contributions
            .prompts
            .iter()
            .map(|prompt| format!("{} ({})", prompt.id, prompt.order))
            .collect(),
    );
    add("slash", code_list(&contributions.slash_commands));
    add(
        "adornments",
        contributions
            .prompt_adornments
            .iter()
            .map(|adornment| format!("{} ({}, {})", adornment.id, adornment.slot, adornment.order))
            .collect(),
    );
    add(
        "statuses",
        contributions
            .statuses
            .iter()
            .map(|status| format!("{} ({})", status.id, status.priority))
            .collect(),
    );
    add("dictation", code_list(&contributions.dictations));
    add("frontends", code_list(&contributions.frontends));
    add("secret stores", code_list(&contributions.secret_stores));
    add("redactors", code_list(&contributions.redactors));
    add("executors", code_list(&contributions.executors));
    add("providers", code_list(&contributions.providers));
    add(
        "context policies",
        code_list(&contributions.context_policies),
    );
    add("external", code_list(&contributions.external_commands));
    match parts.is_empty() {
        true => "-".to_owned(),
        false => parts.join("; "),
    }
}

fn code_list(items: &[String]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

/// What `/plugin enable` or `/plugin disable` did.
fn toggle_markdown(toggle: &PluginToggle) -> String {
    let row = &toggle.plugin;
    let state = match (row.enabled, row.required) {
        (true, true) => "enabled (required)",
        (true, false) => "enabled",
        (false, _) => "disabled",
    };
    let mut text = format!("**Plugin {}** {} — {state}\n\n", row.id, row.version);
    let _ = writeln!(
        text,
        "- Contributions: {}",
        contributions_markdown(&row.contributions)
    );
    match (&toggle.config_path, toggle.changed) {
        (Some(path), true) => {
            let _ = writeln!(text, "- Config: wrote {path}");
        }
        (Some(path), false) => {
            let _ = writeln!(text, "- Config: {path} was already up to date");
        }
        (None, _) => text.push_str("- Config: no path was reported\n"),
    }
    let _ = writeln!(text, "- Applies: {}", toggle.apply.as_str());
    if toggle.changed {
        match toggle.apply {
            PluginApply::Reload => {
                text.push_str("\nRun /reload to rebuild the plugin set for this session.");
            }
            PluginApply::NextSession => {
                text.push_str(
                    "\nThis plugin owns a frontend, so the change takes effect in the next \
                     session. Run /reload to rebuild the rest of the plugin set for this \
                     session.",
                );
            }
            _ => {}
        }
    }
    text
}

#[cfg(test)]
mod tests;
