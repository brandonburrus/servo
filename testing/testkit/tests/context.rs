//! Model-managed context, end to end but in-process: a command's handle edits the
//! context mid-turn, the next request carries the edit, and a resumed session
//! shows the model what the live one did.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_core::{
    ChildHost, ChildRequest, Children, CurrentSession, Emitter, EventSink, Hosting, LocalExecutor,
    Prompt, ResumeFindings, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session, SessionSettings,
    SharedContext, Shell, ShellSettings, StoredLog, fold, render,
};
use servo_agent_plugin_sdk::{
    ContextEdit, ContextInfo, EditContextPolicy, Error, Event, EventPayload, Message, ModelDelta,
    PromptEnv, RegisteredHook, Result, SessionCtx, SessionOps, ToolBeforeAnswer, ToolBeforeHook,
    ToolBeforeInput, Usage,
};
use servo_agent_testkit::{RecordingSink, Script, ScriptedProvider, text_reply, tool_calls_reply};
use tokio_util::sync::CancellationToken;

/// A host that builds no children: these sessions only edit their own context.
struct NoChildren;

#[async_trait]
impl ChildHost for NoChildren {
    async fn build(self: Arc<Self>, _request: ChildRequest<'_>) -> Result<Session> {
        Err(Error::Other("these sessions start no children".to_owned()))
    }
}

/// What a command does from inside a turn: ask for the context, make some edits.
///
/// A hosted command is handed the same `CurrentSession` handle, so a hook that
/// calls it from `ToolBefore` is calling it from where a command runs.
struct Commander {
    handle: Arc<dyn SessionOps>,
    /// The edits to make, worked out from what the command reads.
    plan: Plan,
    seen: Arc<Mutex<Seen>>,
}

/// Which edits a command makes once it has read the context.
type Plan = fn(&ContextInfo) -> Vec<ContextEdit>;

#[derive(Default)]
struct Seen {
    context: Option<ContextInfo>,
    refusals: Vec<String>,
    ran: bool,
}

#[async_trait]
impl ToolBeforeHook for Commander {
    async fn call(&self, _input: ToolBeforeInput, _ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        if std::mem::replace(&mut self.seen.lock().unwrap().ran, true) {
            return Ok(ToolBeforeAnswer::unchanged());
        }
        let context = self.handle.context().await?;
        let edits = (self.plan)(&context);
        self.seen.lock().unwrap().context = Some(context);
        for edit in edits {
            if let Err(error) = self.handle.edit_context(edit).await {
                self.seen.lock().unwrap().refusals.push(error.to_string());
            }
        }
        Ok(ToolBeforeAnswer::unchanged())
    }
}

fn tempdir() -> PathBuf {
    // The clock alone is not unique enough: tests start in parallel and a coarse
    // clock gives two of them one name, so one's cleanup deletes the other's
    // working directory under a running command.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "servo-context-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

fn settings(cwd: &Path, hooks: Vec<RegisteredHook>) -> SessionSettings {
    SessionSettings {
        session_id: "sess_1".into(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: cwd.display().to_string(),
        model: "test-model".to_owned(),
        provider: "test".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        reasoning: servo_agent_core::ReasoningProfile {
            context_window: Some(8000),
            ..Default::default()
        },
        reasoning_effort: None,
        providers: None,
        retry: RetryPolicy::immediate(),
        blobs: None,
        dispatcher: None,
        hooks,
        hook_timeouts: BTreeMap::new(),
        session_dir: None,
    }
}

fn shell(cwd: &Path) -> Shell {
    Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd))
}

