//! Writing a stored session down for somebody else: as Markdown to read, or event by event.
//!
//! It reads the log and changes nothing. A session that runs is read up to the last event
//! that is recorded. See `spec/tech/session-library.md`.

mod markdown;

use std::collections::BTreeSet;
use std::path::PathBuf;

use servo_agent_plugin_sdk::tilde;
use servo_agent_plugin_sdk::{
    AssistantBlock, CallId, ContentPart, ContextOp, Event, EventPayload, LogReadError, Logged,
    Message, MsgId, ReportedAgent, SessionId, SessionMeta, StoppedBy, Transcript, TurnReason,
    agent_answers, display_safe, hook_words, outside_words, split_mentions, tool_result_text,
    visit_committed,
};

use crate::redact::Redactions;
use crate::search::{joined, typed_in};
use crate::store::{EVENTS_FILE, SessionStore, StoreError};
use markdown::{code, contained, fenced, inline, quoted};

/// What a session is written down as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// The conversation, for reading.
    #[default]
    Markdown,
    /// The log, one event on each line.
    Json,
}

/// How to write a session down.
#[derive(Clone, Debug, Default)]
pub struct Export {
    /// What to write it down as.
    pub format: Format,
    /// Whether Markdown has what the model thought. The log always has it.
    pub thinking: bool,
    /// The person's home folder, which Markdown names `~`.
    pub home: Option<PathBuf>,
    secrets: Vec<String>,
}

impl Export {
    /// Take `secrets` out too, beside the variables and patterns that are always taken out.
    #[must_use]
    pub fn with_secrets(mut self, secrets: Vec<String>) -> Self {
        self.secrets = secrets;
        self
    }
}

/// Why a session was not written down.
#[derive(Debug)]
pub enum ExportError<E> {
    /// It could not be read.
    Store(StoreError),
    /// Whoever took what was written failed.
    Took(E),
}

impl<E> From<StoreError> for ExportError<E> {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Why the reading of a log ended early.
enum Stopped<E> {
    Damaged(String),
    Took(E),
}

/// Write the session `id` down as `how` says, and give it to `take` in pieces of whole lines.
///
/// # Errors
///
/// There is no such session, its log cannot be read, or `take` failed.
pub fn export<E>(
    store: &SessionStore,
    id: &SessionId,
    how: &Export,
    mut take: impl FnMut(String) -> Result<(), E>,
) -> Result<(), ExportError<E>> {
    let path = store.dir(id)?.join(EVENTS_FILE);
    if !path.exists() {
        return Err(StoreError::NotFound(id.clone()).into());
    }
    let redactions = Redactions::new(&how.secrets).with_links();
    let mut page = (how.format == Format::Markdown).then(|| {
        let mut page = Page::new(&redactions);
        page.home = how.home.as_ref().and_then(|home| home.to_str());
        page.thinking = how.thinking;
        page.meta = store.listed(id).ok().flatten();
        page
    });
    let read = visit_committed(&path, |_, line| {
        let damaged = |error: serde_json::Error| Stopped::Damaged(error.to_string());
        let Some(page) = &mut page else {
            let line = event_line(line, &redactions).map_err(damaged)?;
            return take(line).map_err(Stopped::Took);
        };
        if let Logged::Known(event) = Logged::parse_line(line).map_err(damaged)? {
            page.add(&event);
        }
        Ok(())
    });
    match read {
        Ok(()) => {}
        Err(LogReadError::Visitor(Stopped::Took(error))) => {
            return Err(ExportError::Took(error));
        }
        Err(error) => {
            return Err(StoreError::of_log(&path, error, |stopped| match stopped {
                Stopped::Damaged(reason) => reason,
                Stopped::Took(_) => "it was not read to its end".to_owned(),
            })
            .into());
        }
    }
    match page {
        Some(page) => take(page.finish(id)).map_err(ExportError::Took),
        None => Ok(()),
    }
}

/// What to call the file of the session `id` before its extension: its title in small
/// letters, or the id when no letter is left of that.
#[must_use]
pub fn file_stem(store: &SessionStore, id: &SessionId, how: &Export) -> String {
    const LONGEST: usize = 60;
    let title = store.listed(id).ok().flatten().and_then(|meta| meta.title);
    let title = Redactions::new(&how.secrets).sanitize(&title.unwrap_or_default());
    let words = title.split(|c: char| !c.is_alphanumeric());
    let mut stem = String::new();
    for word in words.filter(|word| !word.is_empty()) {
        let word = word.to_lowercase();
        if !stem.is_empty() {
            if stem.len() + 1 + word.len() > LONGEST {
                break;
            }
            stem.push('-');
        }
        // A first word as long as that is cut.
        let fits = word.char_indices().take_while(|(at, _)| *at < LONGEST);
        stem.extend(fits.map(|(_, c)| c));
    }
    match stem.is_empty() {
        true => id.to_string(),
        false => stem,
    }
}

/// An event as the log has it, unless a secret is taken out of it.
fn event_line(line: &[u8], redactions: &Redactions) -> Result<String, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_slice(line)?;
    let clean = redactions.sanitize_json(value.clone());
    let mut text = match clean == value {
        true => String::from_utf8_lossy(line).into_owned(),
        false => clean.to_string(),
    };
    text.push('\n');
    Ok(text)
}

