//! The commands a plugin installs, and the call it answers when the model runs one.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::AsyncWrite;

use crate::CancellationToken;
use crate::Result;
use crate::picture::{Picture, PictureToShow, PicturesForUser, ShownPicture};
use crate::protocol::{Asked, CallId, QuestionId, QuestionOutcome, QuestionRequest};
use crate::session::SessionOps;

/// Everything the model can be told about a command without running it.
///
/// The summary is the index line, so it is the one field with a size rule: the
/// index is a prompt contribution, and a command whose summary is a paragraph
/// spends the session's budget on itself. `help` is printed for `--help`, and a
/// subcommand's for `<subcommand> --help`; neither is ever in the prompt.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct CommandSpec {
    /// The name on `PATH`, matching `^[a-z][a-z0-9-]{1,31}$`.
    pub name: String,
    /// One line for the index: when to reach for the command. Sixty words at most.
    pub summary: String,
    /// The full text of `--help`.
    pub help: String,
    /// Extra caller environment variables this command may see, beyond the
    /// always-present `SERVO_*` set. Empty by default.
    pub env_allowlist: Vec<String>,
    /// The subcommands that have a help text of their own. Empty by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subcommands: Vec<SubcommandSpec>,
    /// Whether the model's index of commands leaves it out, because it works only when
    /// something else told the model about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlisted: bool,
}

/// One subcommand of a [`CommandSpec`], and what its `--help` prints.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct SubcommandSpec {
    /// The word after the command's name, such as `start`.
    pub name: String,
    /// The full text of `<command> <name> --help`.
    pub help: String,
}

