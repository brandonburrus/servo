//! `servo session inspect`: the prompt as the model reads it, a stored request
//! as the model received it, and a stored response as it was recorded.
//!
//! Sizes are reported per contribution and for the tool schema separately,
//! because the schema is not in the prompt's budget: it travels beside the
//! prompt on every request, and it is the largest single thing a session sends.

use servo_agent_sdk::json::sorted;
use std::fmt::Write as _;
use std::io::IsTerminal as _;

use servo_agent_core::{
    BASE_PROMPT_MAX_TOKENS, IndexEntry, Prompt, Replay, ReplayError, ResponseError, SessionStore,
    StoredReply, estimate_tokens, replay, response as read_response,
};
use servo_agent_sdk::palette::Role;
use servo_agent_sdk::{PromptSection, SessionId, ToolDefinition};

use crate::args::Fail;
use crate::out::Out;
use crate::sessions;
use crate::style::Ink;
use crate::table::{printable, printable_bidi, printable_json, printable_lines};

/// The cells the report is laid across when stdout is not a terminal.
const WIDTH: usize = 80;

/// What `--json` prints. Stable from M0: the evals and `task verify` read it.
pub(crate) fn report(
    prompt: &Prompt,
    tools: &[ToolDefinition],
    commands: &[IndexEntry],
) -> serde_json::Value {
    let contributions: Vec<serde_json::Value> = prompt
        .sizes()
        .iter()
        .map(|size| {
            serde_json::json!({
                "id": size.id,
                "bytes": size.bytes,
                "tokens": size.tokens,
            })
        })
        .collect();
    let tools_json: Vec<serde_json::Value> = tools
        .iter()
        .map(|tool| {
            let bytes = serde_json::to_vec(tool).map(|json| json.len()).unwrap_or(0);
            serde_json::json!({
                "name": tool.function.name,
                "bytes": bytes,
                "tokens": estimate_tokens(bytes),
            })
        })
        .collect();
    let commands_json: Vec<serde_json::Value> = commands
        .iter()
        .map(|entry| {
            serde_json::json!({
                "name": entry.name,
                "summary": entry.summary,
            })
        })
        .collect();
    serde_json::json!({
        "schema_version": 1,
        "system_prompt_warn_limit": prompt.system_prompt_warn_limit(),
        "base_budget_tokens": BASE_PROMPT_MAX_TOKENS,
        "base_tokens": prompt.base_tokens(),
        "total_tokens": prompt.total_tokens(),
        "over_system_prompt_warn_limit": prompt.over_system_prompt_warn_limit(),
        "contributions": contributions,
        "commands": commands_json,
        "tools": tools_json,
        "prompt": prompt.text(),
        "sections": prompt.sections(),
        "tool_schema": tools,
    })
}

/// The same report for a person: the prompt between two lines, each contribution's
/// block named at the right of `width` cells, then what each piece cost.
pub(crate) fn human(prompt: &Prompt, tools: &[ToolDefinition], width: usize, ink: &Ink) -> String {
    let rule = ink.paint(Role::Faint, &"─".repeat(width));
    let mut out = format!("{rule}\n");
    for (id, piece) in pieces(prompt.text(), prompt.sections()) {
        let piece = printable_bidi(piece);
        match id {
            Some(id) => named(&mut out, &piece, &format!("[{id}]"), width, ink),
            None => out.push_str(&piece),
        }
        out.push('\n');
    }
    let _ = writeln!(out, "{rule}");

    out.push_str("\ntools:\n");
    for tool in tools {
        let bytes = serde_json::to_vec(tool).map(|json| json.len()).unwrap_or(0);
        let _ = writeln!(
            out,
            "  {:<12} {:>6} B {:>6} tok",
            tool.function.name,
            bytes,
            estimate_tokens(bytes)
        );
    }

    out.push_str("\ncontributions:\n");
    for size in prompt.sizes() {
        let _ = writeln!(
            out,
            "  {:<12} {:>6} B {:>6} tok",
            size.id, size.bytes, size.tokens
        );
    }
    let _ = writeln!(
        out,
        "\nprompt total: {} tok (base budget {}, system_prompt_warn_limit {})",
        prompt.total_tokens(),
        BASE_PROMPT_MAX_TOKENS,
        prompt.system_prompt_warn_limit()
    );
    if let Some(warning) = prompt.budget_warning() {
        let _ = writeln!(out, "warning: {warning}");
    }
    out
}

/// The cells to lay the report across: the terminal's, or [`WIDTH`] when stdout is
/// a pipe or a file.
pub(crate) fn width() -> usize {
    let size = std::io::stdout()
        .is_terminal()
        .then(crate::doctor::terminal_size)
        .flatten();
    size.map_or(WIDTH, |(columns, _)| usize::from(columns))
}

