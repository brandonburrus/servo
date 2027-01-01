//! The hooks of Agent Plugins, each asked and heard by the rules of the format that it was
//! written for.
//!
//! One of these can refuse and never approve. Where it asks for more than that, such as to
//! ask the owner or to run another command, the call is refused: to run it as it is would
//! drop a guard without a word.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::packages::{
    Package, PackageDialect, PackageEvent, PackageHook, PackagePiece, PackageProgram, Packages,
};
use servo_agent_plugin_sdk::{
    ConfiguredHook, Error, HandlerCtx, HookOutcome, HookPayload, HookPoint, HostContext, Result,
    SecretsHandle, helpers,
};
use tokio::process::Command;

use crate::hook::{bounded_reason, redact_value, stored};
use crate::process;

mod copilot;

/// What a hook gives as its reason when it gives none.
const NO_REASON: &str = "blocked by hook";

/// The handlers of the packages in `host`, in the order the packages were installed.
pub(crate) fn handlers(host: &HostContext) -> Vec<Arc<dyn ConfiguredHook>> {
    let mut handlers: Vec<Arc<dyn ConfiguredHook>> = Vec::new();
    for package in Packages::of(host) {
        for (index, hook) in package.hooks.iter().enumerate() {
            handlers.push(Arc::new(PackagedHandler {
                id: format!("{}#{index}", package.name),
                package: package.name.clone(),
                hook: hook.clone(),
                folder: folder(package, hook, host.project_trusted()),
                secrets: host.secrets(),
            }));
        }
    }
    handlers
}

/// Where `hook` runs, when that is not the folder of the session. A project that is not
/// trusted could put a program there that the hook takes for one of its own.
fn folder(package: &Package, hook: &PackageHook, trusted: bool) -> Option<PathBuf> {
    if hook.folder.is_some() {
        return hook.folder.clone();
    }
    match (hook.dialect, trusted) {
        (PackageDialect::Claude, true) => None,
        _ => Some(package.root.clone()),
    }
}

struct PackagedHandler {
    id: String,
    package: String,
    hook: PackageHook,
    folder: Option<PathBuf>,
    secrets: SecretsHandle,
}

#[async_trait]
impl ConfiguredHook for PackagedHandler {
    fn point(&self) -> HookPoint {
        match self.hook.event {
            PackageEvent::SessionStart => HookPoint::SessionStart,
            PackageEvent::UserPromptSubmit => HookPoint::UserMessage,
            PackageEvent::PreToolUse => HookPoint::ToolBefore,
            PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure => HookPoint::ToolAfter,
            PackageEvent::Stop => HookPoint::PreTurnEnd,
        }
    }

    fn handler_id(&self) -> String {
        self.id.clone()
    }

    fn name(&self) -> String {
        self.package.clone()
    }

    fn timeout(&self) -> Duration {
        self.hook.timeout
    }

    async fn call(&self, payload: HookPayload, ctx: &HandlerCtx) -> Result<HookOutcome> {
        if !self.is_asked(&payload) {
            return Ok(HookOutcome::Continue);
        }
        let input = match self.hook.dialect {
            PackageDialect::Claude => claude_input(self.hook.event, &payload, ctx),
            PackageDialect::Standard => standard_input(self.hook.event, &payload, ctx),
            dialect => copilot::input(self.hook.event, dialect, &payload, ctx),
        };
        let input = redact_value(&Value::Object(input), ctx);
        if self.hook.dialect.is_copilot() {
            let ran = async { process::ask(self.command(ctx).await?, &input).await };
            return copilot::answer(self.hook.event, ran.await, &payload, ctx);
        }
        let command = self.command(ctx).await?;
        if self.hook.in_background {
            let timeout = self.hook.timeout;
            tokio::spawn(async move {
                // Nobody waits for it, so there is nobody to tell.
                let _ = tokio::time::timeout(timeout, process::ask(command, &input)).await;
            });
            return Ok(HookOutcome::Continue);
        }
        let ran = process::ask(command, &input).await?;
        match self.hook.dialect {
            PackageDialect::Claude => claude_answer(self.hook.event, ran, &payload, ctx),
            _ => standard_answer(self.hook.event, ran),
        }
    }
}

