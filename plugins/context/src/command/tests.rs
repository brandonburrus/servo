use async_trait::async_trait;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::{
    ChildSpec, ContextEdit, ContextEntry, ContextInfo, Error, EventStream, ModelInfo,
    SessionDriver, SessionId, SessionOps, SessionRef, SessionSnapshot, Spawned, TurnId,
    TurnOutcome,
};
use tokio::io::AsyncWrite;

use super::*;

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

/// A session that holds a context and records the edits it is asked to make.
struct Holds {
    info: ContextInfo,
    refuses: Option<String>,
    made: Mutex<Vec<ContextEdit>>,
}

impl Holds {
    fn new(info: ContextInfo) -> Arc<Self> {
        Arc::new(Self {
            info,
            refuses: None,
            made: Mutex::new(Vec::new()),
        })
    }

    fn refusing(info: ContextInfo, message: &str) -> Arc<Self> {
        Arc::new(Self {
            info,
            refuses: Some(message.to_owned()),
            made: Mutex::new(Vec::new()),
        })
    }

    fn made(&self) -> Vec<ContextEdit> {
        self.made.lock().unwrap().clone()
    }
}

#[async_trait]
impl SessionRef for Holds {
    fn id(&self) -> SessionId {
        SessionId::from("sess_1")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Holds {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("no children".to_owned()))
    }

    async fn context(&self) -> Result<ContextInfo> {
        let mut info = self.info.clone();
        info.edits.extend(self.made());
        Ok(info)
    }

    async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
        if let Some(message) = &self.refuses {
            return Err(Error::Invalid(message.clone()));
        }
        self.made.lock().unwrap().push(edit);
        Ok(())
    }
}

#[async_trait]
impl SessionDriver for Holds {
    async fn ask(&self, _: &str) -> Result<String> {
        Err(Error::Other("no asking".to_owned()))
    }

    async fn send(&self, _: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("no sending".to_owned()))
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        Err(Error::Other("no events".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(Error::Other("no snapshot".to_owned()))
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Other("no turn".to_owned()))
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        Err(Error::Other("no switching".to_owned()))
    }
}

fn entry(id: &str, role: &'static str, bytes: usize) -> ContextEntry {
    ContextEntry::new(id, role, bytes)
}

fn info() -> ContextInfo {
    ContextInfo::default()
        .with_entries(vec![
            entry("msg_2", "user", 12),
            entry("msg_4", "assistant", 40),
            entry("msg_6", "user", 7),
        ])
        .with_last_input_tokens(Some(900))
        .with_limit(Some(8000))
}

struct Ran {
    code: i32,
    out: String,
    err: String,
}

async fn run(argv: &[&str], session: Option<Arc<Holds>>) -> Ran {
    let (out, err) = (Capture::default(), Capture::default());
    let mut call = Invocation::new(
        argv.iter().map(|arg| (*arg).to_owned()).collect(),
        PathBuf::from("/work"),
    );
    if let Some(session) = session {
        call = call.with_session(session);
    }
    let code = ContextCommand
        .invoke(call, CommandIo::new(out.clone(), err.clone()))
        .await
        .expect("the command answers");
    Ran {
        code,
        out: out.text(),
        err: err.text(),
    }
}

#[test]
fn the_command_is_named_context_with_an_index_line_inside_the_budget() {
    let spec = ContextCommand.spec();
    assert_eq!(spec.name, "context");
    assert!(CommandSpec::is_valid_name(&spec.name));
    assert!(spec.summary_words() <= 60, "{}", spec.summary_words());
}

#[test]
fn the_index_line_and_help_explain_the_window_and_the_meter_to_a_cold_reader() {
    let spec = ContextCommand.spec();
    for needed in [
        "context window",
        "[context N%]",
        "list messages",
        "drop, summarize, or pin",
    ] {
        assert!(spec.summary.contains(needed), "summary lacks {needed:?}");
    }
    for needed in [
        "counted in tokens",
        "meter line",
        "each 10% step",
        "From 85%",
        "pin",
        "drop",
        "summarize",
        "Nothing is deleted",
    ] {
        assert!(spec.help.contains(needed), "help lacks {needed:?}");
    }
}