impl CommandSpec {
    /// Build a spec.
    pub fn new(
        name: impl Into<String>,
        summary: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            summary: summary.into(),
            help: help.into(),
            env_allowlist: Vec::new(),
            subcommands: Vec::new(),
            unlisted: false,
        }
    }

    /// Leave it out of the index of commands in the model's prompt.
    #[must_use]
    pub fn unlisted(mut self) -> Self {
        self.unlisted = true;
        self
    }

    /// Have the host answer `<command> <name> --help` and `<command> <name> -h`
    /// with `help`.
    #[must_use]
    pub fn with_subcommand(mut self, name: impl Into<String>, help: impl Into<String>) -> Self {
        self.subcommands.push(SubcommandSpec {
            name: name.into(),
            help: help.into(),
        });
        self
    }

    /// The help of the subcommand that `argv` asks about: a subcommand of this spec
    /// with `--help` or `-h` right after it and nothing else.
    ///
    /// A flag anywhere later is the subcommand's own argument, as in
    /// `job start -- npm --help`.
    #[must_use]
    pub fn subcommand_help(&self, argv: &[String]) -> Option<&str> {
        let [name, flag] = argv else {
            return None;
        };
        if flag != "--help" && flag != "-h" {
            return None;
        }
        self.subcommands
            .iter()
            .find(|subcommand| subcommand.name == *name)
            .map(|subcommand| subcommand.help.as_str())
    }

    /// Allow the named caller environment variables through to this command.
    #[must_use]
    pub fn with_env_allowlist<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.env_allowlist = names.into_iter().map(Into::into).collect();
        self
    }

    /// Whether `name` is a valid environment variable name.
    #[must_use]
    pub fn is_valid_env_name(name: &str) -> bool {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// How many words the summary spends. The index rule is counted this way.
    #[must_use]
    pub fn summary_words(&self) -> usize {
        self.summary.split_whitespace().count()
    }

    /// The summary as the index renders it: one line, whatever the author wrote.
    ///
    /// Every run of whitespace becomes one space, so a summary can be wrapped at
    /// the margin in the source and still be a single index line. The host does
    /// this rather than trusting plugins to, because one newline in one summary
    /// breaks the shape of the whole section.
    #[must_use]
    pub fn one_line_summary(&self) -> String {
        self.summary
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Whether `name` is a command name the host can put on `PATH`.
    ///
    /// The shape is `^[a-z][a-z0-9-]{1,31}$`: lower case, no leading digit, because
    /// this is a program name the model types, and short, because it is also an
    /// index line.
    #[must_use]
    pub fn is_valid_name(name: &str) -> bool {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        first.is_ascii_lowercase()
            && (2..=32).contains(&name.chars().count())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }

    /// Whether `name` is a spelling a slash command can answer to.
    ///
    /// A spelling is typed after a `/` and never resolved on `PATH`, so it is not a
    /// program name and has no reason to be shaped like one. It takes the character
    /// set a person can type and nothing else: `/q` is a spelling `/quit` carries
    /// while `q` is not a program name.
    #[must_use]
    pub fn is_valid_spelling(name: &str) -> bool {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        first.is_ascii_lowercase()
            && (1..=32).contains(&name.chars().count())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }

    /// Whether `name` is one that a part of an Agent Plugin has: the name of the plugin and
    /// that of the part, with those of the folders between them, as in `demo:db:migrate`.
    ///
    /// Each is at most 64 lower-case letters, digits, dots, hyphens, and underscores, and does
    /// not begin with a dot or a hyphen.
    #[must_use]
    pub fn is_valid_packaged_spelling(name: &str) -> bool {
        name.contains(':')
            && name.split(':').all(|part| {
                (1..=64).contains(&part.len())
                    && !part.starts_with(['-', '.'])
                    && part
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-._".contains(c))
            })
    }

    /// Whether `name` is the command of an MCP server in an Agent Plugin, `mcp-` with the
    /// names of both. It is a command like any other, and longer than one is otherwise,
    /// because the owner did not choose those names.
    #[must_use]
    pub fn is_valid_packaged_name(name: &str) -> bool {
        name.len() <= 64
            && name.strip_prefix("mcp-").is_some_and(|rest| {
                !rest.is_empty()
                    && rest
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            })
    }

    /// Whether `name` is a spelling that a command of a
    /// [`SlashCommandSource`](crate::SlashCommandSource) can answer to.
    #[must_use]
    pub fn is_valid_sourced_spelling(name: &str) -> bool {
        name.split_once(':').is_some_and(|(of, name)| {
            Self::is_valid_spelling(of)
                && (1..=128).contains(&name.len())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
        })
    }
}

/// What running a command can change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandEffect {
    /// Nothing beyond the session it runs in, such as reading the context or
    /// stopping a job the session started.
    Session,
    /// Something a read-only session may not do. The command refuses it there by
    /// itself, so in one the owner is not asked about it: their yes would do nothing.
    /// Anywhere else, and from a command that does not say that it
    /// [honors read-only](Command::honors_read_only), it is the same as
    /// [`Acts`](CommandEffect::Acts).
    Writes,
    /// Something outside it, or nobody can say.
    #[default]
    Acts,
}

/// A command, hosted in-process and reached through its shim on `PATH`.
///
/// `--help` and `-h` as the only argument never reach [`invoke`](Command::invoke):
/// the host answers them from [`CommandSpec::help`], so the help text and the help
/// output cannot drift apart, unless the command overrides [`help`](Command::help)
/// because its help is only known at run time. The same flags right after a
/// subcommand that the spec has are answered from that subcommand's help.
#[async_trait]
pub trait Command: Send + Sync {
    /// The name, summary, and help text. Called once, when the command registers;
    /// the host keeps the result and answers every later question from it.
    fn spec(&self) -> CommandSpec;

    /// Whether this command is only visible where a person can answer for the
    /// session, such as the TUI. Such a command is absent from a headless or
    /// child session's index, shims, and dispatcher.
    fn requires_owner(&self) -> bool {
        false
    }

    /// Whether this command is only there in a run of an automation, where nobody may be
    /// looking. It is absent from the index, shims, and dispatcher of every other session,
    /// and of the agents of a run. A run that goes on in another session has it there until
    /// it is over, and a message says so in place of the index.
    fn automation_only(&self) -> bool {
        false
    }

