//! The `browser` command, which an app carries out.

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use servo_agent_plugin_sdk::helpers::words::asks_help;
use servo_agent_plugin_sdk::{
    Audience, BrowserDone, BrowserLink, Command, CommandEffect, CommandIo, CommandSpec, Error,
    Invocation, Picture, PictureToShow, Result, WorkOrigin,
};
use tokio::io::AsyncWriteExt as _;

use crate::pages;

const NAME: &str = "browser";
const SUMMARY: &str = "Use a web page in the user's Servo app: open, read, click, type";

pub(crate) struct BrowserCommand(pub(crate) BrowserLink);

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

    async fn invoke(&self, mut invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let show = match Show::taken_from(&mut invocation.argv) {
            Ok(show) => show,
            Err(what) => {
                let text = format!("error: {what}\nhint: `browser picture --help` says how\n");
                return said(&mut io, &BrowserDone::new(2, "", text)).await;
            }
        };
        let done = match self.run(invocation).await {
            Ok(done) => done,
            Err(error) => BrowserDone::new(1, "", problem(&error)),
        };
        let done = match done.picture.as_deref() {
            Some(picture) => match hand_over(&mut io, picture, show).await {
                Err(error) => BrowserDone::new(1, "", unseen(&error)),
                Ok(told) => BrowserDone::new(done.exit, done.stdout + &told, done.stderr),
            },
            None => done,
        };
        said(&mut io, &done).await
    }
}

async fn said(io: &mut CommandIo, done: &BrowserDone) -> Result<i32> {
    let out = io.stdout().write_all(done.stdout.as_bytes()).await;
    let err = io.stderr().write_all(done.stderr.as_bytes()).await;
    out.and(err)
        .map_err(|error| Error::Other(format!("could not write the output: {error}")))?;
    Ok(i32::from(done.exit))
}

/// That the user is to see the picture too, and what is said about it. The app knows nothing
/// of it.
#[derive(Debug, PartialEq, Eq)]
struct Show {
    caption: Option<String>,
}

impl Show {
    /// Take the options about it out of the words after `browser`.
    fn taken_from(argv: &mut Vec<String>) -> std::result::Result<Option<Self>, String> {
        if argv.first().is_none_or(|first| first != "picture") {
            return Ok(None);
        }
        let mut rest = Vec::with_capacity(argv.len());
        let (mut is_shown, mut caption) = (false, None);
        let mut words = std::mem::take(argv).into_iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--show" => is_shown = true,
                "-c" | "--caption" => {
                    caption = Some(words.next().ok_or_else(|| format!("{word} needs a text"))?);
                }
                option if option.starts_with("--caption=") => {
                    caption = Some(option["--caption=".len()..].to_owned());
                }
                "--" => {
                    rest.push(word);
                    rest.extend(words.by_ref());
                }
                _ => rest.push(word),
            }
        }
        *argv = rest;
        if caption.is_some() && !is_shown {
            return Err("-c goes with --show".to_owned());
        }
        let one_line = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let caption = caption.map(one_line).filter(|text| !text.is_empty());
        Ok(is_shown.then_some(Self { caption }))
    }
}

const PAGE: &str = "page.jpg";

/// Give the model `picture`, which came as base64, and the user too when it is to `show` it.
/// Says what the model reads about that. One that the model can't see can still be shown.
async fn hand_over(io: &mut CommandIo, picture: &str, show: Option<Show>) -> Result<String> {
    let bytes = STANDARD
        .decode(picture)
        .map_err(|error| Error::Other(format!("the app sent a broken picture: {error}")))?;
    let told = match show {
        Some(Show { caption }) => {
            let picture = PictureToShow::new(PAGE, bytes.clone()).with_caption(caption);
            let shown = io.show(vec![picture], false).await.pictures.pop();
            let missing = || Err(Error::Other("the picture could not be shown".to_owned()));
            let (width, height) = shown.unwrap_or_else(missing)?;
            let told = format!("{PAGE}: shown to the user, {width} x {height}\n");
            if io.picture_refusal().is_some() {
                return Ok(told);
            }
            told
        }
        None => String::new(),
    };
    let seen = io.pictures(vec![Picture::new(PAGE, bytes)]).await;
    seen.into_iter().collect::<Result<Vec<_>>>().map(|_| told)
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