/// Every subcommand the help names has a page of its own, which starts with its usage.
#[test]
fn every_subcommand_has_a_help_page() {
    let spec = ContextCommand.spec();
    let verbs = ["usage", "drop", "summarize", "pin", "unpin"];
    for verb in verbs {
        assert!(spec.help.contains(&format!("\n{verb} ")), "{verb}");
        let page = spec
            .subcommand_help(&[verb.to_owned(), "--help".to_owned()])
            .unwrap_or_else(|| panic!("context {verb} has no help"));
        assert!(
            page.starts_with(&format!("usage: context {verb}")),
            "{page}"
        );
        assert!(page.lines().all(|line| line.len() <= 91), "{page}");
    }
    assert_eq!(spec.subcommands.len(), verbs.len());
}

/// Trimming its own context changes the session's log and nothing of the project.
#[tokio::test]
async fn a_read_only_session_can_edit_its_context() {
    assert!(ContextCommand.honors_read_only());
    let session = Holds::new(info());
    let argv = ["drop", "msg_1"].map(str::to_owned).to_vec();
    let invocation = Invocation::new(argv, PathBuf::from("/tmp"))
        .with_session(session.clone())
        .with_read_only(true);

    let code = ContextCommand
        .invoke(
            invocation,
            CommandIo::new(Capture::default(), Capture::default()),
        )
        .await
        .expect("the command runs");

    assert_eq!(code, 0);
    assert_eq!(session.made().len(), 1);
}

#[tokio::test]
async fn usage_reports_the_tokens_the_window_and_every_message() {
    let ran = run(&["usage"], Some(Holds::new(info()))).await;

    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(
        ran.out.contains("context: 900 of 8000 tokens (11%)"),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("msg_2  user"), "{}", ran.out);
    assert!(ran.out.contains("msg_4  assistant"), "{}", ran.out);
    assert!(ran.out.contains("40 bytes"), "{}", ran.out);
}

#[tokio::test]
async fn usage_names_who_stated_the_window() {
    let mut held = info();
    held.limit_source = Some("the models.dev catalog".to_owned());
    let ran = run(&["usage"], Some(Holds::new(held.clone()))).await;
    let expected = "context: 900 of 8000 tokens (11%), window from the models.dev catalog\n";
    assert!(ran.out.contains(expected), "{}", ran.out);

    held.last_input_tokens = None;
    let ran = run(&["usage"], Some(Holds::new(held))).await;
    let expected = "context: window 8000 tokens from the models.dev catalog; no reply";
    assert!(ran.out.contains(expected), "{}", ran.out);
}

#[tokio::test]
async fn bare_context_is_usage() {
    let bare = run(&[], Some(Holds::new(info()))).await;
    let named = run(&["usage"], Some(Holds::new(info()))).await;
    assert!(bare.out.contains("messages:"), "{}", bare.out);
    assert_eq!((bare.code, bare.out), (named.code, named.out));
}

#[tokio::test]
async fn usage_marks_what_is_pinned_and_what_is_out_of_the_view() {
    let mut held = info();
    held.edits = vec![
        ContextEdit::pin(vec!["msg_2".into()]),
        ContextEdit::drop_messages(vec!["msg_4".into()]),
    ];

    let ran = run(&["usage"], Some(Holds::new(held))).await;

    let line = |id: &str| {
        ran.out
            .lines()
            .find(|line| line.contains(id))
            .unwrap_or_default()
            .to_owned()
    };
    assert!(line("msg_2").ends_with("pinned"), "{}", ran.out);
    assert!(line("msg_4").ends_with("out of view"), "{}", ran.out);
    assert!(!line("msg_6").contains("pinned") && !line("msg_6").contains("out of view"));
}

