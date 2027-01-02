//! `reflection` in the config.

use std::time::Duration;

use serde::Deserialize;
use servo_agent_plugin_sdk::{Error, PluginConfig, Result};

use crate::suggest::{Does, Suggestion};

/// The most minutes between two looks, which is a day.
const MOST_MINUTES: u64 = 24 * 60;
/// The most hours that a session rests. One older than twice that is not read at all.
const MOST_HOURS: u64 = 7 * 24;

/// A kind of change that reflection makes or suggests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    /// Memories, which it changes by itself.
    Memory,
    /// Lines in the files that tell agents how to work in the project.
    ContextFiles,
    /// Commands that are denied, or that need your permission.
    Permissions,
    /// Workflows for work that you direct by hand.
    Workflows,
    /// Agent definitions for helpers that you keep describing.
    Agents,
    /// Skills for jobs of several steps that the model did more than once.
    Skills,
    /// Hooks for commands that you want to run each time.
    Hooks,
    /// Corrections of something outside the project, such as a ticket, through an MCP server.
    Outside,
}

impl Change {
    pub(crate) const ALL: [Self; 8] = [
        Self::Memory,
        Self::ContextFiles,
        Self::Permissions,
        Self::Workflows,
        Self::Agents,
        Self::Skills,
        Self::Hooks,
        Self::Outside,
    ];
}

/// The settings as written.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// Whether Servo reads finished sessions again by itself. Only your own config can set it.
    pub(crate) auto: bool,
    /// The model that reads a session, as `provider/model`. Without it your own
    /// `model.summarizer` does, or else a small model of the provider that the session ran on.
    /// Only your own config can set it.
    pub(crate) model: Option<String>,
    /// How many minutes pass before Servo looks for sessions to read again, from 1 to 1,440.
    /// Only your own config can set it.
    pub(crate) every_minutes: u64,
    /// How many hours nothing has happened in a session before it is read, from 1 to 168. Only
    /// your own config can set it.
    pub(crate) idle_hours: u64,
    /// What reflection may cost in a day in US dollars, over all sessions together. At the limit
    /// it waits for the next day. Only your own config can set it.
    pub(crate) day_cost: f64,
    /// What reflection may change or suggest: `memory` for your memories, `context_files` for
    /// lines in files such as `AGENTS.md`, `permissions` for commands to deny or to ask about,
    /// `workflows` for work of several steps that you directed by hand, `agents` for
    /// definitions of helpers that you keep describing, `skills` for jobs of several steps that
    /// the model did more than once, `hooks` for commands that you want to run each time, and
    /// `outside` for something that is wrong in a ticket or a page that an MCP server gave. Only
    /// memories are changed without asking. Only your own config can set it.
    pub(crate) changes: Vec<Change>,
}

impl Default for Raw {
    fn default() -> Self {
        Self {
            auto: false,
            model: None,
            every_minutes: 30,
            idle_hours: 3,
            day_cost: 1.0,
            changes: Change::ALL.to_vec(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) auto: bool,
    pub(crate) model: Option<String>,
    pub(crate) every: Duration,
    pub(crate) idle: Duration,
    /// In millionths of a US dollar.
    pub(crate) day_micros: u64,
    pub(crate) changes: Vec<Change>,
}

/// An amount of US dollars in millionths of one. `None` for one that is no limit.
pub(crate) fn micros(dollars: f64) -> Option<u64> {
    let is_one = dollars.is_finite() && (0.0..=1_000_000.0).contains(&dollars);
    is_one.then(|| (dollars * 1e6).round() as u64)
}

/// Which plugins there are whose files a suggestion can change.
pub(crate) struct Has {
    pub(crate) workflows: bool,
    pub(crate) agents: bool,
    pub(crate) skills: bool,
    pub(crate) hooks: bool,
    pub(crate) servers: bool,
}

impl Settings {
    /// Whether the owner is shown `one`.
    pub(crate) fn shows(&self, one: &Suggestion, has: &Has) -> bool {
        let kind = one.kind();
        let can = match kind {
            Change::Workflows => has.workflows,
            Change::Agents => has.agents,
            Change::Skills => has.skills,
            Change::Hooks => has.hooks,
            Change::Outside => has.servers,
            _ => true,
        };
        // A rule of the instructions led to it.
        let from_files = matches!(one.does, Does::Hook { from: Some(_), .. });
        let can = can && (!from_files || self.changes.contains(&Change::ContextFiles));
        can && self.changes.contains(&kind) && !one.is_old()
    }

    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let within = |key: &str, value: u64, most: u64| match (1..=most).contains(&value) {
            true => Ok(value),
            false => Err(Error::Invalid(format!(
                "reflection.{key} has to be from 1 to {most}"
            ))),
        };
        let day_micros = micros(raw.day_cost).ok_or_else(|| {
            let wants = "reflection.day_cost has to be an amount of US dollars, such as 1";
            Error::Invalid(wants.to_owned())
        })?;
        if raw.changes.is_empty() {
            let wants =
                "reflection.changes names nothing. reflection.disabled turns the plugin off";
            return Err(Error::Invalid(wants.to_owned()));
        }
        let every = within("every_minutes", raw.every_minutes, MOST_MINUTES)?;
        let idle = within("idle_hours", raw.idle_hours, MOST_HOURS)?;
        Ok(Self {
            auto: raw.auto,
            model: raw.model,
            every: Duration::from_secs(every * 60),
            idle: Duration::from_secs(idle * 60 * 60),
            day_micros,
            changes: raw.changes,
        })
    }
}

#[cfg(test)]
mod tests;
