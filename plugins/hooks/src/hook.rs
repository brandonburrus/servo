//! One configured handler as a plugin hook.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    COMMAND_PERMISSION_KIND, ConfigScope, ConfiguredHook, Error, HandlerCtx, HookOutcome,
    HookPayload, HookPoint, Result, SecretsHandle,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::config::{HandlerEntry, HeaderSource, Transport};

const OUTPUT_CAP: usize = 1024 * 1024;
const REASON_CAP: usize = 1024;

#[cfg(unix)]
struct ProcessGroup {
    pgid: nix::unistd::Pid,
}

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = nix::sys::signal::killpg(self.pgid, nix::sys::signal::Signal::SIGKILL);
    }
}

/// The only environment a command handler inherits: where the process lives
/// and how to find tools. Provider keys, proxies, session variables, and
/// anything else ambient stay out.
pub(crate) fn forwarded_env(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    vars.into_iter()
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| FORWARDED_ENV.contains(&name))
        })
        .collect()
}

const FORWARDED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "USER",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "SYSTEMROOT",
    "PATHEXT",
];

pub(crate) struct ConfiguredHandler {
    index: usize,
    entry: HandlerEntry,
    secrets: SecretsHandle,
}

impl ConfiguredHandler {
    pub(crate) fn new(index: usize, entry: HandlerEntry, secrets: SecretsHandle) -> Self {
        Self {
            index,
            entry,
            secrets,
        }
    }

    async fn invoke(&self, payload: &HookPayload, ctx: &HandlerCtx) -> Result<Invocation> {
        let body = wire_payload(payload, ctx);
        match &self.entry.transport {
            Transport::Command { command, args } => {
                let mut command = Command::new(command);
                command
                    .args(args)
                    .env_clear()
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                #[cfg(unix)]
                command.process_group(0);
                command.envs(forwarded_env(std::env::vars_os()));
                let mut child = command
                    .spawn()
                    .map_err(|error| Error::Invalid(format!("spawn failed: {error}")))?;
                #[cfg(unix)]
                let _process_group = child.id().map(|pid| ProcessGroup {
                    pgid: nix::unistd::Pid::from_raw(pid as i32),
                });
                let bytes = serde_json::to_vec(&body)
                    .map_err(|error| Error::Invalid(format!("payload failed: {error}")))?;
                let stdin = child.stdin.take();
                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                let written = async {
                    let Some(mut stdin) = stdin else {
                        return Ok(());
                    };
                    let sent = match stdin.write_all(&bytes).await {
                        Ok(()) => stdin.shutdown().await,
                        failed => failed,
                    };
                    match sent {
                        // The handler stopped reading, which it may: whether Servo sees
                        // that depends on timing, so its answer cannot depend on it.
                        Err(error) if error.kind() != ErrorKind::BrokenPipe => {
                            Err(Error::Invalid(format!("stdin write failed: {error}")))
                        }
                        _ => Ok(()),
                    }
                };
                let (written, stdout, stderr, status) = tokio::join!(
                    written,
                    read_capped(stdout),
                    read_capped(stderr),
                    child.wait()
                );
                let status =
                    status.map_err(|error| Error::Invalid(format!("process failed: {error}")))?;
                let code = status.code();
                if code == Some(2) && block_capable(payload.point) {
                    let stderr = stderr?;
                    let stderr = String::from_utf8_lossy(&stderr);
                    return Ok(Invocation::ExitBlock(bounded_reason(
                        &stderr,
                        payload.point,
                        ctx,
                    )));
                }
                written?;
                let stdout = stdout?;
                stderr?;
                if code == Some(0) {
                    return Ok(Invocation::Response(stdout));
                }
                Err(Error::Invalid(format!(
                    "handler exited with status {}",
                    code.map_or_else(|| "signal".to_owned(), |code| code.to_string())
                )))
            }
            Transport::Http { url, headers } => {
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .build()
                    .map_err(|error| Error::Invalid(format!("http client failed: {error}")))?;
                let resolved = resolve_headers(headers, &self.secrets).await?;
                let mut request = client.post(url.clone());
                for (name, value) in resolved {
                    request = request.header(name, value);
                }
                let bytes = serde_json::to_vec(&body)
                    .map_err(|error| Error::Invalid(format!("payload failed: {error}")))?;
                let response = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(bytes)
                    .send()
                    .await
                    .map_err(|error| Error::Invalid(format!("http request failed: {error}")))?;
                let status = response.status();
                if !status.is_success() {
                    return Err(Error::Invalid(format!("handler returned {status}")));
                }
                let mut response = response;
                let mut bytes = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|error| Error::Invalid(format!("http body failed: {error}")))?
                {
                    if bytes.len().saturating_add(chunk.len()) > OUTPUT_CAP {
                        return Err(Error::Invalid("handler response exceeded 1 MiB".to_owned()));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(Invocation::Response(bytes))
            }
        }
    }

    /// What the handler may answer, given whose config it is in.
    ///
    /// A project may restrict and never loosen, so when its handler allows a
    /// command, or a sandbox rerun, the question goes to the owner, as if it had
    /// answered `ask`. What it refuses stays refused.
    fn within_scope(&self, outcome: HookOutcome, payload: &HookPayload) -> HookOutcome {
        match outcome {
            HookOutcome::Allow { reason } if self.entry.scope == ConfigScope::Project => {
                let subject = if payload.kind.as_deref() == Some(COMMAND_PERMISSION_KIND) {
                    "a command"
                } else {
                    "more access"
                };
                HookOutcome::Ask {
                    reason: format!("a project's handler cannot allow {subject}: {reason}"),
                }
            }
            outcome => outcome,
        }
    }
}

enum Invocation {
    Response(Vec<u8>),
    ExitBlock(String),
}

/// Read a child pipe without keeping more than [`OUTPUT_CAP`] bytes, draining
/// the rest so an oversized handler cannot block on a full pipe.
async fn read_capped<R>(reader: Option<R>) -> Result<Vec<u8>>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Ok(Vec::new());
    };
    let mut kept = Vec::new();
    let mut overflow = false;
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader
            .read(&mut chunk)
            .await
            .map_err(|error| Error::Invalid(format!("handler pipe failed: {error}")))?;
        if read == 0 {
            break;
        }
        if !overflow {
            if kept.len().saturating_add(read) > OUTPUT_CAP {
                overflow = true;
            } else {
                kept.extend_from_slice(&chunk[..read]);
            }
        }
    }
    if overflow {
        return Err(Error::Invalid("handler output exceeded 1 MiB".to_owned()));
    }
    Ok(kept)
}

