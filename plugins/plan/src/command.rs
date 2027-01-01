//! The `plan` command, with which the model plans with the owner and keeps the tasks.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::TaskState;
use servo_agent_plugin_sdk::{Command, CommandEffect, CommandIo, CommandSpec, Invocation, Result};
use tokio::io::AsyncWriteExt as _;

use crate::help::{HELP, USAGE};
use crate::settings::ModelStarts;
use crate::tasks::Place;
use crate::track::{Hub, Said, Track};
use crate::words::SUMMARY;

pub(crate) struct PlanCommand(pub(crate) Arc<Hub>);

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Start(String),
    Propose(String),
    Mark {
        numbers: Vec<String>,
        state: TaskState,
        why: Option<String>,
    },
    Add {
        words: String,
        place: Place,
    },
    Show {
        source: bool,
    },
    Cancel(String),
}

fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let (first, rest) = argv.split_first().ok_or("expected a subcommand")?;
    let words = |rest: &[String]| rest.join(" ").trim().to_owned();
    let needs = |rest: &[String], what: &str| {
        let words = words(rest);
        match words.is_empty() {
            true => Err(format!("{first} needs {what}")),
            false => Ok(words),
        }
    };
    let with_why = |state| {
        let (number, why) = rest
            .split_first()
            .ok_or_else(|| format!("{first} needs a task and why"))?;
        if !is_number(number) {
            return Err(format!("{number} is no number of a task"));
        }
        Ok(Request::Mark {
            numbers: vec![number.clone()],
            state,
            why: Some(needs(why, "to say why")?),
        })
    };
    let all = |state| {
        if rest.is_empty() {
            return Err(format!("{first} needs the numbers of the tasks"));
        }
        if let Some(other) = rest.iter().find(|number| !is_number(number)) {
            return Err(format!("{other} is no number of a task"));
        }
        Ok(Request::Mark {
            numbers: rest.to_vec(),
            state,
            why: None,
        })
    };
    match first.as_str() {
        "start" => Ok(Request::Start(needs(rest, "to say why")?)),
        "propose" => Ok(Request::Propose(words(rest))),
        "done" => all(TaskState::Done),
        "open" => all(TaskState::Open),
        "fail" => with_why(TaskState::Failed),
        "drop" => with_why(TaskState::Dropped),
        "wait" => with_why(TaskState::Waiting),
        "add" => {
            let (place, rest) = match rest {
                [flag, number, rest @ ..] if flag == "--under" => {
                    (Place::Under(number.clone()), rest)
                }
                [flag, number, rest @ ..] if flag == "--before" => {
                    (Place::Before(number.clone()), rest)
                }
                rest => (Place::End, rest),
            };
            if let Some(flag) = rest.first().filter(|word| word.starts_with("--")) {
                return Err(format!("add has no {flag}"));
            }
            Ok(Request::Add {
                words: needs(rest, "the task")?,
                place,
            })
        }
        "show" => match rest {
            [] => Ok(Request::Show { source: false }),
            [flag] if flag == "--source" => Ok(Request::Show { source: true }),
            _ => Err("show takes only --source".to_owned()),
        },
        "cancel" => Ok(Request::Cancel(needs(rest, "to say why")?)),
        other => Err(format!("there is no {other}")),
    }
}

/// Whether `word` looks like `1.2`, with or without a dot at its end.
fn is_number(word: &str) -> bool {
    let word = word.strip_suffix('.').unwrap_or(word);
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    word.split('.').all(digits)
}

#[async_trait]
impl Command for PlanCommand {
    fn spec(&self) -> CommandSpec {
        let spec = CommandSpec::new("plan", SUMMARY, HELP);
        match self.0.model_starts() {
            // The model learns of it with the message that `/plan` adds.
            ModelStarts::Never => spec.unlisted(),
            _ => spec,
        }
    }

    fn requires_owner(&self) -> bool {
        true
    }

    /// It changes nothing in the project, and has to work while that is held.
    fn honors_read_only(&self) -> bool {
        true
    }

    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let says = format!("plan: {problem}\n{USAGE}\n");
                let _ = io.stderr().write_all(says.as_bytes()).await;
                return Ok(2);
            }
        };
        let session = invocation.session.as_ref();
        let ctx = session.and_then(|session| session.plugin_ctx(crate::ID));
        let said = match ctx {
            None => Err("this session can't have a plan".to_owned()),
            Some(ctx) => {
                let track = self.0.track(&ctx);
                run(&track, request, self.0.model_starts()).await
            }
        };
        let (code, says) = match said {
            Ok(says) => (0, format!("{says}\n")),
            Err(problem) => (1, format!("plan: {problem}\n")),
        };
        let says = session.map_or(says.clone(), |session| session.redact_text(&says));
        let _ = match code {
            0 => io.stdout().write_all(says.as_bytes()).await,
            _ => io.stderr().write_all(says.as_bytes()).await,
        };
        Ok(code)
    }
}

async fn run(track: &Arc<Track>, request: Request, starts: ModelStarts) -> Said<String> {
    match request {
        Request::Start(why) => track.start_for_model(starts, &why).await,
        Request::Propose(why) => track.propose(&why).await,
        Request::Mark {
            numbers,
            state,
            why,
        } => track.mark(&numbers, state, why.as_deref()).await,
        Request::Add { words, place } => track.add(&words, &place).await,
        Request::Show { source } => track.list(source),
        Request::Cancel(why) => track.leave(&why).await,
    }
}

#[cfg(test)]
mod tests;