/// A message dropped or summarized before it was pinned is still out of the
/// view (a pin protects against later edits and restores nothing), so its row
/// says both rather than letting `pinned` stand for the effective state.
#[tokio::test]
async fn a_message_pinned_after_it_was_removed_is_marked_pinned_and_out_of_view() {
    let mut held = info();
    held.edits = vec![
        ContextEdit::drop_messages(vec!["msg_2".into()]),
        ContextEdit::pin(vec!["msg_2".into()]),
        ContextEdit::summarize(vec!["msg_4".into()], "so far"),
        ContextEdit::pin(vec!["msg_4".into()]),
    ];

    let ran = run(&["usage"], Some(Holds::new(held))).await;

    for id in ["msg_2", "msg_4"] {
        let row = ran
            .out
            .lines()
            .find(|line| line.contains(id))
            .unwrap_or_default();
        assert!(
            row.ends_with("pinned, out of view"),
            "{id} is protected from later edits and still not shown: {row}"
        );
    }
}

/// After `/compact` the report is where a person reads the summary that
/// replaced the older messages, so each committed edit is listed, with the
/// summary text, in a bounded space.
#[tokio::test]
async fn usage_lists_the_edits_and_the_summary_text_they_committed() {
    let mut held = info();
    held.edits = vec![
        ContextEdit::pin(vec!["msg_6".into()]),
        ContextEdit::summarize(
            vec!["msg_2".into(), "msg_4".into()],
            "the build was fixed\nand the tests pass",
        ),
    ];

    let ran = run(&["usage"], Some(Holds::new(held))).await;

    assert!(ran.out.contains("edits:"), "{}", ran.out);
    assert!(ran.out.contains("1. pin msg_6"), "{}", ran.out);
    assert!(ran.out.contains("2. summarize msg_2 msg_4"), "{}", ran.out);
    assert!(ran.out.contains("the build was fixed"), "{}", ran.out);
    assert!(ran.out.contains("and the tests pass"), "{}", ran.out);
}

#[tokio::test]
async fn the_edit_listing_stays_small_however_many_edits_and_however_long_a_summary() {
    let mut held = info();
    held.edits = (0..50)
        .map(|n| ContextEdit::drop_messages(vec![format!("msg_{}", 100 + n).as_str().into()]))
        .collect();
    held.edits.push(ContextEdit::summarize(
        (0..40)
            .map(|n| format!("msg_{n}").as_str().into())
            .collect(),
        "x".repeat(10_000),
    ));

    let ran = run(&["usage"], Some(Holds::new(held))).await;

    assert!(ran.out.len() < 4_000, "{} bytes", ran.out.len());
    assert!(ran.out.contains("earlier edits not shown"), "{}", ran.out);
    assert!(
        ran.out.contains("more bytes") || ran.out.contains("more characters"),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains("more"),
        "the long id list is cut: {}",
        ran.out
    );
}

/// The meter has nothing to show for a request the endpoint refused, because
/// no reply reported a count. The flag is how the report says why the window
/// is full anyway.
#[tokio::test]
async fn usage_names_a_refusal_for_length_and_the_command_that_makes_room() {
    let mut refused = info();
    refused.rejected_for_length = true;

    let ran = run(&["usage"], Some(Holds::new(refused))).await;

    assert_eq!(ran.code, 0, "{}", ran.err);
    let line = ran
        .out
        .lines()
        .find(|line| line.contains("refused"))
        .unwrap_or_else(|| panic!("a line naming the refusal: {}", ran.out));
    assert!(line.contains("too long for the model"), "{line}");
    assert!(line.contains("context drop"), "{line}");
    assert!(line.contains("context summarize"), "{line}");
    assert!(
        ran.out.contains("messages:") && ran.out.contains("msg_2"),
        "the rest of the report is unchanged: {}",
        ran.out
    );
}

#[tokio::test]
async fn usage_says_nothing_of_a_refusal_when_the_last_request_was_taken() {
    let ran = run(&["usage"], Some(Holds::new(info()))).await;
    assert!(!ran.out.contains("refused"), "{}", ran.out);
}

