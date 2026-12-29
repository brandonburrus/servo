//! The commands of Agent Plugins: prompts that a person sends with `/<package>:<command>`.
//! The model is not told of them.

use std::fs;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::packages::{Package, PackageCommand, PackageText};
use servo_agent_sdk::{
    CommandActivity, Error, FrontendServices, Registry, Result, SessionHandle, SlashCommand,
    SlashCommandOptions,
};

use crate::arguments::filled_in;
use crate::catalog::Catalog;
use crate::skill::{one_line, parse_packaged};
use crate::slash::{usage_of, wrapped};

/// Register the commands of `packages`, less those whose name a skill of `catalog` has.
pub(crate) fn register(registry: &mut Registry, packages: &[Arc<Package>], catalog: &Catalog) {
    let mut taken = Vec::new();
    for package in packages {
        for command in &package.commands {
            let skill = catalog.find(&command.name);
            if skill.is_some_and(|skill| skill.user_invocable) {
                taken.push(format!("/{}", command.name));
                continue;
            }
            registry.slash_command_with(
                Arc::new(Prompt::new(Arc::clone(package), command.clone())),
                SlashCommandOptions::default()
                    .yielding()
                    .with_kind("Command"),
            );
        }
    }
    if !taken.is_empty() {
        registry.warning(
            format!(
                "{} {} also a skill of the same Agent Plugin, so the command was left out",
                taken.join(", "),
                if taken.len() == 1 { "is" } else { "are" }
            ),
            "typing the name runs the skill",
        );
    }
}

struct Prompt {
    package: Arc<Package>,
    command: PackageCommand,
    summary: String,
    usage: String,
}

impl Prompt {
    fn new(package: Arc<Package>, command: PackageCommand) -> Self {
        let written = command.description.as_deref().map(one_line);
        let summary = written.filter(|text| !text.is_empty());
        let hint = command.argument_hint.as_deref().map(one_line);
        Self {
            summary: summary.unwrap_or_else(|| format!("A command of {}", package.name)),
            usage: hint.as_deref().map(usage_of).unwrap_or_default(),
            package,
            command,
        }
    }

    fn turn(&self, args: &str) -> Result<String> {
        let written = match &self.command.text {
            PackageText::Inline(text) => text.clone(),
            PackageText::File(file) => fs::read_to_string(file).map_err(|error| {
                Error::Invalid(format!("{} could not be read: {error}", file.display()))
            })?,
        };
        let body = parse_packaged(&self.command.name, &written)
            .map_err(|problem| Error::Invalid(format!("/{}: {problem}", self.command.name)))?
            .body;
        let body = without_execution(&self.package.fill_in(&body, None));
        Ok(wrapped(&self.command.name, &filled_in(&body, args)))
    }
}

/// `text` with each `` !`command` ``, which Claude Code runs while it reads the text, as a
/// request to run it. That way it goes through `bash`, the sandbox, and what the person
/// permits.
fn without_execution(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("!`") {
        let command = &rest[at + 2..];
        let end = command.find(['`', '\n']);
        let opens = rest[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        match end {
            Some(end) if opens && end > 0 && command[end..].starts_with('`') => {
                out.push_str(&rest[..at]);
                out.push_str(&format!(
                    "(run `{}` and use what it prints)",
                    &command[..end]
                ));
                rest = &command[end + 1..];
            }
            _ => {
                out.push_str(&rest[..at + 2]);
                rest = command;
            }
        }
    }
    out.push_str(rest);
    out
}

#[async_trait]
impl SlashCommand for Prompt {
    fn name(&self) -> &str {
        &self.command.name
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new(format!("Starting {}", self.command.name))
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.submit(self.turn(args)?)
    }
}

#[cfg(test)]
mod tests;
