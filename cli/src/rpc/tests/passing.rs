//! What passes between an app and the host of a session, with a host that says what it is told.

use servo_agent_core::connection::RawHost;
use servo_agent_plugin_sdk::protocol::connection as host;
use servo_agent_plugin_sdk::protocol::connection::ClientKind;
use tokio::net::UnixStream;

use super::*;
use crate::rpc::passing::{Raw, Stance};
use servo_agent_plugin_sdk::protocol::connection::OnLost;
use servo_agent_plugin_sdk::protocol::rpc::Shown;

/// The host at the other end of what `servo rpc` passes on.
struct Far {
    lines: tokio::io::Lines<BufReader<ReadHalf<UnixStream>>>,
    output: WriteHalf<UnixStream>,
}

impl Far {
    /// Answer the greeting on `stream` as the host of session `id`.
    async fn greeted(stream: UnixStream, id: &str) -> Self {
        let (lines, output) = split(stream);
        let mut far = Self {
            lines: BufReader::new(lines).lines(),
            output,
        };
        let hello = far.hears("hello").await;
        far.answer(
            &hello,
            json!({
                "protocol": host::PROTOCOL, "version": SERVO_VERSION, "session_id": id,
                "running": {"turn": false, "queued": 0, "jobs": 0},
            }),
        )
        .await;
        far
    }

    async fn next(&mut self) -> Option<Value> {
        let line = tokio::time::timeout(SOON, self.lines.next_line()).await;
        // An app that leaves without reading everything resets the connection.
        let line = line.expect("something is said").ok().flatten()?;
        Some(serde_json::from_str(&line).expect("JSON"))
    }

    /// The next message, which calls `method`.
    async fn hears(&mut self, method: &str) -> Value {
        let call = self.next().await.expect("it goes on");
        assert_eq!(call["method"], method, "{call}");
        call
    }

    async fn say(&mut self, said: Value) {
        let line = format!("{said}\n");
        let written = self.output.write_all(line.as_bytes()).await;
        written.expect("written");
    }

    async fn answer(&mut self, call: &Value, result: Value) {
        self.say(json!({"jsonrpc": "2.0", "id": call["id"], "result": result}))
            .await;
    }

    async fn tell(&mut self, method: &str, params: Value) {
        self.say(json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await;
    }

    async fn ask(&mut self, id: u64, method: &str, params: Value) {
        self.say(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
    }
}

/// Have a session open in `app` as `s1`, and be its host.
async fn hosted(app: &Arc<App>) -> Far {
    hosted_as(app, Stance::of(Shown::Surface)).await
}

async fn hosted_as(app: &Arc<App>, stance: Stance) -> Far {
    let (near, far) = UnixStream::pair().expect("a pair");
    let hello = host::Hello::new(ClientKind::Surface, SERVO_VERSION);
    let (greeted, far) = tokio::join!(RawHost::greet(near, &hello), Far::greeted(far, "first"));
    app.opened(
        "s1".to_owned(),
        stance,
        Raw(greeted.expect("greeted")),
        || {},
    );
    far
}

fn to_s1(params: Value) -> Value {
    json!({"handle": "s1", "params": params})
}

#[tokio::test]
async fn each_side_gets_its_answers_by_its_own_numbers() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;

    // The host sees calls counted without gaps, whatever number the app gives them.
    other.last = 40;
    let sent = other
        .ask("session.send", to_s1(json!({"text": "hi"})))
        .await;
    let heard = far.hears("send").await;
    assert_eq!(heard["id"], 2);
    assert_eq!(heard["params"], json!({"text": "hi"}));
    far.answer(&heard, json!({"outcome": "started"})).await;
    let answer = other.hears().await.expect("an answer");
    assert_eq!(answer["id"], sent);
    assert_eq!(answer["result"], json!({"outcome": "started"}));

    far.tell("ui.print", json!({"text": "done"})).await;
    let told = other.hears().await.expect("it is told");
    assert_eq!(told["method"], "session.ui.print");
    assert_eq!(told["params"], to_s1(json!({"text": "done"})));

    far.ask(7, "ui.ask", json!({"question": "sure?"})).await;
    let asked = other.hears().await.expect("it is asked");
    assert_eq!(asked["method"], "session.ui.ask");
    assert_eq!(asked["params"], to_s1(json!({"question": "sure?"})));
    let reply = json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"answer": "yes"}});
    other.say(&reply).await;
    let answered = far.next().await.expect("an answer");
    assert_eq!(answered["id"], 7);
    assert_eq!(answered["result"], json!({"answer": "yes"}));
    // A second answer is to nothing.
    other.say(&reply).await;

    far.say(json!({"jsonrpc": "2.0", "id": 8, "method": 3}))
        .await;
    let refused = far.next().await.expect("an answer");
    assert_eq!(refused["error"]["code"], INVALID_REQUEST, "{refused}");
}

