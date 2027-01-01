//! A message is not written down while redaction does not know the key of the provider it
//! goes to, because nobody can take a word back out of the log.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{
    ApprovalPolicy, ApprovalReport, ContentPart, Contributions, Delivery, EndReason, Event,
    EventPayload, FinishReason, Input, ModelDelta, ModelRequest, OwnerNeed, PromptEnv, Provider,
    ProviderEndpoint, ProviderFactory, QueueId, Redaction, Redactor, RegisteredHook, Result,
    SessionCtx, SessionHandle, SessionId, SessionStartAnswer, SessionStartHook, SessionStartInput,
    StatusContribution, TextDelta, TransientPayload, TurnId, TurnReason, Usage, WatchFrom,
    WireRequest,
};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::NoChildren;
use crate::actor::{Closer, start};
use crate::child::{Children, CurrentSession, Hosting};
use crate::config::{ReasoningProfile, Sources, load};
use crate::events::{DiscardEvents, Emitter, EventSink, Fanout};
use crate::plugins::RedactionBoundary;
use crate::provider::ConfiguredProviders;
use crate::provider::tests::{Keychain, Owner};
use crate::session::{ResumeFindings, Session, SessionSettings};
use crate::steer::{REMOTE, Remote};
use crate::{
    LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell, ShellSettings, StoredLog,
};

mod held;

/// What the keychain holds. No pattern matches it, so only knowing it hides it.
const KEY: &str = "correct horse battery staple";

const PATIENCE: Duration = Duration::from_secs(20);

/// Hides what it was told of, and nothing else.
struct Known;

impl Redactor for Known {
    fn id(&self) -> &str {
        "known"
    }

    fn redact(&self, text: &str, known: &[String]) -> Redaction {
        let hidden = known.iter().fold(text.to_owned(), |text, value| {
            text.replace(value.as_str(), "[key]")
        });
        let count = usize::from(hidden != text);
        Redaction::new(hidden, count)
    }
}

/// A model that answers everything with a word, once somebody has its key.
struct Answers;

impl ProviderFactory for Answers {
    fn api(&self) -> &str {
        "test"
    }

    fn create(&self, _: &ProviderEndpoint, _: &str) -> Result<Arc<dyn Provider>> {
        Ok(Arc::new(Self))
    }
}

#[async_trait]
impl Provider for Answers {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, _: &ModelRequest) -> Result<WireRequest> {
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _: WireRequest,
        _: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let reply = [
            Ok(ModelDelta::Text(TextDelta::new("done"))),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            }),
        ];
        Ok(futures::stream::iter(reply).boxed())
    }
}

/// A model whose key is in the keychain, and one whose key is in the environment.
const STORED: &str = "stored/m";
const NAMED: &str = "named/m";

/// Says that the keychain waits for its owner, for as long as a prompt stands.
struct Prompting(Arc<Keychain>);

impl StatusContribution for Prompting {
    fn id(&self) -> &str {
        "keychain"
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn needs_owner(&self) -> Option<OwnerNeed> {
        self.0.stands().then_some(OwnerNeed::Keychain)
    }
}

/// Keeps what a session broadcast to get its owner's attention, one line each.
#[derive(Clone, Default)]
struct Ear(Arc<Mutex<Vec<String>>>);

impl EventSink for Ear {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if let EventPayload::Transient(TransientPayload::Attention { line, .. }) = event.payload {
            self.0.lock().expect("heard").push(line);
        }
        Ok(())
    }
}

struct Opened {
    session: Arc<dyn SessionHandle>,
    closer: Closer,
    heard: Ear,
    fanout: Arc<Fanout>,
    keychain: Arc<Keychain>,
    owner: Owner,
    cwd: tempfile::TempDir,
}

fn open(model: &str) -> Opened {
    reopen(model, Vec::new())
}

fn reopen(model: &str, log: Vec<Event>) -> Opened {
    open_with(model, log, Vec::new())
}

