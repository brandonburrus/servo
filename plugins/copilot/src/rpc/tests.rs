use super::*;

#[tokio::test]
async fn a_message_is_read_as_it_was_framed_whatever_other_headers_say() {
    let mut bytes = framed(&json!({ "a": "é" }));
    bytes.extend(b"Content-Type: x\r\ncontent-length: 2\r\n\r\n{}");
    let mut input = bytes.as_slice();
    let first = read_message(&mut input).await.expect("reads");
    assert_eq!(first, Some(json!({ "a": "é" })));
    assert_eq!(
        read_message(&mut input).await.expect("reads"),
        Some(json!({}))
    );
    assert_eq!(read_message(&mut input).await.expect("reads"), None);
}

#[tokio::test]
async fn a_broken_stream_is_an_error_and_not_a_large_buffer() {
    for broken in [
        "Content-Length: 99999999999\r\n\r\n".to_owned(),
        "\r\n".to_owned(),
        "Content-Length: 1\r\n\r\n{".to_owned(),
        "x".repeat(9000),
    ] {
        assert!(read_message(&mut broken.as_bytes()).await.is_err());
    }
}

#[tokio::test]
async fn a_call_is_answered_refused_or_told_that_the_program_is_gone() {
    let (ours, theirs) = tokio::io::duplex(4096);
    let (input, output) = tokio::io::split(ours);
    let connection = Connection::new(input, output);
    let server = tokio::spawn(async move {
        let (input, mut output) = tokio::io::split(theirs);
        let mut input = BufReader::new(input);
        let asked = read_message(&mut input)
            .await
            .expect("reads")
            .expect("a call");
        let refusal = json!({ "id": asked["id"], "error": {
            "code": 1, "message": "Request x failed with message: no" } });
        output.write_all(&framed(&refusal)).await.expect("writes");
        // A call from the runtime is refused rather than left open.
        let own = json!({ "id": 7, "method": "permission.request", "params": {} });
        output.write_all(&framed(&own)).await.expect("writes");
        let answer = read_message(&mut input)
            .await
            .expect("reads")
            .expect("an answer");
        assert_eq!(
            (&answer["id"], &answer["error"]["code"]),
            (&json!(7), &json!(NOT_FOUND))
        );
        read_message(&mut input)
            .await
            .expect("reads")
            .expect("a call");
    });
    let refused = connection.call("x", json!({})).await;
    assert_eq!(refused, Err(Error::Other("copilot refused: no".to_owned())));
    let left = connection.call("y", json!({})).await;
    assert!(matches!(left, Err(Error::Connect(_))), "{left:?}");
    server.await.expect("no panic");
    assert!(connection.is_closed());
    assert!(connection.call("z", json!({})).await.is_err());
    assert!(connection.listen("s").recv().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_call_that_is_never_answered_ends() {
    let (ours, _theirs) = tokio::io::duplex(4096);
    let (input, output) = tokio::io::split(ours);
    let connection = Connection::new(input, output);
    let answer = connection.call("x", json!({})).await;
    assert!(matches!(answer, Err(Error::Timeout(_))), "{answer:?}");
}
