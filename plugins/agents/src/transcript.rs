//! `agent transcript`: what an agent was told, said, ran, and started, read from its
//! log.

use std::collections::HashSet;

use serde_json::Value;
use servo_agent_sdk::{
    Event, EventPayload, Message, ToolCall, Transcript, display_safe, hook_words,
};

use crate::render::{Redact, one_line};

/// How much of a command, or of its output, is shown without `--full`.
const LINES_MAX: usize = 20;

/// Of those lines, how many come from the end. An output says how it went there.
const LINES_FROM_END: usize = 14;

/// The longest line shown whole without `--full`.
const LINE_CHARS: usize = 300;

/// How much of a transcript to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct View {
    /// Only this many entries from the end.
    pub(crate) tail: Option<usize>,
    /// Shorten nothing, and show what a copied conversation started with.
    pub(crate) full: bool,
}

/// The transcript of agent `id`, whose log holds `events`.
///
/// An entry is a message, a command with its output, or an agent it started or that
/// ended.
pub(crate) fn render(id: &str, events: &[Event], view: View, redact: Redact<'_>) -> String {
    let log = Log::read(id, events, redact);
    let clean = |text: &str| redact(&display_safe(text));
    let brief = |text: &str| {
        let text = clean(text);
        if view.full { text } else { shorten(&text) }
    };

    let entries = log.transcript.entries();
    let mut shown = Vec::new();
    let mut from = 0;
    if log.copied > 0 && !view.full {
        shown.push(format!(
            "[a copy of the conversation it was started from, left out here: {}]",
            entries_of(log.copied)
        ));
        from = log.copied;
    }
    let mut agents = log.agents.iter().peekable();
    // The calls that have no result so far. The last one with an id is the one that a result
    // is for, because an endpoint may use an id again in a later reply.
    let mut waiting: Vec<ToolCall> = Vec::new();
    for (index, entry) in entries.iter().enumerate().skip(from) {
        while let Some((_, line)) = agents.next_if(|(before, _)| *before <= index) {
            shown.push(line.clone());
        }
        let message = &entry.message;
        let who = match message {
            Message::User { .. } => "user",
            Message::Outside { from, .. } => &format!("from {}", clean(from)),
            Message::Developer { .. } => "servo",
            Message::Report { content } => match hook_words(content) {
                Some((name, _)) => &format!("hook {name}"),
                None => "its agents",
            },
            Message::Assistant { .. } => "agent",
            Message::Tool { tool_call_id, .. } => {
                let call = waiting
                    .iter()
                    .rposition(|call| call.call_id == *tool_call_id)
                    .map(|at| command(&waiting.remove(at)))
                    .unwrap_or_default();
                shown.push(format!(
                    "$ {}\n{}",
                    brief(&call),
                    brief(message.text().trim_end())
                ));
                continue;
            }
            _ => continue,
        };
        let text = message.text();
        if !text.trim().is_empty() {
            shown.push(format!("{who}: {}", clean(text.trim())));
        }
        if matches!(message, Message::Assistant { .. }) {
            waiting.extend(message.tool_calls());
        }
    }
    shown.extend(agents.map(|(_, line)| line.clone()));
    shown.extend(
        waiting
            .iter()
            .map(|call| format!("$ {}\n[no result yet]", brief(&command(call)))),
    );

    let skipped = view.tail.map_or(0, |tail| shown.len().saturating_sub(tail));
    let mut out = String::new();
    if skipped > 0 {
        out.push_str(&format!(
            "[left out before this: {}]\n\n",
            entries_of(skipped)
        ));
    }
    let entries: Vec<String> = shown[skipped..].iter().map(|entry| fenced(entry)).collect();
    out.push_str(&entries.join("\n\n"));
    out.push('\n');
    out
}

/// An agent's log, folded.
struct Log {
    transcript: Transcript,
    /// How many of the entries it was started with, as a copy of a conversation.
    copied: usize,
    /// What became of the agents it started, each with the entry it goes before.
    agents: Vec<(usize, String)>,
}

impl Log {
    fn read(id: &str, events: &[Event], redact: Redact<'_>) -> Self {
        let mut log = Self {
            transcript: Transcript::new(),
            copied: 0,
            agents: Vec::new(),
        };
        let mut copied_through = 0;
        let mut known = HashSet::new();
        for event in events {
            if let EventPayload::SessionCreated {
                forked_from: Some(from),
                ..
            } = &event.payload
            {
                copied_through = from.seq;
            }
            log.transcript.apply(&event.payload);
            if event.seq().is_some_and(|seq| seq <= copied_through) {
                log.copied = log.transcript.len();
                continue;
            }
            // Named the way whoever reads this names them: agent 1 of agent 3 is 3.1.
            let line = match &event.payload {
                EventPayload::AgentQueued {
                    id: below,
                    label,
                    spec,
                } => {
                    let verb = if known.insert(below) {
                        "started"
                    } else {
                        "continued"
                    };
                    format!(
                        "[{verb} agent {id}.{below} ({}): {}]",
                        one_line(label, redact),
                        one_line(&spec.task, redact)
                    )
                }
                EventPayload::AgentEnded {
                    id: below, state, ..
                } => format!("[agent {id}.{below} ended: {state}]"),
                _ => continue,
            };
            log.agents.push((log.transcript.len(), line));
        }
        log.transcript.finish();
        log
    }
}

/// `entry` with every line after its first set in, so that no text in it reads as
/// the start of another entry.
fn fenced(entry: &str) -> String {
    entry
        .split('\n')
        .enumerate()
        .map(|(at, line)| match (at, line.is_empty()) {
            (0, _) | (_, true) => line.to_owned(),
            _ => format!("  {line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn entries_of(count: usize) -> String {
    if count == 1 {
        "1 entry".to_owned()
    } else {
        format!("{count} entries")
    }
}

/// The command line of a `bash` call, or its arguments as sent when they hold none.
fn command(call: &ToolCall) -> String {
    serde_json::from_str::<Value>(&call.arguments_raw)
        .ok()
        .and_then(|arguments| arguments.get("command")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| call.arguments_raw.clone())
}

/// `text` with its middle lines, and the ends of long ones, left out.
fn shorten(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let left_out = lines.len().saturating_sub(LINES_MAX);
    if left_out == 0 {
        return lines
            .iter()
            .map(|line| cut(line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let end = lines.len() - LINES_FROM_END;
    let start = end - left_out;
    lines[..start]
        .iter()
        .map(|line| cut(line))
        .chain([format!("[{left_out} lines left out]")])
        .chain(lines[end..].iter().map(|line| cut(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(LINE_CHARS) {
        Some((at, _)) => format!("{}...", &line[..at]),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests;
