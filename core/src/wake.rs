//! The core-owned `wake` command: have this session woken when its background jobs or
//! agents end.

use std::io::BufRead as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    BackgroundEntry, BackgroundEntryState, BackgroundKind, BackgroundWake, Command, CommandEffect,
    CommandIo, CommandSpec, Invocation, Result, SessionOps, WakeOnSession, WakeRequest, Warning,
    readable_time, without_escapes,
};
use tokio::io::AsyncWriteExt as _;

use crate::background::{TOO_MANY_TIMERS, describe_status, line_has};

const NAME: &str = "wake";
/// The commands that start something to wait for. A session has `wake` when it has one.
const STARTS_JOBS: [&str; 2] = ["job", "agent"];
const SUMMARY: &str = "Wait for jobs or agents without `sleep` or polling: it returns at once, you can \
     safely end your turn, and a new turn starts when they end.";
const USAGE: &str = "usage: wake [all | any | <id>...] [--only agents|commands] [--within TIME]
       wake <id> --on-output TEXT [--within TIME]
       wake --in TIME";
/// The shortest and the longest time that `--in` takes.
const TIMES: std::ops::RangeInclusive<Duration> =
    Duration::from_secs(60)..=Duration::from_secs(24 * 3600);
/// The longest line `wake` prints of a log that has the text already.
const LONGEST_LINE: usize = 500;
const HELP: &str = "usage: wake [all | any | <id>...] [--only agents|commands] [--within TIME]
       wake <id> --on-output TEXT [--within TIME]
       wake --in TIME

Have this session woken when background jobs or agents end, or after a time. Prefer it
over `sleep` whenever you have to wait.

wake does not block. Once it prints `wake armed`, you can safely end your turn: a new
turn starts when the wake fires. A wake stays armed until it fires, also when other
turns run first, so there is no need to arm it again or to poll.

What to wait for:
  all            every job and agent now running; the default
  any            the first of them to end
  <id>...        these ones, once all of them have ended
  <session id>   once that session has finished, from `session ls`; its last reply
                 comes with the wake. It doesn't fire while that session waits for the
                 user. Two sessions can't wait for each other.

`all` and `any` skip jobs started with `job start --exclude`. An id never does. Jobs
started after the wake was armed are not part of it.

Options:
  --only agents|commands   narrow all or any to one kind; not with an id
  --within TIME            also wake after TIME, such as 90s, 20m, or 1h, if the wake
                           has not fired by then; nothing is stopped
  --on-output TEXT         wake when a line of the job's log contains TEXT, or when the
                           job ends first; takes the id of one command
  --in TIME                wake after TIME, from 1m to 24h, with nothing to wait for; to
                           look again at something outside this computer

Each look after `--in` costs a turn. When a command can do the waiting, such as one that
polls until a deploy is done, start it with `job start --wake` instead. A session has one
`--in` wake at a time: a new one takes the place of the one before.

