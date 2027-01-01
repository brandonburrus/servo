use std::pin::Pin;
use std::task::{Context, Poll};

use async_trait::async_trait;
use futures::stream;
use servo_agent_plugin_sdk::protocol::connection::{AGENT_CALLS, CALLS};
use servo_agent_plugin_sdk::testing::{FakeManager, FakeSession};
use servo_agent_plugin_sdk::{
    CallId, ChildSpec, ConfigApplied, CreateOpts, Event, ModelInfo, QueueId, ReloadReport,
    SessionDriver, SessionOps, SessionRef, SessionSnapshot, SessionSurfaces, Sessions, Spawned,
    TransientPayload, TurnId, TurnOutcome,
};
use tokio::io::{AsyncReadExt as _, ReadBuf};

use super::super::wire::encode_call;
use super::*;

/// How many events a client that stalled has still to be given.
const MISSED: usize = 24;

/// A greeted client with [`MISSED`] events of 1 MiB to be given, none of which says when
/// it was made: what a session recovers for a client that fell behind does not.
fn behind() -> Served {
    let sessions = Arc::new(FakeManager::new(crate::fold)) as Arc<dyn Sessions>;
    let session = Arc::new(FakeSession::new(crate::fold)) as Arc<dyn SessionHandle>;
    let server = Server::new(session, FrontendHost::new(sessions), "1.2.3");
    let arriving = server.shared.register.arrives();
    let mut served = Served::new(server.shared, Outbound::new(), arriving);
    let missed = StreamItem::Event {
        event: Box::new(Event::transient(TransientPayload::ToolOutput {
            call_id: "call_1".into(),
            data: "x".repeat(1024 * 1024),
        })),
        queued_at_unix_us: None,
    };
    let events = stream::iter(vec![missed; MISSED]).chain(stream::pending());
    served.greeting = Greeting::Given;
    served.events = Some(events.boxed().fuse());
    served
}

#[tokio::test]
async fn a_client_that_missed_much_is_given_it_as_it_reads() {
    let mut served = behind();
    served.tell_state();
    let waiting = served.out.waiting();
    assert!(waiting >= UNREAD_MOST, "{waiting}");
    assert!(waiting < UNREAD_MOST + 2 * 1024 * 1024, "{waiting}");
}

/// The answer to a call waits until there was room for each event before it.
#[tokio::test]
async fn an_answer_goes_behind_all_a_client_missed() {
    let mut served = behind();
    let done = answered::<Set>(7, Ok(EmptyResult::new()));
    assert!(served.finish(done).is_none());
    let waiting = served.out.waiting();
    assert!(waiting < UNREAD_MOST + 2 * 1024 * 1024, "{waiting}");

    let (near, mut far) = tokio::io::duplex(64 * 1024);
    let writer = tokio::spawn({
        let out = served.out.clone();
        async move { out.write_to(near).await }
    });
    let reader = tokio::spawn(async move {
        let mut read = Vec::new();
        far.read_to_end(&mut read).await.expect("it is written");
        read
    });
    while !served.due.is_empty() {
        served.out.below(UNREAD_MOST).await;
        assert!(served.give_due().is_none());
        assert!(served.out.waiting() < UNREAD_MOST + 2 * 1024 * 1024);
    }
    served.out.close();
    writer.await.expect("it ran").expect("it wrote");
    let read = reader.await.expect("it ran");
    let mut messages = Reader::new(read.as_slice(), MESSAGE_MOST);
    let mut events = 0;
    loop {
        match messages.next().await.expect("it is read") {
            Some(Incoming::Tell { method, .. }) if method == "event" => events += 1,
            Some(Incoming::Reply { id, .. }) => {
                assert_eq!((id, events), (7, MISSED));
                break;
            }
            Some(_) => {}
            None => panic!("it is never answered"),
        }
    }
}

/// A client that is gone: nothing can be written to it, and what it said can be read.
struct Gone {
    said: VecDeque<Vec<u8>>,
    refused: bool,
}

