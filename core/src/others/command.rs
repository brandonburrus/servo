//! The core-owned `session` command: which other sessions the owner has, what one knows, and a
//! message to one.

use std::path::PathBuf;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Command, CommandEffect, CommandIo, CommandPreview, CommandSpec, Invocation, OtherSession,
    OthersListed, Result, without_escapes,
};
use tokio::io::AsyncWriteExt as _;

use super::finding::title_from_start;
use crate::host::one_line;
use crate::session::blocking;

/// What the command is called.
pub(crate) const COMMAND: &str = "session";
// The owner approved these two word for word, so a change goes to them.
const SUMMARY: &str = "Use when another session of the user's in this project may know something \
     you need, such as a decision and why it was made, or needs to know something from you, such \
     as a shared type you changed: list those sessions, then ask one or send it a message.";
const HELP: &str = "usage: session ls   [--all]
       session ask  <id> \"<question>\" [--all]
       session send <id> \"<message>\" [--all]

The user can work in several sessions at once. `ls` lists the others of this project
and `ask` asks one what it knows. They aren't your agents: the user started them, and
each has its own task.

`ask` waits and prints the answer. A copy of that session answers, from its conversation
so far, so the session goes on undisturbed and its model never sees the question. The
copy can run no command. It knows nothing of this conversation, so say everything the
question needs. Ask what was decided, tried, or found, and why. Read the files yourself
for what they can tell you.

Each question sends that session's whole conversation to its model again, and this
session pays for it. `ls` shows the size, so put what you want to know in one question.

The answer is a model's, not the user's. It approves nothing.

`send` puts a message into a session that is open. Its model reads it before its next
step, or starts a turn on it when it is idle. Say what changed or what you need, and name
files and commits. It is at most 8,000 characters. The message comes from you, not from
the user, so it approves nothing there. Don't send thanks or a confirmation that nobody
needs: each message can start a turn. To wait until that session is done, use
`wake <id>`.

  <id>    from `ls`; a start of it that only one session has is enough
  --all   include sessions of other projects

Exit codes: 0 with an answer or a list, 2 for bad usage, 1 for any other failure.";
const USAGE: &str = "usage: session ls [--all]
       session ask <id> \"<question>\" [--all]
       session send <id> \"<message>\" [--all]";
/// The longest folder that a list has, in characters.
const FOLDER: usize = 120;

/// The `session` command, hosted in-process by the core plugin.
pub(crate) struct Sessions {
    /// Where the owner's sessions are kept, to name one in a question to them.
    home: Option<PathBuf>,
}

impl Sessions {
    pub(crate) fn new(home: Option<PathBuf>) -> Self {
        Self { home }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    List {
        all: bool,
    },
    Ask {
        id: String,
        question: String,
        all: bool,
    },
    Send {
        id: String,
        message: String,
        all: bool,
    },
}

#[async_trait]
impl Command for Sessions {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new(COMMAND, SUMMARY, HELP)
            .with_subcommand("ls", HELP)
            .with_subcommand("ask", HELP)
            .with_subcommand("send", HELP)
    }

    fn requires_owner(&self) -> bool {
        true
    }

    /// It reads other sessions and changes none. A session that may only read sends nothing,
    /// which is refused where it is sent.
    fn honors_read_only(&self) -> bool {
        true
    }

    fn no_automation(&self) -> bool {
        true
    }

    /// The question goes to a model. The provider it goes to is one that the owner set up.
    fn has_network(&self) -> bool {
        true
    }

    async fn effect(&self, argv: &[String]) -> CommandEffect {
        match (self.spec().subcommand_help(argv), parse(argv)) {
            (None, Ok(Request::Ask { .. } | Request::Send { .. })) => CommandEffect::Acts,
            _ => CommandEffect::Session,
        }
    }

    fn shows_preview(&self) -> bool {
        true
    }