#[tokio::test]
async fn what_servo_rpc_does_itself_is_not_passed_on() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let _far = hosted(&app).await;
    for method in ["hello", "piece", "leave", "stop"] {
        let refused = other
            .call(&format!("session.{method}"), to_s1(json!({})))
            .await;
        assert_eq!(refused["error"]["code"], UNKNOWN_METHOD, "{refused}");
    }
}

#[tokio::test]
async fn so_many_calls_wait_and_an_interrupt_is_passed_on_all_the_same() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    for _ in 0..16 {
        other.ask("session.data", to_s1(json!({}))).await;
    }
    let refused = other.call("session.data", to_s1(json!({}))).await;
    assert_eq!(refused["error"]["data"]["code"], "too_many", "{refused}");
    let interrupt = other.ask("session.interrupt", to_s1(json!({}))).await;
    let heard = loop {
        let heard = far.next().await.expect("it goes on");
        if heard["method"] == "interrupt" {
            break heard;
        }
        assert_eq!(heard["method"], "data");
    };
    far.answer(&heard, json!({})).await;
    let answer = other.hears().await.expect("an answer");
    assert_eq!(answer["id"], interrupt);
}

#[tokio::test]
async fn a_host_that_is_lost_leaves_no_call_without_an_answer() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    let sent = other.ask("session.send", to_s1(json!({}))).await;
    far.hears("send").await;
    far.ask(3, "ui.ask", json!({})).await;
    other.hears().await.expect("it is asked");
    far.tell(
        "ui.warn",
        json!({"session_id": "first", "message": "the disk is full", "hint": "free some"}),
    )
    .await;
    other.hears().await.expect("it is told");
    drop(far);

    let refused = other.hears().await.expect("an answer");
    assert_eq!(refused["id"], sent);
    assert_eq!(refused["error"]["data"]["code"], "connect", "{refused}");
    let ended = other.hears().await.expect("it is told");
    assert_eq!(ended["method"], "sessions.ended");
    assert_eq!(ended["params"]["how"], "crashed", "{ended}");
    let problem = &ended["params"]["problem"];
    assert_eq!(problem["message"], "the disk is full", "{ended}");
    assert!(app.asked().waiting.is_empty(), "nobody waits for it");
    let gone = other.call("session.send", to_s1(json!({}))).await;
    assert_eq!(gone["error"]["data"]["code"], "not_open", "{gone}");
}

#[tokio::test]
async fn a_session_that_ends_in_order_is_not_called_a_crash() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    far.tell("state", json!({"activity": {"phase": "ended"}}))
        .await;
    let state = other.hears().await.expect("it is told");
    assert_eq!(state["method"], "session.state");
    drop(far);
    let ended = other.hears().await.expect("it is told");
    let how = json!({"handle": "s1", "how": "ended"});
    assert_eq!(ended["params"], how);
}

#[tokio::test]
async fn a_host_hears_that_the_app_leaves() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    let close = other.ask("sessions.close", json!({"handle": "s1"})).await;
    let leave = far.hears("leave").await;
    far.answer(&leave, json!({})).await;
    let closed = other.hears().await.expect("an answer");
    assert_eq!(
        (&closed["id"], &closed["result"]),
        (&json!(close), &json!({}))
    );
    assert_eq!(far.next().await, None, "the connection ends");

    let mut far = hosted(&app).await;
    other.say(&json!({"jsonrpc": "2.0", "method": "bye"})).await;
    other.input.shutdown().await.expect("shut");
    let leave = far.hears("leave").await;
    far.answer(&leave, json!({})).await;
    assert_eq!(far.next().await, None, "the connection ends");
}