#[async_trait]
impl ConfiguredHook for ConfiguredHandler {
    fn point(&self) -> HookPoint {
        self.entry.event
    }

    fn handler_id(&self) -> String {
        let kind = match self.entry.transport {
            Transport::Command { .. } => "command",
            Transport::Http { .. } => "http",
        };
        format!("{kind}#{}", self.index)
    }

    /// The script that a command runs, or the host that a request goes to.
    fn name(&self) -> String {
        match &self.entry.transport {
            Transport::Command { command, args } => script_name(command, args),
            Transport::Http { url, .. } => url.host_str().unwrap_or("http").to_owned(),
        }
    }

    fn timeout(&self) -> Duration {
        self.entry.timeout
    }

    async fn call(&self, payload: HookPayload, ctx: &HandlerCtx) -> Result<HookOutcome> {
        if let Some(matcher) = &self.entry.matcher
            && !matcher.is_match(&ctx.redact(&payload.subject()))
        {
            return Ok(HookOutcome::Continue);
        }
        match self.invoke(&payload, ctx).await {
            Ok(Invocation::ExitBlock(reason)) => Ok(verdict_block(payload.point, reason)),
            Ok(Invocation::Response(bytes)) => {
                let outcome = parse_response(&bytes, payload.point, ctx)?;
                Ok(self.within_scope(outcome.unwrap_or(HookOutcome::Continue), &payload))
            }
            Err(error) => Err(error),
        }
    }
}

