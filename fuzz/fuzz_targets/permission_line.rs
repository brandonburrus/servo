#![no_main]

use std::path::Path;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use servo_agent_core::fuzz_api::LineCheck;

// It only has to come back. Whether it is right is held to a real bash by a test in
// core, whose lines are made to be harmless: these are not, and must never be run.
fuzz_target!(|data: &[u8]| {
    static CHECKS: OnceLock<[LineCheck; 2]> = OnceLock::new();
    let checks = CHECKS.get_or_init(|| {
        let commands = ["git push", "npm*", "rm"].map(str::to_owned);
        // Nothing is there, so no line makes it look through the disk.
        let files = ["/nonexistent/**".to_owned()];
        [false, true]
            .map(|manual| LineCheck::new(&commands, &files, manual, Path::new("/nonexistent")))
    });
    let line = String::from_utf8_lossy(data);
    for check in checks {
        let _ = check.runs(&line);
    }
});
