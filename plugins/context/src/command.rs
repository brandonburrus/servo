//! The `context` command: report how full the context is, and edit what the model
//! is shown of it.

use std::fmt::Write as _;

use async_trait::async_trait;
use servo_agent_sdk::{
    Command, CommandIo, CommandSpec, ContextEdit, ContextInfo, ContextOp, Invocation, MsgId,
    Result, pinned_ids, removed_ids,
};
use tokio::io::AsyncWriteExt;

const SUMMARY: &str = "Use when the context window approaches its limit, which is reported as a \
     percentage `[context %]` periodically. Run `context usage` to list messages by ID, then \
     drop, summarize, or pin them.";

const HELP: &str = "usage: context [usage]
       context drop <id>...
       context summarize <id>... --text <summary>
       context pin <id>...
       context unpin <id>...

context manages your context window: the conversation sent to you with every request,
made up of the user's messages, your replies, and your command results. The window is
the most the model can read at once, counted in tokens. When the window is half full, a
tool result ends with a meter line such as `[context 60%]`: the percent of the window the
last request used. The meter appears the first time the window reaches 50% and again at
each 10% step above that, and stays quiet in between and while the window size is
unknown. As the meter rises, trim what you no longer need. From 90% the meter becomes a
warning that names this command.

usage      show the tokens the last request used, the window, every message by id
           with its size, and the edits so far with their summaries. Bare
           `context` does the same.
drop       leave messages out of what you are sent, for example a long test log
           you have already read.
summarize  replace messages with one summary you write. --text is required. Keep
           what you still need: file paths, decisions, and what failed.
pin        protect messages from a later drop or summarize, for example the user's
           task and any instruction that must stay in front of you.
unpin      withdraw a pin.

An id is one `context usage` lists. A tool result is edited with the message that
made its call. Nothing is deleted: the session log keeps every message, and an edit
only changes what you are sent from the next request on.";

/// The `context` command.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ContextCommand;

#[async_trait]
impl Command for ContextCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("context", SUMMARY, HELP)
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                say(io.stderr(), &format!("context: {problem}\n{USAGE}\n")).await;
                return Ok(2);
            }
        };
        let Some(session) = invocation.session else {
            say(io.stderr(), "context: no session is hosting this command\n").await;
            return Ok(1);
        };
        let held = match session.context().await {
            Ok(held) => held,
            Err(error) => {
                say(io.stderr(), &format!("context: {error}\n")).await;
                return Ok(1);
            }
        };
        let edit = match request {
            Request::Usage => {
                say(io.stdout(), &usage(&held)).await;
                return Ok(0);
            }
            Request::Edit(edit) => edit,
        };
        if matches!(edit.op, ContextOp::Drop | ContextOp::Summarize) {
            let pinned = pinned_ids(&held.edits);
            if let Some(id) = edit.msg_ids.iter().find(|id| pinned.contains(id)) {
                say(
                    io.stderr(),
                    &format!("context: {id} is pinned; unpin it first with `context unpin {id}`\n"),
                )
                .await;
                return Ok(1);
            }
        }
        let done = confirmation(&edit, &held);
        if let Err(error) = session.edit_context(edit).await {
            say(io.stderr(), &format!("context: {error}\n")).await;
            return Ok(1);
        }
        say(io.stdout(), &done).await;
        Ok(0)
    }
}

const USAGE: &str = "usage: context [usage] | drop <id>... | summarize <id>... --text <summary> \
     | pin <id>... | unpin <id>...";

enum Request {
    Usage,
    Edit(ContextEdit),
}

/// Read the arguments into what to do, or say what is wrong with them.
fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let Some((verb, rest)) = argv.split_first() else {
        return Ok(Request::Usage);
    };
    if verb == "usage" {
        return if rest.is_empty() {
            Ok(Request::Usage)
        } else {
            Err("`usage` takes no arguments".to_owned())
        };
    }
    let wants_text = verb == "summarize";
    if !matches!(verb.as_str(), "drop" | "summarize" | "pin" | "unpin") {
        return Err(format!("`{verb}` is not a subcommand"));
    }
    let (ids, text) = ids_and_text(rest, wants_text)?;
    if ids.is_empty() {
        return Err(format!("`{verb}` needs at least one message id"));
    }
    Ok(Request::Edit(match verb.as_str() {
        "drop" => ContextEdit::drop_messages(ids),
        "pin" => ContextEdit::pin(ids),
        "unpin" => ContextEdit::unpin(ids),
        _ => ContextEdit::summarize(ids, text.ok_or("`summarize` needs --text <summary>")?),
    }))
}

