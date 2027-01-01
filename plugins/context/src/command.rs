//! The `context` command: report how full the context is, and edit what the model
//! is shown of it.

use std::fmt::Write as _;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Command, CommandEffect, CommandIo, CommandSpec, ContextEdit, ContextInfo, ContextOp,
    Invocation, MsgId, Result, pinned_ids, removed_ids,
};
use tokio::io::AsyncWriteExt;

const SUMMARY: &str = "Manage your context window: list messages, then drop, summarize, or \
     pin them. Use it when a finished step leaves long output you no longer need, several messages \
     at once, and always when a `[context N%]` line says the window is filling up.";

const HELP: &str = "usage: context [usage]
       context drop <id>...
       context summarize <id>... --text <summary>
       context pin <id>...
       context unpin <id>...

Run `context <subcommand> --help` for one of them.

context manages your context window: the conversation sent to you with every request,
made up of the user's messages, your replies, and your command results. The window is
the most the model can read at once, counted in tokens. When the window is half full, a
tool result ends with a meter line such as `[context 60%]`: the percent of the window the
last request used. The meter appears the first time the window reaches 50% and again at
each 10% step above that, and stays quiet in between and while the window size is
unknown. As the meter rises, trim what you no longer need. From 85% the meter becomes a
warning that names this command.

usage      show the tokens the last request used, the window, every message by id
           with its size, and the edits so far with their summaries. Bare
           `context` does the same.
drop       leave messages out of what you are sent, for example a long test log
           you have already read.
summarize  replace messages with one summary you write. --text is required. Keep
           what you still need: file paths, decisions, and what failed.
pin        protect messages from a later drop or summarize, for example the user's
           task and any instruction that must stay in front of you.
unpin      withdraw a pin.

An id is one `context usage` lists. A tool result is edited with the message that
made its call. Nothing is deleted: the session log keeps every message, and an edit
only changes what you are sent from the next request on. With some models, dropping or
summarizing a message also leaves out your earlier thinking that came after it.";

const USAGE_HELP: &str = "usage: context usage

Show the tokens the last request used, the window, every message by id with its size, and
the edits so far with their summaries. Bare `context` does the same.";

const DROP_HELP: &str = "usage: context drop <id>...

Leave messages out of what you are sent from the next request on, for example a long test
log you have already read. An id is one `context usage` lists. A tool result is dropped
with the message that made its call, and a pinned message is refused. The session log
keeps every message.";

const SUMMARIZE_HELP: &str = "usage: context summarize <id>... --text <summary>

Replace messages with one summary you write, from the next request on. An id is one
`context usage` lists. A tool result is replaced with the message that made its call, and
a pinned message is refused. The session log keeps every message.

Options:
  --text <summary>  what you are sent in their place; required. Keep what you still need:
                    file paths, decisions, and what failed.";

const PIN_HELP: &str = "usage: context pin <id>...

Protect messages from a later drop or summarize, for example the user's task and any
instruction that must stay in front of you. An id is one `context usage` lists.
`context unpin` withdraws a pin.";

const UNPIN_HELP: &str = "usage: context unpin <id>...

Withdraw the pin of messages, so that they can be dropped or summarized again. An id is one
`context usage` lists.";

/// The `context` command.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ContextCommand;