impl AsyncRead for Gone {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        // Everything after the first line is read once a write has failed.
        if self.said.len() == 1 && !self.refused {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if let Some(line) = self.said.pop_front() {
            buf.put_slice(&line);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Gone {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.refused = true;
        Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// A host that hung wakes to a client that asked it to stop and left. It may find first that
/// it can tell the client nothing, and stops all the same.
#[tokio::test]
async fn what_a_client_asked_before_it_went_is_done() {
    let sessions = Arc::new(FakeManager::new(crate::fold));
    let opened = sessions.create(CreateOpts::default()).await;
    let session = opened.expect("it opens").session;
    let server = Server::new(
        session,
        FrontendHost::new(Arc::clone(&sessions) as _),
        "1.2.3",
    );
    // The first is refused, which is what cannot be written.
    let calls = [
        encode_call(1, &Leave::default()),
        encode_call(2, &Stop::default()),
    ];
    let line = |call: serde_json::Result<String>| format!("{}\n", call.expect("it is JSON"));
    let gone = Gone {
        said: calls.map(|call| line(call).into_bytes()).into(),
        refused: false,
    };
    server.attach(gone).await;
    assert!(sessions.opened()[0].closed().is_some(), "it goes on");
}

/// A file of a message that waited goes back to its client, up to what one may have there.
#[test]
fn files_are_handed_back_until_a_client_has_as_much_as_it_may() {
    let files = Files::default();
    files.held().bytes = STAGED_MOST - 1;
    files.have_room().expect("there is some");
    files.keep(Attachment::new("a.txt", vec![b'a'; 2]));
    let refused = files.have_room().expect_err("there is none").to_string();
    assert!(refused.contains("send them first"), "{refused}");
}

/// What was put in `served`'s queue, as its client reads it: the method of each message with its
/// parameters, or the number of an answer with that.
async fn told(served: &Served) -> Vec<(String, serde_json::Value)> {
    served.out.close();
    let mut written = Vec::new();
    served.out.write_to(&mut written).await.expect("written");
    let lines = written.split(|byte| *byte == b'\n');
    let lines = lines.filter(|line| !line.is_empty());
    let read = |line: &[u8]| {
        let said: serde_json::Value = serde_json::from_slice(line).expect("JSON");
        let answer = || (said["id"].to_string(), said["result"].clone());
        match said["method"].as_str() {
            Some(method) => (method.to_owned(), said["params"].clone()),
            None => answer(),
        }
    };
    lines.map(read).collect()
}

/// A page has all that the client was told before it, and nothing of what it is told after.
#[tokio::test]
async fn a_page_of_blocks_stands_among_the_changes_to_them() {
    use crate::events::{DiscardEvents, EventSink as _, Fanout};
    use crate::view::tests::a_session;

    let nowhere = Arc::new(DiscardEvents);
    let fanout = Fanout::new(nowhere.clone(), nowhere, 1_024, Vec::new());
    let mut served = behind();
    served.events = None;
    let ask = |served: &mut Served, id: u64, params: &str| {
        let params = RawValue::from_string(params.to_owned()).expect("JSON");
        served.call(id, ReadBlocks::METHOD, &params)
    };
    assert!(
        ask(&mut served, 1, "{}").is_none(),
        "it is answered at once"
    );

    let viewed = fanout.view(VIEW_LIMIT);
    let opened = Done {
        then: Then::FollowView(None, viewed.changes, viewed.pages),
        ..answered::<ViewOpen>(2, Ok(viewed.moment))
    };
    assert!(served.finish(opened).is_none());
    let events = a_session().events;
    let (first, rest) = events.split_at(5);
    let write = |events: &[Event]| {
        for event in events {
            fanout.write(event.clone()).expect("written");
        }
    };
    write(first);
    assert!(served.tell_events(u64::MAX));
    write(rest);
    ask(&mut served, 3, "{}");
    assert!(served.tell_events(u64::MAX));
    ask(&mut served, 4, r#"{"after": "2.0", "limit": 1}"#);

    let told = told(&served).await;
    let at = |id: &str| {
        told.iter()
            .position(|(said, _)| said == id)
            .expect("answered")
    };
    assert_eq!(
        told[at("1")].1,
        serde_json::Value::Null,
        "nothing is open yet"
    );
    assert_eq!(told[at("2")].1["blocks"], serde_json::json!([]));
    let page = &told[at("3")].1["blocks"];
    let half = page[1]["markdown"].as_str().expect("a reply");
    assert_eq!(half, "Half a rep", "{page}");
    let next = &told[at("3") + 1];
    assert_eq!((&*next.0, &next.1["add"]), ("view.text", &"ly".into()));
    assert!(
        told[at("3")..at("4")]
            .iter()
            .any(|(method, _)| method == "view.removed")
    );
    assert_eq!(told[at("4")].1["blocks"][0]["kind"], "thought");
}

fn as_raw(value: &serde_json::Value) -> Box<RawValue> {
    RawValue::from_string(value.to_string()).expect("JSON")
}

#[tokio::test]
async fn a_client_counts_as_what_it_last_said_it_is() {
    let mut served = behind();
    served.role = Role::Apart;
    let register = served.shared.register.clone();
    let mut present = |params: serde_json::Value| {
        let done = served.call(1, Present::METHOD, &as_raw(&params));
        assert!(done.expect("it is done at once").answer.is_ok());
        register.now()
    };

    let now = present(serde_json::json!({"as": "surface", "in_view": true}));
    assert_eq!((now.surfaces, now.in_view, now.left), (1, 1, None));
    let now = present(serde_json::json!({"as": "surface", "in_view": false}));
    assert_eq!((now.surfaces, now.in_view, now.left), (1, 0, None));
    // Going on as a preview is leaving on purpose.
    let now = present(serde_json::json!({"as": "preview", "in_view": true}));
    assert_eq!((now.surfaces, now.in_view, now.previews), (0, 0, 1));
    assert_eq!(now.left, Some(Left::Deliberately));
    let now = present(serde_json::json!({"as": "surface", "in_view": true}));
    assert_eq!((now.surfaces, now.in_view, now.previews), (1, 1, 0));
}

#[tokio::test]
async fn what_the_loss_of_a_client_means_is_what_it_said() {
    for (on_lost, left) in [
        (serde_json::json!(null), Left::Lost),
        (serde_json::json!("detach"), Left::Deliberately),
    ] {
        let mut served = behind();
        served.events = None;
        served.role = Role::Apart;
        let register = served.shared.register.clone();
        let params = serde_json::json!({"as": "surface", "in_view": true, "on_lost": on_lost});
        let done = served.call(1, Present::METHOD, &as_raw(&params));
        assert!(done.expect("it is done at once").answer.is_ok());
        // Its connection ends without a word.
        let gone = Reader::new(tokio::io::empty(), MESSAGE_MOST);
        assert_eq!(served.serve(gone).await, left);
        assert_eq!(register.now().left, Some(left));
        assert_eq!((register.now().surfaces, register.now().in_view), (0, 0));
    }
}

#[tokio::test]
async fn a_file_that_is_paged_through_is_read_once() {
    let file: Vec<u8> = (0..BLOB_PART_MOST * 2 + 1).map(|at| at as u8).collect();
    let paging = Paging::default();
    let reads = std::cell::Cell::new(0);
    let blob = BlobRef::new("sha256:file");
    let mut offset = 0;
    let mut paged = Vec::new();
    loop {
        let read = async {
            reads.set(reads.get() + 1);
            Ok(file.clone())
        };
        let part = paging.part(&blob, offset, read).await.expect("read");
        paged.extend(STANDARD.decode(&part.data_b64).expect("base64"));
        match part.next {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(paged, file);
    assert_eq!(reads.get(), 1);
    assert!(
        paging.lock().is_none(),
        "nothing is held after the last part"
    );
}

/// A first part is always read anew, and a later one only for the file that is held.
#[tokio::test]
async fn what_is_held_answers_only_for_the_rest_of_its_own_file() {
    let paging = Paging::default();
    let long = vec![1; BLOB_PART_MOST + 1];
    let held = BlobRef::new("sha256:held");
    let other = BlobRef::new("sha256:other");
    paging
        .part(&held, 0, async { Ok(long) })
        .await
        .expect("read");
    for (blob, offset) in [(&held, 0), (&other, 1)] {
        let gone = async { Err(Error::Other("gone".to_owned())) };
        assert!(paging.part(blob, offset, gone).await.is_err());
    }
}

fn served(shared: Arc<Shared>) -> Served {
    let arriving = shared.register.arrives();
    let mut served = Served::new(shared, Outbound::new(), arriving);
    served.greeting = Greeting::Given;
    served
}

/// A method without an arm would be refused at run time only.
#[tokio::test]
async fn every_call_of_the_protocol_is_answered() {
    let shared = behind().shared.clone();
    let about = |params: &str| RawValue::from_string(params.to_owned()).expect("JSON");
    let rows = CALLS.iter().map(|(method, _)| (*method, about("{}")));
    let agents = AGENT_CALLS
        .iter()
        .map(|method| (*method, about(r#"{"agent": "1"}"#)));
    for (method, params) in rows.chain(agents) {
        let mut served = served(Arc::clone(&shared));
        if method == Hello::METHOD {
            served.greeting = Greeting::Awaited;
        }
        let done = served.call(1, method, &params);
        let refused = match done.map(|done| done.answer) {
            Some(Err(error)) => error.code == UNKNOWN_METHOD || error.message.contains("not for"),
            _ => false,
        };
        assert!(!refused, "{method} {params}");
    }
}

/// A session that writes down when something is done to it, and does none of it.
struct Noted {
    id: &'static str,
    asked: Arc<Mutex<Vec<&'static str>>>,
}

impl Noted {
    fn note<T>(&self) -> Result<T> {
        locked(&self.asked).push(self.id);
        Err(Error::Invalid(
            "it only writes down that it was asked".to_owned(),
        ))
    }
}

impl SessionRef for Noted {
    fn id(&self) -> SessionId {
        self.id.into()
    }
    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Noted {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        self.note()
    }
    async fn record_take(&self, _: ForkTake) -> Result<()> {
        self.note()
    }
}

#[async_trait]
impl SessionDriver for Noted {
    async fn tell_other(&self, _: &TellSession) -> Result<Delivery> {
        self.note()
    }
    async fn ask(&self, _: &str) -> Result<String> {
        self.note()
    }
    async fn send(&self, _: Input) -> Result<TurnId> {
        self.note()
    }
    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        Ok(stream::pending().boxed())
    }
    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(Error::Invalid("there is none".to_owned()))
    }
    async fn interrupt(&self) -> Result<()> {
        self.note()
    }
    async fn wait_idle(&self) -> Result<TurnOutcome> {
        self.note()
    }
    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        self.note()
    }
    async fn set_budget(&self, _: Option<u64>) -> Result<()> {
        self.note()
    }
    async fn take_queued(&self, _: &QueueId) -> Result<Input> {
        self.note()
    }
    async fn drop_queued(&self, _: &QueueId) -> Result<()> {
        self.note()
    }
    async fn send_unsent(&self, _: &QueueId) -> Result<TurnId> {
        self.note()
    }
    async fn retry_turn(&self) -> Result<TurnId> {
        self.note()
    }
    async fn reload(&self) -> Result<ReloadReport> {
        self.note()
    }
    async fn apply_config(&self) -> Result<ConfigApplied> {
        self.note()
    }
    async fn run_shell(&self, _: &str) -> Result<CallId> {
        self.note()
    }
}

/// What a session's plugins have for its surfaces, which is asked for before it is used.
struct Offers(Arc<Mutex<Vec<&'static str>>>, &'static str);

impl Offers {
    fn note<T>(&self) -> Option<T> {
        locked(&self.0).push(self.1);
        None
    }
}

impl SessionSurfaces for Offers {
    fn auto_merge(&self, _: &Arc<dyn SessionHandle>) -> Option<Arc<dyn AutoMerge>> {
        self.note()
    }
    fn widgets(&self, _: &Arc<dyn SessionHandle>) -> Option<Arc<dyn Widgets>> {
        self.note()
    }
    fn jobs(&self, _: &Arc<dyn SessionHandle>) -> Option<Arc<dyn SessionJobs>> {
        self.note()
    }
    fn workflows(&self, _: &Arc<dyn SessionHandle>) -> Option<Arc<dyn SessionWorkflows>> {
        self.note()
    }
    fn canvases(
        &self,
        _: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn servo_agent_plugin_sdk::SessionCanvases>> {
        self.note()
    }
}

/// Moves a session to the one that this holds.
struct Moves(Server);

#[async_trait]
impl Placing for Moves {
    async fn place(&self, _: &Arc<dyn SessionHandle>, _: &placing::Asker) -> Result<placing::Goes> {
        Ok(placing::Goes::To {
            server: self.0.clone(),
            note: "in a worktree".to_owned(),
            warnings: Vec::new(),
        })
    }
}

/// Parameters that the call `method` can be read from.
fn sample(method: &str) -> serde_json::Value {
    use serde_json::json;
    let settings = json!({
        "conflicts": true, "ci": true, "comments": true, "resolve": true, "reply": true,
        "merge": "ask",
    });
    match method {
        "send" | "steer" => json!({"text": "go on"}),
        "queue.take" | "queue.drop" | "queue.send" => json!({"queue_id": "queue_1"}),
        "session.tell" => json!({
            "from": "01J0000000000000000000000B", "text": "go on", "message_limit": 20,
            "limits": {"mode": "all", "checkout": "/w"},
        }),
        "shell" => json!({"command": "ls"}),
        "set" => json!({"model": "beta/other"}),
        "budget.set" => json!({"cost": 1.0}),
        "session.take" => json!({"kind": "untaken", "snapshot": "abc"}),
        "servers.give" => json!({"servers": []}),
        "slash.run" => json!({"name": "goal", "args": ""}),
        "auto_merge.set" => json!({"number": 1, "settings": settings}),
        "auto_merge.open" => json!({"draft": true}),
        "auto_merge.continue" => json!({"number": 1}),
        "auto_merge.merge" => json!({"number": 1, "head": "abc"}),
        "jobs.stop" => json!({"id": "1"}),
        "workflow.repair" => json!({"step": "Test"}),
        "canvas.call" => json!({"name": "board", "action": "add"}),
        "widget.press" => json!({"widget": "it", "id": "1"}),
        _ => json!({}),
    }
}

/// A new call that changes the session is to be marked so in its row, and is then held to
/// reaching the session that is left.
#[tokio::test]
async fn whatever_changes_a_session_that_moved_is_done_to_the_other() {
    // Whose way leads through a manager or through commands, of which there are none here.
    let unseen = ["stop", "servers.give", "slash.run"];
    for (method, _) in CALLS.iter().filter(|(_, facts)| facts.changes) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let server = |id| {
            let session = Arc::new(Noted {
                id,
                asked: Arc::clone(&asked),
            });
            let sessions = Arc::new(FakeManager::new(crate::fold)) as Arc<dyn Sessions>;
            let frontend =
                FrontendHost::new(sessions).with_surfaces(Arc::new(Offers(Arc::clone(&asked), id)));
            Server::new(session, frontend, "1.2.3")
        };
        let old = server("old").placed_by(Arc::new(Moves(server("new"))));
        let settled = Arc::clone(&old.shared).settle().await.expect("it moves");
        assert!(settled.moved.is_some());
        // Making a server looks at what its plugins have.
        locked(&asked).clear();

        let mut served = served(old.shared);
        let done = served.call(1, method, &as_raw(&sample(method)));
        let done = match done {
            Some(done) => done,
            None => served.calls.next().await.expect("it is answered"),
        };
        if let Err(error) = &done.answer {
            assert_ne!(error.code, INVALID_PARAMS, "{method}: {}", error.message);
        }
        let asked = locked(&asked).clone();
        assert!(!asked.contains(&"old"), "{method}: {asked:?}");
        if !unseen.contains(method) {
            assert!(asked.contains(&"new"), "{method}");
        }
    }
}

/// A preview that leaves is none of those who would keep the session, so one terminal does.
#[tokio::test]
async fn a_preview_that_leaves_does_not_end_what_a_terminal_shows() {
    let shared = behind().shared.clone();
    let _shown = shared.register.shows_surface();
    assert!(shared.end_unless_shared(false).await.expect("it is asked"));
    let ends = shared.end_unless_shared(true).await;
    assert!(!matches!(ends, Ok(true)), "nobody else was there");
}

#[test]
fn an_error_is_told_without_what_is_held_back() {
    let error = RpcError::failed(&Error::Other("the key abc is wrong".to_owned()));
    let told = clean(error, |text| text.replace("abc", "[redacted]"));
    assert_eq!(told.message, "the key [redacted] is wrong");
    let data = told.data.expect("what an error has");
    assert_eq!(data.message, "the key [redacted] is wrong");
}
