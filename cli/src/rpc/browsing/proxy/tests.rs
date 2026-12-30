use super::*;

fn lines(all: &str) -> Vec<Vec<u8>> {
    all.lines().map(|line| line.as_bytes().to_vec()).collect()
}

fn passed(all: &str) -> Option<(String, String)> {
    let lines = lines(all);
    let request = Request::read(&lines)?;
    let passed = String::from_utf8(request.passed_on()).expect("text");
    Some((request.site(), passed))
}

#[test]
fn a_request_goes_on_without_what_is_for_the_proxy() {
    let asked = "GET http://localhost:5173/a//b?c=http://d HTTP/1.1\nHost: other\n\
                 Proxy-Authorization: Basic x\nProxy-Connection: keep-alive\nAccept: */*";
    let (site, passed) = passed(asked).expect("a request");
    assert_eq!(site, "localhost:5173");
    assert_eq!(
        passed,
        "GET /a//b?c=http://d HTTP/1.1\r\nHost: localhost:5173\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
}

#[test]
fn what_is_left_out_of_an_address_is_as_usual() {
    let site = |it: &str| passed(it).map(|(site, _)| site);
    assert_eq!(
        site("CONNECT a.example HTTP/1.1").as_deref(),
        Some("a.example:443")
    );
    assert_eq!(site("CONNECT [::1]:9 HTTP/1.1").as_deref(), Some("[::1]:9"));
    let (site, passed) = passed("GET http://a.example?q HTTP/1.1").expect("a request");
    assert_eq!(site, "a.example:80");
    assert!(
        passed.starts_with("GET /?q HTTP/1.1\r\nHost: a.example\r\n"),
        "{passed}"
    );
}

#[test]
fn what_is_no_request_to_a_proxy_is_not_read() {
    for asked in [
        "GET / HTTP/1.1",
        "GET https://a.example/ HTTP/1.1",
        "GET http://a.example/ HTTP/1.0",
        "GET http://a.example/ HTTP/1.1 more",
        "GET http://user@a.example/ HTTP/1.1",
        "GET http:///path HTTP/1.1",
        "CONNECT *.example:443 HTTP/1.1",
        "CONNECT a.example:0 HTTP/1.1",
        "GET",
    ] {
        assert_eq!(passed(asked), None, "{asked}");
    }
}

#[test]
fn an_answer_says_that_the_connection_ends() {
    let said = answered(&lines(
        "HTTP/1.1 200 OK\nconnection: keep-alive\nKeep-Alive: 5\nA: b",
    ));
    assert_eq!(
        said,
        b"HTTP/1.1 200 OK\r\nA: b\r\nConnection: close\r\n\r\n"
    );
}
