#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_core::fuzz_api::shell_sentinel;

fuzz_target!(|data: &[u8]| {
    let rendered = shell_sentinel(data);
    assert!(rendered.starts_with("<shell command=\""));
    assert!(rendered.ends_with("\n</shell>"));
    let lower = rendered.to_ascii_lowercase();
    assert_eq!(lower.matches("<shell").count(), 1);
    assert_eq!(lower.matches("</shell").count(), 1);
});