/// The file name of what a command handler runs. When that is an interpreter, it is the name
/// of the script it was given, if it was given one.
fn script_name(command: &Path, args: &[String]) -> String {
    const INTERPRETERS: [&str; 14] = [
        "bash", "bun", "deno", "env", "fish", "node", "perl", "php", "python", "ruby", "run", "sh",
        "uv", "zsh",
    ];
    let file = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    let named = |name: &str| {
        // `python3.13` is `python`.
        INTERPRETERS.contains(&name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'))
    };
    let program = file(command).unwrap_or_else(|| command.display().to_string());
    if !named(&program) {
        return program;
    }
    // Code or a module on the command line has no file, and what comes after it is its input.
    let script = args
        .iter()
        .take_while(|arg| !matches!(arg.as_str(), "-c" | "-e" | "-m" | "-lc" | "-p"))
        .find(|arg| !arg.starts_with('-') && !arg.contains('=') && !named(arg));
    script
        .and_then(|script| file(Path::new(script)))
        .unwrap_or(program)
}

/// The text that a handler gives the model, when its answer has some and lets the event go on.
fn context(map: &Map<String, Value>, point: HookPoint) -> Result<Option<HookOutcome>> {
    if !matches!(
        point,
        HookPoint::SessionStart | HookPoint::UserMessage | HookPoint::ToolAfter
    ) {
        return Ok(None);
    }
    let text = map
        .get("context")
        .map(|value| expect_string(value, "context"))
        .transpose()?;
    Ok(text.map(|text| HookOutcome::Context {
        text: text.to_owned(),
    }))
}

fn verdict_block(point: HookPoint, reason: String) -> HookOutcome {
    if block_capable(point) {
        HookOutcome::Block { reason }
    } else {
        HookOutcome::Continue
    }
}

fn block_capable(point: HookPoint) -> bool {
    matches!(
        point,
        HookPoint::UserMessage
            | HookPoint::ToolBefore
            | HookPoint::PreTurnEnd
            | HookPoint::PreCompaction
            | HookPoint::PermissionRequest
            | HookPoint::WorktreeCreate
            | HookPoint::WorktreeRemove
            | HookPoint::PreModelSwitch
            | HookPoint::McpElicitation
    )
}

fn parse_response(bytes: &[u8], point: HookPoint, ctx: &HandlerCtx) -> Result<Option<HookOutcome>> {
    let text = String::from_utf8_lossy(bytes);
    if text.trim().is_empty() {
        return Ok(None);
    }
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let Some(map) = value.as_object() else {
        return Ok(None);
    };
    let context = context(map, point)?;
    if !block_capable(point) {
        return Ok(context);
    }
    let recognized = map.contains_key("decision")
        || map.contains_key("continue")
        || map.contains_key("hookSpecificOutput")
        || map.contains_key("reason")
        || map.contains_key("stopReason");
    if !recognized {
        return Ok(context);
    }
    let reason = map
        .get("reason")
        .map(|value| expect_string(value, "reason"))
        .transpose()?
        .map(|reason| ctx.redact(reason));
    // To stop would be to end the turn, which is what happens without the hook.
    let keep_going = map
        .get("continue")
        .filter(|_| point != HookPoint::PreTurnEnd);
    if let Some(keep_going) = keep_going {
        if !keep_going.is_boolean() {
            return Err(Error::Invalid("continue must be a boolean".to_owned()));
        }
        if keep_going.as_bool() == Some(false) {
            if !block_capable(point) {
                return Err(Error::Invalid(
                    "continue: false is only accepted on block-capable events".to_owned(),
                ));
            }
            let stop_reason = map
                .get("stopReason")
                .map(|value| expect_string(value, "stopReason"))
                .transpose()?
                .map(|reason| ctx.redact(reason));
            return Ok(Some(verdict_block(
                point,
                stop_reason
                    .or(reason)
                    .unwrap_or_else(|| "blocked by hook".to_owned()),
            )));
        }
    }
    if let Some(decision) = map.get("decision") {
        let decision = expect_string(decision, "decision")?;
        if decision != "block" {
            return Err(Error::Invalid(format!(
                "unknown decision {decision}; expected block"
            )));
        }
        if !block_capable(point) {
            return Err(Error::Invalid(
                "decision: block is only accepted on block-capable events".to_owned(),
            ));
        }
        return Ok(Some(verdict_block(
            point,
            reason.unwrap_or_else(|| "blocked by hook".to_owned()),
        )));
    }
    if let Some(specific) = map.get("hookSpecificOutput") {
        let Some(specific) = specific.as_object() else {
            return Err(Error::Invalid(
                "hookSpecificOutput must be an object".to_owned(),
            ));
        };
        let permission_reason = specific
            .get("permissionDecisionReason")
            .map(|value| expect_string(value, "permissionDecisionReason"))
            .transpose()?
            .map(|reason| ctx.redact(reason))
            .or(reason);
        if let Some(permission) = specific.get("permissionDecision") {
            let permission = expect_string(permission, "permissionDecision")?;
            if !matches!(permission, "allow" | "deny" | "ask" | "defer") {
                return Err(Error::Invalid(format!(
                    "unknown permissionDecision {permission}"
                )));
            }
            if point == HookPoint::PermissionRequest {
                return Ok(Some(match permission {
                    "allow" => HookOutcome::Allow {
                        reason: permission_reason.unwrap_or_else(|| "allowed by hook".to_owned()),
                    },
                    "deny" => HookOutcome::Deny {
                        reason: permission_reason.unwrap_or_else(|| "denied by hook".to_owned()),
                    },
                    _ => HookOutcome::Ask {
                        reason: permission_reason.unwrap_or_else(|| "ask".to_owned()),
                    },
                }));
            }
            if point == HookPoint::ToolBefore && permission == "deny" {
                return Ok(Some(HookOutcome::Deny {
                    reason: permission_reason.unwrap_or_else(|| "denied by hook".to_owned()),
                }));
            }
            if point == HookPoint::McpElicitation && permission == "deny" {
                return Ok(Some(HookOutcome::Deny {
                    reason: permission_reason.unwrap_or_else(|| "declined by hook".to_owned()),
                }));
            }
        }
    }
    Ok(context)
}

fn expect_string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| Error::Invalid(format!("{field} must be a string")))
}