/// With nothing in the context there is nothing to drop, but the endpoint's
/// answer is still the fact the report leads with.
#[tokio::test]
async fn usage_names_a_refusal_even_when_no_message_is_listed() {
    let refused = ContextInfo::default().with_rejected_for_length(true);

    let ran = run(&["usage"], Some(Holds::new(refused))).await;

    assert!(ran.out.contains("refused"), "{}", ran.out);
    assert!(ran.out.contains("messages: none"), "{}", ran.out);
}

#[tokio::test]
async fn usage_says_what_it_cannot_know_instead_of_guessing() {
    let mut no_window = info();
    no_window.limit = None;
    let ran = run(&["usage"], Some(Holds::new(no_window))).await;
    assert!(ran.out.contains("context: 900 tokens"), "{}", ran.out);
    assert!(
        ran.out.contains("context_window"),
        "names the key: {}",
        ran.out
    );

    let mut no_usage = info();
    no_usage.last_input_tokens = None;
    let ran = run(&["usage"], Some(Holds::new(no_usage))).await;
    assert!(ran.out.contains("window 8000 tokens"), "{}", ran.out);
    assert!(ran.out.contains("no reply has reported"), "{}", ran.out);

    let ran = run(&["usage"], Some(Holds::new(ContextInfo::default()))).await;
    assert!(ran.out.contains("messages: none"), "{}", ran.out);
}

#[tokio::test]
async fn drop_pin_and_unpin_commit_one_edit_naming_every_id() {
    for (verb, expected) in [
        (
            "drop",
            ContextEdit::drop_messages(vec!["msg_6".into(), "msg_4".into()]),
        ),
        (
            "pin",
            ContextEdit::pin(vec!["msg_6".into(), "msg_4".into()]),
        ),
        (
            "unpin",
            ContextEdit::unpin(vec!["msg_6".into(), "msg_4".into()]),
        ),
    ] {
        let session = Holds::new(info());
        let ran = run(&[verb, "msg_6", "msg_4"], Some(session.clone())).await;

        assert_eq!(ran.code, 0, "{verb}: {}", ran.err);
        assert_eq!(session.made(), [expected], "{verb}");
        assert!(
            ran.out.contains("msg_6") && ran.out.contains("msg_4"),
            "{}",
            ran.out
        );
    }
}

fn cached() -> ContextInfo {
    info().with_prompt_cache(true)
}

#[tokio::test]
async fn a_drop_or_a_summary_says_where_the_providers_prompt_cache_starts_missing() {
    // Typed out of order: the cache is lost from the earliest in the transcript.
    let ran = run(&["drop", "msg_6", "msg_4"], Some(Holds::new(cached()))).await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(
        ran.out
            .contains("prompt cache is invalidated from msg_4 on"),
        "{}",
        ran.out
    );

    let ran = run(
        &["summarize", "msg_6", "msg_2", "--text", "gist"],
        Some(Holds::new(cached())),
    )
    .await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(
        ran.out
            .contains("prompt cache is invalidated from msg_2 on"),
        "{}",
        ran.out
    );
}

#[tokio::test]
async fn a_pin_and_an_unpin_change_nothing_sent_and_say_nothing_of_the_cache() {
    for verb in ["pin", "unpin"] {
        let ran = run(&[verb, "msg_2"], Some(Holds::new(cached()))).await;
        assert_eq!(ran.code, 0, "{}", ran.err);
        assert!(!ran.out.contains("cache"), "{verb}: {}", ran.out);
    }
}

#[tokio::test]
async fn an_endpoint_with_no_prompt_cache_hears_nothing_about_one() {
    let ran = run(&["drop", "msg_4"], Some(Holds::new(info()))).await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(!ran.out.contains("cache"), "{}", ran.out);
}

#[tokio::test]
async fn an_id_that_names_no_listed_message_adds_no_cache_line() {
    // The host refuses an unknown id; if it did not, there is no first message
    // to name, so nothing is said rather than a guess.
    let ran = run(&["drop", "msg_99"], Some(Holds::new(cached()))).await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(!ran.out.contains("cache"), "{}", ran.out);
}

