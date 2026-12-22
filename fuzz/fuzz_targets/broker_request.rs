#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_plugin_sandbox::fuzz_api::parse_request;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, data)) = data.split_first() else {
        return;
    };
    // Fixed openings, so that the target parsers are reached without the fuzzer
    // having to spell a request line.
    let opening: &[u8] = match mode % 4 {
        0 => b"",
        1 => b"GET http://",
        2 => b"CONNECT ",
        _ => b"GET / HTTP/1.1\r\nHost: ",
    };
    let head = [opening, data].concat();
    let Some(request) = parse_request(&head) else {
        return;
    };
    assert!(!request.host.is_empty() && request.port != 0);
    // Nothing the client sent can add a word or a line to what is written
    // upstream.
    for part in [
        &request.method,
        &request.version,
        &request.forward_target,
        request.forwarded_host.as_ref().unwrap_or(&request.host),
    ] {
        assert!(!part.contains(|c: char| c.is_whitespace() || c == '\0'));
    }
    if request.connect {
        assert!(request.forward_target.is_empty() && request.forwarded_host.is_none());
        return;
    }
    let host = request
        .forwarded_host
        .as_deref()
        .expect("a Host to send on");
    if request.forward_target == "*" {
        return;
    }
    assert!(request.forward_target.starts_with('/'));
    // What is sent upstream reads back as the destination that was checked.
    let again = format!(
        "{} http://{host}{} {}",
        request.method, request.forward_target, request.version
    );
    let again = parse_request(again.as_bytes()).expect("the forwarded request parses");
    assert_eq!(
        (again.host, again.port, again.forward_target),
        (request.host, request.port, request.forward_target)
    );
});
