use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, ConfigApply, ConfigChange, ConfigEntry, Error, FrontendServices, NoticeKind,
    Result, SessionHandle, SlashCommand,
};

use crate::text::{cell, first_word};

mod page;

/// `/config`: read and write keys of the user config file.
pub(super) struct Config;

#[async_trait]
impl SlashCommand for Config {
    fn name(&self) -> &str {
        "config"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "List the user config, or read, set, or unset one key"
    }

    fn details(&self) -> &str {
        "Reads and writes the user config file, never a project `.servo.json`.\n\n\
         - The file is `~/.servo/config.json`, or `$SERVO_CONFIG`\n\
         - No argument, `ls`, or `list`: every key the file sets\n\
         - `get <key>` prints one, and `unset <key>` removes it\n\
         - `set <key> <value...>` takes the rest of the line, as JSON when it parses and as text otherwise\n\
         - A write is validated first and refused without touching the file\n\
         - It says when a change applies, and never applies it to the running session\n\
         - A key is one word: a quoted key segment holding a space is split"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List every key the user config sets")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, `/config` does the same."),
            CommandDoc::new("get", "Print one key's value")
                .with_usage("<key>")
                .with_details("Reads the key from the user config file."),
            CommandDoc::new("set", "Set one key in the user config")
                .with_usage("<key> <value>")
                .with_details(
                    "Takes the rest of the line after the key as the value, read as JSON when \
                     it parses and as text otherwise. Validated first and refused without \
                     touching the file. Never applies it to the running session.",
                ),
            CommandDoc::new("unset", "Remove one key from the user config")
                .with_usage("<key>")
                .with_details(
                    "Removes the key from the user config file after validating the change.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let Some(config) = services.config() else {
            return Err(Error::Invalid(
                "This surface cannot manage configuration".to_owned(),
            ));
        };
        let (verb, rest) = first_word(args);
        let (key, value) = first_key(rest);
        match (verb, key, value) {
            ("" | "ls" | "list", "", "") => {
                let entries = config.config_list().await?;
                services.print(&config_markdown(&entries));
            }
            ("get", key, "") if !key.is_empty() => {
                // A string reads as the text it is; anything else as the JSON
                // `set` would take back.
                let said = match config.config_get(key).await? {
                    Some(serde_json::Value::String(text)) => format!("{key} is set to {text}"),
                    Some(value) => format!("{key} is set to {value}"),
                    None => format!("The user config does not set {key}"),
                };
                services.done();
                services.notice(NoticeKind::Feedback, &said);
            }
            ("set", key, value) if !value.is_empty() => {
                // For this session, so `<plugin>.disabled` is refused for what
                // the session is using, as `/plugin` refuses it.
                let change = config.config_set_for_session(&session, key, value).await?;
                report_change(services, &change, "Set", "already holds that value");
            }
            ("unset", key, "") if !key.is_empty() => {
                let change = config.config_unset_for_session(&session, key).await?;
                report_change(services, &change, "Removed", "was not set");
            }
            _ => {
                return Err(Error::Invalid(
                    "usage: /config, /config ls, /config get <key>, \
                     /config set <key> <value>, or /config unset <key>"
                        .to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// The user config's leaves as `/config ls` reads them.
fn config_markdown(entries: &[ConfigEntry]) -> String {
    if entries.is_empty() {
        return "The user config sets nothing".to_owned();
    }
    let mut text = String::from("| Key | Value |\n| - | - |\n");
    for entry in entries {
        let _ = writeln!(
            text,
            "| `{}` | `{}` |",
            cell(&entry.key),
            cell(&entry.value.to_string())
        );
    }
    text
}

/// A write that changed nothing is a word; one that did is a report.
fn report_change(
    services: &dyn FrontendServices,
    change: &ConfigChange,
    verb: &str,
    unchanged: &str,
) {
    let said = change_markdown(change, verb, unchanged);
    services.done();
    match change.changed {
        true => services.print(&said),
        false => services.notice(NoticeKind::Feedback, &said),
    }
}

/// What `/config set` or `/config unset` wrote and when it applies, in the
/// words `servo config` uses. A write that changed nothing is one line: there is
/// nothing to apply.
fn change_markdown(change: &ConfigChange, verb: &str, unchanged: &str) -> String {
    if !change.changed {
        return format!("{} {unchanged}", change.key);
    }
    let mut text = format!("**{verb} {}**\n\n", change.key);
    match &change.config_path {
        Some(path) => {
            let _ = writeln!(text, "- Config: wrote {path}");
        }
        None => text.push_str("- Config: no path was reported\n"),
    }
    let _ = writeln!(text, "- Applies: {}", change.apply.as_str());
    match change.apply {
        ConfigApply::Reload => {
            text.push_str("\nRun /reload to pick it up in this session.");
        }
        ConfigApply::NextSession => {
            text.push_str("\nIt applies to the next session (/new or /resume).");
        }
        ConfigApply::Restart => {
            text.push_str("\nRestart servo for it to take effect.");
        }
        _ => {}
    }
    text
}

/// The first config key of `text` and the rest of it, trimmed. A part written as a
/// JSON string can hold spaces, as in `permissions.commands."git push"`.
fn first_key(text: &str) -> (&str, &str) {
    let text = text.trim();
    let (mut quoted, mut escaped) = (false, false);
    let end = text.find(|character: char| {
        match character {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            space => return !quoted && space.is_whitespace(),
        }
        false
    });
    end.map_or((text, ""), |end| (&text[..end], text[end..].trim()))
}

#[cfg(test)]
mod tests;