    /// Whether this command is left out of a run of an automation, which may act on a
    /// stranger's text. It is absent from the index, shims, and dispatcher of a session that an
    /// automation started. A run that goes on in another session finds it there, so the command
    /// refuses by itself while [one is at work](crate::SessionRef::automation).
    fn no_automation(&self) -> bool {
        false
    }

    /// What a session has to be [opened for](crate::NewSession::purpose) to have this command.
    /// It is absent from the index, shims, and dispatcher of every other session, of a fork
    /// of one that has it, and of the agents that one starts. A resume keeps it.
    fn purpose(&self) -> Option<&str> {
        None
    }

    /// Whether the command can be used now, for one that comes and goes with something
    /// outside the session, such as an app. The host asks before each request to the model.
    /// A session that is under way gets the command without a reload, and keeps its system
    /// prompt: a message tells the model that the command is there, or no longer. It must
    /// answer at once.
    fn available(&self) -> bool {
        true
    }

    /// Where the command that `argv` starts begins in it, when this one starts
    /// another: `Some(2)` for `start -- npm install`.
    ///
    /// A permission entry for the inner command then holds for it here too. It
    /// is asked about every call, so it must only read `argv`.
    fn starts(&self, _argv: &[String]) -> Option<usize> {
        None
    }

    /// What running this command with `argv` can change.
    ///
    /// In the `manual` permission mode a command that only touches the session
    /// runs without a question. One that does not say is treated as acting. The
    /// host asks only when nothing else settled the command, so an answer may
    /// take a moment, such as connecting to a server to read a tool's tags.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Acts
    }

    /// What the owner reads before this runs in a session that has
    /// [only this command](crate::NewSession::only_command): everything that it would send or
    /// change. `None` shows them the line and what it reads from standard input. An error is
    /// what the model is told in place of a question, about a call that cannot work.
    async fn preview(&self, _argv: &[String], _stdin: &[u8]) -> Result<Option<CommandPreview>> {
        Ok(None)
    }

    /// Whether the owner is asked before every call with `argv`, whatever the permission mode
    /// and the rules say. They read the [`preview`](Command::preview) of it, and an answer
    /// holds for that one call.
    fn always_asks(&self, _argv: &[String]) -> bool {
        false
    }

    /// Whether the owner reads the [`preview`](Command::preview) in every session, in place of
    /// the line, when the mode has them asked about this command.
    fn shows_preview(&self) -> bool {
        false
    }

    /// Whether this command, with the arguments after its name, may only be used
    /// from the model's own `bash` line. `None` is a word known only when the line
    /// runs. What it reads from standard input has to be written out there too, in a
    /// here-document. A line that names such a command is parsed in every mode.
    fn model_only(&self, _argv: &[Option<String>]) -> bool {
        false
    }

    /// Whether running this command can send something over the network from outside the
    /// sandbox. A run that is held to no network is refused it.
    fn has_network(&self) -> bool {
        false
    }

    /// Whether this command can be one that [`model_only`](Command::model_only)
    /// refuses for some arguments. A session with none never parses a line only
    /// for this check.
    fn has_model_only(&self) -> bool {
        false
    }

    /// Whether this command keeps to read-only in a session that has no write
    /// access to its project.
    ///
    /// A command runs in the host, outside the sandbox, so nothing else can hold it
    /// to that. One that answers `false` is not offered to a read-only session. One
    /// that answers `true` reads [`Invocation::read_only`] and refuses what would
    /// change the project.
    fn honors_read_only(&self) -> bool {
        false
    }

    /// Whether the command may ask the owner a question when an agent runs it.
    ///
    /// The question then goes to the surface that has the top session open, under the name of
    /// the agent. Of a command that answers `false`, nobody is asked there.
    fn asks_for_agents(&self) -> bool {
        false
    }

    /// Which sessions the command is for.
    fn audience(&self) -> Audience {
        Audience::Every
    }

    /// Run the command. The return value is the process exit code.
    ///
    /// The host cancels [`invocation.cancel`](Invocation::cancel) when the call
    /// is interrupted, its connection hangs up, or the session closes. A command
    /// that runs children should stop them when it observes cancellation; the
    /// host gives it a bounded grace period before aborting the future.
    async fn invoke(&self, invocation: Invocation, io: CommandIo) -> Result<i32>;

    /// Answer a lone `--help` or `-h` from something only known now, such as the
    /// tools a server reports once connected.
    ///
    /// The host asks every command, and `Ok(None)` (the default) leaves the answer to
    /// [`CommandSpec::help`], printed with exit code 0. `Ok(Some(code))` says the
    /// command wrote its own help to `io` and exits with `code`. A command that
    /// returns `Ok(None)` must not have written anything, or the output doubles.
    async fn help(&self, _invocation: Invocation, _io: CommandIo) -> Result<Option<i32>> {
        Ok(None)
    }
}

