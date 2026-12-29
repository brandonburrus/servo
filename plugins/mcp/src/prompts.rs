//! The prompts of the servers as commands of the person, such as `/github:review_pull_request`.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use rmcp::model::{ContentBlock, GetPromptResult, Role};
use serde_json::{Map, Value};
use servo_agent_sdk::{
    CommandActivity, CommandSpec, Error, FrontendServices, Result, SessionHandle, SlashCommand,
    SlashCommandEntry, SlashCommandOptions, SlashCommandSource, Warning, reference_block,
};

use crate::connection::{Connections, Server};
use crate::escape::{escape, escape_line};
use crate::offers::{ArgumentInfo, Offers, PromptInfo};
use crate::resources;

/// The most a prompt's message may hold, in bytes, as for a file that a message names.
const LARGEST: usize = 256 * 1024;

/// What a list calls one of these commands.
const KIND: &str = "MCP prompt";

/// The prompts of every server, as each last listed them.
pub(crate) struct PromptCommands {
    connections: Arc<Connections>,
    built: Mutex<Vec<Built>>,
}

/// The commands made of one server's prompts.
struct Built {
    offers: Arc<Offers>,
    commands: Vec<(PromptInfo, Arc<SlashCommandEntry>)>,
}

impl PromptCommands {
    pub(crate) fn new(connections: Arc<Connections>) -> Self {
        Self {
            connections,
            built: Mutex::default(),
        }
    }

    fn build(&self, server: &Arc<Server>, offers: Arc<Offers>, before: Option<Built>) -> Built {
        let mut before = before.map(|built| built.commands).unwrap_or_default();
        let mut commands: Vec<(PromptInfo, Arc<SlashCommandEntry>)> = Vec::new();
        for prompt in &offers.prompts {
            let name = spelling(server.name(), &prompt.name);
            // Two that are spelled alike cannot both be typed, and the first is kept.
            if !CommandSpec::is_valid_sourced_spelling(&name)
                || commands.iter().any(|(_, held)| held.name() == name)
            {
                continue;
            }
            // One that did not change stays the same command.
            if let Some(at) = before.iter().position(|(held, _)| held == prompt) {
                commands.push(before.swap_remove(at));
                continue;
            }
            let command = PromptCommand::new(name, prompt.clone(), server, &self.connections);
            let options = SlashCommandOptions::new().with_kind(KIND);
            let entry = SlashCommandEntry::new(Arc::new(command), options);
            commands.push((prompt.clone(), Arc::new(entry)));
        }
        Built { offers, commands }
    }
}

impl SlashCommandSource for PromptCommands {
    fn commands(&self) -> Vec<Arc<SlashCommandEntry>> {
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        let approved = self.connections.approved();
        let mut before = std::mem::take(&mut *built).into_iter();
        *built = approved
            .map(|server| {
                // The servers of one source never change, so they are in the same places.
                let offers = server.offers();
                match before.next() {
                    Some(built) if Arc::ptr_eq(&built.offers, &offers) => built,
                    before => self.build(server, offers, before),
                }
            })
            .collect();
        let commands = built.iter().flat_map(|built| &built.commands);
        commands.map(|(_, entry)| Arc::clone(entry)).collect()
    }
}

/// How a prompt is typed, without the slash. A character that a command's name cannot have
/// becomes `_`.
pub(crate) fn spelling(server: &str, prompt: &str) -> String {
    let prompt: String = prompt
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() || "_-./".contains(c) {
            true => c,
            false => '_',
        })
        .collect();
    format!("{server}:{prompt}")
}

