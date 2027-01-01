//! The model's `notify` command, which only a run of an automation has. Servo shows the
//! notification itself, because a sandboxed command cannot.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{display_safe, is_invisible};
use servo_agent_plugin_sdk::{
    Command, CommandEffect, CommandIo, CommandSpec, Invocation, Result, RunHost,
};
use tokio::io::AsyncWriteExt as _;

use crate::desk::title;

const SUMMARY: &str = "Show the user a notification.";

const USAGE: &str = "usage: notify <text>";

/// How much of a text is shown, in characters. A notification has room for a few lines.
const MOST: usize = 200;

pub(crate) struct Notify {
    host: Arc<dyn RunHost>,
}

impl Notify {
    pub(crate) fn new(host: Arc<dyn RunHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl Command for Notify {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("notify", SUMMARY, format!("{USAGE}\n\n{SUMMARY}"))
    }

    fn automation_only(&self) -> bool {
        true
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let refused = |said: &str| format!("notify: {said}\n{USAGE}\n");
        let run = invocation
            .session
            .as_deref()
            .and_then(|session| Some((session, session.automation()?)));
        let Some((session, automation)) = run else {
            return refuse(&mut io, &refused("only the run of an automation has it")).await;
        };
        // Redacted whole, because a secret that is cut in two is no longer seen as one.
        let text = shown(&session.redact_text(&invocation.argv.join(" ")));
        if text.is_empty() {
            return refuse(&mut io, &refused("there is no text to show")).await;
        }
        self.host.tell(&title(&automation.name), &text).await;
        Ok(0)
    }
}

async fn refuse(io: &mut CommandIo, said: &str) -> Result<i32> {
    // The caller can have closed its end, and then nobody is left to tell.
    let _ = io.stderr().write_all(said.as_bytes()).await;
    Ok(2)
}

/// `text` as one line with nothing in it that hides, and its end cut off when it is long.
fn shown(text: &str) -> String {
    let seen: String = display_safe(text)
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !is_invisible(*c))
        .collect();
    let line = seen.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MOST {
        return line;
    }
    let cut: String = line.chars().take(MOST - 1).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests;
