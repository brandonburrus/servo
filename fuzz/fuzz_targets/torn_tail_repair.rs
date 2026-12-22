#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_core::fuzz_api::torn_tail;

fuzz_target!(|data: &[u8]| {
    if let Ok((events, dropped)) = torn_tail(data) {
        assert!(dropped <= data.len() as u64);
        let newlines = data.iter().filter(|byte| **byte == b'\n').count();
        assert!(events <= newlines);
    }
});
