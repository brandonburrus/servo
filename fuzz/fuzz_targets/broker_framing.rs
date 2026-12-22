#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_plugin_sandbox::fuzz_api::frame_request;

fuzz_target!(|data: &[u8]| {
    let Some((&[mode, buffered], data)) = data.split_first_chunk::<2>() else {
        return;
    };
    let (head, body) = if mode % 2 == 0 {
        // A fixed head, so that the chunked parser is reached without the
        // fuzzer having to spell the header.
        ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked", data)
    } else {
        // The head ends where the broker ends it: at the first blank line.
        let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") else {
            return;
        };
        let Ok(head) = std::str::from_utf8(&data[..end]) else {
            return;
        };
        (head, &data[end + 4..])
    };
    let Some((forwarded, complete)) = frame_request(head, body, usize::from(buffered)) else {
        return;
    };
    // Only what the client sent is forwarded, in order and unchanged, however
    // the bytes arrived.
    assert!(body.starts_with(&forwarded));
    let framed = Some((forwarded.clone(), complete));
    assert_eq!(frame_request(head, body, 0), framed);
    // Given only what was forwarded, the upstream ends the body where the
    // broker did.
    if complete {
        assert_eq!(frame_request(head, &forwarded, 0), framed);
    }
});