/// What a command would do, for the owner to decide on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommandPreview {
    /// What they are asked, in one line.
    pub question: String,
    /// What would happen, a line each.
    pub about: Vec<String>,
}

impl CommandPreview {
    #[must_use]
    pub fn new(question: impl Into<String>, about: Vec<String>) -> Self {
        Self {
            question: question.into(),
            about,
        }
    }
}

/// Which sessions a command is offered to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Audience {
    /// Every session, as far as its own list of commands allows.
    Every,
    /// A session that a person or a script started, and an agent that hands back what it
    /// found through its [assignment](crate::Assigner). Such an agent has the command
    /// whatever its list of commands says. No other agent has it.
    Coordinator,
}

/// What a caller asked for: the argv after the program name, and where from.
///
/// The first four fields are the caller's, not the session's: a command runs in the
/// cwd of the `bash` call that reached it, with the environment that call was
/// given. `session` is the one thing that is the session's, because a command that
/// starts a child needs a handle to the session it is running in.
#[non_exhaustive]
#[derive(Clone)]
pub struct Invocation {
    /// The arguments, `argv[0]` excluded: `["world"]` for `hello world`.
    pub argv: Vec<String>,
    /// The directory the caller was in.
    pub cwd: PathBuf,
    /// The caller's environment, including the `SERVO_*` variables the host sets.
    pub env: BTreeMap<String, String>,
    /// The caller's stdin, when it was not `/dev/null` and fit the size cap.
    pub stdin: Option<Vec<u8>>,
    /// The session this command is running inside, when a session hosts it.
    pub session: Option<Arc<dyn SessionOps>>,
    /// The `bash` call this was invoked from, while that call is running. A
    /// command that starts a job passes it on, so what the owner allowed for the
    /// call holds for the job.
    pub call_id: Option<CallId>,
    /// Cancelled when the call, connection, or session that is running this
    /// command goes away. A command with child processes stops them itself (or
    /// through its executor) when it observes this.
    pub cancel: CancellationToken,
    /// Whether the session has no write access to its project.
    pub read_only: bool,
    /// The clock of the `bash` call that is waiting for this command, when there is
    /// one. Read through [`pause_timeout`](Invocation::pause_timeout).
    timeout: Option<Arc<dyn CallTimeout>>,
}

/// The clock a `bash` call is timed out by.
pub trait CallTimeout: Send + Sync {
    /// Stop the clock until what this returns is dropped. `None` when the call is no
    /// longer running.
    fn pause(&self) -> Option<TimeoutPaused>;
}

/// Holds a call's timeout off for as long as it is kept.
#[must_use = "the timeout runs again as soon as this is dropped"]
pub struct TimeoutPaused(#[allow(dead_code)] Box<dyn std::any::Any + Send + Sync>);

impl TimeoutPaused {
    /// Wrap whatever keeps the clock stopped until it is dropped.
    pub fn new(guard: impl Send + Sync + 'static) -> Self {
        Self(Box::new(guard))
    }
}

impl fmt::Debug for TimeoutPaused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TimeoutPaused")
    }
}

impl Invocation {
    /// A call with no environment, no stdin, no session, and a fresh
    /// cancellation token.
    #[must_use]
    pub fn new(argv: Vec<String>, cwd: PathBuf) -> Self {
        Self {
            argv,
            cwd,
            env: BTreeMap::new(),
            stdin: None,
            session: None,
            call_id: None,
            cancel: CancellationToken::new(),
            read_only: false,
            timeout: None,
        }
    }

