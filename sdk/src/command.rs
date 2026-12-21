//! The commands a plugin installs, and the call it answers when the model runs one.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::AsyncWrite;

use crate::CancellationToken;
use crate::Result;
use crate::protocol::{QuestionReply, QuestionRequest};
use crate::session::SessionHandle;

/// Everything the model can be told about a command without running it.
///
/// The summary is the index line, so it is the one field with a size rule: the
/// index is a prompt contribution, and a command whose summary is a paragraph
/// spends the session's budget on itself. `help` is printed for `--help` and is
/// never in the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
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
        }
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
}

/// A command, hosted in-process and reached through its shim on `PATH`.
///
/// `--help` and `-h` as the only argument never reach [`invoke`](Command::invoke):
/// the host answers them from [`CommandSpec::help`], so the help text and the help
/// output cannot drift apart, unless the command overrides [`help`](Command::help)
/// because its help is only known at run time.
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
    pub session: Option<Arc<dyn SessionHandle>>,
    /// Cancelled when the call, connection, or session that is running this
    /// command goes away. A command with child processes stops them itself (or
    /// through its executor) when it observes this.
    pub cancel: CancellationToken,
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
            cancel: CancellationToken::new(),
        }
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
    pub fn with_session(mut self, session: Arc<dyn SessionHandle>) -> Self {
        self.session = Some(session);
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
            .field("cancelled", &self.cancel.is_cancelled())
            .finish()
    }
}

/// The session handle and cancellation token are context, so two calls that
/// differ only in them are the same call.
impl PartialEq for Invocation {
    fn eq(&self, other: &Self) -> bool {
        self.argv == other.argv
            && self.cwd == other.cwd
            && self.env == other.env
            && self.stdin == other.stdin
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
    /// Ask one question and wait for the owner's reply. Refuses when no owner
    /// or live call can take it.
    async fn ask_question(&self, request: &QuestionRequest) -> Result<QuestionReply>;
}

pub struct CommandIo {
    stdout: Box<dyn AsyncWrite + Send + Unpin>,
    stderr: Box<dyn AsyncWrite + Send + Unpin>,
    question_host: Option<Arc<dyn QuestionHost>>,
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
        }
    }

    /// Supply the host service a model bash call makes available to a command.
    #[must_use]
    pub fn with_question_host(mut self, host: Arc<dyn QuestionHost>) -> Self {
        self.question_host = Some(host);
        self
    }

    /// Ask the owner one question and wait for the reply.
    ///
    /// Fails when no owner can be asked or this invocation has no live model
    /// bash call.
    pub fn ask_question<'a>(
        &self,
        request: &'a QuestionRequest,
    ) -> impl std::future::Future<Output = Result<QuestionReply>> + Send + 'a {
        let host = self.question_host.clone();
        async move {
            match host {
                Some(host) => host.ask_question(request).await,
                None => Err(crate::Error::Invalid(
                    "no owner can answer a question in this session".to_owned(),
                )),
            }
        }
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
mod tests {
    use std::io;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use super::*;

    /// A sink a test can read back, since [`CommandIo`] takes its writers by value.
    #[derive(Clone, Debug, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl AsyncWrite for Capture {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    struct Echo;

