//! Messages that wait for the model: what the log says of them, and what becomes of
//! them when the session ends before they were read.

#[path = "queue/moved.rs"]
mod moved;
#[path = "queue/names.rs"]
mod names;
#[path = "queue/outside.rs"]
mod outside;
#[path = "queue/skills.rs"]
mod skills;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_core::{
    Children, Closer, DiscardEvents, EventSink, FANOUT_CAPACITY, Fanout, FirstNames, Prompt,
    RedactionBoundary, ResumeFindings, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, Shell, ShellSettings, StoredLog, render,
};
use servo_agent_plugin_sdk::{
    Attachment, BoxStream, ConfiguredHook, ContentPart, Delivery, EndReason, Error, Event,
    EventPayload, HookOutcome, HookPayload, HookPoint, Input, ModelDelta, ModelRequest, PromptEnv,
    Provider, QueueId, RegisteredHook, Result, SessionCtx, SessionHandle, SlashCommandEntry,
    Standing, TurnReason, TurnStartAnswer, TurnStartHook, TurnStartInput, UserMessageAnswer,
    UserMessageHook, UserMessageInput, WatchFrom, WireRequest,
};
use servo_agent_testkit::{
    DyingSink, FakeSession, MemoryBlobs, RecordingSink, Script, ScriptedProvider,
};
use servo_agent_testkit::{text_reply, tool_call_reply};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really a picture";

/// How long to wait for what should happen at once.
const PATIENCE: Duration = Duration::from_secs(20);

fn picture() -> Attachment {
    Attachment::new("shot.png", PNG.to_vec())
}

fn with_picture(text: &str) -> Input {
    Input::new(text).with_attachments(vec![picture()])
}

/// A model that plays a script, whose key is there unless a test says otherwise.
struct Model {
    script: Arc<ScriptedProvider>,
    key: Mutex<Option<Key>>,
    asked_for_key: Notify,
}

/// What becomes of the key of the next turn.
enum Key {
    Arrives(Arc<Notify>),
    NeverArrives,
    IsRefused,
    Panics,
}

impl Model {
    fn playing(script: impl IntoIterator<Item = Script>) -> Arc<Self> {
        Arc::new(Self {
            script: ScriptedProvider::new(script),
            key: Mutex::default(),
            asked_for_key: Notify::new(),
        })
    }

    fn next_key(&self, key: Key) {
        *self.key.lock().unwrap() = Some(key);
    }
}

#[async_trait]
impl Provider for Model {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.script.encode(request)
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn prepare(&self) -> Result<()> {
        let key = self.key.lock().unwrap().take();
        match key {
            Some(Key::Arrives(given)) => {
                self.asked_for_key.notify_one();
                given.notified().await;
                Ok(())
            }
            Some(Key::NeverArrives) => {
                self.asked_for_key.notify_one();
                std::future::pending().await
            }
            Some(Key::IsRefused) => Err(Error::Other("the keychain is locked".to_owned())),
            Some(Key::Panics) => panic!("the keychain broke"),
            None => Ok(()),
        }
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        self.script.send(wire, cancel).await
    }
}

/// One process with the session open, and the log it opened it from.
struct Opened {
    session: Arc<dyn SessionHandle>,
    closer: Closer,
    model: Arc<Model>,
    before: Vec<Event>,
    sink: Arc<RecordingSink>,
}

/// What stays when the process goes.
#[derive(Clone, Default)]
struct Disk {
    blobs: Arc<MemoryBlobs>,
    hooks: Vec<RegisteredHook>,
    /// Whether there is no room for a message that waits, or for anything after it.
    full: bool,
    /// Where the session works, if a test has something there.
    folder: Option<PathBuf>,
    /// What the session's sandbox keeps from commands.
    protected: Vec<PathBuf>,
    redaction: RedactionBoundary,
    commands: Vec<Arc<SlashCommandEntry>>,
    /// Where the first message was typed, if the session was moved for it.
    first: Option<FirstNames>,
}

impl Disk {
    /// Open the session `log` holds, or a new one when it holds none.
    fn open(&self, log: Vec<Event>, script: impl IntoIterator<Item = Script>) -> Opened {
        let model = Model::playing(script);
        let cwd = self.folder.clone().unwrap_or_else(std::env::temp_dir);
        let settings = SessionSettings {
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
            reasoning: servo_agent_core::ReasoningProfile::default(),
            reasoning_effort: None,
            providers: None,
            retry: RetryPolicy::immediate(),
            blobs: Some(self.blobs.clone()),
            dispatcher: None,
            hooks: self.hooks.clone(),
            hook_timeouts: std::collections::BTreeMap::new(),
            session_dir: None,
        };
        let sink = RecordingSink::new();
        let written: Arc<dyn EventSink> = if self.full {
            DyingSink::when(|payload| matches!(payload, EventPayload::MessageQueued { .. }))
        } else {
            Arc::clone(&sink) as Arc<dyn EventSink>
        };
        let fanout = Fanout::new(
            written,
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            log.clone(),
        );
        let emitter = servo_agent_core::Emitter::with_clock(
            Arc::clone(&fanout) as Arc<dyn EventSink>,
            || "1970-01-01T00:00:00.000Z".to_owned(),
        );
        let executor = names::Guarded::new(self.protected.clone());
        let shell = Shell::new(Arc::new(executor), ShellSettings::new(&cwd));
        let provider = Arc::clone(&model) as Arc<dyn Provider>;
        let prompt = prompt();
        let mut session = if log.is_empty() {
            Session::start(settings, prompt, provider, shell, emitter)
        } else {
            let stored = StoredLog::from_slice(&log);
            let found = ResumeFindings::default();
            Session::resume(settings, prompt, provider, shell, emitter, &stored, found)
        };
        session.set_redaction(self.redaction.clone());
        session.set_slash_commands(self.commands.clone());
        if let Some(first) = self.first.clone() {
            session.set_first_names(first);
        }
        let hosted = Arc::new(FakeSession::new(servo_agent_core::fold));
        let started = servo_agent_core::start(session, hosted, Children::new(), fanout);
        Opened {
            session: started.session,
            closer: started.closer,
            model,
            before: log,
            sink,
        }
    }
}

