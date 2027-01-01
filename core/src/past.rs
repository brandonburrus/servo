//! The sessions of a project in short, for a plugin that learns from them.
//!
//! It reads the logs and changes nothing. What commands, servers, and pages returned is not in
//! the short form, nor what an agent answered or the model thought. What an agent was told is. See
//! `spec/tech/reflection.md`.

use std::collections::HashMap;

use async_trait::async_trait;
use brush_parser::{Token, TokenizerOptions, uncached_tokenize_str};
use servo_agent_plugin_sdk::{
    ApprovalBy, AssistantBlock, CallId, ContentPart, Error, EventPayload, ExecOutcome, Logged,
    ModelRef, PastCommand, PastPart, PastSession, PastSessions, PastTask, PastText, PastWhat,
    PastWords, PermissionDecision, PermissionId, Result, SessionId, visit_committed,
};

use crate::keyed;
use crate::plugins::RedactionBoundary;
use crate::redact::Redactions;
use crate::search::typed_in;
use crate::session::blocking;
use crate::store::{EVENTS_FILE, SessionStore, StoreError};

/// The plugin that `/undo` belongs to, and the kind of the event it leaves.
const UNDO: (&str, &str) = ("checkpoints", "undone");

/// How the commands of MCP servers start.
const MCP: &str = "mcp-";

/// The sessions of the project that the folder `cwd` is in.
pub(crate) struct Past {
    pub(crate) store: SessionStore,
    pub(crate) cwd: String,
    /// The session that asks.
    pub(crate) this: SessionId,
    pub(crate) redaction: RedactionBoundary,
}

#[async_trait]
impl PastSessions for Past {
    async fn list(&self) -> Result<Vec<PastSession>> {
        let (store, cwd, this) = (self.store.clone(), self.cwd.clone(), self.this.clone());
        blocking(move || {
            let listed = store.list_repository(&cwd).map_err(unread)?;
            let own = listed.entries.into_iter().filter_map(|meta| {
                if meta.parent_id.is_some() || meta.depth > 0 {
                    return None;
                }
                let (automation, purpose) = store.begun_by(&meta.id);
                automation.is_none().then_some((meta, purpose))
            });
            let sessions = own.map(|(meta, purpose)| {
                let is_open = matches!(store.holder(&meta.id), Ok(Some(_)));
                let is_this = meta.id == this;
                let model = ModelRef::new(meta.provider, meta.model);
                PastSession::new(meta.id, meta.title, meta.updated_at)
                    .with_started_at(Some(meta.created_at))
                    .with_model(Some(model))
                    .with_is_this(is_this)
                    .with_is_open(is_open)
                    .with_purpose(purpose)
            });
            Ok(sessions.collect())
        })
        .await
    }

    async fn read(&self, id: &SessionId) -> Result<PastText> {
        if !self.list().await?.iter().any(|session| session.id == *id) {
            return Err(Error::Invalid(format!(
                "this project has no session {id} of yours"
            )));
        }
        let (store, id, redaction) = (self.store.clone(), id.clone(), self.redaction.clone());
        blocking(move || {
            let none = std::iter::empty::<&str>();
            let redactions = Redactions::new(none).with_links().with_boundary(&redaction);
            read(&store, &id, &redactions).map_err(unread)
        })
        .await
    }
}

fn unread(error: StoreError) -> Error {
    Error::Other(error.to_string())
}

/// The session `id` of `store` in short, with `redactions` made.
fn read(
    store: &SessionStore,
    id: &SessionId,
    redactions: &Redactions,
) -> std::result::Result<PastText, StoreError> {
    let path = store.dir(id)?.join(EVENTS_FILE);
    let mut reader = Reader {
        redactions,
        read: PastText::default(),
        running: HashMap::new(),
        asked: HashMap::new(),
        agents: HashMap::new(),
    };
    let visited = visit_committed(&path, |_, line| {
        if let Logged::Known(event) = Logged::parse_line(line)? {
            let seq = event.seq().unwrap_or(reader.read.until);
            reader.read.until = seq;
            reader.add(seq, event.payload);
        }
        Ok::<_, serde_json::Error>(())
    });
    visited.map_err(|error| StoreError::of_log(&path, error, |damage| damage.to_string()))?;
    let Reader {
        mut read, agents, ..
    } = reader;
    for (at, child) in agents.into_values() {
        if let (Some(child), Some(part)) = (child, read.parts.get_mut(at))
            && let PastWhat::Agent(task) = &mut part.what
        {
            task.requests = requests(store, &child);
        }
    }
    Ok(read)
}

