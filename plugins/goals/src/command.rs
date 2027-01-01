//! The `goal` command, with which the model says that the goal is met, or that it needs the
//! owner.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{Command, CommandEffect, CommandIo, CommandSpec, Invocation, Result};
use tokio::io::AsyncWriteExt as _;

use crate::track::{Hub, Said, Track, now_ms};
use crate::words::{self, dollars};

const USAGE: &str = "usage: goal show
       goal done EVIDENCE
       goal blocked QUESTION";

const HELP: &str = "usage: goal show
       goal done EVIDENCE
       goal blocked QUESTION

Works with the goal that the user set for this session. Until it is met, Servo starts another
turn whenever one ends.

show     Prints the goal, what is still missing, and how much of its limits is used.
done     Says that all of the goal is true. EVIDENCE says how you know. Servo runs the user's
         check, if there is one, and a second model compares EVIDENCE with the commands that
         this session ran and the files that changed. So run what proves it first. When
         something is missing, it says what.
blocked  Asks the user. For when only they can decide something, or when the goal can't be
         met. Their next message goes on with it.

It sets no goal and changes none. Only the user can, with /goal.

Exit codes: 0 on success, 2 for bad usage, 1 when the goal is not met and for anything else.";

pub(crate) struct GoalCommand(pub(crate) Arc<Hub>);

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Show,
    Done(String),
    Blocked(String),
}

fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let (first, rest) = argv.split_first().ok_or("expected a subcommand")?;
    let rest = rest.join(" ").trim().to_owned();
    match (first.as_str(), rest.is_empty()) {
        ("show", true) => Ok(Request::Show),
        ("show", false) => Err("show takes nothing".to_owned()),
        ("done", false) => Ok(Request::Done(rest)),
        ("done", true) => Err("done needs how you know".to_owned()),
        ("blocked", false) => Ok(Request::Blocked(rest)),
        ("blocked", true) => Err("blocked needs a question".to_owned()),
        (other, _) => Err(format!("there is no {other}")),
    }
}

#[async_trait]
impl Command for GoalCommand {
    fn spec(&self) -> CommandSpec {
        let summary = "Say that the user's goal is met, or ask them about it.";
        CommandSpec::new("goal", summary, HELP).unlisted()
    }

    fn requires_owner(&self) -> bool {
        true
    }

    /// The check of the owner is held to what the session may write.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// The check that `done` runs is the owner's own, and it runs in the session's sandbox.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let says = format!("goal: {problem}\n{USAGE}\n");
                let _ = io.stderr().write_all(says.as_bytes()).await;
                return Ok(2);
            }
        };
        let session = invocation.session.as_ref();
        let track = session.and_then(|session| self.0.known(&session.id()));
        let said = match track {
            None => Err("this session has no goal".to_owned()),
            Some(track) => run(&track, request, &invocation).await,
        };
        let (code, says) = match said {
            Ok(says) => (0, format!("{says}\n")),
            Err(problem) => (1, format!("goal: {problem}\n")),
        };
        let says = session.map_or(says.clone(), |session| session.redact_text(&says));
        let _ = match code {
            0 => io.stdout().write_all(says.as_bytes()).await,
            _ => io.stderr().write_all(says.as_bytes()).await,
        };
        Ok(code)
    }
}

async fn run(track: &Arc<Track>, request: Request, invocation: &Invocation) -> Said<String> {
    match request {
        Request::Show => show(track),
        Request::Blocked(question) => track.blocked(&question),
        Request::Done(claim) => {
            // The check and the second model have a pace of their own.
            let _paused = invocation.pause_timeout();
            tokio::select! {
                said = track.done(&claim) => said,
                () = invocation.cancel.cancelled() => Err("interrupted".to_owned()),
            }
        }
    }
}

fn show(track: &Track) -> Said<String> {
    let goal = track.open().ok_or("this session has no goal")?;
    let mut says = format!("{}\n\nState: {}\n", goal.text, goal.stands.name());
    if !goal.missing.is_empty() {
        says.push_str(&format!("Still missing: {}\n", goal.missing));
    }
    if let Some(check) = &goal.check {
        let how = match goal.checked {
            Some(true) => "succeeded when it was last run",
            Some(false) => "failed when it was last run",
            None => "not run yet",
        };
        says.push_str(&format!("The user's check: {check} ({how})\n"));
    }
    if goal.priced {
        let (spent, most) = (dollars(goal.spent), dollars(goal.most_cost));
        says.push_str(&format!("Spent: {spent} of {most}\n"));
    }
    says.push_str(&format!(
        "Turns that Servo started: {} of {}\nTime: {}",
        goal.started,
        goal.most_turns,
        words::time(goal.took(now_ms()))
    ));
    Ok(says)
}

#[cfg(test)]
mod tests;