/// What a prompt takes, as a usage line has it.
pub(crate) fn takes(arguments: &[ArgumentInfo]) -> String {
    let words = arguments.iter().map(|argument| {
        let name = escape_line(&argument.name);
        match argument.required {
            true => format!("<{name}>"),
            false => format!("[{name}]"),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// One prompt of one server.
struct PromptCommand {
    name: String,
    summary: String,
    usage: String,
    details: String,
    prompt: PromptInfo,
    server: Arc<Server>,
    connections: Arc<Connections>,
}

impl PromptCommand {
    fn new(
        name: String,
        prompt: PromptInfo,
        server: &Arc<Server>,
        connections: &Arc<Connections>,
    ) -> Self {
        let said = [prompt.title.as_deref(), Some(&prompt.description)];
        let summary = said
            .into_iter()
            .flatten()
            .filter_map(|text| text.lines().find(|line| !line.trim().is_empty()))
            .map(escape_line)
            .next()
            .unwrap_or_else(|| format!("A prompt of the {} server", server.name()));
        let mut details = escape(prompt.description.trim()).into_owned();
        for argument in &prompt.arguments {
            let _ = write!(details, "\n\n`{}`", escape_line(&argument.name));
            if !argument.required {
                details.push_str(" (optional)");
            }
            if !argument.description.trim().is_empty() {
                let _ = write!(details, ": {}", escape_line(&argument.description));
            }
        }
        let _ = write!(
            details,
            "\n\nThe {} MCP server writes the message, and the transcript shows all of it.",
            server.name()
        );
        Self {
            name,
            summary,
            usage: takes(&prompt.arguments),
            details: details.trim_start().to_owned(),
            prompt,
            server: Arc::clone(server),
            connections: Arc::clone(connections),
        }
    }
}

#[async_trait]
impl SlashCommand for PromptCommand {
    fn name(&self) -> &str {
        &self.name
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new(format!("Getting the prompt from {}", self.server.name()))
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    fn details(&self) -> &str {
        &self.details
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let arguments = match fill(&self.prompt.arguments, args) {
            Ok(arguments) => arguments,
            Err(problem) => {
                // The line comes back, for what is missing to be added to it.
                let line = format!("/{} {}", self.name, args.trim_start());
                let Ok(()) = services.fill_prompt(&line) else {
                    return Err(Error::Invalid(problem));
                };
                let hint = format!("type /{} {}", self.name, self.usage);
                services.warn(&Warning::new(problem, hint.trim_end()));
                return Ok(());
            }
        };
        self.connections.elicitation().attach(Some(session));
        let cwd = self.connections.cwd_or(&current_dir());
        let answer = self
            .server
            .prompt(&cwd, &self.prompt.name, arguments)
            .await?;
        services.submit(message(self.server.name(), &self.prompt.name, &answer)?)
    }
}

fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

/// The arguments that `line` gives, in the order the prompt lists them. Quotes hold words
/// together, and the last argument takes the rest of the line as it is.
fn fill(arguments: &[ArgumentInfo], line: &str) -> std::result::Result<Map<String, Value>, String> {
    let mut filled = Map::new();
    let mut rest = line.trim();
    for (at, argument) in arguments.iter().enumerate() {
        let (word, after) = match at + 1 == arguments.len() {
            true => match first_word(rest)? {
                // Quotes around all of it are not part of it.
                (word, "") => (word, ""),
                _ => (rest.to_owned(), ""),
            },
            false => first_word(rest)?,
        };
        let given = !rest.is_empty();
        rest = after;
        if given {
            filled.insert(argument.name.clone(), Value::String(word));
        } else if argument.required {
            return Err(format!("{} is missing", escape_line(&argument.name)));
        }
    }
    if arguments.is_empty() && !rest.is_empty() {
        return Err("this prompt takes nothing after its name".to_owned());
    }
    Ok(filled)
}

/// The first word of `line`, without the quotes around parts of it, and what follows it.
fn first_word(line: &str) -> std::result::Result<(String, &str), String> {
    let mut word = String::new();
    let mut quote = None;
    let mut chars = line.char_indices();
    while let Some((at, c)) = chars.next() {
        match quote {
            Some(open) if c == open => quote = None,
            Some('"') if c == '\\' => match chars.next() {
                Some((_, next @ ('"' | '\\'))) => word.push(next),
                Some((_, next)) => word.extend(['\\', next]),
                None => word.push('\\'),
            },
            Some(_) => word.push(c),
            None if c.is_whitespace() => return Ok((word, line[at..].trim_start())),
            // One inside a word is an apostrophe.
            None if c == '"' || c == '\'' && word.is_empty() => quote = Some(c),
            None => word.push(c),
        }
    }
    match quote {
        Some(quote) => Err(format!("a {quote} quote is never closed")),
        None => Ok((word, "")),
    }
}

/// What the server worded, as the one message that is sent.
fn message(server: &str, prompt: &str, answer: &GetPromptResult) -> Result<String> {
    let roles = answer.messages.iter().any(|part| part.role != Role::User);
    let mut text = String::new();
    for part in &answer.messages {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        // Servers can write both sides of an exchange, and one message has one.
        if roles {
            text.push_str(match part.role {
                Role::Assistant => "Assistant:\n",
                _ => "User:\n",
            });
        }
        match &part.content {
            ContentBlock::Text(said) => text.push_str(&escape(&said.text)),
            ContentBlock::Resource(embedded) => {
                let read = std::slice::from_ref(&embedded.resource);
                let read = resources::reference(
                    server,
                    resources::uri_of(&embedded.resource).unwrap_or_default(),
                    None,
                    read,
                );
                text.push_str(reference_block(&read).trim_start());
            }
            ContentBlock::ResourceLink(link) => {
                let name = link.title.as_deref().unwrap_or(&link.name);
                let link = resources::named(server, &link.uri, Some(name));
                text.push_str(reference_block(&link).trim_start());
            }
            ContentBlock::Image(image) => {
                text.push_str(&resources::unread(&image.mime_type, &image.data));
            }
            ContentBlock::Audio(audio) => {
                text.push_str(&resources::unread(&audio.mime_type, &audio.data));
            }
            _ => text.push_str("[something Servo cannot read]"),
        }
    }
    let prompt = escape_line(prompt);
    if text.trim().is_empty() {
        return Err(Error::Invalid(format!(
            "the {server} server sent nothing for {prompt}"
        )));
    }
    if text.len() > LARGEST {
        return Err(Error::Invalid(format!(
            "what the {server} server sent for {prompt} is {} KiB, and a message takes at most {} KiB",
            text.len().div_ceil(1024),
            LARGEST / 1024
        )));
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