/// How many requests the session `id` made. 0 when its log is gone.
fn requests(store: &SessionStore, id: &SessionId) -> u64 {
    let Ok(folder) = store.dir(id) else {
        return 0;
    };
    let mut count = 0;
    let _ = visit_committed(&folder.join(EVENTS_FILE), |_, line| {
        if let Logged::Known(event) = Logged::parse_line(line)?
            && matches!(event.payload, EventPayload::ModelResponse { .. })
        {
            count += 1;
        }
        Ok::<_, serde_json::Error>(())
    });
    count
}

struct Reader<'a> {
    redactions: &'a Redactions,
    read: PastText,
    /// The commands of the model that have not ended, by the call.
    running: HashMap<CallId, String>,
    /// The lines that wait for a yes or a no.
    asked: HashMap<PermissionId, String>,
    /// The part of the last task of each agent, and its session once that is known.
    agents: HashMap<String, (usize, Option<SessionId>)>,
}

impl Reader<'_> {
    fn add(&mut self, seq: u64, payload: EventPayload) {
        let what = match payload {
            EventPayload::UserMessage {
                content,
                typed,
                drafted,
                keyed,
                ..
            } => {
                // The draft of a handoff is the model's, and they added no word to it.
                if drafted && typed.as_ref().is_none_or(|typed| typed.trim().is_empty()) {
                    return;
                }
                let texts = content.iter().filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                });
                let text = typed.unwrap_or_else(|| {
                    let whole = texts.collect::<Vec<_>>().join("\n");
                    // Of a message from before `keyed` nothing is proved, and its files are
                    // somebody else's words.
                    match keyed.is_empty() {
                        true => typed_in(&whole),
                        false => whole,
                    }
                });
                PastWhat::Owner(self.words(&text, &keyed))
            }
            EventPayload::ModelResponse { blocks, .. } => {
                let texts = blocks.iter().filter_map(|block| match block {
                    AssistantBlock::Text(said) => Some(said.text.trim()),
                    _ => None,
                });
                let texts: Vec<&str> = texts.filter(|text| !text.is_empty()).collect();
                if texts.is_empty() {
                    return;
                }
                PastWhat::Model(self.redactions.sanitize(&texts.join("\n\n")))
            }
            EventPayload::ToolStarted {
                call_id, command, ..
            } => {
                self.running.insert(call_id, command);
                return;
            }
            EventPayload::ToolFinished {
                call_id, outcome, ..
            } => {
                let Some(line) = self.running.remove(&call_id) else {
                    return;
                };
                let Some(command) = self.command(&line, &outcome) else {
                    return;
                };
                PastWhat::Command(command)
            }
            EventPayload::ShellFinished {
                command, outcome, ..
            } => {
                let Some(command) = self.command(&command, &outcome) else {
                    return;
                };
                PastWhat::Command(command.with_by_owner(true))
            }
            // A step of a workflow was told by the workflow.
            EventPayload::AgentQueued { id, spec, .. } if spec.step.is_none() => {
                self.agents.insert(id, (self.read.parts.len(), None));
                let definition = spec.definition.map(|definition| definition.name);
                let task = PastTask::new(self.redactions.sanitize(&spec.task));
                PastWhat::Agent(
                    task.with_definition(definition)
                        .with_read_only(spec.read_only),
                )
            }
            EventPayload::AgentEnded { id, child_id, .. } => {
                if let Some((_, child)) = self.agents.get_mut(&id) {
                    *child = child_id;
                }
                return;
            }
            // One of an agent is about its work and not about this session's.
            EventPayload::PermissionRequested {
                permission_id,
                line,
                agent: None,
                ..
            } => {
                self.asked.insert(permission_id, line);
                return;
            }
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                reason,
                keyed,
            } => {
                let line = self.asked.remove(&permission_id);
                let no = answer == PermissionDecision::Deny && by == ApprovalBy::User;
                let Some(line) = line.filter(|_| no).and_then(|line| plain(&line)) else {
                    return;
                };
                PastWhat::Refused {
                    line: self.redactions.sanitize(&line),
                    reason: reason.map(|reason| self.words(&reason, &keyed)),
                }
            }
            EventPayload::PluginEvent { plugin, kind, data } if (&*plugin, &*kind) == UNDO => {
                let files = data["files"].as_array().into_iter().flatten();
                let files = files.filter_map(|file| file.as_str());
                PastWhat::Undone {
                    files: files.map(|file| self.redactions.sanitize(file)).collect(),
                }
            }
            _ => return,
        };
        self.read.parts.push(PastPart::new(seq, what));
    }

    fn words(&self, text: &str, by_hand: &[std::ops::Range<usize>]) -> PastWords {
        let clean = self.redactions.sanitize(text);
        let by_hand = keyed::moved(text, &clean, by_hand);
        PastWords::new(clean, by_hand)
    }

    fn command(&self, line: &str, outcome: &ExecOutcome) -> Option<PastCommand> {
        let cut_off = outcome.interrupted || outcome.job.is_some();
        let passed = outcome
            .exit_code
            .map(|code| code == 0 && !outcome.timed_out);
        let (plain, given) = apart(line)?;
        let is_mcp = plain.split_whitespace().any(|word| word.starts_with(MCP));
        let given = given.filter(|_| is_mcp);
        let line = self.redactions.sanitize(&plain);
        let command = PastCommand::new(line, passed.filter(|_| !cut_off));
        Some(command.with_given(given.map(|given| self.redactions.sanitize(&given))))
    }
}