#[async_trait]
impl Command for ContextCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("context", SUMMARY, HELP)
            .with_subcommand("usage", USAGE_HELP)
            .with_subcommand("drop", DROP_HELP)
            .with_subcommand("summarize", SUMMARIZE_HELP)
            .with_subcommand("pin", PIN_HELP)
            .with_subcommand("unpin", UNPIN_HELP)
    }

    /// Every verb reads or edits what this session's model is shown, and one it
    /// does not have prints the usage.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    // An edit goes to the session's log, never to the project.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                say(io.stderr(), &format!("context: {problem}\n{USAGE}\n")).await;
                return Ok(2);
            }
        };
        let Some(session) = invocation.session else {
            say(io.stderr(), "context: no session is hosting this command\n").await;
            return Ok(1);
        };
        let held = match session.context().await {
            Ok(held) => held,
            Err(error) => {
                say(io.stderr(), &format!("context: {error}\n")).await;
                return Ok(1);
            }
        };
        let edit = match request {
            Request::Usage => {
                say(io.stdout(), &usage(&held)).await;
                return Ok(0);
            }
            Request::Edit(edit) => edit,
        };
        if matches!(edit.op, ContextOp::Drop | ContextOp::Summarize) {
            let pinned = pinned_ids(&held.edits);
            if let Some(id) = edit.msg_ids.iter().find(|id| pinned.contains(id)) {
                say(
                    io.stderr(),
                    &format!("context: {id} is pinned; unpin it first with context unpin {id}\n"),
                )
                .await;
                return Ok(1);
            }
        }
        // Some endpoints refuse a conversation that opens with the model's own words, and
        // a dropped message cannot be taken back.
        if edit.op == ContextOp::Drop
            && let Some(first) = held.entries.first()
            && first.role == "user"
            && edit.msg_ids.contains(&first.id)
        {
            let id = &first.id;
            say(
                io.stderr(),
                &format!(
                    "context: {id} opens the conversation and cannot be dropped; replace it \
                     with context summarize {id} --text <summary>\n"
                ),
            )
            .await;
            return Ok(1);
        }
        let done = confirmation(&edit, &held);
        if let Err(error) = session.edit_context(edit).await {
            say(io.stderr(), &format!("context: {error}\n")).await;
            return Ok(1);
        }
        say(io.stdout(), &done).await;
        Ok(0)
    }
}

const USAGE: &str = "usage: context [usage] | drop <id>... | summarize <id>... --text <summary> \
     | pin <id>... | unpin <id>...";

enum Request {
    Usage,
    Edit(ContextEdit),
}

/// Read the arguments into what to do, or say what is wrong with them.
fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let Some((verb, rest)) = argv.split_first() else {
        return Ok(Request::Usage);
    };
    if verb == "usage" {
        return if rest.is_empty() {
            Ok(Request::Usage)
        } else {
            Err("usage takes no arguments".to_owned())
        };
    }
    let wants_text = verb == "summarize";
    if !matches!(verb.as_str(), "drop" | "summarize" | "pin" | "unpin") {
        return Err(format!("{verb} is not a subcommand"));
    }
    let (ids, text) = ids_and_text(rest, wants_text)?;
    if ids.is_empty() {
        return Err(format!("{verb} needs at least one message id"));
    }
    Ok(Request::Edit(match verb.as_str() {
        "drop" => ContextEdit::drop_messages(ids),
        "pin" => ContextEdit::pin(ids),
        "unpin" => ContextEdit::unpin(ids),
        _ => ContextEdit::summarize(ids, text.ok_or("summarize needs --text <summary>")?),
    }))
}

/// The message ids among `args`, and the `--text` value when the verb takes one.
fn ids_and_text(
    args: &[String],
    wants_text: bool,
) -> std::result::Result<(Vec<MsgId>, Option<String>), String> {
    let mut ids = Vec::new();
    let mut text = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if wants_text && arg == "--text" {
            text = Some(
                args.next()
                    .ok_or("--text needs the summary as its value")?
                    .clone(),
            );
        } else if let Some(value) = arg.strip_prefix("--text=").filter(|_| wants_text) {
            text = Some(value.to_owned());
        } else if arg.starts_with('-') {
            return Err(format!("{arg} is not an option here"));
        } else {
            ids.push(MsgId::from(arg.as_str()));
        }
    }
    Ok((ids, text))
}

fn ids_line(ids: &[MsgId]) -> String {
    ids.iter().map(MsgId::as_str).collect::<Vec<_>>().join(" ")
}

fn confirmation(edit: &ContextEdit, held: &ContextInfo) -> String {
    let ids = ids_line(&edit.msg_ids);
    let mut done = match edit.op {
        ContextOp::Drop => {
            format!("dropped {ids}: you are no longer sent them; the log keeps them\n")
        }
        ContextOp::Summarize => {
            format!("summarized {ids} into one summary that you are sent in their place\n")
        }
        ContextOp::Pin => format!("pinned {ids}\n"),
        ContextOp::Unpin => format!("unpinned {ids}\n"),
        _ => format!("updated {ids}\n"),
    };
    // Dropping or summarizing rewrites everything the provider cached from the
    // first message it touches, so the earliest of them in transcript order is
    // where the next request starts paying again. A pin changes nothing sent.
    if held.prompt_cache
        && matches!(edit.op, ContextOp::Drop | ContextOp::Summarize)
        && let Some(first) = held
            .entries
            .iter()
            .find(|entry| edit.msg_ids.contains(&entry.id))
    {
        done.push_str(&format!(
            "the provider's prompt cache is invalidated from {} on, so the next request is \
             a cache miss from there\n",
            first.id
        ));
    }
    done
}

