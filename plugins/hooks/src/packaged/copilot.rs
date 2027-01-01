//! The rules of GitHub Copilot's hooks: what one is told, and how its answer is read.

use servo_agent_plugin_sdk::packages::{PackageDialect, PackageEvent};
use servo_agent_plugin_sdk::{Error, HandlerCtx, HookOutcome, HookPayload, Result};

use serde_json::{Map, Value, json};

use super::{NO_REASON, claude_verdict, command_line, context, failure, output_text, refusal};
use crate::hook::bounded_reason;
use crate::process::{self, Ran};

/// What a hook is told: in Copilot's own fields, or in those that go with the event names it
/// shares with others.
pub(super) fn input(
    event: PackageEvent,
    dialect: PackageDialect,
    payload: &HookPayload,
    ctx: &HandlerCtx,
) -> Map<String, Value> {
    let is_own = dialect == PackageDialect::Copilot;
    let now = jiff::Timestamp::now();
    let mut input = Map::new();
    let mut add = |own: &str, shared: &str, value: Value| {
        let key = if is_own { own } else { shared };
        input.insert(key.to_owned(), value);
    };
    let session = payload.session_id.clone();
    let session = session.or_else(|| ctx.session_id().map(ToString::to_string));
    let session = session.unwrap_or_default();
    let cwd = payload.cwd.clone();
    let cwd = cwd.unwrap_or_else(|| ctx.cwd().display().to_string());
    if payload.depth.is_some() {
        add("agentId", "agent_id", json!(session));
    }
    add("sessionId", "session_id", json!(session));
    add("cwd", "cwd", json!(cwd));
    if is_own {
        add("timestamp", "", json!(now.as_millisecond()));
    } else {
        let now = now.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        add("", "timestamp", json!(now));
        add("", "hook_event_name", json!(event.as_str()));
    }
    match event {
        PackageEvent::SessionStart => {
            let source = payload.source.as_deref().unwrap_or("startup");
            add("source", "source", json!(source));
        }
        PackageEvent::UserPromptSubmit => {
            let prompt = payload.prompt.as_deref().unwrap_or_default();
            add("prompt", "prompt", json!(prompt));
        }
        PackageEvent::PreToolUse | PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure => {
            let mut given = Map::new();
            given.insert("command".to_owned(), json!(command_line(payload)));
            let description = payload.tool_input.as_ref();
            if let Some(text) = description.and_then(|given| given.get("description")) {
                given.insert("description".to_owned(), text.clone());
            }
            let name = if is_own { "bash" } else { "Bash" };
            add("toolName", "tool_name", json!(name));
            add("toolArgs", "tool_input", Value::Object(given));
            let output = output_text(payload);
            match event {
                PackageEvent::PostToolUse => add(
                    "toolResult",
                    "tool_result",
                    match is_own {
                        true => json!({ "resultType": "success", "textResultForLlm": output }),
                        false => json!({ "result_type": "success", "text_result_for_llm": output }),
                    },
                ),
                PackageEvent::PostToolUseFailure => add("error", "error", json!(failure(payload))),
                _ => {}
            }
        }
        PackageEvent::Stop => {
            add("stopReason", "stop_reason", json!("end_turn"));
            let active = payload.continued.unwrap_or(0) > 0;
            add("stop_hook_active", "stop_hook_active", json!(active));
        }
    }
    input
}

/// What `ran` says. Before a command, a hook that does not work refuses it, as it does in
/// Copilot: a guard that is broken is not one that said yes. One that takes too long never
/// gets here, and lets the command go on.
pub(super) fn answer(
    event: PackageEvent,
    ran: Result<Ran>,
    payload: &HookPayload,
    ctx: &HandlerCtx,
) -> Result<HookOutcome> {
    if event != PackageEvent::PreToolUse {
        return heard(event, ran?, payload);
    }
    let said = match &ran {
        // This code is how a hook says no.
        Ok(ran) if ran.code == Some(2) => Some(objection(ran)),
        _ => None,
    };
    if let Some(said) = said {
        let reason = bounded_reason(&said, payload.point, ctx);
        let reason = match reason.is_empty() {
            true => NO_REASON.to_owned(),
            false => reason,
        };
        return Ok(refusal(event, reason));
    }
    ran.and_then(|ran| heard(event, ran, payload))
        .or_else(|error| {
            let reason = format!(
                "the hook did not work ({error}), and a hook made for GitHub Copilot that \
                 does not work refuses the command"
            );
            Ok(refusal(event, bounded_reason(&reason, payload.point, ctx)))
        })
}

