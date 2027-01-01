use servo_agent_plugin_sdk::PastText;

use super::*;
use crate::testing::{ran, typed};

#[test]
fn only_plain_words_make_a_hook() {
    let hook = hook_of("npm run  fmt").unwrap();
    let args = vec!["run".to_owned(), "fmt".to_owned()];
    assert_eq!(hook, CommandHook::new("turn_end", "npm", args));
    assert_eq!(hook_of("/usr/bin/fmt").unwrap().command, "/usr/bin/fmt");
    for bad in ["task fmt && x", "fmt *.rs", "fmt 'a b'", "fmt $X", "fmt\nx"] {
        assert!(hook_of(bad).unwrap_err().contains("plain words"), "{bad}");
    }
    for bad in ["", "bin/fmt", "./fmt", "CI=1 fmt", "-x"] {
        assert!(hook_of(bad).unwrap_err().contains("whole path"), "{bad}");
    }
    assert!(hook_of(&"x".repeat(LONGEST + 1)).is_err());
}

#[test]
fn a_command_that_ran_and_stays_in_the_project_can_be_picked() {
    let lines = [
        "task fmt",
        "cargo fmt",
        "sudo task fmt",
        "git push",
        "npx prettier",
        "cat a.md",
        "eslint --no-verify",
        "cargo fmt; ls",
        "mcp-jira x",
        "task fmt",
    ];
    let mut parts = vec![typed(1, "always format")];
    let ran_all = lines.iter().zip(2..);
    parts.extend(ran_all.map(|(line, n)| ran(n, line, true)));
    parts.push(ran(20, "task docs", false));
    let text = |parts| Text::new(PastText::new(parts, 20), u64::MAX, 0);
    assert_eq!(candidates(&text(parts)), ["task fmt", "cargo fmt"]);
    let many = (1..99).map(|n| ran(n, &format!("task {n:0>100}"), true));
    let most = candidates(&text(many.collect()));
    assert_eq!(most.len(), ROOM / 105);
    assert!(most[0].ends_with("98"), "the latest come first");
}