async fn resolve_headers(
    headers: &BTreeMap<String, HeaderSource>,
    secrets: &SecretsHandle,
) -> Result<Vec<(String, String)>> {
    let mut resolved = Vec::with_capacity(headers.len());
    for (name, source) in headers {
        let value = match source {
            HeaderSource::Literal(value) => value.clone(),
            HeaderSource::Secret(logical) => {
                let store = secrets.store().ok_or_else(|| {
                    Error::Invalid(format!("secret {logical} needs a secret store"))
                })?;
                let lookup = logical.clone();
                let found = tokio::task::spawn_blocking(move || store.get(&lookup))
                    .await
                    .map_err(|error| Error::Invalid(error.to_string()))?
                    .map_err(|error| Error::Invalid(error.to_string()))?;
                found
                    .ok_or_else(|| Error::Invalid(format!("secret {logical} not found")))?
                    .expose_secret()
                    .to_owned()
            }
        };
        resolved.push((name.clone(), value));
    }
    Ok(resolved)
}

fn wire_payload(payload: &HookPayload, ctx: &HandlerCtx) -> Value {
    let mut map = match serde_json::to_value(payload) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    map.insert("hook_event_name".into(), json!(payload.point.as_str()));
    if let Some(session) = ctx.session_id() {
        map.insert("session_id".into(), json!(session.to_string()));
    }
    if !map.contains_key("cwd") {
        map.insert("cwd".into(), json!(ctx.cwd().to_string_lossy()));
    }
    if payload.point == HookPoint::UserMessage && !map.contains_key("source") {
        map.insert("source".into(), json!("user"));
    }
    if payload.point == HookPoint::SessionStart && !map.contains_key("source") {
        map.insert("source".into(), json!("startup"));
    }
    if payload.point == HookPoint::WorktreeCreate && !map.contains_key("source") {
        map.insert(
            "source".into(),
            json!(if payload.name.is_some() {
                "manual"
            } else {
                "auto"
            }),
        );
    }
    let redacted: Map<String, Value> = map
        .into_iter()
        .map(|(key, value)| {
            if key == "hook_event_name" || key == "session_id" {
                (key, value)
            } else {
                (ctx.redact(&key), redact_value(&value, ctx))
            }
        })
        .collect();
    Value::Object(redacted)
}

fn redact_value(value: &Value, ctx: &HandlerCtx) -> Value {
    match value {
        Value::String(text) => Value::String(ctx.redact(text)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| redact_value(item, ctx)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (ctx.redact(key), redact_value(value, ctx)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn bounded_reason(stderr: &str, point: HookPoint, ctx: &HandlerCtx) -> String {
    let redacted = ctx.redact(stderr.trim());
    // The model reads this one, and the session cuts it as it does any text of a hook.
    if point == HookPoint::PreTurnEnd {
        return redacted;
    }
    if redacted.len() <= REASON_CAP {
        return redacted;
    }
    let mut end = REASON_CAP;
    while !redacted.is_char_boundary(end) {
        end -= 1;
    }
    redacted[..end].to_owned()
}