/// `line` without its comments and the text it gives a command on standard input. `None` when
/// it cannot be read as one, since those two could not be told from the rest.
pub(crate) fn plain(line: &str) -> Option<String> {
    apart(line).map(|(plain, _)| plain)
}

/// [`plain`], and the text that was left out of it because it is given on standard input.
fn apart(line: &str) -> Option<(String, Option<String>)> {
    let mut texts: Vec<String> = Vec::new();
    let mut tokens = uncached_tokenize_str(line, &TokenizerOptions::default())
        .ok()?
        .into_iter()
        .peekable();
    let mut plain = String::with_capacity(line.len());
    let mut end = None;
    // The spans of what follows on the line of such a text are not those in `line`.
    let mut moved = false;
    while let Some(token) = tokens.next() {
        let (text, span) = match &token {
            Token::Operator(text, span) => (text, span),
            // What runs inside a word can have both of its own, and is not read apart.
            Token::Word(text, _) if runs_unread(text) => return None,
            Token::Word(text, span) => (text, span),
        };
        let breaks = matches!(&token, Token::Operator(text, _) if text == "\n");
        if breaks {
            moved = false;
            if !plain.is_empty() && !plain.ends_with('\n') {
                plain.push('\n');
            }
        } else {
            let apart = moved || end.is_some_and(|end| end != span.start.byte_offset);
            if apart && !plain.ends_with('\n') {
                plain.push(' ');
            }
            plain.push_str(text);
        }
        end = Some(span.end.byte_offset);
        let Token::Operator(operator, _) = &token else {
            continue;
        };
        match operator.as_str() {
            "<<" | "<<-" => {
                let tag = tokens.next()?;
                plain.push_str(tag.to_str());
                // Its text and the line that ends it.
                let (text, last) = (tokens.next()?, tokens.next()?);
                texts.push(text.to_str().to_owned());
                end = Some(last.location().end.byte_offset);
                moved = true;
            }
            "<<<" => {
                let given = tokens.next()?;
                texts.push(given.to_str().to_owned());
                plain.push_str(" \u{2026}");
                end = Some(given.location().end.byte_offset);
            }
            _ => {}
        }
    }
    let plain = plain.trim();
    let given = (!texts.is_empty()).then(|| texts.join("\n"));
    (!plain.is_empty()).then(|| (plain.to_owned(), given))
}

/// Whether the word `text` runs commands that have a comment or give text on standard input.
fn runs_unread(text: &str) -> bool {
    let runs = ["$(", "`", "<(", ">("]
        .iter()
        .any(|open| text.contains(open));
    runs && (text.contains('#') || text.contains("<<"))
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)] // One range of what was typed is meant.
mod tests;