/// Why a hook that ended with exit code 2 did: what its answer says, else what it wrote
/// beside it.
fn objection(ran: &Ran) -> String {
    let stdout = ran.stdout.as_deref().unwrap_or_default();
    let answer = spoken(stdout);
    let reason = answer.as_ref().and_then(|answer| {
        let specific = answer.get("hookSpecificOutput").and_then(Value::as_object);
        let mut places = [Some(answer), specific].into_iter().flatten();
        places.find_map(|place| place.get("permissionDecisionReason")?.as_str())
    });
    match reason {
        Some(reason) => reason.to_owned(),
        None => String::from_utf8_lossy(ran.stderr.as_deref().unwrap_or_default()).into_owned(),
    }
}

fn heard(event: PackageEvent, ran: Ran, payload: &HookPayload) -> Result<HookOutcome> {
    if event == PackageEvent::PostToolUseFailure && ran.code == Some(2) {
        return Ok(context(event, &String::from_utf8_lossy(&ran.stdout?)));
    }
    if ran.code != Some(0) {
        return Err(process::failed(ran.code));
    }
    ran.written?;
    // Anything but an object says nothing there.
    let Some(mut answer) = spoken(&ran.stdout?) else {
        return Ok(HookOutcome::Continue);
    };
    if event == PackageEvent::Stop {
        let blocks = answer.get("decision").and_then(Value::as_str) == Some("block");
        let reason = answer.get("reason").and_then(Value::as_str);
        // Without a reason there is nothing to go on with.
        let reason = reason.filter(|reason| blocks && !reason.trim().is_empty());
        return Ok(reason.map_or(HookOutcome::Continue, |reason| {
            refusal(event, reason.to_owned())
        }));
    }
    if answer.get("modifiedResult").is_some_and(|it| !it.is_null()) {
        return Err(Error::Invalid(
            "it wanted to change the output of the command, which a hook of an Agent Plugin \
             cannot do"
                .to_owned(),
        ));
    }
    // Copilot takes these fields beside the others too, and has a name of its own for one.
    let specific = answer.remove("hookSpecificOutput");
    let mut specific = match specific {
        Some(Value::Object(specific)) => specific,
        _ => Map::new(),
    };
    for (from, to) in [
        ("permissionDecision", "permissionDecision"),
        ("permissionDecisionReason", "permissionDecisionReason"),
        ("additionalContext", "additionalContext"),
        ("updatedInput", "updatedInput"),
        ("modifiedArgs", "updatedInput"),
    ] {
        if let Some(value) = answer.remove(from).filter(|value| !value.is_null()) {
            specific.insert(to.to_owned(), value);
        }
    }
    answer.insert("hookSpecificOutput".to_owned(), Value::Object(specific));
    Ok(claude_verdict(event, &answer, payload))
}

/// The object that is left of `stdout` without the lines that only say how far a hook is.
fn spoken(stdout: &[u8]) -> Option<Map<String, Value>> {
    let stdout = String::from_utf8_lossy(stdout);
    let is_progress = |line: &&str| {
        let line = serde_json::from_str::<Value>(line.trim());
        line.is_ok_and(|line| line["type"] == "progress")
    };
    let rest: Vec<&str> = (stdout.lines()).filter(|line| !is_progress(line)).collect();
    serde_json::from_str(rest.join("\n").trim()).ok()
}

#[cfg(test)]
mod tests;
