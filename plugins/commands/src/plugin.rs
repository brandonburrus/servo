use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, Error, FrontendServices, NoticeKind, PluginApply, PluginContributionsListing,
    PluginListing, Result, SessionHandle, SlashCommand,
};

mod page;
mod screen;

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
        "See what each plugin does, and turn it on or off"
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Opens a page of the plugins, with what each one adds and the settings it reads.\n\n\
         - `Enter` turns the selected one on, or off after asking, and `s` opens its settings\n\
         - `/` finds one by its name or by a command it adds\n\
         - `enable` and `disable` do the same without the page, and `ls` or `list` prints the plugins\n\
         - The session uses a change at once, or in the next session for the interface itself\n\
         - What this session can't do without stays on"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List installed plugins")
                .with_aliases(vec!["list".to_owned()])
                .with_details("Prints them as a table, with their state and what they add."),
            CommandDoc::new("enable", "Enable an installed plugin")
                .with_usage("<name>")
                .with_details(
                    "Writes the user config, and the session uses the plugin at once. One that \
                     supplies the interface comes on in the next session.",
                ),
            CommandDoc::new("disable", "Disable an installed plugin")
                .with_usage("<name>")
                .with_details(
                    "Writes the user config, and the session goes on without the plugin at once. \
                     Refused for one that Servo or this session can't do without.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let Some(plugins) = services.plugins() else {
            return Err(Error::Invalid(
                "This surface cannot manage plugins".to_owned(),
            ));
        };
        match words.as_slice() {
            [] => screen::screen(services, plugins.as_ref(), &session).await,
            ["ls" | "list"] => {
                let rows = plugins.plugins().await?;
                services.print(&plugins_markdown(&rows));
                Ok(())
            }
            ["enable", name] => {
                let toggle = plugins
                    .set_plugin_enabled_for_session(&session, name, true)
                    .await?;
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &screen::reached(services, &session, &toggle).await,
                );
                Ok(())
            }
            ["disable", name] => {
                let toggle = plugins
                    .set_plugin_enabled_for_session(&session, name, false)
                    .await?;
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &screen::reached(services, &session, &toggle).await,
                );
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
    text.push_str("\nTurn one on or off with `/plugin enable <name>` or `/plugin disable <name>`.");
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

#[cfg(test)]
mod tests;