/// The message ids among `args`, and the `--text` value when the verb takes one.
fn ids_and_text(
    args: &[String],
    wants_text: bool,
) -> std::result::Result<(Vec<MsgId>, Option<String>), String> {
    let mut ids = Vec::new();
    let mut text = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if wants_text && arg == "--text" {
            text = Some(
                args.next()
                    .ok_or("--text needs the summary as its value")?
                    .clone(),
            );
        } else if let Some(value) = arg.strip_prefix("--text=").filter(|_| wants_text) {
            text = Some(value.to_owned());
        } else if arg.starts_with('-') {
            return Err(format!("`{arg}` is not an option here"));
        } else {
            ids.push(MsgId::from(arg.as_str()));
        }
    }
    Ok((ids, text))
}

fn ids_line(ids: &[MsgId]) -> String {
    ids.iter().map(MsgId::as_str).collect::<Vec<_>>().join(" ")
}

fn confirmation(edit: &ContextEdit, held: &ContextInfo) -> String {
    let ids = ids_line(&edit.msg_ids);
    let mut done = match edit.op {
        ContextOp::Drop => {
            format!("dropped {ids}: the model no longer sees them; the log keeps them\n")
        }
        ContextOp::Summarize => {
            format!("summarized {ids} into one summary the model sees in their place\n")
        }
        ContextOp::Pin => format!("pinned {ids}\n"),
        ContextOp::Unpin => format!("unpinned {ids}\n"),
    };
    // Dropping or summarizing rewrites everything the provider cached from the
    // first message it touches, so the earliest of them in transcript order is
    // where the next request starts paying again. A pin changes nothing sent.
    if held.prompt_cache
        && matches!(edit.op, ContextOp::Drop | ContextOp::Summarize)
        && let Some(first) = held
            .entries
            .iter()
            .find(|entry| edit.msg_ids.contains(&entry.id))
    {
        done.push_str(&format!(
            "the provider's prompt cache is invalidated from {} on, so the next request is \
             a cache miss from there\n",
            first.id
        ));
    }
    done
}

/// What `usage` says when the endpoint's last answer was a refusal for length.
const REFUSED_FOR_LENGTH: &str = "refused: the endpoint took the last request as too long for the \
     model; make room with `context drop` or `context summarize`\n";

/// How full the context is, and every message an edit can name.
fn usage(held: &ContextInfo) -> String {
    let mut report = match (held.last_input_tokens, held.limit) {
        (Some(used), Some(limit)) => {
            format!(
                "context: {used} of {limit} tokens ({}%)\n",
                used * 100 / limit
            )
        }
        (Some(used), None) => format!(
            "context: {used} tokens (the model's window is not set: write \
             providers.<name>.models.<id>.context_window)\n"
        ),
        (None, Some(limit)) => {
            format!("context: window {limit} tokens; no reply has reported its usage yet\n")
        }
        (None, None) => "context: usage unknown: no reply has reported it and the model's \
             window is not set\n"
            .to_owned(),
    };
    // The percentage above is the last request that was taken. The one the
    // endpoint refused reported nothing, so this line is the only place that says
    // why a window that reads as not full is in fact too small for what is held.
    if held.rejected_for_length {
        report.push_str(REFUSED_FOR_LENGTH);
    }
    if held.entries.is_empty() {
        report.push_str("messages: none\n");
        return report;
    }
    let pinned = pinned_ids(&held.edits);
    let removed = removed_ids(&held.edits);
    report.push_str("messages:\n");
    for entry in &held.entries {
        // A pin protects against later edits and restores nothing, so a message can
        // be both: the row says what is true of it, not whichever is checked first.
        let mut flags = Vec::new();
        if pinned.contains(&entry.id) {
            flags.push("pinned");
        }
        if removed.contains(&entry.id) {
            flags.push("out of view");
        }
        let flag = if flags.is_empty() {
            String::new()
        } else {
            format!("  {}", flags.join(", "))
        };
        let _ = writeln!(
            report,
            "  {}  {:<9}  {} bytes{flag}",
            entry.id, entry.role, entry.bytes
        );
    }
    report.push_str(&edits_report(&held.edits));
    report
}

/// The most edits listed; older ones are counted.
const EDITS_SHOWN: usize = 20;
/// The most ids named on one edit's line.
const IDS_SHOWN: usize = 8;
/// The most characters of one summary shown.
const SUMMARY_SHOWN: usize = 600;