/// Who a part of the page is from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Speaker {
    /// The owner, or the session that an agent was given its task by.
    Asker,
    Assistant,
    /// Servo itself.
    Servo,
    /// Agents that ended.
    Agents,
    /// A configured hook, by its name.
    Hook(String),
    /// Somewhere that the owner passed a text on from.
    Outside(String),
}

/// A command that has not ended yet, as far as the log was read.
struct Asked {
    id: CallId,
    description: String,
    command: String,
}

/// The conversation as Markdown, as it grows.
struct Page<'a> {
    redactions: &'a Redactions,
    home: Option<&'a str>,
    thinking: bool,
    meta: Option<SessionMeta>,
    /// What comes after the head of the page, in blocks.
    blocks: Vec<String>,
    speaker: Option<Speaker>,
    asked: Vec<Asked>,
    folder: String,
    models: Vec<String>,
    started: String,
    ended: String,
    turns: usize,
    /// The session it was forked from, and the last event that is a copy.
    forked: Option<(SessionId, u64)>,
    /// Whether the page says already that this turn was interrupted.
    interrupted: bool,
    /// The messages that told only the model that its system prompt changed, whose going
    /// is not worth a word either.
    told: BTreeSet<MsgId>,
}

impl<'a> Page<'a> {
    fn new(redactions: &'a Redactions) -> Self {
        Self {
            redactions,
            home: None,
            thinking: false,
            meta: None,
            blocks: Vec::new(),
            speaker: None,
            asked: Vec::new(),
            folder: String::new(),
            models: Vec::new(),
            started: String::new(),
            ended: String::new(),
            turns: 0,
            forked: None,
            interrupted: false,
            told: BTreeSet::new(),
        }
    }

    fn add(&mut self, event: &Event) {
        if let Some(at) = event.ts() {
            if self.started.is_empty() {
                at.clone_into(&mut self.started);
            }
            at.clone_into(&mut self.ended);
        }
        let created = matches!(event.payload, EventPayload::SessionCreated { .. });
        if !created
            && let Some((source, _)) = self
                .forked
                .take_if(|(_, last)| event.seq().is_some_and(|seq| seq > *last))
        {
            self.note(&format!(
                "Forked here from the session {}.",
                code(source.as_str())
            ));
        }
        match &event.payload {
            EventPayload::SessionCreated {
                cwd,
                model,
                forked_from,
                ..
            } => {
                self.folder.clone_from(cwd);
                self.uses(model);
                self.forked = forked_from
                    .as_ref()
                    .map(|from| (from.session_id.clone(), from.seq));
            }
            EventPayload::SessionMoved { to, .. } => self.folder.clone_from(to),
            EventPayload::SessionResumed {
                model: Some(model), ..
            }
            | EventPayload::ModelChanged { model, .. } => {
                self.uses(model);
                self.note(&format!("The model is {} from here on.", code(model)));
            }
            EventPayload::TurnStarted { .. } => {
                self.turns += 1;
                self.interrupted = false;
            }
            EventPayload::TurnFinished {
                reason, stopped_by, ..
            } => self.turn_ended(*reason, stopped_by.as_ref()),
            EventPayload::DeveloperMessage {
                msg_id,
                prompt_changes,
                ..
            } if !prompt_changes.is_empty() => {
                self.told.insert(msg_id.clone());
            }
            EventPayload::ContextEdit { edit }
                if edit.op == ContextOp::Drop
                    && edit.msg_ids.iter().all(|id| self.told.contains(id)) => {}
            EventPayload::ContextEdit { edit } => self.edited(edit.op, edit.msg_ids.len()),
            payload => self.said(payload),
        }
    }