/// Listen as the host of the stored session, and take the next connection to it.
async fn next_host(listener: std::os::unix::net::UnixListener) -> Far {
    listener.set_nonblocking(true).expect("set");
    let listener = tokio::net::UnixListener::from_std(listener).expect("a listener");
    let (stream, _) = listener.accept().await.expect("somebody connects");
    Far::greeted(stream, STORED).await
}

#[test]
fn a_message_goes_to_the_session_that_took_the_place_of_another() {
    at_home(
        "rpc::tests::passing::a_message_goes_to_the_session_that_took_the_place_of_another",
        |root| async move {
            let (_file, listener) = posing(&root, std::process::id());
            let app = app(&root);
            let mut other = Other::greeting(&app).await;
            let mut far = hosted(&app).await;
            let next = tokio::spawn(next_host(listener));

            let placed = other.ask("session.place", to_s1(json!({}))).await;
            let place = far.hears("place").await;
            far.answer(&place, json!({"moved": {"session_id": STORED}}))
                .await;
            let mut next = next.await.expect("it is reached");
            let place = next.hears("place").await;
            assert_eq!(place["params"]["from"], "first", "{place}");
            next.answer(&place, json!({})).await;

            let moved = other.hears().await.expect("it is told");
            assert_eq!(moved["method"], "sessions.moved", "{moved}");
            assert_eq!(moved["params"]["id"], STORED, "{moved}");
            let answer = other.hears().await.expect("an answer");
            assert_eq!(answer["id"], placed, "{answer}");
            // Nobody shows the old one any more, so it is left, and asks in vain.
            far.hears("leave").await;
            far.ask(5, "ui.ask", json!({})).await;
            let refused = far.next().await.expect("an answer");
            assert_eq!(refused["error"]["code"], INVALID_REQUEST, "{refused}");

            other
                .ask("session.send", to_s1(json!({"text": "hi"})))
                .await;
            next.hears("send").await;
        },
    );
}

#[test]
fn a_session_goes_on_as_the_one_its_host_names() {
    at_home(
        "rpc::tests::passing::a_session_goes_on_as_the_one_its_host_names",
        |root| async move {
            let (_file, listener) = posing(&root, std::process::id());
            let app = app(&root);
            let mut other = Other::greeting(&app).await;
            let mut far = hosted(&app).await;
            let next = tokio::spawn(next_host(listener));

            far.ask(4, "ui.switch", json!({"type": "stored", "id": STORED}))
                .await;
            let answer = far.next().await.expect("an answer");
            assert_eq!(answer["result"]["id"], STORED, "{answer}");
            let moved = other.hears().await.expect("it is told");
            assert_eq!(moved["method"], "sessions.moved", "{moved}");

            // The one after it has no host, so there is nothing to go on as.
            let mut next = next.await.expect("it is reached");
            next.ask(1, "ui.switch", json!({"type": "stored", "id": "gone"}))
                .await;
            let ended = other.hears().await.expect("it is told");
            assert_eq!(ended["method"], "sessions.ended", "{ended}");
            assert!(ended["params"]["problem"]["hint"].is_string(), "{ended}");
        },
    );
}

/// The app starts one beside the session by itself, and says why when it cannot.
#[tokio::test]
async fn a_session_that_a_command_starts_beside_its_own_is_not_the_pages_to_open() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    let aside = json!({"type": "aside", "task": "fix it",
        "session": {"cwd": root.path().join("nowhere"), "only_command": "mcp-jira"}});
    far.ask(4, "ui.switch", aside).await;
    let answer = far.next().await.expect("an answer");
    assert_eq!(answer["id"], 4, "{answer}");
    assert!(answer["error"]["message"].is_string(), "{answer}");
    // The next thing that the page hears is about something else.
    far.ask(5, "ui.ask", json!({"question": "Which?"})).await;
    let heard = other.hears().await.expect("it is asked");
    assert_eq!(heard["method"], "session.ui.ask", "{heard}");
}