/// The committed edits, newest last, with the text of each summary: after a
/// compaction this is where the summary that replaced the older messages is read.
fn edits_report(edits: &[ContextEdit]) -> String {
    if edits.is_empty() {
        return String::new();
    }
    let mut report = String::from("edits:\n");
    let hidden = edits.len().saturating_sub(EDITS_SHOWN);
    if hidden > 0 {
        let _ = writeln!(report, "  ({hidden} earlier edits not shown)");
    }
    for (index, edit) in edits.iter().enumerate().skip(hidden) {
        let ids = edit
            .msg_ids
            .iter()
            .take(IDS_SHOWN)
            .map(MsgId::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let more = edit.msg_ids.len().saturating_sub(IDS_SHOWN);
        let more = if more > 0 {
            format!(" (+{more} more)")
        } else {
            String::new()
        };
        let _ = writeln!(report, "  {}. {} {ids}{more}", index + 1, edit.op.as_str());
        if let Some(text) = &edit.text {
            let shown: String = text.chars().take(SUMMARY_SHOWN).collect();
            for line in shown.lines() {
                let _ = writeln!(report, "     {line}");
            }
            let cut = text.chars().count().saturating_sub(SUMMARY_SHOWN);
            if cut > 0 {
                let _ = writeln!(report, "     [... {cut} more characters]");
            }
        }
    }
    report
}

/// A command that cannot reach its caller has nothing left to do about it, so the
/// write's own failure is not a second thing to report.
async fn say(out: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), text: &str) {
    let _ = out.write_all(text.as_bytes()).await;
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use servo_agent_sdk::{
        ChildSpec, ContextEdit, ContextEntry, ContextInfo, Error, EventStream, ModelInfo,
        SessionHandle, SessionId, SessionSnapshot, Spawned, TurnId, TurnOutcome,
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
    impl SessionHandle for Holds {
        fn id(&self) -> SessionId {
            SessionId::from("sess_1")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("no children".to_owned()))
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Err(Error::Other("no asking".to_owned()))
        }

        async fn send(&self, _: &str) -> Result<TurnId> {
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

    fn entry(id: &str, role: &'static str, bytes: usize) -> ContextEntry {
        ContextEntry {
            id: id.into(),
            role,
            bytes,
            steered: false,
        }
    }

    fn info() -> ContextInfo {
        ContextInfo {
            entries: vec![
                entry("msg_2", "user", 12),
                entry("msg_4", "assistant", 40),
                entry("msg_6", "user", 7),
            ],
            last_input_tokens: Some(900),
            limit: Some(8000),
            edits: Vec::new(),
            prompt_cache: false,
            rejected_for_length: false,
        }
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
            "[context %]",
            "context usage",
            "drop, summarize, or pin",
        ] {
            assert!(spec.summary.contains(needed), "summary lacks {needed:?}");
        }
        for needed in [
            "counted in tokens",
            "meter line",
            "each 10% step",
            "From 90%",
            "pin",
            "drop",
            "summarize",
            "Nothing is deleted",
        ] {
            assert!(spec.help.contains(needed), "help lacks {needed:?}");
        }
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
        assert!(line.contains("`context drop`"), "{line}");
        assert!(line.contains("`context summarize`"), "{line}");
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
        let refused = ContextInfo {
            rejected_for_length: true,
            ..ContextInfo::default()
        };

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
                ContextEdit::drop_messages(vec!["msg_2".into(), "msg_4".into()]),
            ),
            (
                "pin",
                ContextEdit::pin(vec!["msg_2".into(), "msg_4".into()]),
            ),
            (
                "unpin",
                ContextEdit::unpin(vec!["msg_2".into(), "msg_4".into()]),
            ),
        ] {
            let session = Holds::new(info());
            let ran = run(&[verb, "msg_2", "msg_4"], Some(session.clone())).await;

            assert_eq!(ran.code, 0, "{verb}: {}", ran.err);
            assert_eq!(session.made(), [expected], "{verb}");
            assert!(
                ran.out.contains("msg_2") && ran.out.contains("msg_4"),
                "{}",
                ran.out
            );
        }
    }

    fn cached() -> ContextInfo {
        ContextInfo {
            prompt_cache: true,
            ..info()
        }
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

    #[tokio::test]
    async fn a_command_with_no_session_says_so() {
        let ran = run(&["usage"], None).await;
        assert_eq!(ran.code, 1);
        assert!(ran.err.contains("session"), "{}", ran.err);
    }
}