/// What `usage` says when the endpoint's last answer was a refusal for length.
const REFUSED_FOR_LENGTH: &str = "refused: the endpoint took the last request as too long for the \
     model; make room with context drop or context summarize\n";

/// How full the context is, and every message an edit can name.
fn usage(held: &ContextInfo) -> String {
    let from = held
        .limit_source
        .as_deref()
        .map(|source| format!(" from {source}"))
        .unwrap_or_default();
    let mut report = match (held.last_input_tokens, held.limit) {
        (Some(used), Some(limit)) => {
            format!(
                "context: {used} of {limit} tokens ({}%){}\n",
                used * 100 / limit,
                if from.is_empty() {
                    String::new()
                } else {
                    format!(", window{from}")
                }
            )
        }
        (Some(used), None) => format!(
            "context: {used} tokens (the model's window is not set: write \
             providers.<name>.models.<id>.context_window)\n"
        ),
        (None, Some(limit)) => {
            format!("context: window {limit} tokens{from}; no reply has reported its usage yet\n")
        }
        (None, None) => "context: usage unknown: no reply has reported it and the model's \
             window is not set\n"
            .to_owned(),
    };
    // The percentage above is the last request that was taken. The one the
    // endpoint refused reported nothing, so this line is the only place that says
    // why a window that reads as not full is in fact too small for what is held.
    if held.rejected_for_length {
        report.push_str(REFUSED_FOR_LENGTH);
    }
    if held.entries.is_empty() {
        report.push_str("messages: none\n");
        return report;
    }
    let pinned = pinned_ids(&held.edits);
    let removed = removed_ids(&held.edits);
    report.push_str("messages:\n");
    for entry in &held.entries {
        // A pin protects against later edits and restores nothing, so a message can
        // be both: the row says what is true of it, not whichever is checked first.
        let mut flags = Vec::new();
        if pinned.contains(&entry.id) {
            flags.push("pinned");
        }
        if removed.contains(&entry.id) {
            flags.push("out of view");
        }
        let flag = if flags.is_empty() {
            String::new()
        } else {
            format!("  {}", flags.join(", "))
        };
        let _ = writeln!(
            report,
            "  {}  {:<9}  {} bytes{flag}",
            entry.id, entry.role, entry.bytes
        );
    }
    report.push_str(&edits_report(&held.edits));
    report
}

/// The most edits listed; older ones are counted.
const EDITS_SHOWN: usize = 20;
/// The most ids named on one edit's line.
const IDS_SHOWN: usize = 8;
/// The most characters of one summary shown.
const SUMMARY_SHOWN: usize = 600;

/// The committed edits, newest last, with the text of each summary: after a
/// compaction this is where the summary that replaced the older messages is read.
fn edits_report(edits: &[ContextEdit]) -> String {
    if edits.is_empty() {
        return String::new();
    }
    let mut report = String::from("edits:\n");
    let hidden = edits.len().saturating_sub(EDITS_SHOWN);
    if hidden > 0 {
        let _ = writeln!(report, "  ({hidden} earlier edits not shown)");
    }
    for (index, edit) in edits.iter().enumerate().skip(hidden) {
        let ids = edit
            .msg_ids
            .iter()
            .take(IDS_SHOWN)
            .map(MsgId::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let more = edit.msg_ids.len().saturating_sub(IDS_SHOWN);
        let more = if more > 0 {
            format!(" (+{more} more)")
        } else {
            String::new()
        };
        let _ = writeln!(report, "  {}. {} {ids}{more}", index + 1, edit.op.as_str());
        if let Some(text) = &edit.text {
            let shown: String = text.chars().take(SUMMARY_SHOWN).collect();
            for line in shown.lines() {
                let _ = writeln!(report, "     {line}");
            }
            let cut = text.chars().count().saturating_sub(SUMMARY_SHOWN);
            if cut > 0 {
                let _ = writeln!(report, "     [... {cut} more characters]");
            }
        }
    }
    report
}

/// A command that cannot reach its caller has nothing left to do about it, so the
/// write's own failure is not a second thing to report.
async fn say(out: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), text: &str) {
    let _ = out.write_all(text.as_bytes()).await;
}

#[cfg(test)]
mod tests;