impl PackagedHandler {
    /// Whether it is about what happened.
    fn is_asked(&self, payload: &HookPayload) -> bool {
        match self.hook.event {
            // An agent's session is not one that the owner started, and a reload is no start.
            PackageEvent::SessionStart => {
                let start = payload.source.as_deref().unwrap_or("startup");
                let known = matches!(start, "startup" | "resume");
                let starts = &self.hook.starts;
                payload.depth.is_none()
                    && known
                    && (starts.is_empty() || starts.iter().any(|it| it == start))
            }
            PackageEvent::PreToolUse => self.is_about(payload),
            PackageEvent::PostToolUse => {
                let told_apart = self.hook.dialect != PackageDialect::Standard;
                self.is_about(payload) && !(told_apart && has_failed(payload))
            }
            PackageEvent::PostToolUseFailure => self.is_about(payload) && has_failed(payload),
            // What an agent is given to do is not a prompt of the owner.
            PackageEvent::UserPromptSubmit => payload.depth.is_none(),
            PackageEvent::Stop => true,
        }
    }

    fn is_about(&self, payload: &HookPayload) -> bool {
        let only = self.hook.only.as_deref();
        only.is_none_or(|only| is_in(only, &command_line(payload)))
    }

    async fn command(&self, ctx: &HandlerCtx) -> Result<Command> {
        let mut command = match &self.hook.program {
            PackageProgram::Direct { program, args } => {
                let mut command = Command::new(program);
                command.args(args);
                command
            }
            PackageProgram::Shell(line) => {
                let bash = helpers::program::find("bash", ctx.cwd())
                    .map_err(|error| Error::Invalid(error.to_string()))?;
                let mut command = Command::new(bash);
                command.arg("-c").arg(line);
                command
            }
        };
        command.current_dir(self.folder.as_deref().unwrap_or(ctx.cwd()));
        for (name, value) in &self.hook.env {
            let mut text = String::new();
            for piece in &value.0 {
                match piece {
                    PackagePiece::Text(plain) => text.push_str(plain),
                    PackagePiece::Secret(secret) => {
                        text.push_str(&stored(secret, &self.secrets).await?);
                    }
                    PackagePiece::Env(from) => {
                        text.push_str(&std::env::var(from).map_err(|_| {
                            Error::Invalid(format!(
                                "the variable {from} is not set in Servo's environment"
                            ))
                        })?);
                    }
                }
            }
            command.env(name, text);
        }
        Ok(command)
    }
}

fn command_line(payload: &HookPayload) -> String {
    let input = payload.tool_input.as_ref();
    let command = input.and_then(|input| input.get("command")?.as_str());
    command.unwrap_or_default().to_owned()
}

/// Whether the command ended as one that did not work. One that goes on as a job has not
/// ended.
fn has_failed(payload: &HookPayload) -> bool {
    payload.job.is_none() && payload.exit_code != Some(0)
}

/// Whether a command in `line` is one that `pattern` has, as Claude Code's `if` reads it.
///
/// It is a filter and no guard. Where it cannot tell what would run, the hook is asked.
fn is_in(pattern: &str, line: &str) -> bool {
    let more_than_a_name = pattern.trim_end_matches([' ', '*', ':']).contains(' ');
    if more_than_a_name && line.contains(['$', '`']) {
        return true;
    }
    let ends = |c: char| matches!(c, ';' | '|' | '&' | '\n' | '(' | ')' | '`');
    [line]
        .into_iter()
        .chain(line.split(ends))
        .any(|command| fits(pattern, without_assignments(command.trim())))
}

/// `command` without the variables that are set in front of it.
fn without_assignments(mut command: &str) -> &str {
    while let Some((first, rest)) = command.split_once(char::is_whitespace) {
        let name = first.split_once('=').map(|(name, _)| name);
        let is_name = |name: &str| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if !name.is_some_and(is_name) {
            break;
        }
        command = rest.trim_start();
    }
    command
}

