#![no_main]

use std::fs;

use libfuzzer_sys::fuzz_target;
use servo_agent_core::fuzz_api::{package, package_source};

/// The files of an Agent Plugin that Servo reads before anyone approved it.
const FILES: [&str; 10] = [
    "plugin.json",
    "mcp.json",
    ".claude-plugin/plugin.json",
    ".mcp.json",
    "skills/a/SKILL.md",
    "commands/b/c.md",
    "agents/d.md",
    "package.json",
    ".github/plugin/plugin.json",
    "com.github.copilot/agents/e.md",
];

// The input is a run of files: which one, its length in two bytes, and its text.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        package_source(text);
    }
    let root = tempfile::tempdir().expect("a temporary folder");
    let mut rest = data;
    while let [which, high, low, more @ ..] = rest {
        let length = usize::from(u16::from_be_bytes([*high, *low])).min(more.len());
        let (text, after) = more.split_at(length);
        let path = root.path().join(FILES[usize::from(*which) % FILES.len()]);
        fs::create_dir_all(path.parent().expect("it is below the root")).expect("a folder");
        fs::write(path, text).expect("a file");
        rest = after;
    }
    package(root.path());
});
