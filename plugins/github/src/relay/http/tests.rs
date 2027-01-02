use super::*;

async fn got(sent: &str) -> Result<Request, Unreadable> {
    read(&mut sent.as_bytes()).await
}

#[tokio::test]
async fn a_request_is_read_with_its_body() {
    let sent = "POST /graphql HTTP/1.1\r\nHost: api.github.com\r\nAccept: a\r\n\
                Content-Length: 5\r\n\r\nhello";
    let request = got(sent).await.expect("a request");
    assert_eq!(request.method, Method::POST);
    assert_eq!(
        (request.target.as_str(), request.host.as_str()),
        ("/graphql", "api.github.com")
    );
    assert_eq!(request.headers["accept"], "a");
    assert_eq!(request.body, b"hello");

    let sent = "PUT /a HTTP/1.1\r\nhost: b\r\ntransfer-encoding: chunked\r\n\r\n\
                3\r\nabc\r\nA\r\n0123456789\r\n0\r\n\r\n";
    assert_eq!(got(sent).await.expect("a request").body, b"abc0123456789");

    // In small pieces too.
    let (mut here, there) = tokio::io::duplex(3);
    let (request, ()) = tokio::join!(read(&mut here), async move {
        let mut there = there;
        there.write_all(sent.as_bytes()).await.expect("sent");
    });
    assert_eq!(request.expect("a request").body, b"abc0123456789");
}

#[tokio::test]
async fn what_two_readers_could_take_for_two_things_is_refused() {
    let long = format!("GET /{} HTTP/1.1\r\n", "a".repeat(2 * HEAD_MAX));
    for sent in [
        "",
        "GET /\r\n\r\n",
        "GET / HTTP/1.0\r\nhost: a\r\n\r\n",
        "GET /  HTTP/1.1\r\nhost: a\r\n\r\n",
        "GET / HTTP/1.1\r\n\r\n",
        "GET / HTTP/1.1\r\nhost: a\r\nhost: b\r\n\r\n",
        "GET / HTTP/1.1\r\nhost : a\r\n\r\n",
        "GET / HTTP/1.1\r\nhost: a\r\n b: c\r\n\r\n",
        "GET / HTTP/1.1\r\nhost: a\r\ncontent-length: 1\r\ncontent-length: 2\r\n\r\nab",
        "GET / HTTP/1.1\r\nhost: a\r\ncontent-length: 1\r\ntransfer-encoding: chunked\r\n\r\n0\r\n\r\n",
        "GET / HTTP/1.1\r\nhost: a\r\ntransfer-encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
        "GET / HTTP/1.1\r\nhost: a\r\ncontent-length: 99999999999\r\n\r\n",
        "GET / HTTP/1.1\r\nhost: a\r\ncontent-length: 3\r\n\r\nab",
        "GET / HTTP/1.1\r\nhost: a\r\ntransfer-encoding: chunked\r\n\r\n2\r\nabc\r\n0\r\n\r\n",
        &long,
    ] {
        assert!(got(sent).await.is_err(), "{sent:.80}");
    }
}
