#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_plugin_sandbox::fuzz_api::parse_denial;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, data)) = data.split_first() else {
        return;
    };
    let Ok(data) = std::str::from_utf8(data) else {
        return;
    };
    // Fixed openings, so that the fields are reached without the fuzzer having
    // to spell the message.
    let opening = match mode % 3 {
        0 => "",
        1 => "Sandbox: ",
        _ => "Sandbox: touch(1) deny(1) ",
    };
    let message = format!("{opening}{data}");
    let Some((tag, operation, target)) = parse_denial(&message) else {
        return;
    };
    // One refusal and one tag: a file name holding a newline cannot forge
    // another of either.
    let (header, last) = message.split_once('\n').expect("two lines");
    assert_eq!(tag, last);
    assert!(!tag.contains('\n') && !target.contains('\n'));
    assert!(!operation.contains([' ', '\n']));
    assert!(header.starts_with("Sandbox: "));
    assert!(header.ends_with(&format!(") {operation} {target}")));
});
