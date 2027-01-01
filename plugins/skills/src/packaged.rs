//! The commands of Agent Plugins, prompts that a person sends with `/<package>:<command>`, and
//! those that are [files](crate::files). The model is not told of them.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::packages::{Package, PackageCommand, PackageText};
use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, Registry, Result, SessionHandle, SlashCommand,
    SlashCommandOptions,
};

use crate::arguments::filled_in;
use crate::catalog::{Catalog, read_text};
use crate::files::{CommandFile, PROJECT};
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

/// Register the commands `files`.
pub(crate) fn register_files(registry: &mut Registry, files: &[CommandFile]) {
    for file in files {
        registry.slash_command_with(
            Arc::new(Prompt::of_file(file)),
            SlashCommandOptions::default()
                .yielding()
                .with_kind("Command"),
        );
    }
}

struct Prompt {
    name: String,
    summary: String,
    usage: String,
    text: Text,
}

/// Where the text of a command is, which is read when it is sent.
enum Text {
    Packaged(Arc<Package>, PackageText),
    /// A file, and the folder that what it leads to has to be in.
    File(PathBuf, Option<PathBuf>),
}

impl Prompt {
    fn new(package: Arc<Package>, command: PackageCommand) -> Self {
        let written = command.description.as_deref().map(one_line);
        let summary = written.filter(|text| !text.is_empty());
        let hint = command.argument_hint.as_deref().map(one_line);
        Self {
            summary: summary.unwrap_or_else(|| format!("A command of {}", package.name)),
            usage: hint.as_deref().map(usage_of).unwrap_or_default(),
            name: command.name,
            text: Text::Packaged(package, command.text),
        }
    }

    fn of_file(file: &CommandFile) -> Self {
        Self {
            name: file.name.clone(),
            summary: one_line(&file.description),
            usage: file
                .argument_hint
                .as_deref()
                .map(usage_of)
                .unwrap_or_default(),
            text: Text::File(file.file.clone(), file.within.clone()),
        }
    }

    fn turn(&self, args: &str) -> Result<String> {
        let written = match &self.text {
            Text::Packaged(_, PackageText::Inline(text)) => text.clone(),
            Text::Packaged(_, PackageText::File(file)) => {
                fs::read_to_string(file).map_err(|error| {
                    Error::Invalid(format!("{} could not be read: {error}", file.display()))
                })?
            }
            Text::File(file, within) => {
                read_text(file, within.as_deref().map(|root| (root, PROJECT))).map_err(
                    |problem| Error::Invalid(format!("{} was not sent: {problem}", file.display())),
                )?
            }
        };
        let body = parse_packaged(&self.name, &written)
            .map_err(|problem| Error::Invalid(format!("/{}: {problem}", self.name)))?
            .body;
        let body = match &self.text {
            Text::Packaged(package, _) => package.fill_in(&body, None),
            Text::File(..) => body,
        };
        Ok(wrapped(
            &self.name,
            &filled_in(&without_execution(&body), args),
        ))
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
        &self.name
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new(format!("Starting {}", self.name))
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
