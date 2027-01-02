//! Folding the committed log back into a session.
//!
//! The log is the source of truth: a resumed session, a reconnected frontend,
//! and the next model request are all derived from it rather than from state the
//! harness kept in memory. The rules are the table in
//! `spec/tech/protocols.md`; anything the log does not answer is absent on
//! purpose rather than guessed.

use servo_agent_plugin_sdk::TextBlock;
use std::collections::BTreeMap;

use crate::provider::thinking_rule;
use servo_agent_plugin_sdk::{
    AssistantBlock, CallId, ContentPart, Event, Message, MsgId, ReasoningEcho, ReasoningField,
    SessionSnapshot,
};

pub use servo_agent_plugin_sdk::tool_result_text;
#[allow(unused_imports)]
pub(crate) use servo_agent_plugin_sdk::{neutralised, safe_string, shell_message_text};

/// One message an edit can name, with what it adds to the transcript.
pub(crate) struct Sized {
    pub(crate) id: MsgId,
    /// `user`, `outside`, `developer`, `report`, or `assistant`.
    pub(crate) role: &'static str,
    /// The text the message adds, in bytes, with the reasoning sent back with it and
    /// the results of its tool calls.
    pub(crate) bytes: usize,
    /// How many of them are results of its tool calls.
    pub(crate) output_bytes: usize,
    /// How many of those came from commands that use an MCP server.
    pub(crate) mcp_bytes: usize,
    /// Whether it is an assistant message that called tools.
    pub(crate) tool_calls: bool,
}

/// The length of [`Message::text`] without building it: sizing runs at every tool
/// call, and building the text would copy the whole transcript to count it.
fn text_len(message: &Message) -> usize {
    match message {
        Message::User { content, .. }
        | Message::Outside { content, .. }
        | Message::Tool { content, .. } => content
            .iter()
            .map(|part| match part {
                ContentPart::Text { text } => text.len(),
                _ => 0,
            })
            .sum(),
        Message::Developer { content } | Message::Report { content } => content.len(),
        Message::Assistant { blocks, .. } => blocks
            .iter()
            .map(|block| match block {
                AssistantBlock::Text(TextBlock { text, .. }) => text.len(),
                _ => 0,
            })
            .sum(),
        _ => 0,
    }
}

/// How much of what `message` thought goes back to the model with it, in bytes, on an
/// endpoint of `api` that takes it as `echo`. The encoder decides what goes back, and
/// this says how long that is, so the two change together.
///
/// An API with a thinking rule of its own takes no echo. Its thoughts count as going
/// back even when the rule leaves one out: which ones go is known only once a request
/// is built, and sizing runs at every tool call.
pub(crate) fn echoed_len(message: &Message, api: &str, echo: ReasoningEcho) -> usize {
    let Message::Assistant {
        blocks,
        reasoning_details,
        reasoning_field,
        ..
    } = message
    else {
        return 0;
    };
    let thought = || {
        blocks
            .iter()
            .map(|block| match block {
                AssistantBlock::Reasoning(thought) => thought.text.len(),
                _ => 0,
            })
            .sum()
    };
    if thinking_rule(api).is_some() {
        return match reasoning_field {
            Some(ReasoningField::Native) => thought(),
            _ => 0,
        };
    }
    match echo {
        ReasoningEcho::ReasoningContent | ReasoningEcho::Reasoning => thought(),
        ReasoningEcho::ReasoningDetails => {
            reasoning_details.iter().flatten().map(strings_len).sum()
        }
        ReasoningEcho::None => 0,
        _ if reasoning_field.is_none() => thought(),
        _ => 0,
    }
}

/// The text in `value`, in bytes, without the JSON around it, which no size counts.
fn strings_len(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::String(text) => text.len(),
        serde_json::Value::Array(items) => items.iter().map(strings_len).sum(),
        serde_json::Value::Object(fields) => fields.values().map(strings_len).sum(),
        _ => 0,
    }
}

/// Whether the line in the arguments of a `bash` call runs a command of an MCP server. It is for
/// a size that is an estimate and is asked for after every message, so the line is not read as
/// bash would.
fn uses_mcp(arguments: &str) -> bool {
    if !arguments.contains("mcp-") {
        return false;
    }
    let Ok(arguments) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return false;
    };
    let line = arguments["command"].as_str().unwrap_or_default();
    let commands = line.split(['|', ';', '&', '(', '`', '\n']);
    commands.into_iter().any(|command| {
        let mut words = command.split_whitespace();
        let first = words.find(|word| !word.contains('='));
        first.is_some_and(|name| name.starts_with("mcp-"))
    })
}

/// The messages an edit can name, in transcript order, and what each adds.
///
/// `messages` pairs each message with the id the log addresses it by. A tool result
/// has none, and neither has a message the log does not hold, so neither gets an
/// entry. A tool result is counted into the assistant message that made its call,
/// which is also what an edit of that message removes, and so is the reasoning that
/// goes back with it on an endpoint of `api` that takes it as `echo`.
///
/// This is the one rule for what a message costs: `context` reports it to the model
/// and `/inspect` shows it to a person, and two copies of it would drift.
pub(crate) fn sized<'a>(
    messages: impl IntoIterator<Item = (Option<&'a MsgId>, &'a Message)>,
    api: &str,
    echo: ReasoningEcho,
) -> Vec<Sized> {
    let mut sizes: Vec<Sized> = Vec::new();
    let mut owners: BTreeMap<&CallId, (usize, bool)> = BTreeMap::new();
    for (id, message) in messages {
        if let Message::Tool { tool_call_id, .. } = message {
            if let Some((owner, uses_mcp)) = owners.get(tool_call_id) {
                let bytes = text_len(message);
                sizes[*owner].bytes += bytes;
                sizes[*owner].output_bytes += bytes;
                if *uses_mcp {
                    sizes[*owner].mcp_bytes += bytes;
                }
            }
            continue;
        }
        let Some(id) = id else {
            continue;
        };
        let mut tool_calls = false;
        let (role, bytes) = match message {
            Message::User { .. } => ("user", text_len(message)),
            Message::Outside { .. } => ("outside", text_len(message)),
            Message::Developer { .. } => ("developer", text_len(message)),
            Message::Report { .. } => ("report", text_len(message)),
            Message::Assistant { blocks, .. } => {
                let mut arguments = 0;
                for block in blocks {
                    if let AssistantBlock::ToolCall(call) = block {
                        let owner = (sizes.len(), uses_mcp(&call.arguments_raw));
                        owners.insert(&call.call_id, owner);
                        arguments += call.arguments_raw.len();
                        tool_calls = true;
                    }
                }
                (
                    "assistant",
                    text_len(message) + echoed_len(message, api, echo) + arguments,
                )
            }
            Message::Tool { .. } => continue,
            _ => ("unknown", 0),
        };
        sizes.push(Sized {
            id: id.clone(),
            role,
            bytes,
            output_bytes: 0,
            mcp_bytes: 0,
            tool_calls,
        });
    }
    sizes
}

/// Fold the committed log into a snapshot.
///
/// The rules live in the SDK's [`servo_agent_plugin_sdk::Transcript`], the same
/// reducer a live session and every frontend use; this wrapper only keeps the
/// core's existing signature.
#[must_use]
pub fn fold(events: impl IntoIterator<Item = Event>) -> SessionSnapshot {
    servo_agent_plugin_sdk::Transcript::from_events(events).into_snapshot()
}

#[cfg(test)]
mod tests;
