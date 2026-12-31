//! The `browser` command, which an app carries out.

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use servo_agent_sdk::{
    Audience, BrowserDone, BrowserLink, Command, CommandEffect, CommandIo, CommandSpec, Error,
    Invocation, Result, WorkOrigin,
};
use tokio::io::AsyncWriteExt as _;

use crate::pages;

const NAME: &str = "browser";
const SUMMARY: &str = "Use a web page in the user's Servo app: open, read, click, type";

pub(crate) struct BrowserCommand(pub(crate) BrowserLink);

/// Whether `argv` only asks how the command is used.
fn asks_help(argv: &[Option<String>]) -> bool {
    let words: Vec<Option<&str>> = argv.iter().map(Option::as_deref).collect();
    matches!(
        words.as_slice(),
        [Some("--help" | "-h")] | [Some(_), Some("--help" | "-h")]
    )
}

impl BrowserCommand {
    async fn run(&self, invocation: Invocation) -> Result<BrowserDone> {
        let session = invocation
            .session
            .clone()
            .ok_or_else(|| Error::Invalid("browser works only in a session".to_owned()))?;
        // Not only by its audience: an agent can be given a command by name.
        if matches!(
            session.work_origin(),
            Some(WorkOrigin::Agent | WorkOrigin::Nested | WorkOrigin::Automation)
        ) {
            return Err(Error::Invalid(
                "only the session that the user talks to can use the browser".to_owned(),
            ));
        }
        let cwd = invocation.cwd.to_str().ok_or_else(|| {
            Error::Invalid("the name of this folder cannot be passed to the browser".to_owned())
        })?;
        // The owner can be asked about a site, or be signing in, for as long as it takes. The
        // app has a time limit for everything else.
        let _paused = invocation.pause_timeout();
        let (call_id, args) = (invocation.call_id.clone(), invocation.argv.clone());
        let ran = self
            .0
            .run(session, call_id, args, cwd, invocation.cancel.clone());
        ran.await
    }
}

#[async_trait]
impl Command for BrowserCommand {
    fn spec(&self) -> CommandSpec {
        let whole = CommandSpec::new(NAME, SUMMARY, pages::HELP);
        pages::PAGES
            .into_iter()
            .fold(whole, |spec, (name, help)| spec.with_subcommand(name, help))
    }

    fn audience(&self) -> Audience {
        Audience::Coordinator
    }

    fn available(&self) -> bool {
        self.0.is_offered()
    }

    /// It changes nothing of the project.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// The owner is asked about each site, in every mode, so nothing else asks.
    async fn effect(&self, _: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// A script that could run it would reach the network through a site that is allowed.
    fn model_only(&self, argv: &[Option<String>]) -> bool {
        !asks_help(argv)
    }

    fn has_model_only(&self) -> bool {
        true
    }

    /// The browser is a program outside the sandbox.
    fn has_network(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let done = match self.run(invocation).await {
            Ok(done) => done,
            Err(error) => BrowserDone::new(1, "", problem(&error)),
        };
        let done = match done.picture.as_deref().map(|it| hand_over(&io, it)) {
            Some(Err(error)) => BrowserDone::new(1, "", unseen(&error)),
            _ => done,
        };
        let out = io.stdout().write_all(done.stdout.as_bytes()).await;
        let err = io.stderr().write_all(done.stderr.as_bytes()).await;
        out.and(err)
            .map_err(|error| Error::Other(format!("could not write the output: {error}")))?;
        Ok(i32::from(done.exit))
    }
}

/// Give the model `picture`, which came as base64.
fn hand_over(io: &CommandIo, picture: &str) -> Result<()> {
    let bytes = STANDARD
        .decode(picture)
        .map_err(|error| Error::Other(format!("the app sent a broken picture: {error}")))?;
    io.picture("page.jpg", bytes)
}

/// What the model reads instead of a picture that it cannot get.
fn unseen(error: &Error) -> String {
    format!(
        "error: {}\nhint: `browser read` gives the page as text\n",
        error.message()
    )
}

/// What the model reads when the browser could not be used at all.
fn problem(error: &Error) -> String {
    let said = error.message();
    let hint = match said.contains("is not running") {
        true => "hint: ask the user to open it\n",
        false => "",
    };
    format!("error: {said}\n{hint}")
}