fn open_with(model: &str, log: Vec<Event>, hooks: Vec<RegisteredHook>) -> Opened {
    let cwd = tempfile::tempdir().expect("a directory");
    let user = cwd.path().join("config.json");
    let config = serde_json::json!({"providers": {
        "stored": {"api": "test", "base_url": "http://127.0.0.1:1/v1", "api_key_secret": "provider/stored"},
        "named": {"api": "test", "base_url": "http://127.0.0.1:1/v1", "api_key_env": "K"},
    }});
    std::fs::write(&user, config.to_string()).expect("a config");
    let sources = Sources::new(cwd.path())
        .with_user_config(user)
        .with_env("K", "from the environment");
    let config = load(&sources, Some(model)).expect("it loads");
    let (keychain, owner) = Keychain::locked();
    let redaction = RedactionBoundary::new(Some(Arc::new(Known)), None);
    let providers = ConfiguredProviders::new(config, sources.env, Some(keychain.clone()))
        .with_factories([Arc::new(Answers) as Arc<dyn ProviderFactory>])
        .with_redaction(redaction.clone());
    let provider = providers.lazy_primary().expect("a provider");
    let id = SessionId::from("sess_1");
    let (name, model) = model.split_once('/').expect("a provider and a model");
    let settings = SessionSettings {
        session_id: id.clone(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: cwd.path().display().to_string(),
        model: model.to_owned(),
        provider: name.to_owned(),
        api: "test".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: RetryPolicy::immediate(),
        blobs: None,
        providers: Some(Arc::new(providers)),
        dispatcher: None,
        hooks,
        hook_timeouts: BTreeMap::new(),
        session_dir: None,
        reasoning: ReasoningProfile::default(),
        reasoning_effort: None,
    };
    let prompt = futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once");
    let heard = Ear::default();
    let broadcast = Arc::new(heard.clone());
    let fanout = Fanout::new(Arc::new(DiscardEvents), broadcast, 1024, log.clone());
    let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);
    let shell = Shell::new(
        Arc::new(LocalExecutor::new()),
        ShellSettings::new(cwd.path()),
    );
    let mut session = if log.is_empty() {
        Session::start(settings, prompt, provider, shell, emitter.clone())
    } else {
        let stored = StoredLog::from_slice(&log);
        let found = ResumeFindings::default();
        Session::resume(
            settings,
            prompt,
            provider,
            shell,
            emitter.clone(),
            &stored,
            found,
        )
    };
    session.set_redaction(redaction.clone());
    session.set_approvals(ApprovalReport::new(ApprovalPolicy::Never).with_asks(true));
    let statuses = vec![Arc::new(Prompting(Arc::clone(&keychain))) as Arc<dyn StatusContribution>];
    session.place().tree.watch_statuses(statuses);
    let children = Children::new();
    let hosted = CurrentSession::surface(
        Hosting::new(id, 0, cwd.path()).with_redaction(redaction),
        Arc::new(NoChildren),
        emitter,
        children.clone(),
    );
    let started = start(session, hosted, children, Arc::clone(&fanout));
    Opened {
        session: started.session,
        closer: started.closer,
        heard,
        fanout,
        keychain,
        owner,
        cwd,
    }
}

/// Long enough for the session to have taken what it was given, and to have done all it
/// can without the key.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

async fn soon<T>(what: impl Future<Output = T>) -> T {
    let done = tokio::time::timeout(PATIENCE, what).await;
    done.expect("it does not take this long")
}

impl Opened {
    /// Send `text` as a person at this process does.
    async fn send(&self, input: impl Into<Input>) -> JoinHandle<Result<TurnId>> {
        let (session, input) = (Arc::clone(&self.session), input.into());
        let sent = tokio::spawn(async move { session.send(input).await });
        settle().await;
        sent
    }

    async fn steer(&self, text: &str) -> JoinHandle<Result<Delivery>> {
        let (session, input) = (Arc::clone(&self.session), Input::new(text));
        let sent = tokio::spawn(async move { session.steer(input).await });
        settle().await;
        sent
    }

    /// Send `text` as a client on a connection does.
    async fn client_sends(&self, text: &str) -> JoinHandle<Result<TurnId>> {
        let (session, input) = (Arc::clone(&self.session), Input::new(text));
        let sending = async move { session.send(input).await };
        let sent = tokio::spawn(REMOTE.scope(Remote::default(), sending));
        settle().await;
        sent
    }

    async fn client_steers(&self, text: &str) -> JoinHandle<Result<Delivery>> {
        let (session, input) = (Arc::clone(&self.session), Input::new(text));
        let sending = async move { session.steer(input).await };
        let sent = tokio::spawn(REMOTE.scope(Remote::default(), sending));
        settle().await;
        sent
    }

    /// Run a command for the person that ends when [`end_command`](Self::end_command)
    /// says so.
    async fn run_command(&self) {
        let waits = "while [ ! -e go ]; do sleep 0.02; done";
        soon(self.session.run_shell(waits)).await.expect("it runs");
    }