    #[async_trait]
    impl Command for Echo {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("echo", "Print the arguments.", "echo <words>")
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            use tokio::io::AsyncWriteExt;
            let line = invocation.argv.join(" ");
            io.stdout()
                .write_all(format!("{line}\n").as_bytes())
                .await
                .expect("the sink accepts writes");
            Ok(0)
        }
    }

    #[tokio::test]
    async fn a_command_writes_where_the_host_streams() {
        let out = Capture::default();
        let err = Capture::default();
        let io = CommandIo::new(out.clone(), err.clone());
        let invocation = Invocation::new(vec!["hi".to_owned()], PathBuf::from("/tmp"));
        assert_eq!(Echo.invoke(invocation, io).await.unwrap(), 0);
        assert_eq!(out.text(), "hi\n");
        assert_eq!(err.text(), "");
    }

    /// A command whose `invoke` would write, so a help that wrongly ran it shows up
    /// as output the default promises not to produce.
    #[tokio::test]
    async fn a_command_that_does_not_override_help_leaves_the_answer_to_the_spec() {
        for flag in ["--help", "-h"] {
            let out = Capture::default();
            let err = Capture::default();
            let io = CommandIo::new(out.clone(), err.clone());
            let invocation = Invocation::new(vec![flag.to_owned()], PathBuf::from("/tmp"));

            let answer = Echo
                .help(invocation, io)
                .await
                .expect("the default cannot fail");

            assert_eq!(answer, None, "{flag} defers to CommandSpec::help");
            assert_eq!(out.text(), "", "{flag} writes nothing to stdout");
            assert_eq!(err.text(), "", "{flag} writes nothing to stderr");
        }
    }

    /// The default `help` is asked with whatever the host built, so it must stay
    /// silent for an invocation that carries more than the flag too.
    #[tokio::test]
    async fn the_default_help_ignores_the_rest_of_the_invocation() {
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let invocation = Invocation::new(
            vec!["--help".to_owned(), "extra".to_owned()],
            PathBuf::from("/tmp"),
        )
        .with_stdin(b"piped".to_vec());

        assert_eq!(Echo.help(invocation, io).await.unwrap(), None);
        assert_eq!(out.text(), "");
    }

    #[test]
    fn the_summary_is_counted_in_words() {
        let spec = CommandSpec::new("echo", "Print  the  arguments.", "help");
        assert_eq!(spec.summary_words(), 3);
    }

    #[test]
    fn a_wrapped_summary_becomes_one_line() {
        let spec = CommandSpec::new("echo", "  Print\n  the  arguments.\t", "help");
        assert_eq!(spec.one_line_summary(), "Print the arguments.");
        assert_eq!(spec.summary_words(), 3);
    }

    #[test]
    fn a_command_name_is_lower_case_words() {
        for valid in ["jo", "job", "hello", "a-1", "mcp-github"] {
            assert!(CommandSpec::is_valid_name(valid), "{valid}");
        }
        for invalid in [
            "",
            "j",
            "Job",
            "1job",
            "-job",
            "job_list",
            "job ",
            &"j".repeat(33),
        ] {
            assert!(!CommandSpec::is_valid_name(invalid), "{invalid:?}");
        }
    }

    #[test]
    fn an_invocation_starts_uncancelled_and_can_be_cancelled_by_its_host() {
        let invocation = Invocation::new(vec!["hi".to_owned()], PathBuf::from("/tmp"));
        assert!(!invocation.cancel.is_cancelled());

        let cancel = CancellationToken::new();
        let invocation = invocation.with_cancel(cancel.clone());
        cancel.cancel();
        assert!(invocation.cancel.is_cancelled());
        assert!(format!("{invocation:?}").contains("cancelled: true"));
    }

    #[test]
    fn cancellation_is_context_and_not_part_of_invocation_equality() {
        let one = Invocation::new(vec!["hi".to_owned()], PathBuf::from("/tmp"));
        let token = CancellationToken::new();
        let two = one.clone().with_cancel(token.clone());
        token.cancel();
        assert_eq!(one, two);
    }

    #[test]
    fn a_command_is_visible_without_an_owner_unless_it_asks_for_one() {
        assert!(!Echo.requires_owner());
    }

    #[tokio::test]
    async fn a_command_without_a_question_host_is_refused() {
        let io = CommandIo::new(Capture::default(), Capture::default());
        let error = io
            .ask_question(&QuestionRequest::new("Which file?"))
            .await
            .expect_err("no owner can answer");
        assert!(error.to_string().contains("no owner"));
    }

    #[test]
    fn a_spelling_can_be_one_letter() {
        for valid in ["q", "jo", "mcp-github"] {
            assert!(CommandSpec::is_valid_spelling(valid), "{valid}");
        }
        for invalid in ["", "Q", "1q", "-q", "q q", &"q".repeat(33)] {
            assert!(!CommandSpec::is_valid_spelling(invalid), "{invalid:?}");
        }
    }
}
