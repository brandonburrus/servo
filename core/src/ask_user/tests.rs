use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Asked, Command, CommandEffect, Error, Invocation, QuestionHost, QuestionReply, QuestionRequest,
    Result,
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
    async fn ask_question(&self, request: &QuestionRequest) -> Result<Asked> {
        self.asked.lock().unwrap().push(request.clone());
        match &self.behavior {
            Behavior::Reply(Ok(QuestionReply::Declined)) => Ok(Asked::Declined),
            Behavior::Reply(Ok(reply)) => Ok(Asked::Answered(reply.clone())),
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

async fn run(argv: &[&str], host: Option<Arc<dyn QuestionHost>>) -> (Result<i32>, String, String) {
    let out = Capture::default();
    let err = Capture::default();
    let mut io = servo_agent_plugin_sdk::CommandIo::new(out.clone(), err.clone());
    if let Some(host) = host {
        io = io.with_question_host(host);
    }
    let code = AskUser::default().invoke(invocation(argv), io).await;
    (code, out.text(), err.text())
}

#[test]
fn help_names_the_surface_and_the_answer_is_never_permission() {
    let spec = AskUser::default().spec();
    assert_eq!(spec.name, "ask-user");
    assert!(spec.help.contains(
        "<question>: [-t <title>] [-m] [-c|-s|-r <choice> [-d <detail>] [-p <preview>]]... [--] <words>..."
    ));
    assert!(spec.help.contains("-t, --title"));
    assert!(spec.help.contains("-c, --choice"));
    assert!(spec.help.contains("-m, --multiple"));
    assert!(spec.help.contains("optional additional context"));
    assert!(spec.help.contains("never permission"));
    assert!(spec.summary.contains("not permission"));
    assert!(AskUser::default().requires_owner());
}

#[tokio::test]
async fn help_flag_defers_to_the_spec() {
    for flag in ["-h", "--help"] {
        let out = Capture::default();
        let err = Capture::default();
        let io = servo_agent_plugin_sdk::CommandIo::new(out.clone(), err.clone());
        let answer = AskUser::default()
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
        [QuestionRequest::new("which file   line\nbreak").with_markdown()]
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
    assert_eq!(
        host.asked(),
        [QuestionRequest::new("-h please").with_markdown()]
    );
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
            .with_choices(vec!["Lint".to_owned(), "Tests".to_owned()], false)
            .with_own_words(true)
            .with_markdown()]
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
            .with_choices(vec!["Lint".to_owned(), "Docs".to_owned()], true)
            .with_own_words(true)
            .with_markdown()]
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
async fn an_answer_in_the_owners_own_words_says_that_no_choice_was_picked() {
    let host = FakeHost::reply(Ok(QuestionReply::AnsweredChoices {
        choices: vec![],
        context: Some("neither, ship it".to_owned()),
    }));
    let (code, out, err) = run(
        &["-c", "Lint", "-c", "Tests", "Pick", "one"],
        Some(Arc::clone(&host) as Arc<dyn QuestionHost>),
    )
    .await;
    assert_eq!(code.unwrap(), 0);
    assert_eq!(
        out,
        "None of the choices was picked. In the user's own words:\nneither, ship it\n"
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
async fn choices_can_start_selected_and_say_more() {
    let host = FakeHost::reply(Ok(QuestionReply::AnsweredChoices {
        choices: vec!["Lint".to_owned()],
        context: None,
    }));
    let argv = [
        "-s",
        "Lint",
        "-d",
        " Fast ",
        "-c",
        "Docs",
        "--selected=Tests",
        "--detail=Takes a minute",
        "-m",
        "Which?",
    ];
    let (code, out, _) = run(&argv, Some(Arc::clone(&host) as Arc<dyn QuestionHost>)).await;
    assert_eq!((code.unwrap(), out.as_str()), (0, "Lint\n"));
    let choices = ["Lint", "Docs", "Tests"].map(str::to_owned).to_vec();
    let details = ["Fast", "", "Takes a minute"].map(str::to_owned).to_vec();
    let expected = QuestionRequest::new("Which?")
        .with_own_words(true)
        .with_choices(choices, true)
        .with_picked(vec![0, 2])
        .with_details(details)
        .with_markdown();
    assert_eq!(host.asked(), [expected]);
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
        vec!["-s", "Lint", "question"],
        vec!["-m", "-d", "Slow", "-c", "Lint", "question"],
        vec!["-m", "-c", "Lint", "-d"],
        vec!["--choice=", "question"],
        vec!["--title=", "question"],
    ] {
        let host = FakeHost::reply(Ok(QuestionReply::Answered("no".to_owned())));
        let (code, out, err) = run(&argv, Some(Arc::clone(&host) as Arc<dyn QuestionHost>)).await;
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
        let (code, out, err) = run(&argv, Some(Arc::clone(&host) as Arc<dyn QuestionHost>)).await;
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
    assert!(err.contains("no user can answer"), "{err}");
}

#[tokio::test]
async fn a_failed_stdout_write_is_a_harness_error_not_a_success() {
    let host = FakeHost::reply(Ok(QuestionReply::Answered("answer".to_owned())));
    let err = Capture::default();
    let io = servo_agent_plugin_sdk::CommandIo::new(Failing, err.clone())
        .with_question_host(host as Arc<dyn QuestionHost>);
    let error = AskUser::default()
        .invoke(invocation(&["question"]), io)
        .await
        .expect_err("a lost answer cannot report success");
    assert!(error.to_string().contains("write to the host"), "{error}");
    assert_eq!(err.text(), "");
}

#[tokio::test]
async fn a_question_only_touches_the_session() {
    for argv in [
        vec!["Which", "one?"],
        vec!["-c", "rm", "-c", "keep", "--", "Which?"],
        // Refused when it runs, which prints the usage and asks nothing.
        vec![],
        vec!["-t"],
    ] {
        let words: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
        assert_eq!(
            AskUser::default().effect(&words).await,
            CommandEffect::Session,
            "{argv:?}"
        );
        assert_eq!(AskUser::default().starts(&words), None, "{argv:?}");
    }
}