#[tokio::test]
async fn a_host_hears_whether_the_owner_is_there() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::greeting(&app).await;
    let detaches = Stance {
        on_lost: Some(OnLost::Detach),
        ..Stance::of(Shown::Surface)
    };
    let mut far = hosted_as(&app, detaches).await;
    // What the app said when it opened the session is told before anything else.
    let heard = far.hears("present").await;
    assert_eq!(heard["params"]["as"], "surface", "{heard}");
    assert_eq!(heard["params"]["on_lost"], "detach", "{heard}");
    far.answer(&heard, json!({})).await;

    let away = json!({"handle": "s1", "as": "preview", "in_view": false});
    let asked = other.ask("sessions.present", away).await;
    let heard = far.hears("present").await;
    let expected = json!({"as": "preview", "in_view": false, "on_lost": "detach"});
    assert_eq!(heard["params"], expected);
    far.answer(&heard, json!({})).await;
    let answer = other.hears().await.expect("an answer");
    assert_eq!(
        (&answer["id"], &answer["result"]),
        (&json!(asked), &json!({}))
    );

    let past = other.call("session.present", to_s1(json!({}))).await;
    assert_eq!(past["error"]["code"], UNKNOWN_METHOD, "{past}");
}

#[test]
fn the_session_that_took_the_place_of_another_hears_it_too() {
    at_home(
        "rpc::tests::passing::the_session_that_took_the_place_of_another_hears_it_too",
        |root| async move {
            let (_file, listener) = posing(&root, std::process::id());
            let app = app(&root);
            let mut other = Other::greeting(&app).await;
            let mut far = hosted(&app).await;
            let elsewhere = json!({"handle": "s1", "as": "surface", "in_view": false});
            other.ask("sessions.present", elsewhere).await;
            let heard = far.hears("present").await;
            far.answer(&heard, json!({})).await;
            other.hears().await.expect("an answer");

            let next = tokio::spawn(next_host(listener));
            far.ask(4, "ui.switch", json!({"type": "stored", "id": STORED}))
                .await;
            let mut next = next.await.expect("it is reached");
            let heard = next.hears("present").await;
            assert_eq!(heard["params"]["in_view"], false, "{heard}");
        },
    );
}

/// `servo web` has an app for each page, and goes on without them.
#[tokio::test]
async fn nothing_goes_on_for_a_page_that_is_gone() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app_at(root.path(), At::Page);
    let mut other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    for method in ["sessions.watch", "workspaces.list"] {
        let answer = other.call(method, json!({})).await;
        assert!(answer["result"].is_object(), "{answer}");
    }
    other.call("sessions.tell", json!({"on": true})).await;
    let home = root.path().join("home/.servo");
    assert!(Teller::is_there(&home));

    drop(other);
    let leave = far.hears("leave").await;
    far.answer(&leave, json!({})).await;
    assert_eq!(far.next().await, None, "the connection ends");
    let kept = Arc::downgrade(&app);
    drop(app);
    let patience = std::time::Instant::now() + SOON;
    while kept.strong_count() > 0 {
        assert!(std::time::Instant::now() < patience, "something goes on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!Teller::is_there(&home));
}

/// Its process can go on for a moment, and the host decides what a lost terminal means.
#[tokio::test]
async fn an_app_that_is_lost_hangs_up_without_a_word() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let other = Other::greeting(&app).await;
    let mut far = hosted(&app).await;
    drop(other);
    assert_eq!(far.next().await, None, "it says nothing");
}

#[tokio::test]
async fn a_session_that_opens_after_the_app_went_is_let_go() {
    let root = tempfile::tempdir().expect("a folder");
    for (at, says) in [(At::Page, true), (At::Process, false)] {
        let app = app_at(root.path(), at);
        let other = Other::greeting(&app).await;
        drop(other);
        app.over.cancelled().await;
        let mut far = hosted(&app).await;
        if says {
            far.hears("leave").await;
        }
        assert_eq!(far.next().await, None, "the connection ends");
        assert!(app.open().links.is_empty());
    }
}