TEXT is matched exactly and is case-sensitive. A line that is already in the log
counts: it is printed, and no wake is armed.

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
        // One page covers them, because they differ in what they wait for and no more.
        CommandSpec::new(NAME, SUMMARY, HELP)
            .with_subcommand("all", HELP)
            .with_subcommand("any", HELP)
    }

    /// A wake is the session's own and runs nothing.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "wake: no session is hosting this command").await;
            return Ok(1);
        };
        let redact = |text: &str| session.redact_text(&without_escapes(text));
        let (sessions, rest) = OnSessions::apart(&invocation.argv);
        let parsed = match sessions.ids.is_empty() {
            true => parse(&rest).map(|request| (request, true)),
            // The jobs beside them, when there are any, are a wake of their own.
            false => beside(&rest),
        };
        let (request, has_jobs) = match parsed {
            Ok(parsed) => parsed,
            Err(problem) => {
                say(io.stderr(), &format!("wake: {}\n{USAGE}", redact(&problem))).await;
                return Ok(2);
            }
        };
        if !sessions.ids.is_empty() {
            let armed = sessions.arm(&session, request.within).await;
            let mut code = 0;
            for said in armed {
                match said {
                    Ok(said) => say(io.stdout(), &redact(&said)).await,
                    Err(why) => {
                        say(io.stderr(), &format!("wake: {}", redact(&why))).await;
                        code = 1;
                    }
                }
            }
            if !has_jobs || code != 0 {
                return Ok(code);
            }
        }
        if let Some(problem) = not_a_command(session.as_ref(), &request) {
            say(io.stderr(), &format!("wake: {}\n{USAGE}", redact(&problem))).await;
            return Ok(2);
        }
        if let Some(line) = already_printed(&session, &request).await {
            say(io.stdout(), &line).await;
            return Ok(0);
        }
        let truncated = past_its_cap(session.as_ref(), &request);
        match arm(session.as_ref(), request).await {
            Ok(said) => {
                say(io.stdout(), &redact(&said)).await;
                if let Some(warning) = truncated {
                    say(io.stderr(), &warning).await;
                }
                Ok(0)
            }
            Err(error) => {
                if matches!(&error, servo_agent_plugin_sdk::Error::Invalid(why) if why == TOO_MANY_TIMERS)
                {
                    let warning = Warning::new(
                        "50 timed wakes fired in a row with nothing from you, so Servo stopped \
                         waking itself",
                        "send a message to have it go on",
                    );
                    // A session that keeps no warnings still refuses.
                    let _ = session.log_warning(NAME, &warning).await;
                }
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

/// The job that `--on-output` names, when the request has one and the host holds it.
fn watched(session: &dyn SessionOps, request: &WakeRequest) -> Option<BackgroundEntry> {
    request.output.as_ref()?;
    let BackgroundWake::Jobs(ids) = &request.on else {
        return None;
    };
    let id = ids.first()?;
    session
        .background()?
        .entries()
        .into_iter()
        .find(|entry| entry.id == *id)
}

/// Why `--on-output` cannot be on what it names, when that is an agent.
fn not_a_command(session: &dyn SessionOps, request: &WakeRequest) -> Option<String> {
    let entry = watched(session, request)?;
    (entry.kind == BackgroundKind::Agent).then(|| {
        format!(
            "--on-output reads a command's log, and {} is an agent",
            entry.id
        )
    })
}

/// The first line of the log that has the text, redacted and cut, when one does.
async fn already_printed(session: &Arc<dyn SessionOps>, request: &WakeRequest) -> Option<String> {
    let text = request.output.clone()?;
    let BackgroundEntryState::Command(status) = watched(session.as_ref(), request)?.state else {
        return None;
    };
    let session = Arc::clone(session);
    // A log runs to the size of its cap, which is too much to read on the runtime.
    tokio::task::spawn_blocking(move || {
        let redact = |line: &str| session.redact_text(line);
        first_line_with(&status.log, &text, status.state.is_running(), redact)
    })
    .await
    .ok()?
}

fn first_line_with(
    log: &Path,
    text: &str,
    running: bool,
    redact: impl Fn(&str) -> String,
) -> Option<String> {
    let mut log = std::io::BufReader::new(std::fs::File::open(log).ok()?);
    let mut line = Vec::new();
    loop {
        line.clear();
        if log.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        let read = String::from_utf8_lossy(&line);
        // A line that is still being written is the watcher's to see.
        if !read.ends_with('\n') && running {
            return None;
        }
        if line_has(&read, text, &redact) {
            let shown = redact(&without_escapes(&read));
            return Some(shown.trim_end().chars().take(LONGEST_LINE).collect());
        }
    }
}

/// What to say when the log has grown past what is kept of it.
fn past_its_cap(session: &dyn SessionOps, request: &WakeRequest) -> Option<String> {
    let entry = watched(session, request)?;
    let BackgroundEntryState::Command(status) = &entry.state else {
        return None;
    };
    (status.truncated && status.is_running()).then(|| {
        format!(
            "wake: the log of job {} is past its size cap, so later output is not kept and only \
             the job's end can fire this wake",
            entry.id
        )
    })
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

/// The other sessions that a line names.
struct OnSessions {
    ids: Vec<String>,
    /// Whether they may be of another project.
    all: bool,
}

impl OnSessions {
    /// Take them out of `argv`. The ID of a session begins with `0`, and a job's number never
    /// does.
    fn apart(argv: &[String]) -> (Self, Vec<String>) {
        let mut ids: Vec<String> = Vec::new();
        let mut is_everywhere = false;
        let mut left = Vec::new();
        let mut is_value = false;
        for word in argv {
            let is_id = !is_value && word.starts_with('0');
            let is_all = !is_value && word == "--all";
            is_value = !is_value
                && matches!(
                    word.as_str(),
                    "--on-output" | "--in" | "--within" | "--only"
                );
            if is_id {
                if !ids.iter().any(|id| id.eq_ignore_ascii_case(word)) {
                    ids.push(word.clone());
                }
            } else if is_all {
                is_everywhere = true;
            } else {
                left.push(word.clone());
            }
        }
        if ids.is_empty() && is_everywhere {
            left.push("--all".to_owned());
        }
        let all = is_everywhere;
        (Self { ids, all }, left)
    }

    /// Wait for each of them, and say how that went.
    async fn arm(
        &self,
        session: &Arc<dyn SessionOps>,
        within: Option<Duration>,
    ) -> Vec<std::result::Result<String, String>> {
        let others = match session.other_sessions() {
            Ok(others) => others,
            Err(error) => return vec![Err(error.to_string())],
        };
        let mut said = Vec::new();
        for id in &self.ids {
            said.push(match others.wake_on(id, within, self.all).await {
                Ok(WakeOnSession::Armed(id)) => Ok(format!("wake armed for session {id}")),
                Ok(WakeOnSession::Nothing(line)) => Ok(line),
                Ok(_) => Err(format!("how session {id} stands is not known")),
                Err(error) => Err(error.to_string()),
            });
        }
        said
    }
}

/// What is left of a line that names sessions, and whether it names jobs too.
fn beside(rest: &[String]) -> std::result::Result<(WakeRequest, bool), String> {
    let request = parse(rest)?;
    if request.output.is_some() {
        return Err("--on-output takes the id of one command".to_owned());
    }
    match &request.on {
        BackgroundWake::Jobs(_) => Ok((request, true)),
        BackgroundWake::All if !rest.iter().any(|word| word == "all") => Ok((request, false)),
        BackgroundWake::Timer => {
            Err("--in waits for time alone, so it takes nothing beside it".to_owned())
        }
        BackgroundWake::AllOf(_) | BackgroundWake::AnyOf(_) => {
            Err("--only narrows all or any, not an id".to_owned())
        }
        _ => Err("all and any take no id beside them".to_owned()),
    }
}

fn parse(argv: &[String]) -> std::result::Result<WakeRequest, String> {
    let mut only = None;
    let mut within = None;
    let mut output: Option<String> = None;
    let mut after = None;
    let mut words: Vec<&str> = Vec::new();
    let mut rest = argv.iter();
    while let Some(token) = rest.next() {
        let sought = match token.strip_prefix("--on-output") {
            // The next word is the text, also when it begins with a dash.
            Some("") => Some(rest.next().map(String::as_str).unwrap_or_default()),
            Some(joined) => joined.strip_prefix('='),
            None => None,
        };
        if let Some(text) = sought {
            if text.is_empty() {
                return Err("--on-output takes the text to wait for".to_owned());
            }
            if output.replace(text.to_owned()).is_some() {
                return Err("--on-output was given twice".to_owned());
            }
            continue;
        }
        let timed = match token.strip_prefix("--in") {
            Some("") => Some(rest.next().map(String::as_str).unwrap_or_default()),
            Some(joined) => joined.strip_prefix('='),
            None => None,
        };
        if let Some(value) = timed {
            let Some(time) = time(value).filter(|time| TIMES.contains(time)) else {
                return Err("--in takes a time from 1m to 24h, such as 10m".to_owned());
            };
            if after.replace(time).is_some() {
                return Err("--in was given twice".to_owned());
            }
            continue;
        }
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
    if let Some(time) = after {
        if !words.is_empty() || only.is_some() || within.is_some() || output.is_some() {
            return Err("--in waits for time alone, so it takes nothing beside it".to_owned());
        }
        return Ok(WakeRequest::after(time));
    }
    const ONE: &str = "--on-output takes the id of one command";
    let every = match words.as_slice() {
        [] | ["all"] | ["any"] if output.is_some() => return Err(ONE.to_owned()),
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
            if output.is_some() && unique.len() > 1 {
                return Err(ONE.to_owned());
            }
            return Ok(WakeRequest::new(BackgroundWake::Jobs(unique))
                .with_within(within)
                .with_output(output));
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
        servo_agent_plugin_sdk::Error::Other(
            "this session has no host that could wake it".to_owned(),
        )
    })?;
    let named = match selector {
        BackgroundWake::Jobs(ids) => ids.clone(),
        _ => Vec::new(),
    };
    if let Some((id, starter)) = named
        .iter()
        .find_map(|id| id.rsplit_once('.').map(|(starter, _)| (id, starter)))
    {
        return Err(servo_agent_plugin_sdk::Error::Invalid(format!(
            "agent {id} reports to agent {starter}, which started it; wake on an agent of this \
             session"
        )));
    }
    if let (BackgroundWake::Timer, Some(time)) = (selector, request.within) {
        let before = background.timer();
        background.arm(&request).await?;
        let instead = match before {
            Some(before) => format!(
                ", in place of the one for {}",
                readable_time(before.time.as_secs())
            ),
            None => String::new(),
        };
        return Ok(format!(
            "wake armed in {}{instead}",
            readable_time(time.as_secs())
        ));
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
            BackgroundEntryState::Workflow(_) if by_id => ended.push(format!(
                "workflow {id} tells you by itself when it needs you and when it ends; no wake \
                 armed"
            )),
            _ => {}
        }
    }
    if armed.is_empty() && ended.is_empty() && !unverified.is_empty() {
        return Err(servo_agent_plugin_sdk::Error::Process(
            unverified.join("; "),
        ));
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