    async fn end_command(&self) {
        let before = self.commands_ended();
        std::fs::write(self.cwd.path().join("go"), "").expect("the command is told");
        soon(async {
            while self.commands_ended() == before {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        settle().await;
    }

    fn commands_ended(&self) -> usize {
        let log = self.fanout.committed();
        let ended = |event: &&Event| matches!(event.payload, EventPayload::ShellFinished { .. });
        log.iter().filter(ended).count()
    }

    /// What the log says of messages and of turns that failed, one line each.
    fn log(&self) -> Vec<String> {
        let line = |event: &Event| match &event.payload {
            EventPayload::MessageQueued { queue_id, text, .. } => {
                Some(format!("{queue_id} waits: {text}"))
            }
            EventPayload::UserMessage { content, .. } => content.iter().find_map(|part| {
                let ContentPart::Text { text } = part else {
                    return None;
                };
                Some(format!("read: {text}"))
            }),
            EventPayload::MessageWithdrawn { queue_id, why } => {
                Some(format!("{queue_id} {}", why.as_str()))
            }
            EventPayload::TurnFinished { reason, .. } if *reason != TurnReason::Completed => {
                Some(format!("{reason:?}"))
            }
            _ => None,
        };
        self.fanout.committed().iter().filter_map(line).collect()
    }

    fn unlock(&self) {
        self.owner.send(Some(KEY)).expect("the session is there");
    }

    fn refuse(&self) {
        self.owner.send(None).expect("the session is there");
    }

    async fn idle(&self) {
        let _ = soon(self.session.wait_idle()).await;
    }
}

/// Wait for the session to take a message.
async fn taken<T: std::fmt::Debug>(sent: JoinHandle<Result<T>>) -> T {
    let taken = soon(sent).await.expect("it ran");
    taken.expect("it is taken")
}

/// Wait for the session to give a message back because of an interrupt.
async fn not_sent<T: std::fmt::Debug>(sent: JoinHandle<Result<T>>) {
    let given_back = soon(sent).await.expect("it ran");
    let why = given_back.expect_err("it is given back").to_string();
    assert!(why.contains("not sent"), "{why}");
}

fn secret() -> String {
    format!("it is {KEY}")
}

const NOTHING: [&str; 0] = [];

/// Its sender is told that the message is safe, so it is in the log by then, and it is
/// only there once the key is out of it.
#[tokio::test]
async fn the_first_message_from_a_client_waits_for_the_key() {
    let open = open(STORED);
    let sent = open.client_sends(&secret()).await;
    open.keychain.asked(1).await;
    assert_eq!(open.log(), NOTHING);
    assert!(!sent.is_finished(), "nobody was told that it is safe");
    open.unlock();
    taken(sent).await;
    assert_eq!(open.log()[0], "queue_1 waits: it is [key]");
    open.idle().await;
    assert_eq!(
        open.log(),
        ["queue_1 waits: it is [key]", "read: it is [key]"]
    );
    assert_eq!(open.keychain.prompts(), 1, "the turn uses what was read");
}

#[tokio::test]
async fn the_first_message_a_client_steers_waits_for_the_key() {
    let open = open(STORED);
    let sent = open.client_steers(&secret()).await;
    open.keychain.asked(1).await;
    assert_eq!(open.log(), NOTHING);
    open.unlock();
    let delivery = taken(sent).await;
    assert!(matches!(delivery, Delivery::Queued(_)), "{delivery:?}");
    open.idle().await;
    assert_eq!(
        open.log(),
        ["queue_1 waits: it is [key]", "read: it is [key]"]
    );
    assert_eq!(open.keychain.prompts(), 1);
}

/// The first message is not in the log before its turn has the key, and neither is what is
/// sent meanwhile. All of them wait for one prompt, and get their turns in the order they
/// were sent.
#[tokio::test]
async fn what_is_sent_while_a_turn_waits_for_the_key_waits_with_it() {
    let open = open(STORED);
    let first = open.send("one").await;
    open.keychain.asked(1).await;
    let second = open.send(secret().as_str()).await;
    let third = open.client_sends("three").await;
    let fourth = open.steer("four").await;
    assert_eq!(open.log(), NOTHING);
    assert!(!second.is_finished() && !third.is_finished() && !fourth.is_finished());
    open.unlock();
    for sent in [first, second, third] {
        taken(sent).await;
    }
    taken(fourth).await;
    open.idle().await;
    let log = open.log();
    // What steers is read in whichever turn runs by the time that it has the key.
    let (steered, sent): (Vec<_>, Vec<_>) = log
        .iter()
        .filter(|line| line.starts_with("read"))
        .partition(|line| line.ends_with("four"));
    assert_eq!(
        sent,
        ["read: one", "read: it is [key]", "read: three"],
        "{log:?}"
    );
    assert_eq!(steered.len(), 1, "{log:?}");
    assert_eq!(log[0], "read: one");
    // The turn before one of the others can be over by the time that it has the key, and
    // then it does not wait. What a client sent is written down all the same.
    assert!(
        log.iter().any(|line| line.ends_with("waits: three")),
        "{log:?}"
    );
    assert_eq!(open.keychain.prompts(), 1);
}

/// A command of the person's needs no key, so nothing has read it when a message comes to
/// wait behind the command, which goes on and ends meanwhile.
#[tokio::test]
async fn a_message_behind_a_command_waits_for_the_key() {
    let open = open(STORED);
    open.run_command().await;
    let second = open.send(secret().as_str()).await;
    let first = open.send(Input::new("one").with_front(true)).await;
    open.keychain.asked(1).await;
    open.end_command().await;
    assert_eq!(open.log(), NOTHING);
    assert!(!second.is_finished() && !first.is_finished());
    let refused = soon(open.session.run_shell("true")).await;
    refused.expect_err("the message has been promised the session");
    open.unlock();
    for sent in [second, first] {
        taken(sent).await;
    }
    open.idle().await;
    let log = open.log();
    assert!(log.contains(&"read: it is [key]".to_owned()), "{log:?}");
    assert!(log.contains(&"read: one".to_owned()), "{log:?}");
    assert_eq!(open.keychain.prompts(), 1);
}

/// The key can come while the command still runs, and then the messages are put down as
/// they would have been, the one for the front of the queue ahead.
#[tokio::test]
async fn messages_that_had_the_key_wait_for_the_command_alone() {
    let open = open(STORED);
    open.run_command().await;
    let second = open.send(secret().as_str()).await;
    let first = open.send(Input::new("one").with_front(true)).await;
    open.unlock();
    taken(second).await;
    taken(first).await;
    assert_eq!(
        open.log(),
        ["queue_1 waits: it is [key]", "queue_2 waits: one"]
    );
    // From here on it is known, and a message waits for nothing but its turn.
    soon(open.session.send(Input::new("three")))
        .await
        .expect("it is taken");
    open.end_command().await;
    open.idle().await;
    assert_eq!(
        open.log()[2..],
        [
            "queue_3 waits: three",
            "read: one",
            "read: it is [key]",
            "read: three"
        ]
    );
    assert_eq!(open.keychain.prompts(), 1);
}

/// It was never sent, so the log that says so may have the key in it. What is written now
/// has not.
#[tokio::test]
async fn an_unsent_message_waits_for_the_key_and_stays_unsent_until_then() {
    let earlier = open(NAMED);
    earlier.run_command().await;
    let left = Input::new(secret());
    soon(earlier.session.send(left)).await.expect("it is taken");
    let closed = earlier.closer.close(EndReason::Interrupted);
    soon(closed).await.expect("it ends");

    let open = reopen(STORED, earlier.fanout.committed());
    let before = open.log();
    let id = QueueId::new("queue_1");
    let send = || {
        let (session, id) = (Arc::clone(&open.session), id.clone());
        tokio::spawn(async move { session.send_unsent(&id).await })
    };
    open.run_command().await;
    let interrupted = send();
    open.keychain.asked(1).await;
    assert_eq!(open.log(), before);
    soon(open.session.interrupt()).await.expect("it stops");
    not_sent(interrupted).await;
    let watched = open.session.watch(WatchFrom::Newest(0)).await;
    let unsent = watched.expect("it is open").moment.unsent;
    assert_eq!(unsent.len(), 1, "it can still be sent");

    let sent = send();
    open.unlock();
    taken(sent).await;
    open.idle().await;
    let log = open.log();
    assert_eq!(log[log.len() - 1], "read: it is [key]");
    assert_eq!(open.keychain.prompts(), 1);
}

#[tokio::test]
async fn a_message_after_a_switch_waits_for_the_key_of_the_new_model() {
    let open = open(NAMED);
    taken(open.client_sends("one").await).await;
    open.idle().await;
    soon(open.session.set_model(STORED))
        .await
        .expect("it switches");
    let sent = open.client_sends(&secret()).await;
    open.keychain.asked(1).await;
    assert_eq!(open.log(), ["queue_1 waits: one", "read: one"]);
    open.unlock();
    taken(sent).await;
    open.idle().await;
    assert_eq!(
        open.log()[2..],
        ["queue_2 waits: it is [key]", "read: it is [key]"]
    );
}

/// An owner who does not want to unlock the keychain can ask another model instead.
#[tokio::test]
async fn a_message_stops_waiting_for_the_key_of_a_model_that_is_not_asked_any_more() {
    let open = open(STORED);
    let first = open.client_sends("one").await;
    let second = open.client_sends("two").await;
    open.keychain.asked(1).await;
    soon(open.session.set_model(NAMED))
        .await
        .expect("it switches");
    taken(first).await;
    taken(second).await;
    open.idle().await;
    let log = open.log();
    let read: Vec<_> = log.iter().filter(|line| line.starts_with("read")).collect();
    assert_eq!(read, ["read: one", "read: two"]);
}

/// An interrupt is the owner's word on the messages too: nothing is written of them, each
/// sender hears it, and the prompt that still stands serves the next one.
#[tokio::test]
async fn an_interrupt_gives_back_the_messages_that_wait_for_the_key() {
    let open = open(STORED);
    let first = open.client_sends(&secret()).await;
    let second = open.client_steers("two").await;
    open.keychain.asked(1).await;
    assert!(open.session.activity().busy);
    soon(open.session.interrupt()).await.expect("it stops");
    not_sent(first).await;
    not_sent(second).await;
    assert!(!open.session.activity().busy);
    assert_eq!(open.log(), NOTHING);

    let again = open.client_sends(&secret()).await;
    open.unlock();
    taken(again).await;
    open.idle().await;
    assert_eq!(
        open.log(),
        ["queue_1 waits: it is [key]", "read: it is [key]"]
    );
    assert_eq!(open.keychain.prompts(), 1);
}

#[tokio::test]
async fn an_interrupt_stops_the_turn_and_gives_back_what_waits_with_it() {
    let open = open(STORED);
    let first = open.send("one").await;
    let second = open.send("two").await;
    open.keychain.asked(1).await;
    soon(open.session.interrupt()).await.expect("it stops");
    taken(first).await;
    not_sent(second).await;
    let ended = soon(open.session.wait_idle()).await.expect("a turn ran");
    assert_eq!(ended.reason, TurnReason::Interrupted);
    assert_eq!(open.log(), ["Interrupted"], "no other turn took its place");
}

/// Holds the start of a session until it is told.
#[derive(Default)]
struct SlowStart(Notify);

#[async_trait]
impl SessionStartHook for SlowStart {
    async fn call(&self, _: SessionStartInput, _: &SessionCtx) -> Result<SessionStartAnswer> {
        self.0.notified().await;
        Ok(SessionStartAnswer::Continue)
    }
}

/// The turn is over before it asked for the key, so nobody knows what to keep out of the
/// log.
#[tokio::test]
async fn a_message_interrupted_before_its_turn_asked_for_the_key_is_not_written_down() {
    let start = Arc::new(SlowStart::default());
    let hook = RegisteredHook::session_start("slow", start.clone());
    let open = open_with(STORED, Vec::new(), vec![hook]);
    let sent = open.send(secret().as_str()).await;
    soon(open.session.interrupt()).await.expect("it stops");
    start.0.notify_one();
    taken(sent).await;
    let ended = soon(open.session.wait_idle()).await.expect("a turn ran");
    assert_eq!(ended.reason, TurnReason::Interrupted);
    assert_eq!(open.log(), ["Interrupted"]);
    assert_eq!(open.keychain.prompts(), 0);
}

#[tokio::test]
async fn an_interrupt_stops_the_command_and_gives_back_what_waits_behind_it() {
    let open = open(STORED);
    open.run_command().await;
    let sent = open.send("one").await;
    open.keychain.asked(1).await;
    soon(open.session.interrupt()).await.expect("it stops");
    not_sent(sent).await;
    settle().await;
    assert_eq!(open.log(), NOTHING);
}

/// Redaction cannot know a key that nobody can read, so waiting longer would help no one:
/// the messages go on, and their turns say what is wrong without asking the owner again.
#[tokio::test]
async fn a_refusal_is_asked_for_once_and_loses_no_message() {
    let open = open(STORED);
    open.run_command().await;
    let first = open.send("one").await;
    let second = open.send("two").await;
    open.keychain.asked(1).await;
    open.refuse();
    taken(first).await;
    taken(second).await;
    assert_eq!(open.log(), ["queue_1 waits: one", "queue_2 waits: two"]);
    open.end_command().await;
    open.idle().await;
    assert_eq!(
        open.log()[2..],
        ["read: one", "Error", "read: two", "Error"]
    );
    assert_eq!(open.keychain.prompts(), 1);

    let later = open.send(secret().as_str()).await;
    open.unlock();
    taken(later).await;
    open.idle().await;
    assert_eq!(open.log()[6..], ["read: it is [key]"]);
    assert_eq!(
        open.keychain.prompts(),
        2,
        "whoever sends again is asked again"
    );
}

#[tokio::test]
async fn a_client_whose_key_is_refused_finds_each_message_in_a_turn_that_failed() {
    let open = open(STORED);
    let sent = open.client_sends("one").await;
    let steered = open.client_steers("two").await;
    open.refuse();
    taken(sent).await;
    taken(steered).await;
    open.idle().await;
    assert_eq!(
        open.log(),
        [
            "queue_1 waits: one",
            "read: one",
            "Error",
            "queue_2 waits: two",
            "read: two",
            "Error"
        ]
    );
    assert_eq!(open.keychain.prompts(), 1);
}

/// The answer that counts is the owner's last one. What waits for its turn alone can be
/// taken back while another message waits for the key.
#[tokio::test]
async fn a_key_given_for_a_later_message_serves_the_one_that_was_refused() {
    let open = open(STORED);
    open.run_command().await;
    let first = open.send("one").await;
    let second = open.send("two").await;
    open.refuse();
    taken(first).await;
    taken(second).await;
    let third = open.send("three").await;
    open.keychain.asked(2).await;
    let id = QueueId::new("queue_2");
    let back = soon(open.session.take_queued(&id)).await;
    assert_eq!(back.expect("it is there").text, "two");
    open.unlock();
    taken(third).await;
    open.end_command().await;
    open.idle().await;
    assert_eq!(
        open.log()[2..],
        [
            "queue_2 taken",
            "queue_3 waits: three",
            "read: one",
            "read: three"
        ]
    );
    assert_eq!(open.keychain.prompts(), 2);
}

#[tokio::test]
async fn a_message_that_was_refused_a_key_is_answered_by_a_model_that_needs_none() {
    let open = open(STORED);
    open.run_command().await;
    let sent = open.send("one").await;
    open.refuse();
    taken(sent).await;
    let session = Arc::clone(&open.session);
    let switched = tokio::spawn(async move { session.set_model(NAMED).await });
    settle().await;
    open.end_command().await;
    soon(switched).await.expect("it ran").expect("it switches");
    open.idle().await;
    assert_eq!(open.log(), ["queue_1 waits: one", "read: one"]);
}

/// Several messages and a turn wait for one prompt, which is one thing the owner has to do.
#[tokio::test]
async fn the_owner_is_told_once_that_the_keychain_waits() {
    let open = open(STORED);
    let turn = open.send("one").await;
    let waits = open.client_sends("two").await;
    open.keychain.asked(1).await;
    // The clock is moved by hand: it stands still while something blocks a thread.
    tokio::time::pause();
    let look_again = async || {
        for _ in 0..3 {
            tokio::time::advance(Duration::from_secs(3)).await;
            settle().await;
        }
    };
    look_again().await;
    let heard = || open.heard.0.lock().expect("heard").clone();
    assert_eq!(heard(), ["Needs you: keychain"]);
    open.session.interrupt().await.expect("it stops");
    not_sent(waits).await;
    taken(turn).await;
    let again = open.client_sends("three").await;
    look_again().await;
    assert_eq!(heard(), ["Needs you: keychain"], "it is the same prompt");
    tokio::time::resume();
    open.unlock();
    taken(again).await;
    open.idle().await;
    let needs = heard().into_iter().filter(|line| line.starts_with("Needs"));
    assert_eq!(needs.count(), 1);
}

/// Nothing says that it waited, so its sender is told that it went with the session.
#[tokio::test]
async fn a_session_that_ends_first_tells_the_sender() {
    let open = open(STORED);
    let sent = open.client_sends(&secret()).await;
    open.keychain.asked(1).await;
    let closed = open.closer.close(EndReason::Interrupted);
    soon(closed).await.expect("it ends");
    let lost = soon(sent).await.expect("it ran");
    let lost = lost.expect_err("nobody will read it").to_string();
    assert!(lost.contains("no longer running"), "{lost}");
    assert_eq!(open.log(), NOTHING);
}