/// Whether `text` is what `pattern` says, where each `*` is any text, and one after a space
/// at the end, or after a `:`, is any arguments or none.
fn fits(pattern: &str, text: &str) -> bool {
    let start = pattern
        .strip_suffix(":*")
        .or_else(|| pattern.strip_suffix(" *"));
    if let Some(start) = start.filter(|start| !start.contains('*')) {
        let rest = text.strip_prefix(start);
        return rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace));
    }
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// What every hook is told, whichever format it has.
fn common(event: PackageEvent, payload: &HookPayload, ctx: &HandlerCtx) -> Map<String, Value> {
    let session = payload.session_id.clone();
    let session = session.or_else(|| ctx.session_id().map(ToString::to_string));
    let cwd = payload.cwd.clone();
    let cwd = cwd.unwrap_or_else(|| ctx.cwd().display().to_string());
    let mut input = Map::new();
    input.insert("hook_event_name".to_owned(), json!(event.as_str()));
    input.insert("session_id".to_owned(), json!(session.unwrap_or_default()));
    input.insert("cwd".to_owned(), json!(cwd));
    input
}

fn output_text(payload: &HookPayload) -> &str {
    let output = payload.tool_output.as_ref();
    let text = output.and_then(|output| output.get("text")?.as_str());
    text.unwrap_or_default()
}

/// How a command failed, and what it said.
fn failure(payload: &HookPayload) -> String {
    let how = match payload.exit_code {
        Some(code) => format!("Exit code {code}"),
        None if payload.timed_out == Some(true) => "Timed out".to_owned(),
        None => "Ended by a signal".to_owned(),
    };
    format!("{how}\n{}", output_text(payload))
}

fn claude_input(
    event: PackageEvent,
    payload: &HookPayload,
    ctx: &HandlerCtx,
) -> Map<String, Value> {
    let mut input = common(event, payload, ctx);
    let mut add = |key: &str, value: Value| {
        input.insert(key.to_owned(), value);
    };
    // Hooks tell an agent by this field.
    if payload.depth.is_some() {
        add("agent_id", json!(payload.session_id));
    }
    match event {
        PackageEvent::SessionStart => {
            add(
                "source",
                json!(payload.source.as_deref().unwrap_or("startup")),
            );
        }
        PackageEvent::UserPromptSubmit => {
            add(
                "prompt",
                json!(payload.prompt.as_deref().unwrap_or_default()),
            );
        }
        PackageEvent::PreToolUse | PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure => {
            let given = payload.tool_input.as_ref();
            let given = |key: &str| given.and_then(|input| input.get(key)).cloned();
            let mut tool = Map::new();
            tool.insert("command".to_owned(), json!(command_line(payload)));
            if let Some(description) = given("description") {
                tool.insert("description".to_owned(), description);
            }
            if let Some(seconds) = given("timeout").and_then(|seconds| seconds.as_u64()) {
                let milliseconds = seconds.saturating_mul(1000);
                tool.insert("timeout".to_owned(), json!(milliseconds));
            }
            add("tool_name", json!("Bash"));
            add("tool_input", Value::Object(tool));
            add("tool_use_id", json!(payload.call_id));
            let output = output_text(payload);
            match event {
                PackageEvent::PostToolUse => add(
                    "tool_response",
                    json!({
                        "stdout": output,
                        "stderr": "",
                        "interrupted": false,
                        "isImage": false,
                    }),
                ),
                PackageEvent::PostToolUseFailure => {
                    add("error", json!(failure(payload)));
                    add("is_interrupt", json!(false));
                }
                _ => {}
            }
        }
        PackageEvent::Stop => {
            add(
                "stop_hook_active",
                json!(payload.continued.unwrap_or(0) > 0),
            );
            add("last_assistant_message", json!(payload.answer));
        }
    }
    input
}