    /// What somebody said or did.
    fn said(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::UserMessage {
                content,
                typed,
                drafted,
                ..
            } => {
                let typed = typed.clone().filter(|_| !drafted);
                let whole = text_of(content);
                self.by(Speaker::Asker);
                self.text(&typed.unwrap_or_else(|| typed_in(&whole)));
                self.came_with(content, &whole);
            }
            EventPayload::OutsideMessage { content, from, .. } => {
                let sent = outside_words(content);
                self.by(Speaker::Outside(from.clone()));
                self.text(&text_of(sent));
                self.came_with(sent, "");
            }
            // What it is about is on the page already.
            EventPayload::DeveloperMessage { quiet: true, .. }
            | EventPayload::AgentDirections { .. } => {}
            EventPayload::DeveloperMessage { content, .. } => {
                self.by(Speaker::Servo);
                self.text(content);
            }
            EventPayload::AgentReport {
                content, agents, ..
            } => {
                self.by(Speaker::Agents);
                self.report(content, agents);
            }
            EventPayload::QuestionAnswered { said, .. } => {
                if let Some(answer) = &said.answer {
                    self.by(Speaker::Asker);
                    self.text(answer);
                    let name = inline(&self.clean(&said.name()));
                    self.note(&format!("Answer to {name}"));
                }
            }
            EventPayload::HookContext { name, content, .. } => {
                self.by(Speaker::Hook(name.clone()));
                self.text(hook_words(content).map_or(content, |(_, words)| words));
            }
            EventPayload::AgentDirected {
                id,
                label,
                started,
                text,
            } => {
                self.by(Speaker::Asker);
                self.text(text);
                let did = match started {
                    true => "Started",
                    false => "Told",
                };
                let label = inline(&self.clean(label));
                self.note(&format!("{did} agent {id} ({label})"));
            }
            EventPayload::ModelResponse {
                blocks,
                interrupted,
                ..
            } => self.replied(blocks, *interrupted),
            EventPayload::ModelError { message, .. } => {
                let message = inline(&self.clean(message));
                self.by(Speaker::Assistant);
                self.note(&format!("The request to the model failed: {message}"));
            }
            _ => self.ran(payload),
        }
    }

    /// What became of a command.
    fn ran(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                ..
            } => self.asks(call_id, description, command),
            EventPayload::ShellStarted {
                shell_id, command, ..
            } => self.asks(shell_id, "", command),
            EventPayload::ToolFinished { call_id, .. } => {
                self.by(Speaker::Assistant);
                self.command(call_id);
                self.output(payload);
            }
            EventPayload::PicturesShown { pictures, .. } => {
                self.by(Speaker::Assistant);
                let shown = pictures.iter().map(|it| {
                    let name = code(&self.clean(&it.name));
                    it.caption.as_ref().map_or_else(
                        || name.clone(),
                        |caption| format!("{name} ({})", inline(&self.clean(caption))),
                    )
                });
                let shown: Vec<_> = shown.collect();
                self.note(&format!("Showed {}", shown.join(", ")));
            }
            EventPayload::ShellFinished {
                shell_id, command, ..
            } => {
                self.asks(shell_id, "", command);
                self.by(Speaker::Asker);
                self.command(shell_id);
                self.output(payload);
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
                ..
            } => {
                self.by(Speaker::Assistant);
                self.command(call_id);
                let (plugin, reason) = (inline(plugin), inline(&self.clean(reason)));
                self.note(&format!("Not run. Refused by {plugin}: {reason}"));
            }
            _ => {}
        }
    }

    fn uses(&mut self, model: &str) {
        if !self.models.iter().any(|known| known == model) {
            self.models.push(model.to_owned());
        }
    }

    fn turn_ended(&mut self, reason: TurnReason, by: Option<&StoppedBy>) {
        match (reason, by) {
            (TurnReason::Interrupted, _) if !self.interrupted => {
                self.note("This turn was interrupted.");
            }
            (TurnReason::Stopped, Some(by)) => {
                let (plugin, reason) = (inline(&by.plugin), inline(&self.clean(&by.reason)));
                self.note(&format!("Stopped by {plugin}: {reason}"));
            }
            _ => {}
        }
    }

    fn edited(&mut self, op: ContextOp, messages: usize) {
        let these = match messages {
            1 => "One earlier message".to_owned(),
            count => format!("{count} earlier messages"),
        };
        match op {
            ContextOp::Summarize => self.note(&format!(
                "The conversation was compacted here. {these} went to the model as a summary from then on."
            )),
            ContextOp::Drop => self.note(&format!(
                "{these} did not go to the model any more from here on."
            )),
            _ => {}
        }
    }

    fn replied(&mut self, blocks: &[AssistantBlock], interrupted: bool) {
        self.by(Speaker::Assistant);
        for block in blocks {
            match block {
                AssistantBlock::Text(block) => self.text(&block.text),
                AssistantBlock::Reasoning(block) if self.thinking => {
                    let thought = contained(&self.clean(&block.text));
                    if !thought.is_empty() {
                        self.blocks
                            .push(quoted(&format!("**Thinking**\n\n{thought}")));
                    }
                }
                AssistantBlock::ToolCall(call) => {
                    let arguments: serde_json::Value =
                        serde_json::from_str(&call.arguments_raw).unwrap_or_default();
                    let said = |name: &str| arguments[name].as_str().unwrap_or_default();
                    let command = match said("command") {
                        "" => &call.arguments_raw,
                        command => command,
                    };
                    self.asks(&call.call_id, said("description"), command);
                }
                _ => {}
            }
        }
        if interrupted {
            self.note("This reply was interrupted.");
            self.interrupted = true;
        }
    }

    /// Remember a command until it is known how it ended.
    fn asks(&mut self, id: &CallId, description: &str, command: &str) {
        let asked = Asked {
            id: id.clone(),
            description: description.to_owned(),
            command: command.to_owned(),
        };
        match self.asked.iter_mut().find(|other| other.id == *id) {
            Some(known) => *known = asked,
            None => self.asked.push(asked),
        }
    }

    /// Write down the command `id`, which ended.
    fn command(&mut self, id: &CallId) {
        if let Some(at) = self.asked.iter().position(|asked| asked.id == *id) {
            let asked = self.asked.remove(at);
            self.show(&asked);
        }
    }

    fn show(&mut self, asked: &Asked) {
        let description = inline(&self.clean(&asked.description));
        if !description.is_empty() {
            self.blocks.push(format!("**{description}**"));
        }
        let command = fenced(&self.clean(&asked.command), "sh");
        self.blocks.push(command);
    }

    /// The result in `payload`, as the model was given it.
    fn output(&mut self, payload: &EventPayload) {
        let mut seen = Transcript::new();
        seen.apply(payload);
        let result = seen.into_snapshot().messages.pop();
        let result = match (result, payload) {
            (Some(Message::Tool { content, .. }), _) => text_of(&content),
            // What the owner ran is in the message between tags, which are for the model.
            (_, EventPayload::ShellFinished { outcome, .. }) => tool_result_text(
                outcome.exit_code,
                outcome.signal,
                outcome.timed_out,
                outcome.interrupted,
                outcome.duration_ms,
                &outcome.output_inline,
            ),
            _ => return,
        };
        let result = fenced(&self.clean(&result), "text");
        self.blocks.push(result);
    }

    /// What agents answered, without the lines that tell the model whose words they are.
    fn report(&mut self, content: &str, agents: &[ReportedAgent]) {
        let Some(answers) = agent_answers(content, agents) else {
            return self.text(content);
        };
        for (agent, (id, words)) in agents.iter().zip(answers) {
            let what = match agent.workflow {
                Some(_) => "Workflow",
                None => "Agent",
            };
            self.blocks.push(format!("**{what} {}**", inline(&id)));
            self.text(words);
        }
    }

    /// The names of what came with a message whose text is `whole`.
    fn came_with(&mut self, content: &[ContentPart], whole: &str) {
        let mut names: Vec<String> = content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Image { name, .. } => {
                    Some(name.clone().unwrap_or_else(|| "an image".to_owned()))
                }
                ContentPart::Document { name, .. } | ContentPart::Audio { name, .. } => {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        names.extend(
            split_mentions(whole)
                .into_iter()
                .flat_map(|(_, files)| files)
                .map(|file| match file.range {
                    Some(range) => format!("{}:{range}", file.path),
                    None => file.path,
                }),
        );
        if names.is_empty() {
            return;
        }
        let names: Vec<String> = names.iter().map(|name| code(&self.clean(name))).collect();
        self.note(&format!("With {}", names.join(", ")));
    }

    /// Whose words follow, which has a heading when it changes.
    fn by(&mut self, speaker: Speaker) {
        if self.speaker.as_ref() == Some(&speaker) {
            return;
        }
        let agent = self
            .meta
            .as_ref()
            .is_some_and(|meta| meta.parent_id.is_some());
        let name = match &speaker {
            Speaker::Asker if agent => "Task".to_owned(),
            Speaker::Asker => "You".to_owned(),
            Speaker::Assistant => "Assistant".to_owned(),
            Speaker::Servo => "Servo".to_owned(),
            Speaker::Agents => "Agents".to_owned(),
            Speaker::Hook(name) => format!("Hook {}", inline(&self.clean(name))),
            Speaker::Outside(from) => format!("From {}", inline(&self.clean(from))),
        };
        self.blocks.push(format!("## {name}"));
        self.speaker = Some(speaker);
    }

    fn text(&mut self, text: &str) {
        let text = contained(&self.clean(text));
        if !text.is_empty() {
            self.blocks.push(text);
        }
    }

    /// Say something that nobody in the conversation did. `said` is Markdown.
    fn note(&mut self, said: &str) {
        self.blocks.push(format!("*{said}*"));
    }

    /// `text` without secrets, without what a terminal would act on, and with `~` for home.
    fn clean(&self, text: &str) -> String {
        let text = self.redactions.sanitize(text);
        let text = display_safe(&text);
        match self.home {
            Some(home) => tilde(&text, home).into_owned(),
            None => text.into_owned(),
        }
    }

    fn finish(mut self, id: &SessionId) -> String {
        for asked in std::mem::take(&mut self.asked) {
            self.by(Speaker::Assistant);
            self.show(&asked);
            self.note("No result was recorded.");
        }
        let title = self.meta.as_ref().and_then(|meta| meta.title.clone());
        let title = title.unwrap_or_else(|| "Untitled session".to_owned());
        let models: Vec<String> = self.models.iter().map(|model| code(model)).collect();
        let model = if models.len() == 1 { "Model" } else { "Models" };
        let head = [
            format!("Session: {}", code(id.as_str())),
            format!("Folder: {}", code(&self.clean(&self.folder))),
            format!("{model}: {}", models.join(", ")),
            format!("Started: {}", minute(&self.started)),
            format!("Last used: {}", minute(&self.ended)),
            format!("Turns: {}", self.turns),
        ];
        let mut page = format!("# {}\n\n", inline(&self.clean(&title)));
        page.extend(head.map(|line| format!("- {line}\n")));
        for block in &self.blocks {
            page.push('\n');
            page.push_str(block);
            page.push('\n');
        }
        page
    }
}

fn text_of(content: &[ContentPart]) -> String {
    joined(content.iter().filter_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    }))
}

/// A time of the log to the minute.
fn minute(at: &str) -> String {
    let at: String = at.chars().take(16).collect();
    format!("{} UTC", at.replacen('T', " ", 1))
}

#[cfg(test)]
mod tests;
