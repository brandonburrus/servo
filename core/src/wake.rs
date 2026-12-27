//! The core-owned `wake` command: have this session woken when its background jobs or
//! agents end.

use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    BackgroundEntry, BackgroundEntryState, BackgroundKind, BackgroundWake, Command, CommandEffect,
    CommandIo, CommandSpec, Invocation, Result, SessionOps, WakeRequest, without_escapes,
};
use tokio::io::AsyncWriteExt as _;

use crate::background::describe_status;

const NAME: &str = "wake";
/// The commands that start something to wait for. A session has `wake` when it has one.
const STARTS_JOBS: [&str; 2] = ["job", "agent"];
const SUMMARY: &str = "Use when you have to wait for background jobs or agents: arms a wake and \
     returns, so you can safely end your turn and be woken when they end (prefer it over `sleep`).";
const USAGE: &str = "usage: wake [all | any | <id>...] [--only agents|commands] [--within TIME]";
const HELP: &str = "usage: wake [all | any | <id>...] [--only agents|commands] [--within TIME]

Have this session woken when background jobs or agents end. Prefer it over `sleep`
whenever you have to wait.

wake does not block. Once it prints `wake armed`, you can safely end your turn: a new
turn starts when the wake fires. A wake stays armed until it fires, also when other
turns run first, so there is no need to arm it again or to poll.

What to wait for:
  all            every job and agent now running; the default
  any            the first of them to end
  <id>...        these ones, once all of them have ended

`all` and `any` skip jobs started with `job start --exclude`. An id never does. Jobs
started after the wake was armed are not part of it.

Options:
  --only agents|commands   narrow all or any to one kind; not with an id
  --within TIME            also wake after TIME, such as 90s, 20m, or 1h, if the wake
                           has not fired by then; nothing is stopped

A job that has already ended has its status printed, and no wake is armed for it. Each
ended job wakes you once, however many wakes cover it. A job you stop with `job kill`
does not wake you.

An agent's answer reaches you without a wake. Waiting on agents decides when: with
`all` or ids their answers arrive together, and with `any` each one starts a turn of
its own. A turn that is still running reads every answer that is there.

When woken by a command, read its output with `job logs <id>`.

Exit codes: 0 when a wake is armed or there is nothing to wait for, 2 for bad usage,
1 for an unknown id or any other failure.";

/// Whether a session that offers `commands` has something `wake` could wait for.
#[must_use]
pub fn has_something_to_wake_on<'a>(commands: impl IntoIterator<Item = &'a str>) -> bool {
    commands.into_iter().any(|name| STARTS_JOBS.contains(&name))
}

/// The `wake` command, hosted in-process by the core plugin.
pub(crate) struct Wake;

#[async_trait]
impl Command for Wake {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new(NAME, SUMMARY, HELP)
    }

    /// A wake is the session's own and runs nothing.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "wake: no session is hosting this command").await;
            return Ok(1);
        };
        let redact = |text: &str| session.redact_text(&without_escapes(text));
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                say(io.stderr(), &format!("wake: {}\n{USAGE}", redact(&problem))).await;
                return Ok(2);
            }
        };
        match arm(session.as_ref(), request).await {
            Ok(said) => {
                say(io.stdout(), &redact(&said)).await;
                Ok(0)
            }
            Err(error) => {
                say(
                    io.stderr(),
                    &format!("wake: {}", redact(&error.to_string())),
                )
                .await;
                Ok(1)
            }
        }
    }
}

async fn say<W: tokio::io::AsyncWrite + Unpin + ?Sized>(writer: &mut W, message: &str) {
    let _ = writer.write_all(format!("{message}\n").as_bytes()).await;
}

/// A time as `--within` takes it: a whole number of seconds, minutes, or hours.
fn time(value: &str) -> Option<Duration> {
    let number = value.get(..value.len().checked_sub(1)?)?;
    let seconds = match value.chars().last()? {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return None,
    };
    let number: u64 = number.parse().ok()?;
    (number > 0)
        .then(|| number.checked_mul(seconds))?
        .map(Duration::from_secs)
}

fn parse(argv: &[String]) -> std::result::Result<WakeRequest, String> {
    let mut only = None;
    let mut within = None;
    let mut words: Vec<&str> = Vec::new();
    let mut rest = argv.iter();
    while let Some(token) = rest.next() {
        let timed = match token.strip_prefix("--within") {
            Some("") => Some(rest.next().map(String::as_str).unwrap_or_default()),
            Some(joined) => joined.strip_prefix('='),
            None => None,
        };
        if let Some(value) = timed {
            let Some(time) = time(value) else {
                return Err("--within takes a time such as 90s, 20m, or 1h".to_owned());
            };
            if within.replace(time).is_some() {
                return Err("--within was given twice".to_owned());
            }
            continue;
        }
        let value = match token.strip_prefix("--only") {
            Some("") => Some(rest.next().map(String::as_str).unwrap_or_default()),
            Some(joined) => joined.strip_prefix('='),
            None => None,
        };
        let Some(value) = value else {
            if token.starts_with('-') {
                return Err(format!("unknown option {token}"));
            }
            words.push(token);
            continue;
        };
        let kind = match value {
            "agents" => BackgroundKind::Agent,
            "commands" => BackgroundKind::Command,
            _ => return Err("--only takes agents or commands".to_owned()),
        };
        if only.replace(kind).is_some() {
            return Err("--only was given twice".to_owned());
        }
    }
    let every = match words.as_slice() {
        [] | ["all"] => true,
        ["any"] => false,
        ids => {
            if ids.iter().any(|word| matches!(*word, "all" | "any")) {
                return Err("all and any take no id beside them".to_owned());
            }
            if only.is_some() {
                return Err("--only narrows all or any, not an id".to_owned());
            }
            let mut unique: Vec<String> = Vec::new();
            for id in ids {
                if !unique.iter().any(|held| held == id) {
                    unique.push((*id).to_owned());
                }
            }
            return Ok(WakeRequest::new(BackgroundWake::Jobs(unique)).with_within(within));
        }
    };
    let on = match (every, only) {
        (true, None) => BackgroundWake::All,
        (false, None) => BackgroundWake::Any,
        (true, Some(kind)) => BackgroundWake::AllOf(kind),
        (false, Some(kind)) => BackgroundWake::AnyOf(kind),
    };
    Ok(WakeRequest::new(on).with_within(within))
}