    /// Whether a person typed this themselves, and not a model or one of its scripts.
    ///
    /// The host of a session settles the variable that says so for every command it runs,
    /// whatever the caller sent.
    #[must_use]
    pub fn by_person(&self) -> bool {
        !self.env.contains_key("SERVO_BASH")
    }

    /// Hold off the timeout of the `bash` call that is waiting for this command, for
    /// a command that waits on something with a pace of its own.
    ///
    /// `None` when no call is waiting, which is also when there is no timeout to
    /// hold off.
    pub fn pause_timeout(&self) -> Option<TimeoutPaused> {
        self.timeout.as_ref().and_then(|timeout| timeout.pause())
    }

    /// The clock of the call that is waiting.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Arc<dyn CallTimeout>) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Whether the session has no write access to its project.
    #[must_use]
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// The caller's environment: what a shim on `PATH` would have inherited, plus
    /// the `SERVO_*` variables the host adds.
    #[must_use]
    pub fn with_env(mut self, env: BTreeMap<String, String>) -> Self {
        self.env = env;
        self
    }

    /// The caller's stdin, when it piped something that fit the size cap.
    #[must_use]
    pub fn with_stdin(mut self, stdin: Vec<u8>) -> Self {
        self.stdin = Some(stdin);
        self
    }

    /// The session the command runs inside.
    #[must_use]
    pub fn with_session(mut self, session: Arc<dyn SessionOps>) -> Self {
        self.session = Some(session);
        self
    }

    /// The `bash` call it was invoked from.
    #[must_use]
    pub fn with_call_id(mut self, call_id: Option<CallId>) -> Self {
        self.call_id = call_id;
        self
    }

    /// The token that is cancelled when this invocation should stop.
    #[must_use]
    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }
}

impl fmt::Debug for Invocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invocation")
            .field("argv", &self.argv)
            .field("cwd", &self.cwd)
            .field("env", &self.env)
            .field("stdin", &self.stdin)
            .field("session", &self.session.as_deref())
            .field("call_id", &self.call_id)
            .field("cancelled", &self.cancel.is_cancelled())
            .field("read_only", &self.read_only)
            .finish()
    }
}

/// The session handle, the call, and the cancellation token are context, so two calls that
/// differ only in them are the same call.
impl PartialEq for Invocation {
    fn eq(&self, other: &Self) -> bool {
        self.argv == other.argv
            && self.cwd == other.cwd
            && self.env == other.env
            && self.stdin == other.stdin
            && self.read_only == other.read_only
            && self.session.as_ref().map(|session| session.id())
                == other.session.as_ref().map(|session| session.id())
    }
}

impl Eq for Invocation {}

/// Where a command writes while it runs.
///
/// Bytes go back over the socket as they are written, so a command that streams is
/// one the model can watch the way it watches `bash` output. Nothing here is a
/// buffer to return: a command that finishes without writing anything says nothing.
/// The host service through which a command asks the owner a question.
///
/// The dispatcher supplies one only for a live model bash call on an
/// owner-capable surface. Command authors reach it through
/// [`CommandIo::ask_question`], not by building this trait themselves.
#[async_trait]
pub trait QuestionHost: Send + Sync {
    /// Ask one question and wait for what becomes of it. Fails for a question that cannot
    /// be put, such as a blank one.
    async fn ask_question(&self, request: &QuestionRequest) -> Result<Asked>;

    /// The command waits for the answer to a question that another command asked.
    fn waits_for_answer(&self) {}

    /// Take back a question that waits. Says what became of it, which is
    /// [`QuestionOutcome::Withdrawn`] when this call withdrew it, and nothing for one that
    /// never waited.
    fn take_back(&self, _question: &QuestionId) -> Option<QuestionOutcome> {
        None
    }
}

const NO_PICTURES: &str = "no model can see a picture from this command";
const NONE_TO_SHOW: &str = "the user can be shown no picture from this command";

