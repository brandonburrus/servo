//! An automation from what a person filled in, in place of a file that they write.

use std::fs;

use jiff::ZonedDateTime;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::rpc::{
    AutomationCreated, CreateAutomation, NewAutomationEvent, NewAutomationStart,
};
use servo_agent_plugin_sdk::{GitHubRepository, brief, shown_path};

use crate::limits::Limits;
use crate::manage::Automations;

/// How much of the task its line in a list has: words, and letters of a text without spaces.
const ABOUT_WORDS: usize = 16;
const ABOUT_MAX: usize = 120;

/// How much of it the name has: words, and letters.
const WORDS_MAX: usize = 5;
const LETTERS_MAX: usize = 40;

impl Automations {
    /// Write a new automation as `asked`, and turn it on when that is asked too. `repository` is
    /// the one that its folder has on GitHub.
    ///
    /// # Errors
    ///
    /// When it cannot run like that, or cannot be written. One that is saved and could not be
    /// turned on is an answer, which says why.
    pub async fn create_from(
        &self,
        asked: &CreateAutomation,
        repository: Option<&GitHubRepository>,
        now: &ZonedDateTime,
    ) -> Result<AutomationCreated, String> {
        let home = self.desk.host.user_home();
        let cwd = shown_path(&asked.cwd, home.as_deref());
        let text = written(asked, &cwd, repository)?;
        let name = self.free_name(&name_of(&asked.task))?;
        let none = |file: &str| Err(format!("{file} is no script of it"));
        let proposal = self.propose(&name, text, none, now).await?;
        if !asked.turn_on {
            self.save(&proposal)?;
            return Ok(AutomationCreated::new(name, None));
        }
        let on = self.turn_on(&proposal, now).await;
        // One that is saved is there, so that asking again would make a second one.
        let is_saved = fs::symlink_metadata(self.desk.store.file(&name)).is_ok();
        match on {
            Ok(says) => Ok(AutomationCreated::new(name, Some(says))),
            Err(why) if is_saved => Ok(AutomationCreated::new(name, None).with_trouble(Some(why))),
            Err(why) => Err(why),
        }
    }

    /// `name`, with a number behind it when there is or was one of that name whose runs are
    /// still counted.
    fn free_name(&self, name: &str) -> Result<String, String> {
        let state = self.state()?;
        let store = &self.desk.store;
        let is_free = |name: &String| {
            let mut files = [store.file(name), store.draft(name), store.log_file(name)].into_iter();
            !state.automations.contains_key(name)
                && files.all(|file| fs::symlink_metadata(file).is_err())
        };
        let mut names = std::iter::once(name.to_owned())
            .chain((2..1000_u32).map(|number| format!("{name}-{number}")));
        names
            .find(is_free)
            .ok_or_else(|| format!("there are too many automations called {name}"))
    }
}

/// The file of what was `asked`.
fn written(
    asked: &CreateAutomation,
    cwd: &str,
    repository: Option<&GitHubRepository>,
) -> Result<String, String> {
    let task = asked.task.trim();
    if task.is_empty() {
        return Err("say what it is to do".to_owned());
    }
    // JSON is YAML too, so nothing in a value can end it.
    let mut lines = vec![
        format!("description: {}", json!(about(task))),
        format!("cwd: {}", json!(cwd)),
        "on:".to_owned(),
        format!("  - {}", start(&asked.start, repository)?),
    ];
    if asked.worktree {
        lines.push("worktree: true".to_owned());
    }
    if let Some(micros) = asked.cost_micros {
        let mut limits = vec![format!("cost: {}", usd(micros))];
        // A day has to have room for one run.
        if micros > Limits::default().day_cost_micros {
            limits.push(format!("day_cost: {}", usd(micros)));
        }
        lines.push(format!("limits: {{ {} }}", limits.join(", ")));
    }
    Ok(format!("---\n{}\n---\n{task}\n", lines.join("\n")))
}

/// The entry that starts it.
fn start(
    start: &NewAutomationStart,
    repository: Option<&GitHubRepository>,
) -> Result<String, String> {
    let one = |key: &str, value: &Value| format!("{key}: {value}");
    Ok(match start {
        NewAutomationStart::Cron { line } => one("cron", &json!(line)),
        NewAutomationStart::Every { every } => one("every", &json!(every)),
        NewAutomationStart::Once { at } => one("once", &json!(at)),
        NewAutomationStart::Git { branch } => format!("git: {{ branch: {} }}", json!(branch)),
        NewAutomationStart::Files { paths } => format!("files: {{ paths: {} }}", json!(paths)),
        NewAutomationStart::Github { event, label, mine } => {
            let repository = repository.ok_or("its folder has no repository on GitHub")?;
            let event = match event {
                NewAutomationEvent::CiFailed => "ci_failed",
                NewAutomationEvent::ReviewRequested => "review_requested",
                NewAutomationEvent::Assigned => "assigned",
                NewAutomationEvent::Labeled => "labeled",
                NewAutomationEvent::Commented => "commented",
                _ => return Err("this version of Servo does not know that event".to_owned()),
            };
            let mut parts = vec![
                format!("repo: {}", json!(repository.to_string())),
                format!("event: {event}"),
            ];
            parts.extend(
                label
                    .as_ref()
                    .map(|label| format!("label: {}", json!(label))),
            );
            if *mine {
                parts.push("mine: true".to_owned());
            }
            format!("github: {{ {} }}", parts.join(", "))
        }
        _ => return Err("this version of Servo does not know that start".to_owned()),
    })
}

/// The first sentence of `task`, without its full stop.
fn about(task: &str) -> String {
    let line = task.lines().next().unwrap_or_default();
    let end = line
        .find(". ")
        .or_else(|| line.strip_suffix('.').map(str::len));
    let about = brief(&line[..end.unwrap_or(line.len())], ABOUT_WORDS);
    about.chars().take(ABOUT_MAX).collect()
}

/// The first words of `task`, as the name of a file.
fn name_of(task: &str) -> String {
    let lower = task.to_lowercase().replace(['\'', '’'], "");
    let words = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    let mut name = String::new();
    for word in words.take(WORDS_MAX) {
        if name.len() + word.len() >= LETTERS_MAX {
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.push_str(word);
    }
    match name.is_empty() {
        true => "automation".to_owned(),
        false => name,
    }
}

/// An amount as a file has it, such as `2` or `0.5`.
fn usd(micros: u64) -> String {
    let (whole, rest) = (micros / 1_000_000, micros % 1_000_000);
    let text = format!("{whole}.{rest:06}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests;