fn prompt() -> Prompt {
    futures::FutureExt::now_or_never(render(
        &PromptEnv::new("linux", "x86_64", "/work"),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

impl Opened {
    /// The whole log, as the next process finds it.
    fn log(&self) -> Vec<Event> {
        let mut log = self.before.clone();
        log.extend(self.sink.committed());
        log
    }

    async fn send(&self, input: impl Into<Input>) {
        self.session.send(input.into()).await.expect("it is taken");
    }

    async fn steer(&self, input: impl Into<Input>) {
        self.session.steer(input.into()).await.expect("it is taken");
    }

    /// Wait for the model to have been asked `times` times.
    async fn asked(&self, times: u32) {
        let asked = async {
            while self.model.script.attempts() < times {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        let asked = tokio::time::timeout(PATIENCE, asked).await;
        asked.expect("the model is asked");
    }

    /// What waits to be read, and what waits for a person to send it.
    async fn lists(&self) -> (Vec<String>, Vec<String>) {
        let watched = self.session.watch(WatchFrom::Newest(0)).await;
        let moment = watched.expect("it is open").moment;
        let line = |id: &QueueId, text: &str, files: &[String]| {
            let files = files.iter().map(|name| format!(" +{name}"));
            format!("{id}: {text}{}", files.collect::<String>())
        };
        let queue = moment.queue.iter();
        let unsent = moment.unsent.iter();
        (
            queue
                .map(|m| line(&m.id, &m.text, &m.attachments))
                .collect(),
            unsent
                .map(|m| line(&m.id, &m.text, &m.attachments))
                .collect(),
        )
    }

    async fn idle(&self) {
        let idle = tokio::time::timeout(PATIENCE, self.session.wait_idle());
        idle.await.expect("it ends").expect("a turn ran");
    }

    /// End the session, and hand back the log it leaves.
    async fn stop(self) -> Vec<Event> {
        let closing = self.closer.close(EndReason::Interrupted);
        let closed = tokio::time::timeout(PATIENCE, closing).await;
        closed.expect("it ends").expect("the log is whole");
        self.log()
    }
}

/// What the log says of each message from a person, one line each.
fn messages(log: &[Event]) -> Vec<String> {
    let files = |parts: &[ContentPart]| {
        let files = parts.iter().filter_map(|part| match part {
            ContentPart::Image { name, .. } => name.clone(),
            _ => None,
        });
        files.map(|name| format!(" +{name}")).collect::<String>()
    };
    log.iter()
        .filter_map(|event| match &event.payload {
            EventPayload::MessageQueued {
                queue_id,
                text,
                attachments,
                steering,
                front,
                ..
            } => {
                let place = match (steering, front) {
                    (true, _) => "steering",
                    (_, true) => "first",
                    _ => "queued",
                };
                Some(format!("{queue_id} {place}: {text}{}", files(attachments)))
            }
            EventPayload::MessageWithdrawn { queue_id, why } => {
                Some(format!("{queue_id} {}", why.as_str()))
            }
            EventPayload::UserMessage {
                content, queue_id, ..
            } => {
                let text = content.iter().find_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                });
                let id = queue_id.as_ref().map_or("-", |id| id.as_str());
                let text = text.unwrap_or_default();
                Some(format!("{id} read: {text}{}", files(content)))
            }
            _ => None,
        })
        .collect()
}

/// A first turn that goes on until the gate is opened, and asks once more after it.
fn held(gate: &Arc<Notify>) -> Script {
    let command = serde_json::json!({"command": "true", "description": "Nothing"});
    Script::Gated(
        tool_call_reply("call_1", "bash", &command.to_string()),
        Arc::clone(gate),
    )
}

fn says(text: &str) -> Script {
    Script::Deltas(text_reply(text))
}

/// Whoever sent it is told once it is safe, so the record is there by then.
#[tokio::test]
async fn a_message_that_waits_is_in_the_log_before_its_sender_is_told() {
    let open = Disk::default().open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.send(with_picture("two")).await;
    assert_eq!(
        messages(&open.log()),
        ["- read: one", "queue_1 queued: two +shot.png"],
        "a message whose turn starts at once does not wait"
    );
    open.steer("now").await;
    assert_eq!(messages(&open.log())[2..], ["queue_2 steering: now"]);
}

/// Delivery and "no longer queued" are one record.
#[tokio::test]
async fn a_message_that_waited_is_named_by_the_record_of_its_delivery() {
    let gate = Arc::new(Notify::new());
    let open = Disk::default().open(Vec::new(), [held(&gate), says("done"), says("two too")]);
    open.send("one").await;
    open.send(with_picture("two")).await;
    open.steer("now").await;
    gate.notify_one();
    open.idle().await;
    assert_eq!(
        messages(&open.stop().await),
        [
            "- read: one",
            "queue_1 queued: two +shot.png",
            "queue_2 steering: now",
            "queue_2 read: now",
            "queue_1 read: two +shot.png",
        ]
    );
}

#[tokio::test]
async fn a_message_that_was_taken_back_says_so() {
    let gate = Arc::new(Notify::new());
    let open = Disk::default().open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("two").await;
    open.steer("now").await;
    for (id, text) in [("queue_1", "two"), ("queue_2", "now")] {
        let taken = open.session.take_queued(&QueueId::new(id)).await;
        assert_eq!(taken.expect("it waits"), Input::new(text));
    }
    open.session
        .take_queued(&QueueId::new("queue_1"))
        .await
        .expect_err("it is taken back once");
    gate.notify_one();
    open.idle().await;
    let log = messages(&open.stop().await);
    assert_eq!(log[3..], ["queue_1 taken", "queue_2 taken"]);
}

/// The turn fails, and the message is in it, so it is not there to be sent again.
#[tokio::test]
async fn a_message_whose_turn_has_no_key_was_read_all_the_same() {
    let gate = Arc::new(Notify::new());
    let disk = Disk::default();
    let open = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("two").await;
    open.model.next_key(Key::IsRefused);
    gate.notify_one();
    let outcome = tokio::time::timeout(PATIENCE, open.session.wait_idle()).await;
    let failed = outcome.expect("it ends").expect("a turn ran");
    assert_eq!(failed.reason, TurnReason::Error);
    let log = open.stop().await;
    assert_eq!(messages(&log)[2..], ["queue_1 read: two"]);
    assert_eq!(disk.open(log, []).lists().await, (vec![], vec![]));
}

/// The turn never came to the message and the session is over, so it is there to be sent
/// again.
#[tokio::test]
async fn a_message_whose_turn_broke_before_it_was_read_is_unsent() {
    let gate = Arc::new(Notify::new());
    let disk = Disk::default();
    let open = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("two").await;
    open.model.next_key(Key::Panics);
    gate.notify_one();
    let ended = tokio::time::timeout(PATIENCE, open.session.wait_idle()).await;
    ended.expect("it ends").expect_err("the session broke");
    let log = open.log();
    assert_eq!(messages(&log), ["- read: one", "queue_1 queued: two"]);
    let reopened = disk.open(log, []);
    assert_eq!(reopened.lists().await.1, ["queue_1: two"]);
}

/// Refuses each message that says `no`, and fails at one that says `broken`.
struct Refuses;

#[async_trait]
impl UserMessageHook for Refuses {
    async fn call(&self, input: UserMessageInput, _: &SessionCtx) -> Result<UserMessageAnswer> {
        Ok(match input.input.as_str() {
            "no" => UserMessageAnswer::stop("not that"),
            "broken" => return Err(Error::Other("the hook broke".to_owned())),
            _ => UserMessageAnswer::unchanged(),
        })
    }
}

#[tokio::test]
async fn a_message_a_hook_refused_says_so() {
    let gate = Arc::new(Notify::new());
    let disk = Disk {
        hooks: vec![RegisteredHook::user_message("no", Arc::new(Refuses))],
        ..Disk::default()
    };
    let open = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("no").await;
    open.send("broken").await;
    open.steer("no").await;
    gate.notify_one();
    open.idle().await;
    let log = messages(&open.stop().await);
    assert_eq!(
        log[4..],
        ["queue_3 refused", "queue_1 refused", "queue_2 refused"]
    );
}

/// `Esc` before the message is recorded: it is neither read nor left to be sent later.
#[tokio::test]
async fn a_message_interrupted_while_the_key_is_fetched_says_so() {
    let gate = Arc::new(Notify::new());
    let open = Disk::default().open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("two").await;
    open.model.next_key(Key::NeverArrives);
    gate.notify_one();
    open.model.asked_for_key.notified().await;
    open.session.interrupt().await.expect("a turn is running");
    open.idle().await;
    let log = messages(&open.stop().await);
    assert_eq!(log[2..], ["queue_1 interrupted"]);
}

/// A stop is nobody's decision about the message, so it is still there to be sent.
#[tokio::test]
async fn a_session_that_ends_while_the_key_is_fetched_leaves_the_message() {
    let gate = Arc::new(Notify::new());
    let open = Disk::default().open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("two").await;
    open.model.next_key(Key::NeverArrives);
    gate.notify_one();
    open.model.asked_for_key.notified().await;
    let log = messages(&open.stop().await);
    assert_eq!(log, ["- read: one", "queue_1 queued: two"]);
}

/// The hooks of a session that starts run before its first turn has read anything.
#[tokio::test]
async fn a_message_interrupted_while_the_session_starts_says_so() {
    for ends in [false, true] {
        let log = stopped_with_three(&Disk::default()).await;
        let before = messages(&log).len();
        let starts = Holding::at(HookPoint::SessionStart);
        let disk = Disk {
            hooks: vec![starts.hook()],
            ..Disk::default()
        };
        let open = disk.open(log, [says("done")]);
        let session = Arc::clone(&open.session);
        tokio::spawn(async move { session.send_unsent(&QueueId::new("queue_2")).await });
        starts.reached().await;
        let log = if ends {
            let after_it = async {
                tokio::task::yield_now().await;
                starts.let_go();
            };
            tokio::join!(open.stop(), after_it).0
        } else {
            open.session.interrupt().await.expect("a turn is running");
            starts.let_go();
            open.idle().await;
            open.stop().await
        };
        let said: &[&str] = if ends { &[] } else { &["queue_2 interrupted"] };
        assert_eq!(messages(&log)[before..], *said);
    }
}

/// Never answers about a message that says `slow`, or about the turn that opens with it.
#[derive(Default)]
struct Slow {
    reached: Arc<Notify>,
}

#[async_trait]
impl UserMessageHook for Slow {
    async fn call(&self, input: UserMessageInput, _: &SessionCtx) -> Result<UserMessageAnswer> {
        if input.input == "slow" {
            self.reached.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(UserMessageAnswer::unchanged())
    }
}

/// Holds the second turn's start for ever, or refuses it.
struct AtStart {
    turns: AtomicU32,
    reached: Arc<Notify>,
    refuses: bool,
}

#[async_trait]
impl TurnStartHook for AtStart {
    async fn call(&self, _: TurnStartInput, _: &SessionCtx) -> Result<TurnStartAnswer> {
        if self.turns.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(TurnStartAnswer::Continue);
        }
        if self.refuses {
            return Ok(TurnStartAnswer::stop("not now"));
        }
        self.reached.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_message_interrupted_while_a_hook_reads_it_says_so() {
    let reached = Arc::new(Notify::new());
    let at_start = AtStart {
        turns: AtomicU32::new(0),
        reached: Arc::clone(&reached),
        refuses: false,
    };
    let reads = Slow {
        reached: Arc::clone(&reached),
    };
    for hook in [
        RegisteredHook::user_message("slow", Arc::new(reads)),
        RegisteredHook::turn_start("slow", Arc::new(at_start)),
    ] {
        let gate = Arc::new(Notify::new());
        let disk = Disk {
            hooks: vec![hook],
            ..Disk::default()
        };
        let open = disk.open(Vec::new(), [held(&gate), says("done")]);
        open.send("one").await;
        open.send("slow").await;
        gate.notify_one();
        reached.notified().await;
        open.session.interrupt().await.expect("a turn is running");
        open.idle().await;
        let log = messages(&open.stop().await);
        assert_eq!(log[2..], ["queue_1 interrupted"]);
    }
}

#[tokio::test]
async fn a_message_whose_turn_a_hook_did_not_let_start_was_refused() {
    let gate = Arc::new(Notify::new());
    let hook = AtStart {
        turns: AtomicU32::new(0),
        reached: Arc::default(),
        refuses: true,
    };
    let disk = Disk {
        hooks: vec![RegisteredHook::turn_start("no", Arc::new(hook))],
        ..Disk::default()
    };
    let open = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send("two").await;
    gate.notify_one();
    open.idle().await;
    let log = messages(&open.stop().await);
    assert_eq!(log[2..], ["queue_1 refused"]);
}

/// A steered message the interrupt left unread goes on to a turn of its own.
#[tokio::test]
async fn a_steered_message_an_interrupt_left_unread_is_read_by_the_next_turn() {
    let open = Disk::default().open(Vec::new(), [held(&Arc::default()), says("done")]);
    open.send("one").await;
    open.asked(1).await;
    open.steer("now").await;
    open.session.interrupt().await.expect("a turn is running");
    open.idle().await;
    let log = messages(&open.stop().await);
    assert_eq!(log[1..], ["queue_1 steering: now", "queue_1 read: now"]);
}

/// The log of a session that was stopped with two messages queued, the first with a
/// picture, and one steered into the turn that ran.
async fn stopped_with_three(disk: &Disk) -> Vec<Event> {
    let open = disk.open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.send(with_picture("two")).await;
    open.send("three").await;
    open.steer("now").await;
    open.stop().await
}

#[tokio::test]
async fn what_waited_at_a_stop_is_unsent_when_the_session_opens_again() {
    let disk = Disk::default();
    let log = stopped_with_three(&disk).await;
    let open = disk.open(log, []);
    let (queue, unsent) = open.lists().await;
    assert_eq!(queue, Vec::<String>::new(), "it does not count as queued");
    assert_eq!(
        unsent,
        ["queue_3: now", "queue_1: two +shot.png", "queue_2: three"]
    );
    let standing = Standing::default().with_finished(true).with_empty(true);
    assert_eq!(open.session.standing(), standing.with_used(true));
    assert_eq!(open.model.script.attempts(), 0, "nothing starts by itself");
}

/// One is taken back with its file, one is dropped, one is sent, and none of them is
/// there again the next time.
#[tokio::test]
async fn an_unsent_message_is_taken_back_dropped_or_sent_once() {
    let disk = Disk::default();
    let log = stopped_with_three(&disk).await;
    let before = messages(&log).len();
    let open = disk.open(log, [says("done")]);
    let id = |id: &str| QueueId::new(id);
    let taken = open.session.take_queued(&id("queue_1")).await;
    assert_eq!(taken.expect("it is unsent"), with_picture("two"));
    let dropped = open.session.drop_queued(&id("queue_2")).await;
    dropped.expect("it is unsent");
    let sent = open.session.send_unsent(&id("queue_3")).await;
    let sent = sent.expect("it is unsent");
    let outcome = open.session.wait_idle().await.expect("the turn ran");
    assert_eq!((outcome.turn_id, outcome.text.as_str()), (sent, "done"));
    assert_eq!(open.lists().await, (vec![], vec![]));
    for id in ["queue_1", "queue_2", "queue_3"].map(id) {
        let again = [
            open.session.take_queued(&id).await.map(drop),
            open.session.drop_queued(&id).await,
            open.session.send_unsent(&id).await.map(drop),
        ];
        for again in again {
            let refused = again.expect_err("it is gone").to_string();
            assert!(refused.contains("no longer waiting"), "{refused}");
        }
    }
    let log = open.stop().await;
    assert_eq!(
        messages(&log)[before..],
        ["queue_1 taken", "queue_2 dropped", "queue_3 read: now"]
    );
    let open = disk.open(log, []);
    assert_eq!(open.lists().await, (vec![], vec![]));
}

/// Two people, or one who is quick, decide about one message at the same moment, and both
/// find it there. The first to be heard has it.
#[tokio::test]
async fn an_unsent_message_that_is_sent_twice_at_once_is_sent_once() {
    let disk = Disk::default();
    let log = stopped_with_three(&disk).await;
    let before = messages(&log).len();
    let id = QueueId::new("queue_2");
    for running in [false, true] {
        let gate = Arc::new(Notify::new());
        let replies = [held(&gate), says("done"), says("three"), says("three")];
        let open = disk.open(log.clone(), replies.into_iter().skip(usize::from(!running)));
        if running {
            open.send("go").await;
        }
        let (first, second) =
            tokio::join!(open.session.send_unsent(&id), open.session.send_unsent(&id));
        let sent = first.expect("it is unsent");
        let refused = second.expect_err("it was sent").to_string();
        assert!(refused.contains("no longer waiting"), "{refused}");
        gate.notify_one();
        let last = tokio::time::timeout(PATIENCE, open.session.wait_idle()).await;
        assert_eq!(last.expect("it ends").expect("a turn ran").turn_id, sent);
        let log = messages(&open.stop().await);
        let read = log[before..]
            .iter()
            .filter(|line| line.contains("read: three"));
        assert_eq!(read.count(), 1, "{log:?}");
    }
}

/// One with a file is read back first, so either of them can be the first to be heard.
#[tokio::test]
async fn an_unsent_message_that_is_sent_and_taken_back_at_once_goes_one_way() {
    let disk = Disk::default();
    let log = stopped_with_three(&disk).await;
    let before = messages(&log).len();
    for id in ["queue_1", "queue_2"].map(QueueId::new) {
        let open = disk.open(log.clone(), [says("done")]);
        let both = tokio::join!(open.session.send_unsent(&id), open.session.take_queued(&id));
        let (went, refused) = match both {
            (Ok(_), Err(refused)) => ("read", refused.to_string()),
            (Err(refused), Ok(_)) => ("taken", refused.to_string()),
            both => panic!("one of them has it: {both:?}"),
        };
        assert!(refused.contains("no longer waiting"), "{refused}");
        let idle = tokio::time::timeout(PATIENCE, open.session.wait_idle()).await;
        let _ = idle.expect("nothing is left to wait for");
        let log = messages(&open.stop().await);
        assert_eq!(log.len(), before + 1, "{log:?}");
        assert!(log[before].starts_with(&format!("{id} {went}")), "{log:?}");
    }
}

/// It waits like any other, at the place it has now and under the name it had.
#[tokio::test]
async fn an_unsent_message_sent_while_a_turn_runs_waits_for_it() {
    let disk = Disk::default();
    let log = stopped_with_three(&disk).await;
    let before = messages(&log).len();
    let gate = Arc::new(Notify::new());
    let open = disk.open(log, [held(&gate), says("done"), says("four"), says("two")]);
    open.send("go").await;
    open.send("four").await;
    let sent = open.session.send_unsent(&QueueId::new("queue_1")).await;
    sent.expect("it is unsent");
    let (queue, unsent) = open.lists().await;
    assert_eq!(queue, ["queue_4: four", "queue_1: two +shot.png"]);
    assert_eq!(unsent, ["queue_3: now", "queue_2: three"]);
    let killed = disk.open(open.log(), []);
    assert_eq!(
        killed.lists().await.1,
        [
            "queue_3: now",
            "queue_2: three",
            "queue_4: four",
            "queue_1: two +shot.png"
        ]
    );
    gate.notify_one();
    open.idle().await;
    assert_eq!(
        messages(&open.stop().await)[before..],
        [
            "- read: go",
            "queue_4 queued: four",
            "queue_1 queued: two +shot.png",
            "queue_4 read: four",
            "queue_1 read: two +shot.png",
        ]
    );
}

/// A file that is gone keeps the message from being sent or taken back whole, and it
/// can still be dropped.
#[tokio::test]
async fn an_unsent_message_whose_file_is_gone_stays_until_it_is_dropped() {
    let log = stopped_with_three(&Disk::default()).await;
    let open = Disk::default().open(log, []);
    let id = QueueId::new("queue_1");
    for refused in [
        open.session.take_queued(&id).await.map(drop),
        open.session.send_unsent(&id).await.map(drop),
    ] {
        let refused = refused.expect_err("its file is gone").to_string();
        assert!(refused.contains("could not be read"), "{refused}");
    }
    assert!(
        open.lists()
            .await
            .1
            .contains(&"queue_1: two +shot.png".to_owned())
    );
    open.session.drop_queued(&id).await.expect("it is unsent");
    assert_eq!(open.lists().await.1, ["queue_3: now", "queue_2: three"]);
}

#[tokio::test]
async fn a_message_that_waits_can_be_dropped() {
    let open = Disk::default().open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.send("two").await;
    open.steer("now").await;
    for id in ["queue_1", "queue_2"] {
        let dropped = open.session.drop_queued(&QueueId::new(id)).await;
        dropped.expect("it waits");
    }
    assert_eq!(open.lists().await, (vec![], vec![]));
    let log = messages(&open.stop().await);
    assert_eq!(log[3..], ["queue_1 dropped", "queue_2 dropped"]);
}

/// A closed session's messages are for whoever opens it next.
#[tokio::test]
async fn a_message_left_in_a_session_that_ended_is_out_of_reach() {
    let disk = Disk::default();
    let log = stopped_with_three(&disk).await;
    let open = disk.open(log, []);
    let session = Arc::clone(&open.session);
    let before = open.before.clone();
    let after = open.stop().await;
    let id = QueueId::new("queue_2");
    for refused in [
        session.take_queued(&id).await.map(drop),
        session.drop_queued(&id).await,
        session.send_unsent(&id).await.map(drop),
    ] {
        let refused = refused.expect_err("it ended").to_string();
        assert!(refused.contains("no longer running"), "{refused}");
    }
    assert_eq!(messages(&after), messages(&before));
}

/// An edited message goes back to where it came from, and is there again after a stop.
#[tokio::test]
async fn a_message_sent_to_the_front_is_read_before_the_others() {
    let gate = Arc::new(Notify::new());
    let disk = Disk::default();
    let open = disk.open(
        Vec::new(),
        [held(&gate), says("done"), says("first"), says("two")],
    );
    open.send("one").await;
    open.send("two").await;
    open.send(Input::new("first").with_front(true)).await;
    open.steer("now").await;
    let order = ["queue_3: now", "queue_2: first", "queue_1: two"];
    assert_eq!(open.lists().await.0, order);
    let killed = disk.open(open.log(), []);
    assert_eq!(killed.lists().await.1, order);
    gate.notify_one();
    open.idle().await;
    assert_eq!(
        messages(&open.stop().await)[1..],
        [
            "queue_1 queued: two",
            "queue_2 first: first",
            "queue_3 steering: now",
            "queue_3 read: now",
            "queue_2 read: first",
            "queue_1 read: two",
        ]
    );
}

/// Holds what is asked of the hooks at one point until the test lets go of it, and then
/// says no, which stops nothing where a hook only watches.
struct Holding {
    point: HookPoint,
    reached: Notify,
    held: Semaphore,
}

impl Holding {
    fn at(point: HookPoint) -> Arc<Self> {
        Arc::new(Self {
            point,
            reached: Notify::new(),
            held: Semaphore::new(0),
        })
    }

    fn hook(self: &Arc<Self>) -> RegisteredHook {
        RegisteredHook::configured("slow", Arc::clone(self) as Arc<dyn ConfiguredHook>)
    }

    async fn reached(&self) {
        let reached = tokio::time::timeout(PATIENCE, self.reached.notified());
        reached.await.expect("the hook is asked");
    }

    fn let_go(&self) {
        self.held.close();
    }
}

#[async_trait]
impl ConfiguredHook for Holding {
    fn point(&self) -> HookPoint {
        self.point
    }

    fn handler_id(&self) -> String {
        "command#0".to_owned()
    }

    fn timeout(&self) -> Duration {
        PATIENCE
    }

    async fn call(
        &self,
        _: HookPayload,
        _: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> Result<HookOutcome> {
        self.reached.notify_one();
        let _ = self.held.acquire().await;
        Ok(HookOutcome::Stop {
            reason: "not that".to_owned(),
        })
    }
}

/// A turn that is over reads nothing more, also while its `turn_end` hooks run. What is
/// sent then is behind what the turn left unread, for the owner as after a crash.
#[tokio::test]
async fn what_is_steered_as_a_turn_ends_waits_behind_what_it_left_unread() {
    let at_end = Holding::at(HookPoint::TurnEnd);
    let disk = Disk {
        hooks: vec![at_end.hook()],
        ..Disk::default()
    };
    let replies = ["a", "b", "two", "c"].map(says);
    let script = [held(&Arc::default())].into_iter().chain(replies);
    let open = disk.open(Vec::new(), script);
    open.send("one").await;
    open.asked(1).await;
    open.send("two").await;
    open.steer("a").await;
    open.steer("b").await;
    open.session.interrupt().await.expect("a turn is running");
    at_end.reached().await;
    let late = open.session.steer("c".into()).await.expect("it is taken");
    let order = ["queue_2: a", "queue_3: b", "queue_1: two", "queue_4: c"];
    assert_eq!(open.lists().await.0, order);
    assert_eq!(disk.open(open.log(), []).lists().await.1, order);

    // Whoever waits is not told of a moment in between.
    let session = Arc::clone(&open.session);
    let idle = tokio::spawn(async move { session.wait_idle().await });
    tokio::task::yield_now().await;
    at_end.let_go();
    let last = tokio::time::timeout(PATIENCE, idle).await;
    let last = last.expect("it ends").expect("it ran").expect("a turn ran");
    assert_eq!(late, Delivery::Queued(last.turn_id));
    let read = messages(&open.stop().await);
    assert_eq!(
        read[read.len() - 4..],
        [
            "queue_2 read: a",
            "queue_3 read: b",
            "queue_1 read: two",
            "queue_4 read: c",
        ]
    );
}

/// The owner takes back what is first, and gives it back to the front it came from.
#[tokio::test]
async fn a_message_edited_as_a_turn_ends_is_first_again() {
    let at_end = Holding::at(HookPoint::TurnEnd);
    let disk = Disk {
        hooks: vec![at_end.hook()],
        ..Disk::default()
    };
    let replies = ["a", "b", "two"].map(says);
    let script = [held(&Arc::default())].into_iter().chain(replies);
    let open = disk.open(Vec::new(), script);
    open.send("one").await;
    open.asked(1).await;
    open.send("two").await;
    open.steer("a").await;
    open.steer("b").await;
    open.session.interrupt().await.expect("a turn is running");
    at_end.reached().await;
    let first = open.session.take_queued(&QueueId::new("queue_2")).await;
    assert_eq!(first.expect("it still waits"), Input::new("a"));
    open.send(Input::new("a, edited").with_front(true)).await;
    let order = ["queue_4: a, edited", "queue_3: b", "queue_1: two"];
    assert_eq!(open.lists().await.0, order);
    assert_eq!(disk.open(open.log(), []).lists().await.1, order);
    at_end.let_go();
    open.idle().await;
    let read = messages(&open.stop().await);
    assert_eq!(
        read[read.len() - 3..],
        [
            "queue_4 read: a, edited",
            "queue_3 read: b",
            "queue_1 read: two"
        ]
    );
}

/// How the first turn ends, in each case with a message steered into it that it did not
/// read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    Interrupted,
    InterruptedBeforeItsMessage,
    Refused,
    Failed,
}

#[tokio::test]
async fn however_a_turn_ends_what_waits_has_one_order() {
    for ending in [
        Ending::Interrupted,
        Ending::InterruptedBeforeItsMessage,
        Ending::Refused,
        Ending::Failed,
    ] {
        let at_end = Holding::at(HookPoint::TurnEnd);
        let reads = Holding::at(HookPoint::UserMessage);
        let mut hooks = vec![at_end.hook()];
        if ending == Ending::Refused {
            hooks.push(reads.hook());
        }
        let disk = Disk {
            hooks,
            ..Disk::default()
        };
        // A reply that breaks off, and nothing after it.
        let gate = Arc::new(Notify::new());
        let open = disk.open(Vec::new(), [Script::Gated(Vec::new(), Arc::clone(&gate))]);
        if ending == Ending::InterruptedBeforeItsMessage {
            open.model.next_key(Key::NeverArrives);
        }
        let session = Arc::clone(&open.session);
        tokio::spawn(async move { session.send("one".into()).await });
        match ending {
            Ending::InterruptedBeforeItsMessage => open.model.asked_for_key.notified().await,
            Ending::Refused => reads.reached().await,
            Ending::Interrupted | Ending::Failed => open.asked(1).await,
        }
        open.steer("a").await;
        match ending {
            Ending::Interrupted | Ending::InterruptedBeforeItsMessage => {
                open.session.interrupt().await.expect("a turn is running");
            }
            Ending::Refused => reads.let_go(),
            Ending::Failed => gate.notify_one(),
        }
        at_end.reached().await;
        open.steer("b").await;
        open.send(Input::new("first").with_front(true)).await;
        let order = ["queue_3: first", "queue_1: a", "queue_2: b"];
        assert_eq!(open.lists().await.0, order, "{ending:?}");
        let killed = disk.open(open.log(), []);
        assert_eq!(killed.lists().await.1, order, "{ending:?}");
    }
}

/// A turn that is over still has what it left unread, so that can be taken back, dropped,
/// or left for whoever opens the session next.
#[tokio::test]
async fn what_a_turn_left_unread_is_in_reach_while_the_turn_ends() {
    let at_end = Holding::at(HookPoint::TurnEnd);
    let disk = Disk {
        hooks: vec![at_end.hook()],
        ..Disk::default()
    };
    let open = disk.open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.asked(1).await;
    for text in ["a", "b", "c"] {
        open.steer(text).await;
    }
    open.session.interrupt().await.expect("a turn is running");
    at_end.reached().await;
    let taken = open.session.take_queued(&QueueId::new("queue_1")).await;
    assert_eq!(taken.expect("it still waits"), Input::new("a"));
    let dropped = open.session.drop_queued(&QueueId::new("queue_2")).await;
    dropped.expect("it still waits");
    assert_eq!(open.lists().await.0, ["queue_3: c"]);

    let session = Arc::clone(&open.session);
    let idle = tokio::spawn(async move { session.wait_idle().await });
    let ((), log) = tokio::join!(
        async {
            tokio::task::yield_now().await;
            at_end.let_go();
        },
        open.stop()
    );
    let idle = tokio::time::timeout(PATIENCE, idle).await;
    let told = idle.expect("it ends").expect("it ran");
    told.expect_err("the session is over");
    assert_eq!(messages(&log)[4..], ["queue_1 taken", "queue_2 dropped"]);
    assert_eq!(disk.open(log, []).lists().await.1, ["queue_3: c"]);
}

/// With nothing to go ahead of, it is a message like any other.
#[tokio::test]
async fn a_message_sent_to_the_front_of_an_idle_session_starts_at_once() {
    let open = Disk::default().open(Vec::new(), [says("done")]);
    open.send(Input::new("one").with_front(true)).await;
    open.idle().await;
    assert_eq!(messages(&open.stop().await), ["- read: one"]);
}

/// A side question is asked of a copy, and what waits is not the copy's to send.
#[tokio::test]
async fn a_side_question_knows_nothing_of_what_waits() {
    let gate = Arc::new(Notify::new());
    let open = Disk::default().open(Vec::new(), [says("done"), held(&gate)]);
    open.send("one").await;
    open.idle().await;
    open.send("two").await;
    open.asked(2).await;
    open.send("three").await;
    let aside = open.session.ephemeral_fork().await.expect("it is copied");
    let watched = aside.watch(WatchFrom::Newest(0)).await;
    let moment = watched.expect("it is open").moment;
    assert_eq!((moment.queue, moment.unsent), (vec![], vec![]));
}

/// How often each message was read that `log` says was accepted and not taken back.
fn times_read(log: &[Event]) -> BTreeMap<String, usize> {
    let mut read = BTreeMap::new();
    let mut named = BTreeMap::new();
    for line in messages(log) {
        let Some((record, text)) = line.split_once(": ") else {
            let id = line
                .strip_suffix(" taken")
                .expect("nothing else happens to one");
            read.remove(&named[id]);
            continue;
        };
        let (id, record) = record.split_once(' ').expect("a name and a record");
        named.insert(id.to_owned(), text.to_owned());
        *read.entry(text.to_owned()).or_default() += usize::from(record == "read");
    }
    read
}

/// The process can die after any record. What the log holds by then was accepted, and
/// is read once in all.
#[tokio::test]
async fn a_crash_after_any_record_loses_no_message_and_sends_none_twice() {
    let gate = Arc::new(Notify::new());
    let disk = Disk::default();
    let replies = ["done", "first", "two", "three"].map(says);
    let open = disk.open(Vec::new(), [held(&gate)].into_iter().chain(replies));
    open.send("one").await;
    open.asked(1).await;
    open.send(with_picture("two")).await;
    open.send("three").await;
    open.send("mistake").await;
    open.send(Input::new("first").with_front(true)).await;
    open.steer("now").await;
    let taken = open.session.take_queued(&QueueId::new("queue_3")).await;
    assert_eq!(taken.expect("it waits"), Input::new("mistake"));
    gate.notify_one();
    open.idle().await;
    let whole = open.stop().await;
    assert_eq!(times_read(&whole).len(), 5);
    for end in 1..=whole.len() {
        let cut = whole[..end].to_vec();
        let accepted = times_read(&cut);
        let open = disk.open(cut, (0..6).map(|_| says("sent")));
        let (queue, unsent) = open.lists().await;
        assert_eq!(queue, Vec::<String>::new(), "after record {end}");
        assert_eq!(open.model.script.attempts(), 0, "after record {end}");
        let waiting = accepted.values().filter(|read| **read == 0).count();
        assert_eq!(unsent.len(), waiting, "after record {end}: {unsent:?}");
        for message in &unsent {
            let (id, _) = message.split_once(':').expect("it is named");
            let sent = open.session.send_unsent(&QueueId::new(id)).await;
            sent.expect("its file is there");
        }
        if !unsent.is_empty() {
            open.idle().await;
        }
        let log = open.stop().await;
        let read = times_read(&log);
        assert!(
            read.values().all(|read| *read == 1),
            "after record {end}: {read:?}"
        );
        assert_eq!(read.len(), accepted.len(), "after record {end}");
    }
}

/// A log from before messages were in it goes on as any other, and says from here on what
/// waits.
#[tokio::test]
async fn an_older_log_opens_and_goes_on_with_a_queue() {
    let log = include_str!("../../../core/tests/fixtures/logs/0.12.0.jsonl");
    let log: Vec<Event> = log
        .lines()
        .map(|line| serde_json::from_str(line).expect("a record"))
        .collect();
    assert!(matches!(
        log[0].payload,
        EventPayload::SessionCreated {
            schema_version: 6,
            ..
        }
    ));
    let before = messages(&log).len();
    let disk = Disk::default();
    let open = disk.open(log, [held(&Arc::default())]);
    assert_eq!(open.lists().await, (vec![], vec![]));
    open.send("go on").await;
    open.send("later").await;
    let log = open.stop().await;
    assert_eq!(
        messages(&log)[before..],
        ["- read: go on", "queue_1 queued: later"]
    );
    let open = disk.open(log, []);
    assert_eq!(open.lists().await.1, ["queue_1: later"]);
}

/// A sender that was told its message was taken would not send it again, so one the log
/// did not take is refused, and nobody waits for a turn it will not have.
#[tokio::test]
async fn a_message_the_log_has_no_room_for_is_refused() {
    for steering in [false, true] {
        let gate = Arc::new(Notify::new());
        let disk = Disk {
            full: true,
            ..Disk::default()
        };
        let open = disk.open(Vec::new(), [held(&gate), says("done")]);
        open.send("one").await;
        let refused = if steering {
            open.session.steer("two".into()).await.map(drop)
        } else {
            open.session.send("two".into()).await.map(drop)
        };
        let refused = refused.expect_err("there is no room").to_string();
        assert!(refused.contains("could not be written"), "{refused}");
        assert_eq!(open.lists().await, (vec![], vec![]));
        gate.notify_one();
        let ended = tokio::time::timeout(PATIENCE, open.session.wait_idle()).await;
        let _ = ended.expect("nothing is left to wait for");
        assert!(open.session.standing().finished);
    }
}
