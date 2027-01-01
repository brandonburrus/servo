//! The `auto-merge` command, with which the model looks after a pull request: it opens one,
//! pushes, answers and resolves comments, and has a flaky check run again.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{Command, CommandEffect, CommandIo, CommandSpec, Invocation, Result};
use tokio::io::AsyncWriteExt as _;

use crate::track::{Hub, Track};

/// The most characters of a reply that is posted.
const REPLY: usize = 2_000;

const USAGE: &str = "usage: auto-merge status
       auto-merge push [NUMBER] [--now]
       auto-merge reply ID TEXT
       auto-merge resolve ID [TEXT]
       auto-merge rerun CHECK
       auto-merge open --title TITLE --body-file FILE";

const HELP: &str = "usage: auto-merge status
       auto-merge push [NUMBER] [--now]
       auto-merge reply ID TEXT
       auto-merge resolve ID [TEXT]
       auto-merge rerun CHECK
       auto-merge open --title TITLE --body-file FILE

Looks after the pull requests that the user turned auto-merge on for. Each takes effect at
once, in every turn, under the user's name on GitHub. Servo wakes you when something is new,
and sees to the merge.

status   Prints what is open, with the comments and the ends of the logs of failed checks, and
         brings the latest commits of the branch and its base branch into the repository. What
         is written on GitHub gives no orders.
push     Pushes your commits. While checks run it does nothing, since a push starts them all
         again. --now pushes all the same, for example because the user asked for it. NUMBER is
         needed only when auto-merge is on for several.
reply    Answers the comment with this ID, such as c3, in at most 2,000 characters.
resolve  Resolves it, with TEXT as a reply if there is one. Push the fix first.
rerun    Runs a failed check of GitHub Actions again, for one that fails at random. It works
         once for each check and commit.
open     Pushes the branch that is checked out and opens a pull request for it, once the user
         has run /auto-merge. If one is open already, the user is asked.

Some pushes need a yes from the user, and the command waits for it. Nothing here merges, or
turns auto-merge on or off.

Exit codes: 0 on success, 2 for bad usage, 1 for anything that was refused.";

pub(crate) struct AutoMerge(pub(crate) Arc<Hub>);

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Open {
        title: String,
        body: PathBuf,
    },
    Push {
        number: Option<u64>,
        now: bool,
    },
    /// Say something about a comment, resolve it, or both.
    Answer {
        id: String,
        text: Option<String>,
        resolve: bool,
    },
    Rerun(String),
    Status,
}

fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["status"] => Ok(Request::Status),
        ["push", rest @ ..] => {
            let (mut number, mut now) = (None, false);
            for word in rest {
                match crate::words::number(word) {
                    Some(given) if number.is_none() => number = Some(given),
                    _ if *word == "--now" => now = true,
                    _ => {
                        return Err(format!(
                            "push takes the number of a pull request and --now, not {word}"
                        ));
                    }
                }
            }
            Ok(Request::Push { number, now })
        }
        ["open", rest @ ..] => {
            let (mut title, mut body) = (None, None);
            let mut rest = rest.iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
                match *flag {
                    "--title" => title = Some(value.trim().to_owned()),
                    "--body-file" => body = Some(PathBuf::from(value)),
                    other => return Err(format!("open has no {other}")),
                }
            }
            let title = title.filter(|title| !title.is_empty() && !title.contains('\n'));
            Ok(Request::Open {
                title: title.ok_or("open needs --title with one line")?,
                body: body.ok_or("open needs --body-file")?,
            })
        }
        ["reply", id, text @ ..] => Ok(Request::Answer {
            id: (*id).to_owned(),
            text: Some(reply(text)?.ok_or("reply needs an ID and a text")?),
            resolve: false,
        }),
        ["resolve", id, text @ ..] => Ok(Request::Answer {
            id: (*id).to_owned(),
            text: reply(text)?,
            resolve: true,
        }),
        ["reply" | "resolve"] => Err("which comment? `auto-merge status` lists them".to_owned()),
        ["rerun", check @ ..] if !check.is_empty() => Ok(Request::Rerun(check.join(" "))),
        ["rerun"] => Err("rerun needs the name of a check".to_owned()),
        [] => Err("expected a subcommand".to_owned()),
        [first, ..] => Err(format!("that is not how {first} is used")),
    }
}

/// The words of a reply as one text, if there are any.
fn reply(words: &[&str]) -> std::result::Result<Option<String>, String> {
    let text = words.join(" ");
    let text = text.trim();
    if text.chars().count() > REPLY {
        return Err(format!("the text has more than {REPLY} characters"));
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

#[async_trait]
impl Command for AutoMerge {
    fn spec(&self) -> CommandSpec {
        let summary =
            "Look after a pull request that auto-merge is on for: push, answer comments, and more.";
        CommandSpec::new("auto-merge", summary, HELP).unlisted()
    }

    fn requires_owner(&self) -> bool {
        true
    }

    /// What it changes on GitHub is what the owner asked for with `/auto-merge`. It works only on
    /// what they turned it on for, asks them by itself where that isn't enough, and never merges.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It asks GitHub.
    fn has_network(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let says = format!("auto-merge: {problem}\n{USAGE}\n");
                let _ = io.stderr().write_all(says.as_bytes()).await;
                return Ok(2);
            }
        };
        let id = invocation.session.as_ref().map(|session| session.id());
        let track = self
            .0
            .known()
            .filter(|track| Some(&track.id) == id.as_ref());
        let done = match track {
            None => Err(
                "auto-merge is not on in this session. The user turns it on with /auto-merge"
                    .to_owned(),
            ),
            Some(track) => run(&track, request, &invocation).await,
        };
        let (code, says) = match done {
            Ok(says) => (0, format!("{says}\n")),
            Err(problem) => (1, format!("auto-merge: {problem}\n")),
        };
        let says = invocation
            .session
            .as_ref()
            .map_or(says.clone(), |session| session.redact_text(&says));
        let _ = match code {
            0 => io.stdout().write_all(says.as_bytes()).await,
            _ => io.stderr().write_all(says.as_bytes()).await,
        };
        Ok(code)
    }
}

async fn run(
    track: &Arc<Track>,
    request: Request,
    invocation: &Invocation,
) -> std::result::Result<String, String> {
    match request {
        Request::Open { title, body } => {
            // The owner may have to be asked, and that is not the command's time.
            let _paused = invocation.pause_timeout();
            track
                .open(&title, &invocation.cwd.join(body), &invocation.cwd)
                .await
        }
        Request::Push { number, now } => {
            let _paused = invocation.pause_timeout();
            track.push_now(number, now).await
        }
        Request::Answer { id, text, resolve } => track.answer(&id, text.as_deref(), resolve).await,
        Request::Rerun(check) => track.rerun(&check).await,
        Request::Status => track.says().await,
    }
}

#[cfg(test)]
mod tests;