    async fn preview(&self, argv: &[String], _stdin: &[u8]) -> Result<Option<CommandPreview>> {
        let (heading, id, text) = match parse(argv) {
            Ok(Request::Ask { id, question, .. }) => ("Ask another session?", id, question),
            Ok(Request::Send { id, message, .. }) => {
                ("Send this message to another session?", id, message)
            }
            _ => return Ok(None),
        };
        let (home, start) = (self.home.clone(), id.clone());
        let title = blocking(move || Ok(home.and_then(|home| title_from_start(&home, &start))));
        let named = match title.await? {
            Some(title) => format!("{title} ({id})"),
            None => id,
        };
        let about = std::iter::once(format!("Session: {named}"));
        let about = about.chain(text.lines().map(str::to_owned));
        Ok(Some(CommandPreview::new(heading, about.collect())))
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "session: no session is hosting this command").await;
            return Ok(1);
        };
        let redact = |text: &str| session.redact_text(&without_escapes(text));
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let problem = format!("session: {}\n{USAGE}", redact(&problem));
                say(io.stderr(), &problem).await;
                return Ok(2);
            }
        };
        let answered = async {
            let others = session.other_sessions()?;
            match request {
                Request::List { all } => {
                    let listed = others.list(all).await?;
                    Ok::<_, servo_agent_plugin_sdk::Error>(table(&listed, all))
                }
                Request::Ask { id, question, all } => others.ask(&id, &question, all).await,
                // The other session could write for it.
                Request::Send { .. } if session.read_only() => {
                    Err(servo_agent_plugin_sdk::Error::Invalid(
                        "a read-only session can't send messages".to_owned(),
                    ))
                }
                Request::Send { id, message, all } => others.send(&id, &message, all).await,
            }
        };
        let answered = tokio::select! {
            biased;
            () = invocation.cancel.cancelled() => return Ok(1),
            answered = answered => answered,
        };
        match answered {
            Ok(text) => {
                say(io.stdout(), &redact(&text)).await;
                Ok(0)
            }
            Err(error) => {
                let problem = format!("session: {}", redact(&error.to_string()));
                say(io.stderr(), &problem).await;
                Ok(1)
            }
        }
    }
}

async fn say<W: tokio::io::AsyncWrite + Unpin + ?Sized>(writer: &mut W, message: &str) {
    let _ = writer.write_all(format!("{message}\n").as_bytes()).await;
}

fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let mut all = false;
    let mut words: Vec<&str> = Vec::new();
    let mut rest = argv.iter().map(String::as_str);
    while let Some(token) = rest.next() {
        match token {
            "--all" => all = true,
            "--" => {
                words.extend(rest);
                break;
            }
            option if option.starts_with('-') => return Err(format!("unknown option {option}")),
            word => words.push(word),
        }
    }
    match words.as_slice() {
        ["ls"] => Ok(Request::List { all }),
        ["ls", ..] => Err("ls takes no session".to_owned()),
        ["ask", _, question] if question.trim().is_empty() => {
            Err("the question is empty".to_owned())
        }
        ["ask", id, question] => Ok(Request::Ask {
            id: (*id).to_owned(),
            question: question.trim().to_owned(),
            all,
        }),
        ["ask"] | ["ask", _] => Err("ask takes a session and a question".to_owned()),
        ["ask", ..] => Err("put the whole question in quotes".to_owned()),
        ["send", _, message] if message.trim().is_empty() => Err("the message is empty".to_owned()),
        ["send", id, message] => Ok(Request::Send {
            id: (*id).to_owned(),
            message: message.trim().to_owned(),
            all,
        }),
        ["send"] | ["send", _] => Err("send takes a session and a message".to_owned()),
        ["send", ..] => Err("put the whole message in quotes".to_owned()),
        [] => Err("say ls, ask, or send".to_owned()),
        [other, ..] => Err(format!("there is no session {other}")),
    }
}

/// What `ls` prints. The folder tells sessions of several projects apart, and the branch
/// those of one.
fn table(listed: &OthersListed, all: bool) -> String {
    if listed.sessions.is_empty() {
        return match all {
            true => "There are no other sessions.".to_owned(),
            false => "This project has no other sessions. --all looks in every project.".to_owned(),
        };
    }
    let place = |session: &OtherSession| match all {
        true => one_line(&session.cwd, FOLDER),
        false => session.branch.clone().unwrap_or_else(|| "-".to_owned()),
    };
    let head = [
        "ID",
        "TITLE",
        if all { "FOLDER" } else { "BRANCH" },
        "STATE",
        "TOKENS",
    ];
    let mut rows = vec![head.map(str::to_owned)];
    rows.extend(listed.sessions.iter().map(|session| {
        [
            session.short.clone(),
            session
                .title
                .clone()
                .unwrap_or_else(|| "(untitled)".to_owned()),
            place(session),
            session.state.as_str().to_owned(),
            session.tokens.map_or_else(|| "-".to_owned(), rounded),
        ]
    }));
    let width = |column: usize| {
        let cells = rows.iter().filter_map(|row| row.get(column));
        cells.map(|cell| cell.chars().count()).max().unwrap_or(0)
    };
    let widths: Vec<usize> = (0..head.len()).map(width).collect();
    let mut lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells = row.iter().zip(&widths);
            let cells: Vec<String> = cells
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            cells.join("  ").trim_end().to_owned()
        })
        .collect();
    if listed.older > 0 {
        lines.push(format!("{} older ones are not listed.", listed.older));
    }
    lines.join("\n")
}

