//! The names a person typed in a message: read when its turn starts, and not before.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_core::{LocalExecutor, RedactionBoundary};
use servo_agent_plugin_sdk::{
    Error, Event, EventPayload, ExecChild, Executor, ExecutorInfo, Input, QueueId, Reaped,
    Redaction, Redactor, RegisteredHook, Result, SandboxPosture, SessionCtx, SpawnSpec,
    UserMessageAnswer, UserMessageHook, UserMessageInput, WatchFrom,
};
use tokio::sync::Notify;

use super::{Disk, Key, Opened, held, messages, says};

/// Runs commands as the local executor does, and says that `protected` is kept from them.
pub(crate) struct Guarded {
    inner: LocalExecutor,
    protected: Vec<PathBuf>,
}

impl Guarded {
    pub(crate) fn new(protected: Vec<PathBuf>) -> Self {
        Self {
            inner: LocalExecutor::new(),
            protected,
        }
    }
}

impl Executor for Guarded {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn info(&self) -> ExecutorInfo {
        self.inner.info()
    }

    fn posture(&self) -> SandboxPosture {
        let mut posture = self.inner.posture();
        posture.protected_paths.clone_from(&self.protected);
        posture
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        self.inner.spawn(spec)
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }
}

/// A workspace of its own, gone with the test.
pub(super) struct Workspace(pub(super) PathBuf);