/// `text` cut before each of `sections`, each piece with the id of its section:
/// one under the other they are the lines of `text` again. Sections that do not
/// each begin a line of it, in order, name nothing. The terminal surface has its
/// own copy, because it depends on the SDK alone.
fn pieces<'a>(text: &'a str, sections: &'a [PromptSection]) -> Vec<(Option<&'a str>, &'a str)> {
    let whole = vec![(None, text)];
    let mut pieces = Vec::with_capacity(sections.len() + 1);
    let (mut from, mut id) = (0, None);
    for section in sections {
        if section.start > from || id.is_some() {
            let before = text.get(from..section.start);
            let Some(before) = before.and_then(|piece| piece.strip_suffix('\n')) else {
                return whole;
            };
            pieces.push((id, before));
        }
        (from, id) = (section.start, Some(section.id.as_str()));
    }
    let Some(rest) = text.get(from..) else {
        return whole;
    };
    pieces.push((id, rest));
    pieces
}

/// Write `piece` with `name` at the right of its first line, or on a line of its
/// own above it where that line leaves no room, so no word of the prompt moves.
///
/// Cells are counted as characters, as the tables here are: a first line of wide
/// characters or tabs can push its name onto the next terminal line.
fn named(out: &mut String, piece: &str, name: &str, width: usize, ink: &Ink) {
    let (first, rest) = match piece.split_once('\n') {
        Some((first, rest)) => (first, Some(rest)),
        None => (piece, None),
    };
    let used = first.chars().count();
    let taken = name.chars().count();
    let label = ink.paint(Role::Dim, name);
    if used + 2 + taken <= width {
        let _ = write!(out, "{first}{}{label}", " ".repeat(width - used - taken));
        if let Some(rest) = rest {
            let _ = write!(out, "\n{rest}");
        }
    } else {
        let _ = write!(
            out,
            "{}{label}\n{piece}",
            " ".repeat(width.saturating_sub(taken))
        );
    }
}

/// Re-encode the stored request at `seq` and print the body it was sent as.
///
/// The body only reaches stdout once its bytes have been checked against the
/// fingerprint the log recorded: a refusal exits 2 naming which check failed and
/// prints no body at all. The session is read without its writer lock, so a
/// request another process is running right now is still one a person can look at.
pub(crate) fn request(session: &str, seq: u64) -> Result<u8, Fail> {
    let (store, _cwd) = sessions::store()?;
    let id = store.resolve(session).map_err(sessions::fail)?;
    let replayed = replay_of(&store, &id, seq)?;
    let mut out = Out::stdout();
    out.text(human_request(&replayed))?;
    Ok(0)
}

/// The replay, with the store's and the record's refusals shaped the way every
/// other error is: what failed, then what to do about it.
///
/// Both lines are escaped: a refusal names values out of the record — a model, an
/// `api`, a blob reference, a session id — and those are the person's to have
/// written, so a control character in one must reach the terminal spelled, not
/// acting on it. The code and the hint are fixed text; escaping them is a no-op.
fn replay_of(store: &SessionStore, id: &SessionId, seq: u64) -> Result<Replay, Fail> {
    replay(store, id, seq).map_err(|error| {
        let hint = match &error {
            ReplayError::Store(cause) => sessions::hint(cause),
            _ => error.hint(),
        };
        Fail::new(printable(&error.to_string()), printable(hint))
    })
}

/// The request for a person: the wire body, then what says it is the right one.
///
/// The body is printed verbatim rather than pretty-printed, so what a reader
/// copies out is the bytes that were hashed; the hashes follow it with the
/// record's and the recomputation's side by side, because their agreeing is the
/// only thing that makes the body the request that was sent.
///
/// Everything after the body comes out of the record — a provider, a model id, an
/// `api`, a turn or request id — so each of those is escaped before it is printed:
/// a newline in a model id would otherwise forge a report line, and an escape
/// sequence would be the terminal's to obey rather than the reader's to read. The
/// body is not: it is the verified bytes, and re-spelling them would be lying
/// about what was sent.
pub(crate) fn human_request(replayed: &Replay) -> String {
    let mut out = replayed.body_text();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let _ = writeln!(
        out,
        "\nrequest:   seq {} (turn {}, {}, attempt {})",
        replayed.seq,
        printable(replayed.turn_id.as_str()),
        printable(replayed.req_id.as_str()),
        replayed.attempt
    );
    let _ = writeln!(
        out,
        "sent by:   provider {}  model {}  api {} v{}",
        printable(&replayed.provider),
        printable(&replayed.model),
        printable(&replayed.api),
        replayed.encoder_version
    );
    let _ = writeln!(
        out,
        "messages:  {}  prompt {}",
        replayed.messages,
        printable(replayed.system_prompt_sha256.as_str())
    );
    let _ = writeln!(
        out,
        "recorded:  sha256:{}  {} B",
        printable(replayed.recorded_sha256.as_str()),
        replayed.recorded_len
    );
    let _ = writeln!(
        out,
        "replayed:  sha256:{}  {} B",
        printable(replayed.recomputed_sha256.as_str()),
        replayed.recomputed_len
    );
    let _ = writeln!(
        out,
        "verified:  {}",
        if replayed.verified() {
            "the replayed bytes match the record"
        } else {
            "the replayed bytes do NOT match the record"
        }
    );
    out
}