fn standard_input(
    event: PackageEvent,
    payload: &HookPayload,
    ctx: &HandlerCtx,
) -> Map<String, Value> {
    let mut input = common(event, payload, ctx);
    let mut add = |key: &str, value: Value| {
        input.insert(key.to_owned(), value);
    };
    let shell = json!({ "command": command_line(payload) });
    match event {
        PackageEvent::SessionStart => {}
        PackageEvent::UserPromptSubmit => {
            add(
                "prompt",
                json!(payload.prompt.as_deref().unwrap_or_default()),
            );
        }
        PackageEvent::Stop => {
            let active = payload.continued.unwrap_or(0) > 0;
            add("continuation_active", json!(active));
        }
        PackageEvent::PreToolUse | PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure => {
            add("tool_use_id", json!(payload.call_id));
            add("tool_name", json!(payload.tool_name));
            add("tool_input", json!(payload.tool_input));
            if event == PackageEvent::PreToolUse {
                add("tool_profile", json!({ "name": "shell", "input": shell }));
                return input;
            }
            add("tool_result", json!(payload.tool_output));
            // The profile has no form for a command that gave no exit code.
            if let Some(code) = payload.exit_code {
                let result = json!({ "output": output_text(payload), "exit_code": code });
                let profile = json!({ "name": "shell", "input": shell, "result": result });
                add("tool_profile", profile);
            }
        }
    }
    input
}

/// What a refusal is at `event`, where one is possible.
fn refusal(event: PackageEvent, reason: String) -> HookOutcome {
    match event {
        PackageEvent::PreToolUse => HookOutcome::Deny { reason },
        PackageEvent::UserPromptSubmit | PackageEvent::Stop => HookOutcome::Block { reason },
        PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure => {
            HookOutcome::Context { text: reason }
        }
        PackageEvent::SessionStart => HookOutcome::Continue,
    }
}

/// Text for the model, or nothing when there is none. At the end of a turn that is a reason
/// to go on.
fn context(event: PackageEvent, text: &str) -> HookOutcome {
    let text = text.trim();
    match event {
        _ if text.is_empty() => HookOutcome::Continue,
        // The model reads what a hook says there only as the reason of a refusal.
        PackageEvent::PreToolUse => HookOutcome::Continue,
        PackageEvent::Stop => HookOutcome::Block {
            reason: text.to_owned(),
        },
        _ => HookOutcome::Context {
            text: text.to_owned(),
        },
    }
}

fn claude_answer(
    event: PackageEvent,
    ran: process::Ran,
    payload: &HookPayload,
    ctx: &HandlerCtx,
) -> Result<HookOutcome> {
    if ran.code == Some(2) && event != PackageEvent::SessionStart {
        let stderr = ran.stderr?;
        let said = String::from_utf8_lossy(&stderr);
        let reason = match event {
            PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure => said.trim().to_owned(),
            _ => bounded_reason(&said, payload.point, ctx),
        };
        return Ok(match (event, reason.is_empty()) {
            (PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure, true) => {
                HookOutcome::Continue
            }
            (_, true) => refusal(event, NO_REASON.to_owned()),
            (_, false) => refusal(event, reason),
        });
    }
    ran.written?;
    if ran.code != Some(0) {
        return Err(process::failed(ran.code));
    }
    let stdout = ran.stdout?;
    let stdout = String::from_utf8_lossy(&stdout);
    let answer = match serde_json::from_str(stdout.trim()) {
        Ok(Value::Object(answer)) => answer,
        // Plain text is for the model at these two events, and for nobody at the others.
        _ => {
            return Ok(match event {
                PackageEvent::SessionStart | PackageEvent::UserPromptSubmit => {
                    context(event, &stdout)
                }
                _ => HookOutcome::Continue,
            });
        }
    };
    Ok(claude_verdict(event, &answer, payload))
}