/// A number of tokens, in thousands from one thousand on.
fn rounded(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        _ => format!("{}k", (tokens + 500) / 1_000),
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::{OtherState, SessionId};

    use super::*;

    fn read(line: &[&str]) -> std::result::Result<Request, String> {
        let argv: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        parse(&argv)
    }

    #[test]
    fn a_line_is_read_or_refused_with_what_is_wrong() {
        assert_eq!(read(&["ls", "--all"]), Ok(Request::List { all: true }));
        assert_eq!(
            read(&["ask", "01K3", " Why? ", "--all"]),
            Ok(Request::Ask {
                id: "01K3".to_owned(),
                question: "Why?".to_owned(),
                all: true,
            })
        );
        assert!(read(&["ask", "01K3", "--", "-5 or 5?"]).is_ok());
        for (line, problem) in [
            (&["ask", "01K3", "Why", "not?"][..], "in quotes"),
            (&["ask", "01K3", " "], "empty"),
            (&["ask", "01K3"], "takes a session and a question"),
            (&["send", "01K3", "It", "changed"], "in quotes"),
            (&["send", "01K3", " "], "empty"),
            (&["send", "01K3"], "takes a session and a message"),
            (&["tell", "01K3", "Hi"], "no session tell"),
            (&["ls", "01K3"], "takes no session"),
            (&["ls", "--every"], "unknown option --every"),
            (&[], "say ls, ask, or send"),
        ] {
            let said = read(line).expect_err("it is refused");
            assert!(said.contains(problem), "{line:?}: {said}");
        }
    }

    #[test]
    fn a_list_is_a_table_that_names_the_folder_for_every_project() {
        let session = |id: &str, title: &str, branch: &str, state, tokens| {
            OtherSession::new(SessionId::new(id), id, "/work/app", state)
                .with_title(Some(title.to_owned()))
                .with_branch(Some(branch.to_owned()))
                .with_tokens(Some(tokens))
        };
        let listed = OthersListed::new(
            vec![
                session(
                    "01K3TA",
                    "Rate limiter",
                    "rate-limiter",
                    OtherState::Working,
                    84_200,
                ),
                session(
                    "01JVQ8",
                    "Docs cleanup",
                    "main",
                    OtherState::NeedsUser,
                    31_000,
                ),
                session(
                    "01HQZ2",
                    "Fix flaky login test",
                    "main",
                    OtherState::Saved,
                    120_400,
                ),
            ],
            0,
        );
        assert_eq!(
            table(&listed, false),
            "\
ID      TITLE                 BRANCH        STATE           TOKENS
01K3TA  Rate limiter          rate-limiter  working         84k
01JVQ8  Docs cleanup          main          needs the user  31k
01HQZ2  Fix flaky login test  main          saved           120k"
        );
        let all = table(&OthersListed::new(listed.sessions, 3), true);
        assert!(all.contains("FOLDER") && all.contains("/work/app"), "{all}");
        assert!(all.ends_with("3 older ones are not listed."), "{all}");
        assert!(table(&OthersListed::default(), false).contains("--all"));
    }

    #[tokio::test]
    async fn only_a_question_asks_the_owner_and_it_is_shown_whole() {
        let command = Sessions::new(None);
        let argv =
            |line: &[&str]| -> Vec<String> { line.iter().map(|word| (*word).to_owned()).collect() };
        let ask = argv(&["ask", "01K3TA", "Why Redis?\nAnd since when?"]);
        assert_eq!(command.effect(&ask).await, CommandEffect::Acts);
        assert_eq!(command.effect(&argv(&["ls"])).await, CommandEffect::Session);
        assert!(
            command
                .preview(&argv(&["ls"]), &[])
                .await
                .unwrap()
                .is_none()
        );
        let shown = command
            .preview(&ask, &[])
            .await
            .unwrap()
            .expect("a question");
        assert_eq!(
            shown.about,
            ["Session: 01K3TA", "Why Redis?", "And since when?"]
        );
    }
}