#[tokio::test]
async fn summarize_commits_the_text_the_model_wrote() {
    let session = Holds::new(info());

    let ran = run(
        &[
            "summarize",
            "msg_2",
            "msg_4",
            "--text",
            "the build was fixed",
        ],
        Some(session.clone()),
    )
    .await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(
        session.made(),
        [ContextEdit::summarize(
            vec!["msg_2".into(), "msg_4".into()],
            "the build was fixed"
        )]
    );

    let joined = Holds::new(info());
    run(
        &["summarize", "--text=one line", "msg_2"],
        Some(joined.clone()),
    )
    .await;
    assert_eq!(
        joined.made(),
        [ContextEdit::summarize(vec!["msg_2".into()], "one line")],
        "the `--text=` spelling and flags before ids"
    );
}

#[tokio::test]
async fn a_malformed_call_exits_2_with_the_usage_and_changes_nothing() {
    for argv in [
        vec!["shuffle", "msg_2"],
        vec!["drop"],
        vec!["pin"],
        vec!["summarize", "msg_2"],
        vec!["summarize", "--text", "no ids"],
        vec!["summarize", "msg_2", "--text"],
        vec!["drop", "msg_2", "--force"],
        vec!["usage", "msg_2"],
    ] {
        let session = Holds::new(info());
        let ran = run(&argv, Some(session.clone())).await;

        assert_eq!(ran.code, 2, "{argv:?}");
        assert!(ran.err.contains("usage:"), "{argv:?}: {}", ran.err);
        assert!(session.made().is_empty(), "{argv:?}");
    }
}

#[tokio::test]
async fn the_sessions_refusal_is_the_commands_failure() {
    let session = Holds::refusing(info(), "`msg_99` is not a message in this session");

    let ran = run(&["drop", "msg_99"], Some(session)).await;

    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("msg_99"), "{}", ran.err);
}

#[tokio::test]
async fn dropping_or_summarizing_a_pinned_message_is_refused_before_it_is_committed() {
    let mut held = info();
    held.edits = vec![ContextEdit::pin(vec!["msg_2".into()])];
    for argv in [
        vec!["drop", "msg_2", "msg_4"],
        vec!["summarize", "msg_2", "--text", "x"],
    ] {
        let session = Holds::new(held.clone());
        let ran = run(&argv, Some(session.clone())).await;

        assert_eq!(ran.code, 1, "{argv:?}");
        assert!(
            ran.err.contains("msg_2") && ran.err.contains("unpin"),
            "{}",
            ran.err
        );
        assert_eq!(session.made(), [], "{argv:?}: nothing is half-applied");
    }
}

/// What is sent has to open with a message of the user's, and a drop is for good.
#[tokio::test]
async fn the_message_that_opens_the_conversation_is_not_dropped() {
    let session = Holds::new(info());
    let ran = run(&["drop", "msg_4", "msg_2"], Some(session.clone())).await;
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("context summarize msg_2"), "{}", ran.err);
    assert_eq!(session.made(), []);
    let ran = run(
        &["summarize", "msg_2", "--text", "x"],
        Some(session.clone()),
    )
    .await;
    assert_eq!(ran.code, 0, "{}", ran.err);
}

#[tokio::test]
async fn a_command_with_no_session_says_so() {
    let ran = run(&["usage"], None).await;
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("session"), "{}", ran.err);
}

#[tokio::test]
async fn every_verb_only_touches_the_session() {
    for argv in [
        vec![],
        vec!["usage"],
        vec!["drop", "msg_1"],
        vec!["summarize", "msg_1", "--text", "read"],
        vec!["pin", "msg_1"],
        vec!["unpin", "msg_1"],
        vec!["--help"],
        // Refused when it runs, which prints the usage and changes nothing.
        vec!["drop"],
        vec!["bogus"],
    ] {
        let words: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
        assert_eq!(
            ContextCommand.effect(&words).await,
            CommandEffect::Session,
            "{argv:?}"
        );
        assert_eq!(ContextCommand.starts(&words), None, "{argv:?}");
    }
}