impl Workspace {
    pub(super) fn new() -> Self {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let name = format!("names-{}-{made}", std::process::id());
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&folder).expect("a workspace");
        let workspace = Self(folder);
        workspace.write("a.txt", "alpha");
        workspace.write("b.txt", "beta");
        workspace
    }

    pub(super) fn write(&self, name: &str, body: &str) {
        std::fs::write(self.0.join(name), body).expect("a file");
    }

    pub(super) fn disk(&self) -> Disk {
        Disk {
            folder: Some(self.0.clone()),
            ..Disk::default()
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A message in which every word that begins with `@` was typed.
fn naming(text: &str) -> Input {
    Input::new(text).with_expand(names(text))
}

fn names(text: &str) -> Vec<Range<usize>> {
    let begins = text.match_indices('@').map(|(at, _)| at);
    let ends = |at: usize| {
        let word = text[at..].split_whitespace().next().unwrap_or_default();
        at..at + word.len()
    };
    begins.map(ends).collect()
}

pub(super) fn block(name: &str, body: &str) -> String {
    servo_agent_plugin_sdk::mention_block(name, body)
}

/// What the log says the person was warned of.
pub(super) fn warnings(log: &[Event]) -> Vec<(String, String)> {
    let warned = log.iter().filter_map(|event| match &event.payload {
        EventPayload::Warning { code, message, .. } => Some((code.clone(), message.clone())),
        _ => None,
    });
    warned.collect()
}

#[tokio::test]
async fn a_message_carries_the_files_it_names() {
    let workspace = Workspace::new();
    let open = workspace.disk().open(Vec::new(), [says("done")]);
    open.send(naming("see @a.txt")).await;
    open.idle().await;
    let sent = format!("see @a.txt{}", block("a.txt", "alpha"));
    let asked = format!("{:?}", open.model.script.requests()[0].messages);
    assert!(asked.contains("alpha"), "{asked}");
    let log = open.stop().await;
    assert_eq!(messages(&log), [format!("- read: {sent}")]);
    assert_eq!(warnings(&log), []);
}

/// A program that sends text, and a paste, name nothing whatever they look like.
#[tokio::test]
async fn a_message_that_marks_no_name_reads_none() {
    let workspace = Workspace::new();
    let open = workspace.disk().open(Vec::new(), [says("done")]);
    open.send("see @a.txt").await;
    open.idle().await;
    assert_eq!(messages(&open.stop().await), ["- read: see @a.txt"]);
}

/// It waits as it was typed, so what the person gets is the file as it is when the model
/// reads it.
#[tokio::test]
async fn a_message_that_waits_reads_its_files_when_its_turn_starts() {
    let workspace = Workspace::new();
    let gate = Arc::new(Notify::new());
    let replies = [held(&gate), says("done"), says("two")];
    let open = workspace.disk().open(Vec::new(), replies);
    open.send("one").await;
    open.send(naming("see @a.txt")).await;
    assert_eq!(open.lists().await.0, ["queue_1: see @a.txt"]);
    workspace.write("a.txt", "omega");
    gate.notify_one();
    open.idle().await;
    let read = format!("queue_1 read: see @a.txt{}", block("a.txt", "omega"));
    assert_eq!(
        messages(&open.stop().await)[1..],
        ["queue_1 queued: see @a.txt".to_owned(), read]
    );
}

#[tokio::test]
async fn a_steered_message_reads_its_files_in_the_running_turn() {
    let workspace = Workspace::new();
    let gate = Arc::new(Notify::new());
    let open = workspace
        .disk()
        .open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.asked(1).await;
    open.steer(naming("and @a.txt or @gone.txt")).await;
    gate.notify_one();
    open.idle().await;
    let log = open.stop().await;
    let read = format!(
        "queue_1 read: and @a.txt or @gone.txt{}",
        block("a.txt", "alpha")
    );
    assert_eq!(messages(&log)[2..], [read]);
    assert_eq!(warnings(&log).len(), 1);
}

/// The words are the message, and the person hears why it carries no more, beside it.
#[tokio::test]
async fn a_file_that_is_gone_by_then_is_told_after_the_message() {
    let workspace = Workspace::new();
    let gate = Arc::new(Notify::new());
    let replies = [held(&gate), says("done"), says("two")];
    let open = workspace.disk().open(Vec::new(), replies);
    open.send("one").await;
    open.send(naming("see @a.txt")).await;
    std::fs::remove_file(workspace.0.join("a.txt")).expect("it was there");
    gate.notify_one();
    open.idle().await;
    let asked = format!("{:?}", open.model.script.requests().last());
    assert!(!asked.contains("was sent as typed"), "{asked}");
    let log = open.stop().await;
    assert_eq!(messages(&log)[2..], ["queue_1 read: see @a.txt"]);
    let said = "@a.txt was sent as typed: there is no such file in this workspace";
    assert_eq!(
        warnings(&log),
        [("mention_unread".to_owned(), said.to_owned())]
    );
    let of = |found: fn(&EventPayload) -> bool| {
        let mut events = log.iter();
        events
            .rposition(|event| found(&event.payload))
            .expect("it is logged")
    };
    let message = of(|payload| matches!(payload, EventPayload::UserMessage { .. }));
    let warning = of(|payload| matches!(payload, EventPayload::Warning { .. }));
    assert_eq!(warning, message + 1);
}

/// The sandbox keeps it from commands, and a person's `@` does not get around that.
#[tokio::test]
async fn a_file_the_sandbox_protects_is_not_read() {
    let workspace = Workspace::new();
    let disk = Disk {
        protected: vec![workspace.0.join("a.txt")],
        ..workspace.disk()
    };
    let open = disk.open(Vec::new(), [says("done")]);
    open.send(naming("see @a.txt")).await;
    open.idle().await;
    let log = open.stop().await;
    assert_eq!(messages(&log), ["- read: see @a.txt"]);
    let said = "@a.txt was sent as typed: the sandbox protects it";
    assert_eq!(warnings(&log)[0].1, said);
}

/// Hides one word, wherever it is.
struct Hides;

impl Redactor for Hides {
    fn id(&self) -> &str {
        "hides"
    }

    fn redact(&self, text: &str, _: &[String]) -> Redaction {
        let count = text.matches("alpha").count();
        Redaction::new(text.replace("alpha", "[hidden]"), count)
    }
}

#[tokio::test]
async fn a_secret_in_a_named_file_is_not_in_the_log() {
    let workspace = Workspace::new();
    let disk = Disk {
        redaction: RedactionBoundary::new(Some(Arc::new(Hides)), None),
        ..workspace.disk()
    };
    let open = disk.open(Vec::new(), [says("done")]);
    open.send(naming("see @a.txt and @alpha.txt")).await;
    open.idle().await;
    let log = serde_json::to_string(&open.stop().await).expect("a log");
    assert!(log.contains("[hidden]"), "{log}");
    assert!(log.contains("@[hidden].txt was sent as typed"), "{log}");
    assert!(!log.contains("alpha"), "{log}");
}

/// The text is edited again, so its names are where they were.
#[tokio::test]
async fn a_message_taken_back_is_as_it_was_typed() {
    let workspace = Workspace::new();
    let open = workspace.disk().open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.asked(1).await;
    open.send(naming("see @a.txt")).await;
    open.steer(naming("or @b.txt now")).await;
    for (id, text) in [("queue_1", "see @a.txt"), ("queue_2", "or @b.txt now")] {
        let taken = open.session.take_queued(&QueueId::new(id)).await;
        assert_eq!(taken.expect("it waits"), naming(text));
    }
}

/// Nothing was read for it, so it can still be edited, and what it names is read when it
/// is sent.
#[tokio::test]
async fn an_unsent_message_keeps_its_names_over_a_restart() {
    let workspace = Workspace::new();
    let disk = workspace.disk();
    let open = disk.open(Vec::new(), [held(&Arc::default())]);
    open.send("one").await;
    open.send(naming("see @a.txt")).await;
    open.send(naming("or @b.txt")).await;
    let log = open.stop().await;
    let before = messages(&log).len();
    let open = disk.open(log, [says("done")]);
    let watched = open.session.watch(WatchFrom::Newest(0)).await;
    let unsent = watched.expect("it is open").moment.unsent;
    let listed: Vec<_> = unsent.into_iter().map(|left| left.expand).collect();
    assert_eq!(listed, [names("see @a.txt"), names("or @b.txt")]);
    let taken = open.session.take_queued(&QueueId::new("queue_1")).await;
    assert_eq!(taken.expect("it is unsent"), naming("see @a.txt"));
    let sent = open.session.send_unsent(&QueueId::new("queue_2")).await;
    sent.expect("it is unsent");
    open.idle().await;
    let read = format!("queue_2 read: or @b.txt{}", block("b.txt", "beta"));
    assert_eq!(
        messages(&open.stop().await)[before..],
        ["queue_1 taken".to_owned(), read]
    );
}

/// What sends may be another process, so a range is not taken at its word.
#[tokio::test]
async fn a_range_that_holds_no_name_refuses_the_message() {
    let workspace = Workspace::new();
    let open = workspace.disk().open(Vec::new(), [says("done")]);
    let input = |expand: Range<usize>| Input::new("see @é").with_expand(vec![expand]);
    for refused in [
        open.session.send(input(0..3)).await.map(drop),
        open.session.send(input(4..99)).await.map(drop),
        open.session.steer(input(4..6)).await.map(drop),
    ] {
        assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    }
    assert!(!open.session.activity().busy, "nothing is left to wait for");
    assert!(messages(&open.stop().await).is_empty());
}

/// The key hides what is recorded, so nothing is read for a message that waits for it.
#[tokio::test]
async fn nothing_is_read_before_the_key_is_there() {
    let workspace = Workspace::new();
    let key = Arc::new(Notify::new());
    let open = workspace.disk().open(Vec::new(), [says("done")]);
    open.model.next_key(Key::Arrives(Arc::clone(&key)));
    let arrives = async {
        open.model.asked_for_key.notified().await;
        workspace.write("a.txt", "omega");
        key.notify_one();
    };
    tokio::join!(open.send(naming("see @a.txt")), arrives);
    open.idle().await;
    let read = format!("- read: see @a.txt{}", block("a.txt", "omega"));
    assert_eq!(messages(&open.stop().await), [read]);
}

#[tokio::test]
async fn nothing_is_read_for_a_message_that_was_interrupted() {
    let workspace = Workspace::new();
    let gate = Arc::new(Notify::new());
    let open = workspace
        .disk()
        .open(Vec::new(), [held(&gate), says("done")]);
    open.send("one").await;
    open.send(naming("see @gone.txt")).await;
    open.model.next_key(Key::NeverArrives);
    gate.notify_one();
    open.model.asked_for_key.notified().await;
    open.session.interrupt().await.expect("a turn is running");
    open.idle().await;
    let log = open.stop().await;
    assert_eq!(messages(&log)[2..], ["queue_1 interrupted"]);
    assert_eq!(warnings(&log), [], "nobody looked for it");
}

/// Keeps what it was shown, and refuses a message that holds `omega`.
#[derive(Default)]
struct Shown(Mutex<Vec<String>>);

#[async_trait]
impl UserMessageHook for Shown {
    async fn call(&self, input: UserMessageInput, _: &SessionCtx) -> Result<UserMessageAnswer> {
        let refused = input.input.contains("omega");
        self.0.lock().unwrap().push(input.input);
        Ok(match refused {
            true => UserMessageAnswer::stop("not that"),
            false => UserMessageAnswer::unchanged(),
        })
    }
}

/// A hook that decides about a message decides about its files too.
#[tokio::test]
async fn a_hook_is_shown_the_files_with_the_message() {
    let workspace = Workspace::new();
    workspace.write("o.txt", "omega");
    let shown = Arc::new(Shown::default());
    let disk = Disk {
        hooks: vec![RegisteredHook::user_message(
            "shown",
            Arc::clone(&shown) as _,
        )],
        ..workspace.disk()
    };
    let gate = Arc::new(Notify::new());
    let open: Opened = disk.open(Vec::new(), [held(&gate), says("done")]);
    open.send(naming("see @a.txt")).await;
    open.asked(1).await;
    open.send(naming("see @o.txt")).await;
    gate.notify_one();
    open.idle().await;
    let log = open.stop().await;
    assert_eq!(messages(&log)[2..], ["queue_1 refused"]);
    assert_eq!(
        *shown.0.lock().unwrap(),
        [
            format!("see @a.txt{}", block("a.txt", "alpha")),
            format!("see @o.txt{}", block("o.txt", "omega")),
        ]
    );
}