/// Arm the wake, and say what it covers.
async fn arm(session: &dyn SessionOps, request: WakeRequest) -> Result<String> {
    let selector = &request.on;
    let background = session.background().ok_or_else(|| {
        servo_agent_sdk::Error::Other("this session has no host that could wake it".to_owned())
    })?;
    let named = match selector {
        BackgroundWake::Jobs(ids) => ids.clone(),
        _ => Vec::new(),
    };
    if let Some((id, starter)) = named
        .iter()
        .find_map(|id| id.rsplit_once('.').map(|(starter, _)| (id, starter)))
    {
        return Err(servo_agent_sdk::Error::Invalid(format!(
            "agent {id} reports to agent {starter}, which started it; wake on an agent of this \
             session"
        )));
    }
    let entries = background.arm(&request).await?;
    let mut said = report(&entries, !named.is_empty())?;
    // One that was asked for by id and that the host has no entry for is from an
    // earlier run of the session.
    said.extend(
        named
            .iter()
            .filter(|id| !entries.iter().any(|entry| entry.id == **id))
            .map(|id| format!("{id} already ended; no wake armed")),
    );
    if said.is_empty() {
        let kind = match selector {
            BackgroundWake::AllOf(kind) | BackgroundWake::AnyOf(kind) => Some(*kind),
            _ => None,
        };
        said.push(match left_out(&background.entries(), kind) {
            Some(excluded) => excluded,
            None => format!(
                "no {} are running",
                match kind {
                    Some(BackgroundKind::Agent) => "agents",
                    Some(BackgroundKind::Command) => "background commands",
                    _ => "background jobs",
                }
            ),
        });
    }
    Ok(said.join("\n"))
}

/// What to say when the only jobs of `kind` that run are ones `all` and `any` leave out.
fn left_out(entries: &[BackgroundEntry], kind: Option<BackgroundKind>) -> Option<String> {
    let excluded: Vec<&BackgroundEntry> = entries
        .iter()
        .filter(|entry| entry.excluded && entry.is_running())
        .filter(|entry| kind.is_none_or(|kind| kind == entry.kind))
        .collect();
    let ids: Vec<&str> = excluded.iter().map(|entry| entry.id.as_str()).collect();
    Some(match excluded.as_slice() {
        [] => return None,
        [one] => {
            let id = &one.id;
            let called = one
                .label
                .as_deref()
                .map(|label| format!(" ({})", crate::agents::name(label)))
                .unwrap_or_default();
            format!("nothing to wait for: job {id}{called} is excluded; wake {id} waits for it")
        }
        _ => format!(
            "nothing to wait for: jobs {} are excluded; wake {} waits for them",
            ids.join(", "),
            ids.join(" ")
        ),
    })
}

/// One line for what is armed, and one for each job that needs none.
fn report(entries: &[BackgroundEntry], by_id: bool) -> Result<Vec<String>> {
    let mut armed = Vec::new();
    let mut ended = Vec::new();
    let mut unverified = Vec::new();
    for entry in entries {
        let id = &entry.id;
        match &entry.state {
            BackgroundEntryState::Command(status) if status.unverified.is_some() => {
                unverified.push(format!(
                    "unverified background job {id} was not armed: {}",
                    status.unverified.as_deref().unwrap_or_default()
                ));
            }
            BackgroundEntryState::Command(status) if status.is_running() => {
                armed.push(id.clone());
            }
            BackgroundEntryState::Command(status) => ended.push(format!(
                "{id} already ended ({}); no wake armed",
                describe_status(status)
            )),
            BackgroundEntryState::Agent(state) if state.is_live() => {
                armed.push(format!("agent {id}"));
            }
            BackgroundEntryState::Agent(state) if by_id => {
                ended.push(format!("agent {id} already ended ({state}); no wake armed"));
            }
            _ => {}
        }
    }
    if armed.is_empty() && ended.is_empty() && !unverified.is_empty() {
        return Err(servo_agent_sdk::Error::Process(unverified.join("; ")));
    }
    let mut said = Vec::new();
    if !armed.is_empty() {
        said.push(format!("wake armed for {}", armed.join(", ")));
    }
    said.append(&mut ended);
    said.append(&mut unverified);
    Ok(said)
}

#[cfg(test)]
mod tests;
