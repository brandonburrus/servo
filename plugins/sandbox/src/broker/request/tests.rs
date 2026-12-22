use super::{Destination, RequestHead};

fn destination(head: &str) -> Option<Destination> {
    RequestHead::parse(head.as_bytes())?.destination()
}

fn sent_to(
    host: &str,
    port: u16,
    forward_target: &str,
    forwarded_host: Option<&str>,
) -> Destination {
    Destination {
        host: host.to_owned(),
        port,
        forward_target: forward_target.to_owned(),
        forwarded_host: forwarded_host.map(str::to_owned),
    }
}

#[test]
fn an_absolute_target_names_the_destination_and_the_path_to_send_on() {
    let head = RequestHead::parse(
        b"GET http://Example.com:8080/a/b?c=d HTTP/1.1\r\nHost: other.test\r\nAccept: */*",
    )
    .expect("a request head");

    assert_eq!(
        (head.method, head.version, head.is_connect()),
        ("GET", "HTTP/1.1", false)
    );
    assert_eq!(head.headers, ["Host: other.test", "Accept: */*"]);
    assert_eq!(
        head.destination(),
        Some(sent_to(
            "example.com",
            8080,
            "/a/b?c=d",
            Some("example.com:8080")
        ))
    );
}

#[test]
fn a_connect_names_only_the_host_and_port() {
    assert_eq!(
        destination("CONNECT example.com:8443 HTTP/1.1"),
        Some(sent_to("example.com", 8443, "", None))
    );
    assert_eq!(
        destination("connect [::1] HTTP/1.1"),
        Some(sent_to("::1", 443, "", None))
    );
}

#[test]
fn an_origin_target_takes_its_destination_from_the_host_header() {
    assert_eq!(
        destination("GET /a HTTP/1.1\r\nhost:  example.com:81 "),
        Some(sent_to("example.com", 81, "/a", Some("example.com:81")))
    );
    assert_eq!(
        destination("OPTIONS * HTTP/1.1\r\nHost: example.com"),
        Some(sent_to("example.com", 80, "*", Some("example.com")))
    );
}

#[test]
fn an_absolute_target_without_a_path_is_sent_on_in_origin_form() {
    assert_eq!(
        destination("GET HTTP://example.com HTTP/1.1"),
        Some(sent_to("example.com", 80, "/", Some("example.com")))
    );
    assert_eq!(
        destination("GET http://example.com?q HTTP/1.1"),
        Some(sent_to("example.com", 80, "/?q", Some("example.com")))
    );
}

#[test]
fn a_head_that_is_not_a_request_is_refused() {
    for head in [
        &b""[..],
        b"GET /a",
        b"GET /a HTTP/1.1 more",
        b"GET /\0 HTTP/1.1",
        b"GET /a\nX: y HTTP/1.1",
        b"GET /a HTTP/1.1\r\nno colon",
        b"GET /a HTTP/1.1\r\nX: a\nY: b",
        b"GET /a HTTP/1.1\r\n\r\nX: y",
        b"GET /\xff HTTP/1.1",
    ] {
        assert!(
            RequestHead::parse(head).is_none(),
            "{:?}",
            String::from_utf8_lossy(head)
        );
    }
}

#[test]
fn a_target_with_no_destination_is_refused() {
    for head in [
        "GET /a HTTP/1.1",
        "GET /a HTTP/1.1\r\nHost:",
        "GET example.com/a HTTP/1.1\r\nHost: example.com",
        "GET https://example.com/ HTTP/1.1",
        "GET http:///a HTTP/1.1",
        "GET http://exa_mple.com/ HTTP/1.1",
        "CONNECT example.com:0 HTTP/1.1",
        "CONNECT example.com:https HTTP/1.1",
    ] {
        assert_eq!(destination(head), None, "{head:?}");
    }
}