/// Read the stored response at `seq` and print what was recorded and verified.
///
/// The stored bytes are the parsed reply, not provider wire bytes. Nothing is
/// printed until the blob's hash and every field checked against the event pass.
pub(crate) fn response(session: &str, seq: u64, json: bool) -> Result<u8, Fail> {
    let (store, _cwd) = sessions::store()?;
    let id = store.resolve(session).map_err(sessions::fail)?;
    let reply = read_response(&store, &id, seq).map_err(response_fail)?;
    let mut out = Out::stdout();
    if json {
        let report = sorted(response_report(id.as_str(), &reply));
        match serde_json::to_string_pretty(&report) {
            Ok(text) => out.line(printable_json(text))?,
            Err(error) => {
                return Err(Fail::new(
                    format!("the response report could not be serialized: {error}"),
                    "this is a bug in servo",
                ));
            }
        }
    } else {
        out.text(human_response(&reply))?;
    }
    Ok(0)
}

fn response_fail(error: ResponseError) -> Fail {
    let hint = match &error {
        ResponseError::Store(cause) => sessions::hint(cause),
        _ => error.hint(),
    };
    Fail::new(printable(&error.to_string()), printable(hint))
}

/// The stable `--json` report for a verified response.
pub(crate) fn response_report(session: &str, reply: &StoredReply) -> serde_json::Value {
    let tool_calls: Vec<serde_json::Value> = reply
        .tool_calls
        .iter()
        .map(|call| {
            serde_json::json!({
                "call_id": call.call_id.as_str(),
                "name": call.name,
                "arguments_raw": call.arguments_raw,
            })
        })
        .collect();
    let blocks: Vec<serde_json::Value> = reply
        .blocks
        .iter()
        .map(|block| serde_json::to_value(block).unwrap_or(serde_json::Value::Null))
        .collect();
    serde_json::json!({
        "session": session,
        "seq": reply.seq,
        "req_id": reply.req_id.as_str(),
        "msg_id": reply.msg_id.as_str(),
        "fidelity": "parsed_reply",
        "raw_wire_bytes": false,
        "blob": {
            "ref": reply.blob.as_str(),
            "bytes": reply.blob_len,
            "verified": true,
        },
        "response": {
            "blocks": blocks,
            "text": reply.text,
            "reasoning": reply.reasoning,
            "thought_ms": reply.thought_ms,
            "tool_calls": tool_calls,
            "finish_reason": reply.finish_reason.as_str(),
            "usage": {
                "input_tokens": reply.usage.input_tokens,
                "output_tokens": reply.usage.output_tokens,
                "reasoning_tokens": reply.usage.reasoning_tokens,
                "cached_tokens": reply.usage.cached_tokens,
                "cache_write_tokens": reply.usage.cache_write_tokens,
            },
            "latency_ms": reply.latency_ms,
            "interrupted": reply.interrupted,
        },
    })
}

/// The response for a person: what it said, then the accounting that verified it.
///
/// Reply content is prose, so its line breaks stay; every other control
/// character from the stored reply is spelled rather than obeyed, and the
/// accounting fields are escaped whole so a record value cannot forge a line.
pub(crate) fn human_response(reply: &StoredReply) -> String {
    let mut out = String::new();
    out.push_str(&printable_lines(&reply.text));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if let Some(reasoning) = &reply.reasoning {
        out.push_str("\nreasoning:\n");
        out.push_str(&printable_lines(reasoning));
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    if !reply.tool_calls.is_empty() {
        out.push_str("\ntool calls:\n");
        for call in &reply.tool_calls {
            let _ = writeln!(
                out,
                "  {}  {}  {}",
                printable(call.call_id.as_str()),
                printable(&call.name),
                printable(&call.arguments_raw)
            );
        }
    }
    out.push('\n');
    let _ = writeln!(
        out,
        "response:  seq {} (req {}, msg {})",
        reply.seq,
        printable(reply.req_id.as_str()),
        printable(reply.msg_id.as_str())
    );
    let _ = writeln!(
        out,
        "fidelity:  parsed reply (provider wire bytes are not stored)"
    );
    let _ = writeln!(
        out,
        "blob:      {}  {} B  verified",
        printable(reply.blob.as_str()),
        reply.blob_len
    );
    let _ = writeln!(
        out,
        "finish:    {} ({})",
        printable(reply.finish_reason.as_str()),
        if reply.interrupted {
            "interrupted"
        } else {
            "not interrupted"
        }
    );
    let thought = reply
        .thought_ms
        .map_or_else(|| "-".to_owned(), |ms| format!("{ms} ms"));
    let _ = writeln!(
        out,
        "timing:    latency {} ms  thought {thought}",
        reply.latency_ms
    );
    let count = |tokens: Option<u64>| tokens.map_or_else(|| "-".to_owned(), |n| n.to_string());
    let _ = writeln!(
        out,
        "usage:     input {}  output {}  reasoning {}  cached {}  cache written {}",
        reply.usage.input_tokens,
        reply.usage.output_tokens,
        count(reply.usage.reasoning_tokens),
        count(reply.usage.cached_tokens),
        count(reply.usage.cache_write_tokens),
    );
    out
}

#[cfg(test)]
mod tests;
