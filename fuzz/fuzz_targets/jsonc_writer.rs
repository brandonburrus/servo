#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_core::fuzz_api::{jsonc_edit, jsonc_parse};

fuzz_target!(|data: &[u8]| {
    let _ = jsonc_parse(data);
    if let Ok(updated) = jsonc_edit(data) {
        let parsed = jsonc_parse(updated.as_bytes());
        assert!(parsed.is_ok(), "an edit produced invalid JSONC: {parsed:?}");
    }
});
