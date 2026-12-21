#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_core::fuzz_api::sse;

fuzz_target!(|data: &[u8]| {
    let (boundary, payload) = sse(data);
    if let Some(end) = boundary {
        assert!(end > 0);
        assert!(end <= data.len());
        let (again, _) = sse(&data[..end]);
        assert_eq!(again, Some(end));
    }
    if let Some(payload) = payload {
        assert!(!payload.is_empty());
    }
});
