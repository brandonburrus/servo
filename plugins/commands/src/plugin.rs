use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Error, FrontendServices, NoticeKind, PluginApply,
    PluginContributionsListing, PluginListing, Result, SessionHandle, SlashCommand,
};

use packages::Flow;
use screen::First;

mod packages;
mod page;
mod screen;

/// `/plugin`: look through the plugins and the Agent Plugins, and change what is there.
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

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening plugins")
            .with_form("add", "Installing the plugin")
            .with_form("update", "Updating plugins")
            .with_form("rm", "Removing {}")
            .with_form("enable", "Turning on {}")
            .with_form("disable", "Turning off {}")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Opens a page of the plugins and your Agent Plugins, with what each one adds and the \
         settings it reads.\n\n\
         - `Enter` turns the selected one on, or off after asking, and `s` opens its settings\n\
         - `a` adds an Agent Plugin, `u` updates the selected one, and `x` removes it\n\
         - An Agent Plugin is shown before it is installed or updated, with what it runs \
         outside the sandbox first\n\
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
            CommandDoc::new("add", "Install an Agent Plugin after showing it")
                .with_usage("<source> [name]")
                .with_details(
                    "The source is owner/repository, an https address, or a folder. A name \
                     picks one plugin of a repository that has several.",
                ),
            CommandDoc::new(
                "update",
                "Update an Agent Plugin after showing what differs",
            )
            .with_usage("[name]")
            .with_details("Without a name it looks for an update of each one."),
            CommandDoc::new("rm", "Remove an Agent Plugin after asking")
                .with_usage("<name>")
                .with_details("Its settings go too, and the files it saved when you say so."),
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
        let show = |first| screen::screen(services, plugins.as_ref(), &session, first);
        let packages = plugins.packages();
        if let (Some(admin), ["enable" | "disable", name]) = (&packages, words.as_slice()) {
            let installed = admin.packages().await?;
            if installed.iter().any(|package| package.about.name == *name) {
                let flow = Flow {
                    services,
                    admin: Arc::clone(admin),
                    session: &session,
                };
                let said = flow.enable(name, words[0] == "enable").await?;
                services.done();
                services.notice(NoticeKind::Feedback, &said);
                return Ok(());
            }
        }
        match words.as_slice() {
            [] => show(First::Nothing).await,
            ["ls" | "list"] => {
                let rows = plugins.plugins().await?;
                let mut text = plugins_markdown(&rows);
                if let Some(packages) = &packages {
                    let packages = packages.packages().await?;
                    text = format!("{}{text}", packages::markdown(&packages));
                }
                services.print(&text);
                Ok(())
            }
            ["add", source] if packages.is_some() => {
                show(First::Add {
                    source: (*source).to_owned(),
                    name: None,
                })
                .await
            }
            ["add", source, name] if packages.is_some() => {
                show(First::Add {
                    source: (*source).to_owned(),
                    name: Some((*name).to_owned()),
                })
                .await
            }
            ["update"] if packages.is_some() => show(First::Update(None)).await,
            ["update", name] if packages.is_some() => {
                show(First::Update(Some((*name).to_owned()))).await
            }
            ["rm", name] if packages.is_some() => show(First::Remove((*name).to_owned())).await,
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
                "usage: /plugin, /plugin ls (or list), /plugin add <source> [name], \
                 /plugin update [name], /plugin rm <name>, /plugin enable <name>, or \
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
