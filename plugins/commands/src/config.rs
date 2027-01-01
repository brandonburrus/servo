use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, ConfigChange, ConfigEntry, Error, FrontendServices, NoticeKind,
    Result, SessionHandle, SlashCommand,
};

use crate::text::{cell, first_word};

mod page;
mod screen;

pub(crate) use page::Scope;
pub(crate) use screen::screen;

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
        "Find any setting, and change it"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening settings")
            .with_form("get", "Reading the setting")
            .with_form("set", "Saving the setting")
            .with_form("unset", "Removing the setting")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Opens a page of every setting, with what it does, what it is set to, and its default.\n\n\
         - `Enter` changes the selected one, and `u` goes back to its default\n\
         - `/` searches all of them\n\
         - Writes `~/.servo/config.json`, or `$SERVO_CONFIG`, and never a project's `.servo.json`\n\
         - `ls` or `list` lists every key the file sets\n\
         - `get <key>` prints one, and `unset <key>` removes it\n\
         - `set <key> <value...>` takes the rest of the line, as JSON when it parses and as text otherwise\n\
         - A write is validated first and refused without touching the file\n\
         - The session uses a change at once, unless the setting is only read when Servo or a session starts\n\
         - A key is one word: a quoted key segment holding a space is split"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List every key the user config sets")
                .with_aliases(vec!["list".to_owned()])
                .with_details("Only what your own file says, with each value as JSON."),
            CommandDoc::new("get", "Print one key's value")
                .with_usage("<key>")
                .with_details("Reads the key from the user config file."),
            CommandDoc::new("set", "Set one key in the user config")
                .with_usage("<key> <value>")
                .with_details(
                    "Takes the rest of the line after the key as the value, read as JSON when \
                     it parses and as text otherwise. Validated first and refused without \
                     touching the file. Says when it applies.",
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
            ("", ..) => {
                screen(services, config.as_ref(), &session, &Scope::All).await?;
            }
            ("ls" | "list", "", "") => {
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
                report_change(services, &session, &change, true).await;
            }
            ("unset", key, "") if !key.is_empty() => {
                let change = config.config_unset_for_session(&session, key).await?;
                report_change(services, &session, &change, false).await;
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

/// Bring what was written to this session, and say so in the words the page uses.
async fn report_change(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    change: &ConfigChange,
    set: bool,
) {
    let says = screen::reached(services, session, change, set).await;
    services.done();
    services.notice(NoticeKind::Feedback, &says);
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
pub(crate) mod tests;