/// The host service that hands a command's pictures to the model and to the user.
///
/// The dispatcher supplies one for a model bash call. Command authors reach it through
/// [`CommandIo::pictures`] and [`CommandIo::show`], not by building this trait themselves.
#[async_trait]
pub trait PictureHost: Send + Sync {
    /// Why no picture is taken at all, when none is.
    fn refusal(&self) -> Option<String> {
        None
    }

    /// Make each picture fit and take it, in this order, or say why not.
    async fn pictures(&self, pictures: Vec<Picture>) -> Vec<Result<ShownPicture>>;

    /// Why the user can be shown no picture at all, when none is.
    fn show_refusal(&self) -> Option<String> {
        Some(NONE_TO_SHOW.to_owned())
    }

    /// Show the user these pictures side by side, or laid over each other to `compare` two.
    async fn show(&self, pictures: Vec<PictureToShow>, _compare: bool) -> PicturesForUser {
        shown_none(&pictures)
    }
}

fn shown_none(pictures: &[PictureToShow]) -> PicturesForUser {
    let refused = |_| Err(crate::Error::Invalid(NONE_TO_SHOW.to_owned()));
    PicturesForUser::new(pictures.iter().map(refused).collect(), false)
}

/// The host service that reads a file as a program of the call would.
///
/// The dispatcher supplies one for a model bash call. Command authors reach it through
/// [`CommandIo::read_file`], not by building this trait themselves.
#[async_trait]
pub trait FileHost: Send + Sync {
    /// The bytes of `path`, seen from the directory `cwd`. Fails for more than `most`.
    async fn read_file(&self, cwd: &Path, path: &str, most: usize) -> Result<Vec<u8>>;
}

#[non_exhaustive]
pub struct CommandIo {
    stdout: Box<dyn AsyncWrite + Send + Unpin>,
    stderr: Box<dyn AsyncWrite + Send + Unpin>,
    question_host: Option<Arc<dyn QuestionHost>>,
    picture_host: Option<Arc<dyn PictureHost>>,
    file_host: Option<Arc<dyn FileHost>>,
}

impl CommandIo {
    /// Wrap the two sinks the host is streaming into.
    pub fn new(
        stdout: impl AsyncWrite + Send + Unpin + 'static,
        stderr: impl AsyncWrite + Send + Unpin + 'static,
    ) -> Self {
        Self {
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
            question_host: None,
            picture_host: None,
            file_host: None,
        }
    }

    /// Supply the host service that hands pictures to the model and to the user.
    #[must_use]
    pub fn with_picture_host(mut self, host: Arc<dyn PictureHost>) -> Self {
        self.picture_host = Some(host);
        self
    }

    /// Why the model can be shown no picture from here, when it cannot.
    ///
    /// A command that has to do work for its pictures asks this first. The reason can be
    /// shown to the model: it takes no pictures, or the command is in a job.
    #[must_use]
    pub fn picture_refusal(&self) -> Option<String> {
        match &self.picture_host {
            Some(host) => host.refusal(),
            None => Some(NO_PICTURES.to_owned()),
        }
    }

    /// Hand the model pictures together with this command's output, in this order.
    ///
    /// Each is a PNG, JPEG, GIF, or WebP file, told by its first bytes. It is made small
    /// enough here, so the command has no need to. The answer has an entry for each: where it
    /// is among the call's pictures and its sizes, or a reason that the model can be shown.
    /// Reasons are a model that takes no pictures, a job, a place outside a bash call, more
    /// than four pictures in one call, and a file that is no picture or too large.
    pub fn pictures(
        &self,
        pictures: Vec<Picture>,
    ) -> impl std::future::Future<Output = Vec<Result<ShownPicture>>> + Send + use<> {
        let host = self.picture_host.clone();
        async move {
            match host {
                Some(host) => host.pictures(pictures).await,
                None => pictures
                    .iter()
                    .map(|_| Err(crate::Error::Invalid(NO_PICTURES.to_owned())))
                    .collect(),
            }
        }
    }

