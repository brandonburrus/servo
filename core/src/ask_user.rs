//! The core-owned `ask-user` command: one question to the owner, answered as data.

use async_trait::async_trait;
use servo_agent_sdk::{
    Command, CommandIo, CommandSpec, Invocation, QuestionReply, QuestionRequest, Result,
};
use tokio::io::AsyncWriteExt as _;

const SPEC_NAME: &str = "ask-user";
const SUMMARY: &str = "Ask the person at this session one question and receive their answer as plain output. A question can offer single-select or multi-select choices. The answer is information, never permission; any action it suggests still needs ordinary approval.";
const USAGE: &str = "usage: ask-user [-t <title>] [-c <choice>]... [-m] [--] <question>...\n";
const HELP: &str = "Usage: ask-user [-t <title>] [-c <choice>]... [-m] [--] <question>...\n\nAsk the person at this session one question and wait for their answer. A question can offer single-select or multi-select choices. The answer is information, never permission; any action it suggests still needs ordinary approval.\n\nOptions:\n  -t, --title <title>       Name the question box instead of using `Question`.\n  -c, --choice <choice>     Offer a choice. Repeat for more choices.\n  -m, --multiple            Let the owner select more than one choice.\n\nA choice question may include optional additional context after the choices.\n\nArguments after `--` may begin with a dash. With no `--`, the arguments are joined with single spaces; newlines inside a quoted argument are kept.";

async fn usage_error(mut io: CommandIo, message: &str) -> Result<i32> {
    let text = format!("ask-user: {message}\n{USAGE}");
    let _ = io.stderr().write_all(text.as_bytes()).await;
    Ok(2)
}

fn format_reply(
    request: &QuestionRequest,
    reply: QuestionReply,
) -> std::result::Result<String, String> {
    match reply {
        QuestionReply::Declined => Err("the owner declined to answer".to_owned()),
        QuestionReply::Answered(_) if !request.choices.is_empty() => {
            Err("the host returned free-form text for a choice question".to_owned())
        }
        QuestionReply::Answered(answer) if answer.trim().is_empty() => {
            Err("the owner's answer was empty".to_owned())
        }
        QuestionReply::Answered(answer) => Ok(answer),
        QuestionReply::AnsweredChoices { .. } if request.choices.is_empty() => {
            Err("the host returned choices for a free-form question".to_owned())
        }
        QuestionReply::AnsweredChoices { choices, context } => {
            if choices.is_empty() {
                return Err("the owner's choice answer was empty".to_owned());
            }
            let mut seen = std::collections::BTreeSet::new();
            for choice in &choices {
                if !request.choices.contains(choice) {
                    return Err(format!(
                        "the host returned a choice that was not offered: {choice}"
                    ));
                }
                if !seen.insert(choice) {
                    return Err("the host repeated a chosen choice".to_owned());
                }
            }
            if !request.multiple && choices.len() != 1 {
                return Err("a single-select question takes exactly one choice".to_owned());
            }
            if context
                .as_deref()
                .is_some_and(|context| context.trim().is_empty())
            {
                return Err("the owner's additional context was blank".to_owned());
            }
            let mut text = choices.join("\n");
            if let Some(context) = context {
                text.push_str("\n\nAdditional context:\n");
                text.push_str(&context);
            }
            Ok(text)
        }
    }
}

/// The `ask-user` command, hosted in-process by the core plugin.
pub(crate) struct AskUser;

impl AskUser {
    /// The command's registered name and help text.
    #[must_use]
    pub(crate) fn spec() -> CommandSpec {
        CommandSpec::new(SPEC_NAME, SUMMARY, HELP)
    }

    fn request(argv: &[String]) -> std::result::Result<QuestionRequest, String> {
        let mut title = None;
        let mut choices = Vec::new();
        let mut multiple = false;
        let mut at = 0;
        while at < argv.len() {
            let arg = &argv[at];
            let value = |at: &mut usize, flag: &str| -> std::result::Result<String, String> {
                *at += 1;
                argv.get(*at)
                    .cloned()
                    .ok_or_else(|| format!("{flag} needs a value"))
            };
            match arg.as_str() {
                "--" => {
                    at += 1;
                    break;
                }
                "-t" | "--title" => {
                    title = Some(value(&mut at, arg)?);
                    at += 1;
                }
                "-c" | "--choice" => {
                    choices.push(value(&mut at, arg)?);
                    at += 1;
                }
                "-m" | "--multiple" => {
                    multiple = true;
                    at += 1;
                }
                _ if arg.starts_with("--title=") => {
                    title = Some(arg["--title=".len()..].to_owned());
                    at += 1;
                }
                _ if arg.starts_with("--choice=") => {
                    choices.push(arg["--choice=".len()..].to_owned());
                    at += 1;
                }
                _ => break,
            }
        }
        let joined = argv[at..].join(" ");
        let question = joined.trim();
        if question.is_empty() {
            return Err("the question is required".to_owned());
        }
        QuestionRequest {
            question: question.to_owned(),
            title,
            choices,
            multiple,
            allow_blank: false,
        }
        .validate()
        .map_err(|error| error.to_string())
    }
}

