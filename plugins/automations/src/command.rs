//! The model's `automation` command. It looks at the automations and proposes one, and the
//! owner decides.

use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;

use async_trait::async_trait;
use jiff::ZonedDateTime;
use servo_agent_plugin_sdk::{
    Asked, Command, CommandEffect, CommandIo, CommandSpec, Error, Invocation, QuestionReply,
    QuestionRequest, Result, SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

use crate::file::FILE_MAX;
use crate::listing::{Form, plain_table};
use crate::manage::{Automations, Proposal};
use crate::words::uncolored;

/// Neutral on purpose: it says what the command does and never when to use it.
const SUMMARY: &str = "Propose a task that starts by itself, at set times or when something new \
                       turns up, or look at the ones there are. The user sees each proposal and decides.";

const USAGE: &str = "usage: automation propose <file>
       automation enable <name>
       automation ls [--json]
       automation show <name> [--json]";

const HELP: &str = "Run `automation <subcommand> --help` for one of them.

An automation is one file: settings between two `---` lines, then the task. At each of
its times, or for each new thing that a check finds, a new session gets the task, with
nobody there. `automation propose` shows
the user all of a file, and they save it, turn it on, or say no. `automation enable`
asks them to turn on one that is saved.

Read one with `automation show`, or as a file in ~/.servo/automations. Nothing there can
be written but by the user's answer to `automation propose`.

The user's own commands are under `servo automation`, and in /automation. Only they
can turn one off, run it, or remove it.

Exit codes: 0 on success, 2 when a command cannot be read or is refused, 1 for any
other failure.";

const PROPOSE: &str = "usage: automation propose <file>

Show the user the automation in <file>, and wait for their answer. The name of the file
without `.md` is the name of the automation: 1 to 64 lowercase letters, digits, - and _.
A file with the name of one that exists is a change to it. The version that is on goes
on until the user turns the new one on.

Write the file in the session's temporary folder ($TMPDIR). For example:

---
description: Say which new issues need the user
cwd: ~/project
on:
  - cron: \"0 9 * * 1-5\"
limits: { cost: 1 }
---
Read the issues that were opened since yesterday. Say which ones need me, and why, in
at most five lines.

Settings:
  description  what it does, in one line (required)
  cwd          the folder it works in, absolute or under ~/ (required)
  on           a list of what starts it (required). Each entry is one of
                 cron: \"0 9 * * 1-5\"      minute, hour, day, month, weekday, in local time
                 every: 2h                from the time it was turned on
                 once: 2030-01-31T09:00   one time, in local time
                 git: { branch: main }            new commits on a branch of cwd
                 files: { paths: [\"docs/**\"] }   files in cwd that changed
                 session: { ends: true }          a session of the user's in cwd that ended
                 github: { repo: owner/name, event: ci_failed }   see below
                 check: watch-prices.py           what a script prints, see below
               The last five are looked at every 5 minutes, or as `every: 15m` beside them
               says. What is there when it is turned on starts nothing, and neither does
               what an automation did. The run is told what was found.
  goes_to      new (default) for a new session for each run; continue for one session that
               every run goes on in; dispatch to have a small model pick, for each thing that
               was found, an earlier session, a new one, or none
  session      with goes_to: continue, the ID of a session of the user's to go on in
  worktree     true for a git worktree of its own for each new session
  on_ask       when a run needs the user: wait, refuse, or a time to wait (24h)
  model        provider/model; the user's by default
  effort       the model's reasoning effort
  agent        the agent definition it runs as
  permissions  manual, all, or auto, in which a model reviews what no rule decides; the
               user's by default, or manual where that is auto. Without a word from the
               user it is manual, which asks about commands
  limits       cost (2) and day_cost (10) in US dollars, day_runs (20), time (1h), and
               for a model without a known price tokens and day_tokens
  missed       once (default) or skip, for times when the computer was off
  tell         always, problems (default), or never
  workflow     a workflow that each run starts, in place of the task: there is no text below
               the settings then, and goes_to stays new
  inputs       what the workflow gets, as { name: value }. {{item.title}}, {{item.text}},
               {{item.url}}, and {{item.id}} in a value stand for what was found

A time that the user gave without AM or PM, such as \"at 5\": look at the time now with
`date`, and take the reading that fits the task and their day. For one time that is the
next 5 o'clock, unless that is in the night. When both readings make sense, ask with
`ask-user` before you propose it.

A check script is a Python or Node file next to <file>, for what no other entry can look
up. The user sees all of it. It starts with a line such as `#!/usr/bin/env python3` and
prints one JSON object on a line for each thing that is there now:
  {\"id\": \"order-41\", \"title\": \"Price fell below 40\", \"text\": \"...\", \"url\": \"...\"}
Each `id` that was not there before starts one run; id and title are required. It exits
with 0, also when there is nothing, and has 60 seconds. It has the standard library only,
and its working folder for notes. It reads no other file, reaches no host, and gets no
secret unless these stand beside `check`:
  reads: [~/data/prices.csv]    hosts: [api.example.com]    secrets: [shop-token]
A host is reached over HTTPS at port 443. The secret shop-token comes as $SHOP_TOKEN.
Try the script here before you propose it. Without a sandbox on this computer a script
is refused.

The entry github asks with the login of the user's gh. Its event is one of
  ci_failed          a check failed on an open pull request or the default branch. The run
                     gets two more tries when its own fix fails too
  review_requested   the user's review was asked for
  assigned           an issue or pull request was assigned to the user, also by themselves
  labeled            an issue or pull request got a label, which `label: bug` names
  commented          somebody wrote a comment
Take the event that is what the user asked for. When none is, such as for a merge, do not
take one that is close to it: tell them what can be watched, and offer a check script or a
look at set times instead.
`mine: true` keeps to pull requests and issues of the user's. A run gets text only of people
who can write to the repository, unless `by: anyone` stands there too.

A run has no memory of this conversation, so the task says everything it needs. It gets
the last answer of the run before it.

Exit codes: 0 when it was saved, 1 when the user said no or for another failure, 2 when
the file is refused.";

const ENABLE: &str = "usage: automation enable <name>

Ask the user to turn on an automation that is off or was changed, and wait for their
answer. They see all of it first, or what is different since they approved it. Use this
when they want one on: they answer here, and need no other command. It is not a step
after `automation propose`, which has asked them that already.

Exit codes: 0 when it is on, 1 when the user said no or for another failure, 2 when it
cannot be turned on.";

const LS: &str = "usage: automation ls [--json]

List the user's automations: whether each is on, when it runs next, how its last run
ended, and what it cost today.

Exit codes: 0 on success, 2 for bad usage, 1 for any other failure.";

const SHOW: &str = "usage: automation show <name> [--json]

Print an automation's settings, its task, its script, how it stands, and its last runs. To change
it, write a file with the same name and use `automation propose`.

Exit codes: 0 on success, 2 for bad usage or an unknown name, 1 for any other failure.";

/// The choices under a proposal. The last one changes nothing.
pub(crate) const ON: &str = "Save and turn on";
pub(crate) const SAVE: &str = "Save";
pub(crate) const NO: &str = "No";

/// The choice under one that is saved already.
pub(crate) const TURN_ON: &str = "Turn on";

pub(crate) struct AutomationCommand {
    automations: Automations,
}

impl AutomationCommand {
    pub(crate) fn new(automations: Automations) -> Self {
        Self { automations }
    }

    async fn answer(&self, invocation: &Invocation, io: &mut CommandIo) -> Result<String> {
        let now = ZonedDateTime::now();
        let refused = Error::Invalid;
        match parse(&invocation.argv).map_err(refused)? {
            Request::Propose(file) => self.propose(file, invocation, io, &now).await,
            Request::Enable(name) => self.enable(name, invocation, io, &now).await,
            Request::Ls { json } => {
                let list = self.automations.ls(&now, form(json)).await;
                list.map_err(Error::Other)
            }
            Request::Show { name, json } => {
                self.automations.file(name).map_err(refused)?;
                self.automations
                    .show(name, &now, form(json))
                    .await
                    .map_err(refused)
            }
        }
    }

    async fn propose(
        &self,
        file: &str,
        invocation: &Invocation,
        io: &mut CommandIo,
        now: &ZonedDateTime,
    ) -> Result<String> {
        let refused = Error::Invalid;
        let session = attended(invocation).map_err(refused)?;
        // Read once. The page, what is saved, and what is approved are all this text.
        let path = invocation.cwd.join(file);
        let own = self.automations.scratch(&session.id());
        let (name, text) = read(&path, &own, session).map_err(refused)?;
        let beside = |file: &str| read_text(&path.with_file_name(file), &own, session);
        let proposal = self.automations.propose(&name, text, beside, now).await;
        let proposal = proposal.map_err(refused)?;
        confined(&proposal).map_err(refused)?;
        let question = format!("Save the automation {name}?");
        let chosen = ask(question, &[ON, SAVE, NO], &proposal, invocation, io).await?;
        match chosen.as_deref() {
            Some(ON) => {
                let now = ZonedDateTime::now();
                let next = self.automations.turn_on(&proposal, &now).await;
                let next = next.map_err(Error::Other)?;
                Ok(format!("The user turned {name} on. {next}.\n"))
            }
            Some(SAVE) => {
                self.automations.save(&proposal).map_err(Error::Other)?;
                Ok(format!(
                    "The user saved {name} and chose not to turn it on now, so do not ask them \
                     again. If they say later that they want it on, use automation enable {name}.\n"
                ))
            }
            _ => Err(Error::Other(REFUSED.to_owned())),
        }
    }

    async fn enable(
        &self,
        name: &str,
        invocation: &Invocation,
        io: &mut CommandIo,
        now: &ZonedDateTime,
    ) -> Result<String> {
        attended(invocation).map_err(Error::Invalid)?;
        let proposal = self.automations.saved(name, now).await;
        let proposal = proposal.map_err(Error::Invalid)?;
        confined(&proposal).map_err(Error::Invalid)?;
        let question = format!("Turn on the automation {name}?");
        let chosen = ask(question, &[TURN_ON, NO], &proposal, invocation, io).await?;
        if chosen.as_deref() != Some(TURN_ON) {
            return Err(Error::Other(format!(
                "the user said no, so {name} was not turned on"
            )));
        }
        let now = ZonedDateTime::now();
        let next = self.automations.turn_on(&proposal, &now).await;
        let next = next.map_err(Error::Other)?;
        Ok(format!("The user turned {name} on. {next}.\n"))
    }
}

fn form(json: bool) -> Form<'static> {
    match json {
        true => Form::Json,
        false => Form::Text(&uncolored, plain_table),
    }
}

/// The session of `invocation`, when it is one in which the owner can be asked to turn an
/// automation on.
fn attended(invocation: &Invocation) -> std::result::Result<&dyn SessionOps, String> {
    let session = invocation.session.as_deref();
    let session = session.ok_or("no session is hosting this command")?;
    if session.depth() > 0 {
        return Err(
            "an agent cannot propose an automation or turn one on; say in your answer what \
             it should be"
                .to_owned(),
        );
    }
    if session.automation().is_some() {
        return Err("a run of an automation cannot propose another one or turn one on".to_owned());
    }
    Ok(session)
}

/// Refuse a `proposal` with a script that nothing would hold, because the model can have
/// written it.
fn confined(proposal: &Proposal) -> std::result::Result<(), String> {
    match proposal.unconfined() {
        None => Ok(()),
        Some(file) => Err(format!(
            "no sandbox would hold {file} here, so you cannot propose it; the user can put both \
             files in ~/.servo/automations and run servo automation enable {}",
            proposal.name()
        )),
    }
}

/// Show the owner all of `proposal`, and wait for which of `choices` they take. The last one
/// changes nothing, as does no answer.
async fn ask(
    question: String,
    choices: &[&str],
    proposal: &Proposal,
    invocation: &Invocation,
    io: &mut CommandIo,
) -> Result<Option<String>> {
    let choices = choices.iter().map(ToString::to_string).collect();
    let request = QuestionRequest::new(question)
        .with_choices(choices, false)
        .with_page(proposal.page().clone());
    // The limit on the call is for a command that hangs, and not for a person who reads.
    let paused = invocation.pause_timeout();
    let asked = io.ask_question(&request).await?;
    drop(paused);
    if asked == Asked::Declined {
        return Ok(None);
    }
    Ok(match asked.answer()? {
        QuestionReply::AnsweredChoices { choices, .. } => choices.into_iter().next(),
        _ => None,
    })
}

const REFUSED: &str = "the user said no, so nothing was saved; ask what should be different";

#[async_trait]
impl Command for AutomationCommand {
    fn spec(&self) -> CommandSpec {
        [
            ("propose", PROPOSE),
            ("enable", ENABLE),
            ("ls", LS),
            ("show", SHOW),
        ]
        .into_iter()
        .fold(
            CommandSpec::new("automation", SUMMARY, format!("{USAGE}\n\n{HELP}")),
            |spec, (name, help)| spec.with_subcommand(name, help),
        )
    }

    /// What is proposed is the owner's to decide, and nothing changes before that.
    fn honors_read_only(&self) -> bool {
        true
    }

    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let session = invocation.session.clone();
        let redact = |text: &str| match &session {
            Some(session) => session.redact_text(text),
            None => text.to_owned(),
        };
        match self.answer(&invocation, &mut io).await {
            Ok(text) => {
                say(io.stdout(), &redact(&text)).await;
                Ok(0)
            }
            Err(error) => {
                let message = redact(error.message());
                say(io.stderr(), &format!("automation: {message}\n")).await;
                Ok(match error {
                    Error::Invalid(_) => 2,
                    _ => 1,
                })
            }
        }
    }
}

async fn say(out: &mut (dyn AsyncWrite + Send + Unpin), text: &str) {
    // The caller can have closed its end, and then nobody is left to tell.
    let _ = out.write_all(text.as_bytes()).await;
    let _ = out.flush().await;
}

/// The name and the text of the automation in the file at `path`. What the model's own
/// commands may not read is refused, because this reads it for them. `own` is the folder for
/// temporary files that they have among those of the sessions, which are closed.
fn read(
    path: &Path,
    own: &Path,
    session: &dyn SessionOps,
) -> std::result::Result<(String, String), String> {
    let shown = path.display();
    let named = path.file_name().and_then(|name| name.to_str());
    let name = named.and_then(|name| name.strip_suffix(".md"));
    let name = name.ok_or_else(|| {
        format!("{shown} must end in .md; the rest of its name is the automation's name")
    })?;
    crate::file::check_name(name)?;
    Ok((name.to_owned(), read_text(path, own, session)?))
}

/// The text of the file at `path`, in the same way.
fn read_text(
    path: &Path,
    own: &Path,
    session: &dyn SessionOps,
) -> std::result::Result<String, String> {
    let shown = path.display();
    let cannot = |error: std::io::Error| format!("{shown} could not be read: {error}");
    let meta = fs::symlink_metadata(path).map_err(cannot)?;
    if !meta.is_file() {
        return Err(format!("{shown} is not a file, or is a link to one"));
    }
    let real = fs::canonicalize(path).map_err(cannot)?;
    let own = fs::canonicalize(own).ok();
    let own = own.filter(|own| real.starts_with(own));
    let opened = |denied: &Path| own.as_ref().is_some_and(|own| own.starts_with(denied));
    let allowed = |real: &Path| match session.read_denied() {
        Some(denied) => !denied
            .iter()
            .any(|denied| real.starts_with(denied) && !opened(denied)),
        None => session.cwd().is_some_and(|cwd| real.starts_with(cwd)),
    };
    if !allowed(&real) {
        return Err(format!("{shown} is closed to this session"));
    }
    let mut text = Vec::new();
    let file = File::open(&real).map_err(cannot)?;
    let most = FILE_MAX as u64 + 1;
    file.take(most).read_to_end(&mut text).map_err(cannot)?;
    // A folder on the way can have become a link meanwhile.
    if fs::canonicalize(&real).map_err(cannot)? != real {
        return Err(format!("{shown} changed while it was read"));
    }
    if text.len() > FILE_MAX {
        return Err(format!("{shown} is larger than {} KiB", FILE_MAX / 1024));
    }
    String::from_utf8(text).map_err(|_| format!("{shown} is not text"))
}

#[derive(Debug, PartialEq, Eq)]
enum Request<'a> {
    Propose(&'a str),
    Enable(&'a str),
    Ls { json: bool },
    Show { name: &'a str, json: bool },
}

fn parse(argv: &[String]) -> std::result::Result<Request<'_>, String> {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    match words[..] {
        ["propose", file] if !file.starts_with('-') => Ok(Request::Propose(file)),
        ["enable", name] if !name.starts_with('-') => Ok(Request::Enable(name)),
        ["ls"] => Ok(Request::Ls { json: false }),
        ["ls", "--json"] => Ok(Request::Ls { json: true }),
        ["show", name] if !name.starts_with('-') => Ok(Request::Show { name, json: false }),
        ["show", name, "--json"] | ["show", "--json", name] => {
            Ok(Request::Show { name, json: true })
        }
        ["propose" | "enable" | "ls" | "show", ..] => Err(format!(
            "the arguments of {} could not be read\n{USAGE}",
            words[0]
        )),
        [] => Err(format!("expected a subcommand\n{USAGE}")),
        [other, ..] => Err(format!(
            "{other} is not something that you can do here; only the user can, with servo \
             automation\n{USAGE}"
        )),
    }
}

#[cfg(test)]
mod tests;
