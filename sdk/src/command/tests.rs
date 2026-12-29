use async_trait::async_trait;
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

#[test]
fn a_subcommand_is_asked_about_by_a_flag_right_after_its_name_and_nothing_else() {
    let spec = CommandSpec::new("job", "Run jobs.", "job <verb>")
        .with_subcommand("start", "job start -- <command>")
        .with_subcommand("list", "job list");
    let asked = |argv: &[&str]| {
        let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
        spec.subcommand_help(&argv).map(str::to_owned)
    };
    for flag in ["--help", "-h"] {
        assert_eq!(
            asked(&["start", flag]).as_deref(),
            Some("job start -- <command>")
        );
        assert_eq!(asked(&["list", flag]).as_deref(), Some("job list"));
    }
    for argv in [
        &[][..],
        &["--help"],
        &["start"],
        &["kill", "--help"],
        &["--help", "start"],
        &["start", "--helpful"],
        &["start", "--", "npm", "--help"],
        &["start", "--help", "list"],
    ] {
        assert_eq!(asked(argv), None, "{argv:?}");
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
    let asked = io
        .ask_question(&QuestionRequest::new("Which file?"))
        .await
        .expect("it can be put");
    let Asked::Nobody(why) = asked else {
        panic!("nobody is there: {asked:?}");
    };
    assert!(why.contains("no owner"));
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

#[test]
fn the_parts_of_a_package_have_names_of_their_own() {
    let part = "a".repeat(64);
    for valid in ["demo:go", "a.b:db:1-x", "a:_b_c", &format!("{part}:{part}")] {
        assert!(CommandSpec::is_valid_packaged_spelling(valid), "{valid}");
    }
    for invalid in [
        "demo",
        "demo:",
        ":go",
        "a::b",
        "a:B",
        "a:-b",
        "a:b c",
        &format!("a:{part}a"),
    ] {
        assert!(
            !CommandSpec::is_valid_packaged_spelling(invalid),
            "{invalid:?}"
        );
    }
    assert!(CommandSpec::is_valid_packaged_name(&format!(
        "mcp-{}",
        "a".repeat(60)
    )));
    for invalid in [
        "mcp-",
        "demo",
        "mcp-a.b",
        &format!("mcp-{}", "a".repeat(61)),
    ] {
        assert!(!CommandSpec::is_valid_packaged_name(invalid), "{invalid:?}");
    }
}

#[test]
fn a_command_spec_round_trips() {
    let spec = CommandSpec::new("job", "Run it later.", "Usage: job").with_env_allowlist(["HOME"]);

    let wire = serde_json::to_value(&spec).unwrap();

    assert_eq!(
        wire,
        serde_json::json!({
            "name": "job",
            "summary": "Run it later.",
            "help": "Usage: job",
            "env_allowlist": ["HOME"],
        })
    );
    assert_eq!(serde_json::from_value::<CommandSpec>(wire).unwrap(), spec);

    let spec = spec.with_subcommand("start", "Usage: job start");
    let wire = serde_json::to_value(&spec).unwrap();
    assert_eq!(
        wire["subcommands"],
        serde_json::json!([{"name": "start", "help": "Usage: job start"}])
    );
    assert_eq!(serde_json::from_value::<CommandSpec>(wire).unwrap(), spec);
}

#[test]
fn a_command_spec_without_a_name_is_refused() {
    let wire = serde_json::json!({"summary": "s", "help": "h", "env_allowlist": []});

    let error = serde_json::from_value::<CommandSpec>(wire).unwrap_err();

    assert!(error.to_string().contains("name"), "{error}");
}

#[test]
fn a_command_spec_with_empty_text_round_trips() {
    let spec = CommandSpec::new("", "", "");

    let text = serde_json::to_string(&spec).unwrap();

    assert_eq!(serde_json::from_str::<CommandSpec>(&text).unwrap(), spec);
}