fn prompt(cwd: &Path) -> Prompt {
    futures::FutureExt::now_or_never(render(
        &PromptEnv::new("linux", "x86_64", cwd.display().to_string()),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

fn call_arguments(dir: &Path) -> String {
    serde_json::json!({
        "command": "printf hi",
        "description": "Print a greeting",
        "dir": dir.display().to_string(),
    })
    .to_string()
}

/// A session whose command-side handle makes `edits` the first time it runs a call.
struct Rig {
    session: Session,
    sink: Arc<RecordingSink>,
    provider: Arc<ScriptedProvider>,
    seen: Arc<Mutex<Seen>>,
    shared: SharedContext,
    dir: PathBuf,
}

/// Turn one answers in text; turn two runs one command and then answers.
fn rig(plan: Plan) -> Rig {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let emitter: Emitter = sink.emitter();
    let shared = SharedContext::default();
    let handle = CurrentSession::handle(
        Hosting::new("sess_1".into(), 0, &dir).with_context(shared.clone()),
        Arc::new(NoChildren),
        emitter.clone(),
        Children::new(),
    );
    let seen = Arc::new(Mutex::new(Seen::default()));
    let hooks = vec![RegisteredHook::tool_before(
        "commander",
        Arc::new(Commander {
            handle,
            plan,
            seen: Arc::clone(&seen),
        }),
    )];
    let provider = ScriptedProvider::new([
        Script::Deltas(text_reply("first answer")),
        Script::Deltas(used(tool_calls_reply(&[(
            "call_1",
            "bash",
            &call_arguments(&dir),
        )]))),
        Script::Deltas(text_reply("second answer")),
        Script::Deltas(used(text_reply("third answer"))),
    ]);
    let mut session = Session::start(
        settings(&dir, hooks),
        prompt(&dir),
        provider.clone(),
        shell(&dir),
        emitter,
    );
    session.share_context(&shared);
    session.set_context_policy(Arc::new(EditContextPolicy));
    Rig {
        session,
        sink,
        provider,
        seen,
        shared,
        dir,
    }
}

/// The reply, reporting that the request it answered used 1234 input tokens.
fn used(mut deltas: Vec<ModelDelta>) -> Vec<ModelDelta> {
    for delta in &mut deltas {
        if let ModelDelta::Finish { usage, .. } = delta {
            *usage = Usage::new(1234, 5, None, None);
        }
    }
    deltas
}

/// `text` with each `exit=N <seconds>s` header's duration replaced by `<time>`, so a
/// snapshot does not depend on how fast the machine ran `printf`.
fn without_durations(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("exit=") {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let header_end = from.find(' ').map_or(from.len(), |space| space + 1);
        let (header, after) = from.split_at(header_end);
        out.push_str(header);
        let duration = after.find('s').filter(|end| {
            after[..*end]
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.')
        });
        match duration {
            Some(end) => {
                out.push_str("<time>");
                rest = &after[end..];
            }
            None => rest = after,
        }
    }
    out.push_str(rest);
    out
}

fn texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .map(|message| match message {
            Message::Tool { .. } => format!("[tool] {}", message.text()),
            Message::Assistant { .. } if !message.tool_calls().is_empty() => {
                format!("[calls] {}", message.text())
            }
            other => other.text(),
        })
        .collect()
}

async fn two_turns(rig: &mut Rig) {
    let cancel = CancellationToken::new();
    rig.session
        .send("first question", &cancel)
        .await
        .expect("turn one");
    rig.session
        .send("second question", &cancel)
        .await
        .expect("turn two");
}

/// The ids of the entries at `positions`, in the order the command read them.
fn at(context: &ContextInfo, positions: &[usize]) -> Vec<servo_agent_plugin_sdk::MsgId> {
    positions
        .iter()
        .map(|position| context.entries[*position].id.clone())
        .collect()
}

/// Turn one: a question and an answer. Turn two: a question, a command, an answer.
/// A command reads `[q1, a1, q2, a2-with-the-call]`.
const FIRST_TURN: [usize; 2] = [0, 1];

#[tokio::test]
async fn an_edit_a_command_makes_changes_the_next_request_and_not_the_log() {
    let mut rig = rig(|context| vec![ContextEdit::drop_messages(at(context, &FIRST_TURN))]);

    two_turns(&mut rig).await;

    let requests = rig.provider.requests();
    assert_eq!(
        texts(&requests[1].messages),
        ["first question", "first answer", "second question"],
        "before the edit the model sees the whole conversation"
    );
    let after = texts(&requests[2].messages);
    assert_eq!(after.len(), 3, "{after:?}");
    assert_eq!(
        (after[0].as_str(), after[1].as_str()),
        ("second question", "[calls] "),
        "after the edit the first turn is out of the model's view"
    );
    assert!(after[2].starts_with("[tool] "), "{after:?}");
    assert!(rig.seen.lock().unwrap().refusals.is_empty());

    // The log keeps every message and says what was done to the view.
    let folded = fold(rig.sink.committed());
    assert_eq!(folded.messages.len(), 6, "{:?}", folded.messages);
    let context = rig.seen.lock().unwrap().context.clone().unwrap();
    assert_eq!(
        folded.edits,
        [ContextEdit::drop_messages(at(&context, &FIRST_TURN))]
    );
    std::fs::remove_dir_all(&rig.dir).ok();
}

#[tokio::test]
async fn a_pinned_message_survives_a_drop_that_names_it() {
    let mut rig = rig(|context| {
        vec![
            ContextEdit::pin(at(context, &[0])),
            ContextEdit::drop_messages(at(context, &FIRST_TURN)),
        ]
    });

    two_turns(&mut rig).await;

    let after = texts(&rig.provider.requests()[2].messages);
    assert_eq!(after[0], "first question", "the pin held");
    assert!(
        !after.contains(&"first answer".to_owned()),
        "the unpinned answer went: {after:?}"
    );
    std::fs::remove_dir_all(&rig.dir).ok();
}

#[tokio::test]
async fn dropping_the_message_that_made_a_call_takes_its_result_with_it() {
    // Position 3 is the reply that asked for the command the hook is running under.
    let mut rig = rig(|context| vec![ContextEdit::drop_messages(at(context, &[3]))]);

    two_turns(&mut rig).await;

    let after = &rig.provider.requests()[2].messages;
    assert!(
        after
            .iter()
            .all(|message| !matches!(message, Message::Tool { .. })),
        "a result with no call is an invalid conversation: {after:?}"
    );
    assert_eq!(
        texts(after),
        ["first question", "first answer", "second question"]
    );
    std::fs::remove_dir_all(&rig.dir).ok();
}

#[tokio::test]
async fn an_edit_naming_a_message_the_session_does_not_hold_is_refused_and_changes_nothing() {
    let mut rig = rig(|_| vec![ContextEdit::drop_messages(vec!["msg_99".into()])]);

    two_turns(&mut rig).await;

    let seen = rig.seen.lock().unwrap();
    assert_eq!(seen.refusals.len(), 1, "{:?}", seen.refusals);
    assert!(seen.refusals[0].contains("msg_99"), "{:?}", seen.refusals);
    drop(seen);
    assert!(
        !rig.sink.types().contains(&"context.edit".to_owned()),
        "a refused edit is never committed"
    );
    assert_eq!(rig.provider.requests()[2].messages.len(), 5);
    std::fs::remove_dir_all(&rig.dir).ok();
}

#[tokio::test]
async fn a_command_reads_the_ids_the_usage_and_the_limit_its_session_published() {
    let mut rig = rig(|_| Vec::new());

    two_turns(&mut rig).await;

    let seen = rig.seen.lock().unwrap();
    let context = seen.context.as_ref().expect("the command read the context");
    let roles: Vec<&str> = context.entries.iter().map(|entry| &*entry.role).collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
    assert!(
        context.entries.iter().all(|entry| entry.bytes > 0),
        "{:?}",
        context.entries
    );
    assert_eq!(context.limit, Some(8000));
    assert_eq!(
        context.last_input_tokens,
        Some(1234),
        "the reply that asked for this command reported its request's tokens"
    );
    let calls: Vec<bool> = context
        .entries
        .iter()
        .map(|entry| entry.tool_calls)
        .collect();
    assert_eq!(
        calls,
        [false, false, false, true],
        "only the last one called"
    );
    drop(seen);
    std::fs::remove_dir_all(&rig.dir).ok();
}

/// What the session had published each time a turn ended.
struct AtTheEnd {
    shared: SharedContext,
    read: Mutex<Vec<Option<u64>>>,
}

impl EventSink for AtTheEnd {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if matches!(event.payload, EventPayload::TurnFinished { .. }) {
            let read = self.shared.get().last_input_tokens;
            self.read.lock().unwrap().push(read);
        }
        Ok(())
    }
}

/// A surface asks how full the context is as soon as it is told that a turn ended.
#[tokio::test]
async fn the_usage_of_a_turn_is_there_when_its_end_is_told() {
    let dir = tempdir();
    let shared = SharedContext::default();
    let sink = Arc::new(AtTheEnd {
        shared: shared.clone(),
        read: Mutex::default(),
    });
    let mut session = Session::start(
        settings(&dir, Vec::new()),
        prompt(&dir),
        ScriptedProvider::new([Script::Deltas(used(text_reply("an answer")))]),
        shell(&dir),
        Emitter::new(Arc::clone(&sink) as Arc<dyn EventSink>),
    );
    session.share_context(&shared);
    session
        .send("a question", &CancellationToken::new())
        .await
        .expect("the turn");
    assert_eq!(*sink.read.lock().unwrap(), [Some(1234)]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A reading describes the context its request carried, so an edit made since is
/// one it did not count until the next reply does.
#[tokio::test]
async fn a_reading_says_how_many_edits_its_request_already_carried() {
    let mut rig = rig(|context| vec![ContextEdit::drop_messages(at(context, &FIRST_TURN))]);

    two_turns(&mut rig).await;

    let measured = rig.seen.lock().unwrap().context.clone().unwrap();
    assert_eq!(measured.measured_edits, 0, "asked before the edit");
    assert_eq!(
        rig.shared.get().measured_edits,
        0,
        "that reply had no usage"
    );
    rig.session
        .send("third question", &CancellationToken::new())
        .await
        .expect("turn three");
    assert_eq!(rig.shared.get().measured_edits, 1);
    std::fs::remove_dir_all(&rig.dir).ok();
}

/// The same committed edits must show the model the same thing after a resume as
/// they did live.
#[tokio::test]
async fn a_resumed_session_shows_the_model_what_the_live_one_would_have() {
    let mut rig = rig(|context| {
        vec![
            ContextEdit::pin(at(context, &[0])),
            ContextEdit::summarize(at(context, &FIRST_TURN), "greetings were exchanged"),
        ]
    });
    two_turns(&mut rig).await;
    let log = rig.sink.committed();

    // The live session asks again.
    rig.session
        .send("third question", &CancellationToken::new())
        .await
        .expect("turn three");
    let live = rig.provider.requests().last().unwrap().messages.clone();

    // A new process opens the stored log and asks the same thing.
    let resumed_provider = ScriptedProvider::always(Script::Deltas(text_reply("third answer")));
    let mut resumed = Session::resume(
        settings(&rig.dir, Vec::new()),
        prompt(&rig.dir),
        resumed_provider.clone(),
        shell(&rig.dir),
        RecordingSink::new().emitter(),
        &StoredLog {
            events: log,
            dropped_bytes: 0,
        },
        ResumeFindings::default(),
    );
    resumed.set_context_policy(Arc::new(EditContextPolicy));
    resumed
        .send("third question", &CancellationToken::new())
        .await
        .expect("the resumed turn");
    let replayed = resumed_provider.requests().last().unwrap().messages.clone();

    assert_eq!(replayed, live);
    // The shell reports how long the command took, which is the one thing in the
    // view that is not the same twice; the equality above is exact.
    insta::assert_snapshot!(without_durations(&texts(&replayed).join("\n---\n")));
    std::fs::remove_dir_all(&rig.dir).ok();
}
