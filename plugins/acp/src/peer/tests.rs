use serde_json::json;

use super::*;

async fn read_all(text: &[u8]) -> (Vec<Said>, Option<String>) {
    let mut listener = Listener::new(text);
    let mut said = Vec::new();
    loop {
        match listener.next().await {
            Ok(Some(one)) => said.push(one),
            Ok(None) => return (said, None),
            Err(problem) => return (said, Some(problem)),
        }
    }
}

#[tokio::test]
async fn each_kind_of_message_is_told_apart() {
    let text = [
        r#"{"id":"a","method":"m","params":{"x":1}}"#,
        "",
        r#"{"method":"t"}"#,
        r#"{"id":3,"result":null}"#,
        r#"{"id":4,"error":{"code":-5,"message":"no","data":[1]}}"#,
        r#"{"id":5,"error":"odd"}"#,
        r#"{"id":"b","result":1}"#,
        r#"{"id":6,"method":7}"#,
        r#"{}"#,
        "",
    ];
    let (said, problem) = read_all(text.join("\n").as_bytes()).await;
    assert_eq!(problem, None);
    let mut said = said.into_iter();
    let mut next = || said.next().expect("there is one more");
    assert!(matches!(next(), Said::Call { id, method, params }
        if id == "a" && method == "m" && params.get() == r#"{"x":1}"#));
    assert!(
        matches!(next(), Said::Tell { method, params } if method == "t" && params.get() == "{}")
    );
    assert!(matches!(
        next(),
        Said::Reply {
            id: 3,
            result: Ok(_)
        }
    ));
    assert!(matches!(next(), Said::Reply { id: 4, result: Err(error) }
        if error.code == -5 && error.message == "no"));
    assert!(matches!(next(), Said::Reply { id: 5, result: Err(error) }
        if error.code == INVALID_REQUEST));
    assert!(matches!(next(), Said::Malformed { id: None }));
    assert!(matches!(next(), Said::Malformed { id: Some(id) } if id == 6));
    assert!(matches!(next(), Said::Malformed { id: None }));
}

#[tokio::test]
async fn what_is_no_message_ends_the_reading() {
    for (text, why) in [
        (&b"nonsense\n"[..], "not JSON"),
        (b"\xff\n", "not text"),
        (b"{\"method\":\"t\"}", "ends within a line"),
        (b"{\"method\":\"piece\",\"params\":{}}\n", "missing"),
    ] {
        let problem = read_all(text).await.1.expect("it cannot be read");
        assert!(problem.contains(why), "{problem}");
    }
}

#[tokio::test]
async fn a_long_message_goes_and_comes_in_pieces() {
    let peer = Peer::servo();
    let long = "é".repeat(PIECE_SIZE);
    peer.tell("t", &json!({"long": long}));
    peer.close();
    // Nothing is said after the end.
    peer.tell("late", &json!({}));
    let mut wrote = Vec::new();
    peer.write_to(&mut wrote).await.expect("it is written");
    assert!(wrote.split(|byte| *byte == b'\n').count() > 2);
    let (said, problem) = read_all(&wrote).await;
    assert_eq!(problem, None);
    assert_eq!(said.len(), 1);
    assert!(matches!(&said[0], Said::Tell { method, params }
        if method == "t" && params.get().contains(&long)));
}

#[tokio::test]
async fn nobody_waits_for_a_side_that_is_gone() {
    let peer = Peer::editor();
    let lost = peer.clone();
    let nothing = json!({});
    let (answer, ()) = tokio::join!(peer.call("m", &nothing), async move { lost.lost() });
    assert!(answer.is_err());
    assert_eq!(
        peer.call_then("m", &json!({}), |_| panic!("no answer comes")),
        0
    );
}

#[tokio::test]
async fn an_answer_goes_to_its_call_once() {
    let peer = Peer::editor();
    let (heard, mut told) = tokio::sync::mpsc::unbounded_channel();
    let id = peer.call_then("m", &json!({}), move |answer| {
        heard
            .send(answer.expect("a result").get().to_owned())
            .expect("it is open");
    });
    let answer = || Ok(RawValue::from_string("7".to_owned()).expect("JSON"));
    peer.heard(id, answer());
    peer.heard(id, answer());
    assert_eq!(told.recv().await.as_deref(), Some("7"));
    assert_eq!(told.recv().await, None);
    let id = peer.call_then("m", &json!({}), |_| panic!("it was forgotten"));
    assert!(peer.forget(id));
    assert!(!peer.forget(id));
}