    /// Why the user can be shown no picture from here, when they cannot.
    ///
    /// The reason can be shown to the model: the session is an agent's, or the command is in
    /// a job.
    #[must_use]
    pub fn show_refusal(&self) -> Option<String> {
        match &self.picture_host {
            Some(host) => host.show_refusal(),
            None => Some(NONE_TO_SHOW.to_owned()),
        }
    }

    /// Show the user pictures in the conversation, side by side in this order. The model does
    /// not see them.
    ///
    /// Each is a PNG, JPEG, GIF, or WebP file, told by its first bytes, and the session keeps a
    /// copy of it. With `compare`, two pictures of the same proportions are laid over each other
    /// with a slider, where the user's screen can do that. One bash call can show four. They
    /// stand in the conversation once the bash call is over.
    pub fn show(
        &self,
        pictures: Vec<PictureToShow>,
        compare: bool,
    ) -> impl std::future::Future<Output = PicturesForUser> + Send + use<> {
        let host = self.picture_host.clone();
        async move {
            match host {
                Some(host) => host.show(pictures, compare).await,
                None => shown_none(&pictures),
            }
        }
    }

    /// Supply the host service that reads files as a program of the call would.
    #[must_use]
    pub fn with_file_host(mut self, host: Arc<dyn FileHost>) -> Self {
        self.file_host = Some(host);
        self
    }

    /// Read a file that the model named, as `cat` in the same bash call would.
    ///
    /// A command runs outside the sandbox. This reads through the session's executor
    /// instead, so the sandbox and the user's file rules hold for `path`, which counts from
    /// `cwd`. Fails, with a reason that the model can be shown, for a file that cannot be read,
    /// one of more than `most` bytes, and outside a bash call.
    pub fn read_file<'a>(
        &self,
        cwd: &'a Path,
        path: &'a str,
        most: usize,
    ) -> impl std::future::Future<Output = Result<Vec<u8>>> + Send + use<'a> {
        let host = self.file_host.clone();
        async move {
            match host {
                Some(host) => host.read_file(cwd, path, most).await,
                None => Err(crate::Error::Invalid(
                    "files can only be read from here in a bash call".to_owned(),
                )),
            }
        }
    }

    /// Supply the host service a model bash call makes available to a command.
    #[must_use]
    pub fn with_question_host(mut self, host: Arc<dyn QuestionHost>) -> Self {
        self.question_host = Some(host);
        self
    }

    /// Ask the owner one question and wait for what becomes of it.
    ///
    /// It is [`Asked::Nobody`] when no owner can be asked or this invocation has no live
    /// model bash call. A command to which every end but an answer is the same reads
    /// [`Asked::answer`].
    pub fn ask_question<'a>(
        &self,
        request: &'a QuestionRequest,
    ) -> impl std::future::Future<Output = Result<Asked>> + Send + 'a {
        let host = self.question_host.clone();
        async move {
            match host {
                Some(host) => host.ask_question(request).await,
                None => Ok(Asked::Nobody(
                    "no user can answer a question in this session".to_owned(),
                )),
            }
        }
    }

    /// Say that the command waits from here on for the answer to a question that another
    /// command asked, as when many of them need the same one. An agent then holds no slot
    /// that another could work in, as while it asks itself.
    pub fn waits_for_answer(&self) {
        if let Some(host) = &self.question_host {
            host.waits_for_answer();
        }
    }

    /// Take back a question that waits, as [`QuestionHost::take_back`] does.
    #[must_use]
    pub fn take_back(&self, question: &QuestionId) -> Option<QuestionOutcome> {
        self.question_host.as_ref()?.take_back(question)
    }

    /// Standard output.
    pub fn stdout(&mut self) -> &mut (dyn AsyncWrite + Send + Unpin) {
        self.stdout.as_mut()
    }

    /// Standard error.
    pub fn stderr(&mut self) -> &mut (dyn AsyncWrite + Send + Unpin) {
        self.stderr.as_mut()
    }
}

impl fmt::Debug for CommandIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandIo").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