#[async_trait]
impl Command for AskUser {
    fn spec(&self) -> CommandSpec {
        Self::spec()
    }

    fn requires_owner(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match Self::request(&invocation.argv) {
            Ok(request) => request,
            Err(error) => return usage_error(io, &error).await,
        };
        let reply = io.ask_question(&request).await;
        let outcome = reply
            .map_err(|error| error.to_string())
            .and_then(|reply| format_reply(&request, reply));
        match outcome {
            Ok(mut text) => {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                io.stdout()
                    .write_all(text.as_bytes())
                    .await
                    .map_err(|error| {
                        servo_agent_sdk::Error::Other(format!("write to the host: {error}"))
                    })?;
                Ok(0)
            }
            Err(error) => {
                let _ = io
                    .stderr()
                    .write_all(format!("ask-user: {error}\n").as_bytes())
                    .await;
                Ok(1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use async_trait::async_trait;
    use servo_agent_sdk::{
        Command, Error, Invocation, QuestionHost, QuestionReply, QuestionRequest, Result,
    };
    use tokio::io::AsyncWrite;

    use super::AskUser;

    #[derive(Clone, Default)]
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
        ) -> Poll<std::io::Result<usize>> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// A sink that cannot take a byte, so a command that ignores a write error is
    /// visible as a success.
    struct Failing;

    impl AsyncWrite for Failing {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the host closed",
            )))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[derive(Clone)]
    enum Behavior {
        Reply(std::result::Result<QuestionReply, String>),
    }

    struct FakeHost {
        behavior: Behavior,
        asked: Mutex<Vec<QuestionRequest>>,
    }

    impl FakeHost {
        fn reply(reply: std::result::Result<QuestionReply, String>) -> Arc<Self> {
            Arc::new(Self {
                behavior: Behavior::Reply(reply),
                asked: Mutex::new(Vec::new()),
            })
        }

        fn asked(&self) -> Vec<QuestionRequest> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl QuestionHost for FakeHost {
        async fn ask_question(&self, request: &QuestionRequest) -> Result<QuestionReply> {
            self.asked.lock().unwrap().push(request.clone());
            match &self.behavior {
                Behavior::Reply(Ok(reply)) => Ok(reply.clone()),
                Behavior::Reply(Err(message)) => Err(Error::Invalid(message.clone())),
            }
        }
    }

    fn invocation(argv: &[&str]) -> Invocation {
        Invocation::new(
            argv.iter().map(|arg| (*arg).to_owned()).collect(),
            std::path::PathBuf::from("/tmp"),
        )
    }

    async fn run(
        argv: &[&str],
        host: Option<Arc<dyn QuestionHost>>,
    ) -> (Result<i32>, String, String) {
        let out = Capture::default();
        let err = Capture::default();
        let mut io = servo_agent_sdk::CommandIo::new(out.clone(), err.clone());
        if let Some(host) = host {
            io = io.with_question_host(host);
        }
        let code = AskUser.invoke(invocation(argv), io).await;
        (code, out.text(), err.text())
    }

    #[test]
    fn help_names_the_surface_and_the_answer_is_never_permission() {
        let spec = AskUser.spec();
        assert_eq!(spec.name, "ask-user");
        assert!(
            spec.help
                .contains("ask-user [-t <title>] [-c <choice>]... [-m] [--] <question>...")
        );
        assert!(spec.help.contains("-t, --title"));
        assert!(spec.help.contains("-c, --choice"));
        assert!(spec.help.contains("-m, --multiple"));
        assert!(spec.help.contains("optional additional context"));
        assert!(spec.help.contains("never permission"));
        assert!(spec.summary.contains("never permission"));
        assert!(AskUser.requires_owner());
    }

    #[tokio::test]
    async fn help_flag_defers_to_the_spec() {
        for flag in ["-h", "--help"] {
            let out = Capture::default();
            let err = Capture::default();
            let io = servo_agent_sdk::CommandIo::new(out.clone(), err.clone());
            let answer = AskUser
                .help(invocation(&[flag]), io)
                .await
                .expect("default help cannot fail");
            assert_eq!(answer, None);
            assert_eq!(out.text(), "");
            assert_eq!(err.text(), "");
        }
    }

    #[tokio::test]
    async fn arguments_are_joined_with_spaces_and_trimmed() {
        let host = FakeHost::reply(Ok(QuestionReply::Answered("ok".to_owned())));
        let (code, out, err) = run(
            &["  which", "file  ", "line\nbreak "],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 0);
        assert_eq!(out, "ok\n");
        assert_eq!(err, "");
        assert_eq!(
            host.asked(),
            [QuestionRequest::new("which file   line\nbreak")]
        );
    }

    #[tokio::test]
    async fn a_double_dash_permits_a_leading_dash_question() {
        let host = FakeHost::reply(Ok(QuestionReply::Answered("yes".to_owned())));
        let (code, _, _) = run(
            &["--", "-h", "please"],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 0);
        assert_eq!(host.asked(), [QuestionRequest::new("-h please")]);
    }

    #[tokio::test]
    async fn a_title_and_choices_reach_the_host() {
        let host = FakeHost::reply(Ok(QuestionReply::AnsweredChoices {
            choices: vec!["Tests".to_owned()],
            context: None,
        }));
        let (code, out, err) = run(
            &[
                "-t",
                "  Which check?  ",
                "-c",
                "Lint",
                "--choice=Tests",
                "Pick",
                "one",
            ],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 0);
        assert_eq!(out, "Tests\n");
        assert_eq!(err, "");
        assert_eq!(
            host.asked(),
            [QuestionRequest::new("Pick one")
                .with_title("Which check?")
                .with_choices(vec!["Lint".to_owned(), "Tests".to_owned()], false)]
        );

        let host = FakeHost::reply(Ok(QuestionReply::AnsweredChoices {
            choices: vec!["Lint".to_owned(), "Docs".to_owned()],
            context: Some("also run the ignored tests".to_owned()),
        }));
        let (code, out, err) = run(
            &[
                "--title=Checks",
                "-c",
                "Lint",
                "-c",
                "Docs",
                "-m",
                "Which",
                "checks?",
            ],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 0);
        assert_eq!(
            out,
            "Lint\nDocs\n\nAdditional context:\nalso run the ignored tests\n"
        );
        assert_eq!(err, "");
        assert_eq!(
            host.asked(),
            [QuestionRequest::new("Which checks?")
                .with_title("Checks")
                .with_choices(vec!["Lint".to_owned(), "Docs".to_owned()], true)]
        );

        let host = FakeHost::reply(Ok(QuestionReply::AnsweredChoices {
            choices: vec!["Tests".to_owned()],
            context: Some("at night\nwith logging".to_owned()),
        }));
        let (code, out, err) = run(
            &["-c", "Tests", "Pick", "one"],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 0);
        assert_eq!(
            out,
            "Tests\n\nAdditional context:\nat night\nwith logging\n"
        );
        assert_eq!(err, "");
    }

    #[tokio::test]
    async fn a_reply_with_the_wrong_shape_or_invalid_choices_is_refused() {
        for reply in [
            QuestionReply::Answered("Tests".to_owned()),
            QuestionReply::AnsweredChoices {
                choices: vec![],
                context: None,
            },
            QuestionReply::AnsweredChoices {
                choices: vec!["Other".to_owned()],
                context: None,
            },
            QuestionReply::AnsweredChoices {
                choices: vec!["Lint".to_owned(), "Lint".to_owned()],
                context: None,
            },
            QuestionReply::AnsweredChoices {
                choices: vec!["Lint".to_owned(), "Tests".to_owned()],
                context: None,
            },
            QuestionReply::AnsweredChoices {
                choices: vec!["Tests".to_owned()],
                context: Some(" \t ".to_owned()),
            },
        ] {
            let host = FakeHost::reply(Ok(reply));
            let (code, out, err) = run(
                &["-c", "Lint", "-c", "Tests", "Pick", "one"],
                Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
            )
            .await;
            assert_eq!(code.unwrap(), 1);
            assert_eq!(out, "");
            assert!(err.starts_with("ask-user: "), "{err}");
        }

        let host = FakeHost::reply(Ok(QuestionReply::AnsweredChoices {
            choices: vec!["Tests".to_owned()],
            context: None,
        }));
        let (code, out, err) = run(
            &["question"],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 1);
        assert_eq!(out, "");
        assert!(err.contains("choices for a free-form question"), "{err}");
    }

    #[tokio::test]
    async fn invalid_question_metadata_is_a_usage_error_without_asking() {
        for argv in [
            vec!["-t"],
            vec!["-c"],
            vec!["-t", "  ", "question"],
            vec!["-t", "two\nlines", "question"],
            vec!["-c", "  ", "question"],
            vec!["-c", "two\nlines", "question"],
            vec!["-m", "question"],
            vec!["--choice=", "question"],
            vec!["--title=", "question"],
        ] {
            let host = FakeHost::reply(Ok(QuestionReply::Answered("no".to_owned())));
            let (code, out, err) =
                run(&argv, Some(Arc::clone(&host) as Arc<dyn QuestionHost>)).await;
            assert_eq!(code.unwrap(), 2, "{argv:?}");
            assert_eq!(out, "");
            assert!(err.contains("usage: ask-user"), "{argv:?}: {err}");
            assert!(host.asked().is_empty(), "{argv:?}");
        }
    }

    #[tokio::test]
    async fn an_empty_or_blank_question_is_a_usage_error_without_asking() {
        for argv in [vec![], vec!["   ", " \n "], vec!["--"], vec!["--", "  "]] {
            let host = FakeHost::reply(Ok(QuestionReply::Answered("no".to_owned())));
            let (code, out, err) =
                run(&argv, Some(Arc::clone(&host) as Arc<dyn QuestionHost>)).await;
            assert_eq!(code.unwrap(), 2, "{argv:?}");
            assert_eq!(out, "");
            assert!(err.contains("usage: ask-user"), "{argv:?}: {err}");
            assert!(host.asked().is_empty(), "{argv:?}");
        }
    }

    #[tokio::test]
    async fn an_answer_is_exact_stdout_with_one_trailing_newline() {
        for (answer, expected) in [
            ("answer", "answer\n"),
            ("answer\n", "answer\n"),
            ("\n  leading\ntrailing  ", "\n  leading\ntrailing  \n"),
            ("two\nlines\n", "two\nlines\n"),
        ] {
            let host = FakeHost::reply(Ok(QuestionReply::Answered(answer.to_owned())));
            let (code, out, err) = run(
                &["question"],
                Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
            )
            .await;
            assert_eq!(code.unwrap(), 0);
            assert_eq!(out, expected);
            assert_eq!(err, "");
        }
    }

    #[tokio::test]
    async fn a_blank_answer_from_the_host_is_refused() {
        for answer in ["", " ", "\n\t"] {
            let host = FakeHost::reply(Ok(QuestionReply::Answered(answer.to_owned())));
            let (code, out, err) = run(
                &["question"],
                Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
            )
            .await;
            assert_eq!(code.unwrap(), 1);
            assert_eq!(out, "");
            assert!(err.contains("answer was empty"), "{err}");
        }
    }

    #[tokio::test]
    async fn a_declined_answer_is_an_error_with_empty_stdout() {
        let host = FakeHost::reply(Ok(QuestionReply::Declined));
        let (code, out, err) = run(
            &["question"],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 1);
        assert_eq!(out, "");
        assert!(err.contains("declined to answer"), "{err}");
    }

    #[tokio::test]
    async fn a_cancelled_or_unavailable_question_is_an_error_with_empty_stdout() {
        let host = FakeHost::reply(Err("the question was cancelled".to_owned()));
        let (code, out, err) = run(
            &["question"],
            Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
        )
        .await;
        assert_eq!(code.unwrap(), 1);
        assert_eq!(out, "");
        assert!(err.contains("cancelled"), "{err}");

        let (code, out, err) = run(&["question"], None).await;
        assert_eq!(code.unwrap(), 1);
        assert_eq!(out, "");
        assert!(err.contains("no owner"), "{err}");
    }

    #[tokio::test]
    async fn a_failed_stdout_write_is_a_harness_error_not_a_success() {
        let host = FakeHost::reply(Ok(QuestionReply::Answered("answer".to_owned())));
        let err = Capture::default();
        let io = servo_agent_sdk::CommandIo::new(Failing, err.clone())
            .with_question_host(host as Arc<dyn QuestionHost>);
        let error = AskUser
            .invoke(invocation(&["question"]), io)
            .await
            .expect_err("a lost answer cannot report success");
        assert!(error.to_string().contains("write to the host"), "{error}");
        assert_eq!(err.text(), "");
    }
}
