use std::path::PathBuf;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::rpc::{ListSessions, StartSession, Which};
use tokio::io::Lines;

use super::*;
use crate::far::tests::There;

/// The terminal's end of the pipe of an open session.
struct Terminal {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    output: tokio::io::WriteHalf<DuplexStream>,
}

impl Terminal {
    async fn says(&mut self, said: Value) {
        let line = format!("{said}\n");
        let written = self.output.write_all(line.as_bytes()).await;
        written.expect("written");
    }

    async fn calls(&mut self, id: u64, method: &str, params: Value) {
        self.says(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
    }

    async fn hears(&mut self) -> Option<Value> {
        let line = self.lines.next_line().await.ok().flatten()?;
        Some(serde_json::from_str(&line).expect("JSON"))
    }
}

fn a_new_one() -> OpenSession {
    OpenSession::new(Which::New(StartSession::new(PathBuf::from("/app"))))
}

/// Open a session as `s1`.
async fn opened(link: &Link, mini: &mut There) -> Terminal {
    let asked = a_new_one();
    let answers = async {
        let asked = mini.hears("sessions.open").await;
        let opened = json!({"opened": {"handle": "s1", "id": "first"}});
        mini.answers(&asked, opened).await;
    };
    let (came, ()) = tokio::join!(link.open(&asked), answers);
    let Ok(Came::Opened { opened, stream }) = came else {
        panic!("it was not opened");
    };
    assert_eq!(opened.id.as_str(), "first");
    let (lines, output) = tokio::io::split(stream);
    Terminal {
        lines: BufReader::new(lines).lines(),
        output,
    }
}

#[tokio::test]
async fn what_a_shell_prints_first_is_no_message() {
    for noise in ["", "Welcome to mini!\n\nLast login: today\n", "no line end"] {
        let (link, mut mini) = There::greeted(noise).await;
        let list = ListSessions::default();
        let answers = async {
            let asked = mini.hears("sessions.list").await;
            mini.answers(&asked, json!({"sessions": [], "more": false}))
                .await;
        };
        let (listed, ()) = tokio::join!(link.call(&list), answers);
        assert!(listed.is_ok(), "{noise:?}");
    }
    // A shell that never stops is given up on.
    let (from, mut into) = tokio::io::duplex(1 << 20);
    let endless = "chatter\n".repeat(NOISE_MOST / 4);
    into.write_all(endless.as_bytes()).await.expect("written");
    let greeted = Link::greet("mini", from, tokio::io::sink()).await;
    assert!(greeted.is_none());
}

#[tokio::test]
async fn a_session_is_heard_as_its_own_host_would_be() {
    let (link, mut mini) = There::greeted("").await;
    let mut terminal = opened(&link, &mut mini).await;

    // The greeting never leaves this machine.
    terminal.calls(1, "hello", json!({})).await;
    let hello = terminal.hears().await.expect("an answer");
    assert_eq!(hello["result"]["session_id"], "first");
    assert_eq!(hello["result"]["version"], "1.2.3");

    terminal.calls(2, "send", json!({"text": "hi"})).await;
    let sent = mini.hears("session.send").await;
    let params = json!({"handle": "s1", "params": {"text": "hi"}});
    assert_eq!(sent["params"], params);
    mini.answers(&sent, json!({"outcome": "started"})).await;
    let answer = terminal.hears().await.expect("an answer");
    assert_eq!(answer["id"], 2);
    assert_eq!(answer["result"], json!({"outcome": "started"}));

    let print = json!({"handle": "s1", "params": {"text": "done"}});
    mini.tells("session.ui.print", print).await;
    let told = terminal.hears().await.expect("it is told");
    assert_eq!(told["method"], "ui.print");
    assert_eq!(told["params"], json!({"text": "done"}));

    let ask = json!({"handle": "s1", "params": {"question": "sure?"}});
    mini.asks(7, "session.ui.ask", ask).await;
    let asked = terminal.hears().await.expect("it is asked");
    assert_eq!(asked["method"], "ui.ask");
    terminal
        .says(json!({"jsonrpc": "2.0", "id": 7, "result": "yes"}))
        .await;
    let answer = mini.next().await.expect("an answer");
    assert_eq!(
        (&answer["id"], &answer["result"]),
        (&json!(7), &json!("yes"))
    );

    // What is about no open session is refused, and the rest goes on.
    let ask = json!({"handle": "s9", "params": {}});
    mini.asks(8, "session.ui.ask", ask).await;
    let refused = mini.next().await.expect("an answer");
    assert_eq!(refused["error"]["code"], INVALID_REQUEST);
}

#[tokio::test]
async fn being_shown_leaving_and_stopping_are_calls_of_their_own() {
    let (link, mut mini) = There::greeted("").await;
    let mut terminal = opened(&link, &mut mini).await;
    let env = json!({"as": "surface", "in_view": true, "env": {"DISPLAY": ":7"}});
    terminal.calls(1, "present", env).await;
    let shown = mini.hears("sessions.present").await;
    let params = json!({"handle": "s1", "as": "surface", "in_view": true});
    assert_eq!(
        shown["params"], params,
        "nothing of the environment goes there"
    );
    terminal.calls(2, "stop", json!({})).await;
    let stopped = mini.hears("sessions.stop").await;
    assert_eq!(stopped["params"]["id"], "first");
    terminal.calls(3, "leave", json!({})).await;
    let left = mini.hears("sessions.close").await;
    assert_eq!(left["params"]["handle"], "s1");
    mini.answers(&left, json!({})).await;
    assert_eq!(terminal.hears().await.expect("an answer")["id"], 3);
}

#[tokio::test]
async fn a_terminal_that_hangs_up_leaves_the_session() {
    let (link, mut mini) = There::greeted("").await;
    drop(opened(&link, &mut mini).await);
    let left = mini.hears("sessions.close").await;
    assert_eq!(left["params"]["handle"], "s1");
}

#[tokio::test]
async fn a_move_is_told_as_a_switch_unless_the_terminal_asked_for_it() {
    let (link, mut mini) = There::greeted("").await;
    let mut terminal = opened(&link, &mut mini).await;
    let moved = json!({"handle": "s1", "id": "second", "cwd": "/tree"});

    terminal.calls(1, "place", json!({})).await;
    let place = mini.hears("session.place").await;
    mini.tells("sessions.moved", moved.clone()).await;
    mini.answers(&place, json!({"moved": {"session_id": "second"}}))
        .await;
    let answer = terminal.hears().await.expect("an answer");
    assert_eq!(
        answer["id"], 1,
        "the answer says it, and nothing before: {answer}"
    );

    mini.tells("sessions.moved", moved).await;
    let switch = terminal.hears().await.expect("it is told");
    assert_eq!(switch["method"], SwitchTo::METHOD);
    assert!(switch["params"].to_string().contains("second"), "{switch}");
    // The answer is to nobody there.
    let id = switch["id"].clone();
    terminal
        .says(json!({"jsonrpc": "2.0", "id": id, "result": {}}))
        .await;
    terminal.calls(2, "state", json!({})).await;
    mini.hears("session.state").await;
}

#[tokio::test]
async fn a_session_that_ends_and_a_connection_that_is_lost_hang_up() {
    let (link, mut mini) = There::greeted("").await;
    let mut terminal = opened(&link, &mut mini).await;
    mini.tells("sessions.ended", json!({"handle": "s1", "how": "ended"}))
        .await;
    assert_eq!(terminal.hears().await, None);
    assert!(!link.is_lost());

    let mut terminal = opened(&link, &mut mini).await;
    let list = ListSessions::default();
    let goes = async {
        mini.hears("sessions.list").await;
        drop(mini);
    };
    let (listed, ()) = tokio::join!(link.call(&list), goes);
    let lost = "the connection to mini was lost";
    assert_eq!(listed.expect_err("it is lost").to_string(), lost);
    assert_eq!(terminal.hears().await, None);
    assert!(link.is_lost());
    let refused = link.call(&list).await.expect_err("it stays lost");
    assert_eq!(refused.to_string(), lost);
}

#[tokio::test]
async fn whoever_leaves_says_goodbye_and_ends_its_input() {
    let (link, mut mini) = There::greeted("").await;
    link.says_goodbye();
    mini.hears("bye").await;
    assert_eq!(mini.next().await, None);
}

#[tokio::test]
async fn what_opening_needs_is_passed_on() {
    let (link, mut mini) = There::greeted("").await;
    let asked = a_new_one();
    let answers = async {
        let asked = mini.hears("sessions.open").await;
        mini.answers(&asked, json!({"needs": {"kind": "provider"}}))
            .await;
        let asked = mini.hears("sessions.open").await;
        let error = json!({"code": INVALID_REQUEST, "message": "there is no such folder"});
        let refusal = json!({"jsonrpc": "2.0", "id": asked["id"], "error": error});
        mini.prints(&format!("{refusal}\n")).await;
    };
    let asks = async { (link.open(&asked).await, link.open(&asked).await) };
    let ((needs, refused), ()) = tokio::join!(asks, answers);
    assert!(matches!(needs, Ok(Came::Needs(Need::Provider))));
    let Err(refused) = refused else {
        panic!("it was opened");
    };
    assert!(refused.to_string().contains("no such folder"), "{refused}");
}

#[tokio::test]
async fn what_the_terminal_says_otherwise_is_passed_on_or_refused() {
    let (link, mut mini) = There::greeted("").await;
    let mut terminal = opened(&link, &mut mini).await;
    let told = json!({"jsonrpc": "2.0", "method": "typed", "params": {"at": 1}});
    terminal.says(told).await;
    let passed = mini.hears("session.typed").await;
    assert_eq!(
        passed["params"],
        json!({"handle": "s1", "params": {"at": 1}})
    );

    // Without an ID there is nobody to answer.
    terminal.says(json!({"jsonrpc": "2.0"})).await;
    terminal.says(json!({"jsonrpc": "2.0", "id": 7})).await;
    let refused = terminal.hears().await.expect("an answer");
    assert_eq!(refused["id"], 7);
    assert_eq!(refused["error"]["code"], INVALID_REQUEST);
}

#[tokio::test]
async fn an_answer_that_makes_no_sense_is_an_error() {
    let (link, mut mini) = There::greeted("").await;
    let asked = a_new_one();
    let answers = async {
        let asked = mini.hears("sessions.open").await;
        mini.answers(&asked, json!({"opened": 3})).await;
        let asked = mini.hears("sessions.list").await;
        mini.answers(&asked, json!([])).await;
    };
    let asks = async {
        let opened = link.open(&asked).await;
        (
            opened.err(),
            link.call(&ListSessions::default()).await.err(),
        )
    };
    let ((opened, listed), ()) = tokio::join!(asks, answers);
    for (error, method) in [(opened, "sessions.open"), (listed, "sessions.list")] {
        let error = error.expect("it is an error").to_string();
        let problem = format!("the answer to {method} could not be read");
        assert!(error.contains(&problem), "{error}");
    }
}

/// Another build can write the fields of a message in another order.
#[test]
fn a_message_is_known_by_what_it_has_and_not_by_how_it_begins() {
    for (line, starts) in [
        (r#"{"jsonrpc":"2.0","id":1,"result":{}}"#, Some(0)),
        (r#"{"id":1,"result":{"a":{}},"jsonrpc":"2.0"}"#, Some(0)),
        (r#"no line end {"id":1,"jsonrpc":"2.0"}"#, Some(12)),
        (r#"{odd} {"id":1,"jsonrpc":"2.0"}"#, Some(6)),
        (r#"{"id":1}"#, None),
        (r#"we speak "jsonrpc" here {}"#, None),
    ] {
        assert_eq!(message_in(line.as_bytes()), starts, "{line}");
    }
}
