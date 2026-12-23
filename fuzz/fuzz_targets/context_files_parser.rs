#![no_main]

use libfuzzer_sys::fuzz_target;
use servo_agent_plugin_context_files::fuzz_api::{parse_rule, render_excerpt};

fuzz_target!(|data: &[u8]| {
    let copilot = data.first().is_some_and(|byte| byte % 2 == 0);
    let first = parse_rule(data, copilot);
    let second = parse_rule(data, copilot);
    assert_eq!(first, second);
    let excerpt = render_excerpt(data);
    assert_eq!(excerpt, render_excerpt(data));
});