fn claude_verdict(
    event: PackageEvent,
    answer: &Map<String, Value>,
    payload: &HookPayload,
) -> HookOutcome {
    let empty = Map::new();
    let specific = answer.get("hookSpecificOutput").and_then(Value::as_object);
    let specific = specific.unwrap_or(&empty);
    let text = |from: &Map<String, Value>, key: &str| {
        let text = from.get(key).and_then(Value::as_str);
        text.filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    if answer.get("continue") == Some(&Value::Bool(false)) {
        // To end the turn is what a hook at its end asks for by this, and what no hook of a
        // package can do before that.
        return match event {
            PackageEvent::PreToolUse | PackageEvent::UserPromptSubmit => {
                let reason = text(answer, "stopReason").or_else(|| text(answer, "reason"));
                refusal(event, reason.unwrap_or_else(|| NO_REASON.to_owned()))
            }
            _ => HookOutcome::Continue,
        };
    }
    if event == PackageEvent::PreToolUse {
        let reason = text(specific, "permissionDecisionReason").or_else(|| text(answer, "reason"));
        let decision = text(specific, "permissionDecision").or_else(|| text(answer, "decision"));
        let wanted = match decision.as_deref() {
            Some("deny" | "block") => {
                return refusal(event, reason.unwrap_or_else(|| NO_REASON.to_owned()));
            }
            Some("ask" | "defer") => Some("to ask you first"),
            _ => None,
        };
        let changed = specific
            .get("updatedInput")
            .and_then(|input| input.get("command"));
        let changed = changed.and_then(Value::as_str);
        let changed = changed.filter(|changed| *changed != command_line(payload));
        let wanted = match (wanted, changed) {
            (Some(wanted), _) => wanted.to_owned(),
            (None, Some(changed)) => format!("to run this instead: {changed}"),
            (None, None) => return HookOutcome::Continue,
        };
        let reason = reason.map_or_else(String::new, |reason| format!(". Its reason: {reason}"));
        return refusal(
            event,
            format!(
                "the hook wanted {wanted}, which a hook of an Agent Plugin cannot do in Servo, \
                 so the command was not run{reason}"
            ),
        );
    }
    let added = text(specific, "additionalContext").or_else(|| text(answer, "additionalContext"));
    if text(answer, "decision").as_deref() == Some("block") {
        let reason = text(answer, "reason").or(added);
        return refusal(event, reason.unwrap_or_else(|| NO_REASON.to_owned()));
    }
    added.map_or(HookOutcome::Continue, |added| context(event, &added))
}

fn standard_answer(event: PackageEvent, ran: process::Ran) -> Result<HookOutcome> {
    if ran.code != Some(0) {
        return Err(process::failed(ran.code));
    }
    ran.written?;
    let invalid = |problem: &str| Error::Invalid(format!("its answer is not valid: {problem}"));
    let stdout = String::from_utf8(ran.stdout?).map_err(|_| invalid("it is not UTF-8"))?;
    if stdout.trim().is_empty() {
        return Ok(HookOutcome::Continue);
    }
    let answer: Map<String, Value> =
        serde_json::from_str(&stdout).map_err(|error| invalid(&error.to_string()))?;
    let field = |key: &str| {
        let text = answer.get(key).and_then(Value::as_str);
        text.filter(|text| !text.is_empty())
    };
    let exactly = |fields: usize| answer.len() == fields;
    match event {
        PackageEvent::PreToolUse if field("decision") == Some("allow") && exactly(1) => {
            return Ok(HookOutcome::Continue);
        }
        PackageEvent::PreToolUse | PackageEvent::UserPromptSubmit | PackageEvent::Stop => {
            let refuses = match event {
                PackageEvent::Stop => "continue",
                _ => "deny",
            };
            if let (Some(decision), Some(reason)) = (field("decision"), field("reason"))
                && decision == refuses
                && exactly(2)
            {
                return Ok(refusal(event, reason.to_owned()));
            }
        }
        _ => {}
    }
    let takes_context = !matches!(event, PackageEvent::PreToolUse | PackageEvent::Stop);
    match field("additional_context") {
        Some(text) if takes_context && exactly(1) => Ok(context(event, text)),
        _ => Err(invalid("the format has no such answer at this event")),
    }
}

#[cfg(test)]
mod tests;
