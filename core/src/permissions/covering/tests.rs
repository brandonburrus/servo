use servo_agent_plugin_sdk::{
    PermissionAccess, PermissionCause, PermissionItem, PermissionMode, PermissionVerdict,
};

use super::*;

fn cause() -> PermissionCause {
    PermissionCause::mode(PermissionMode::Manual, None)
}

fn command(words: &[Option<&str>], suggested: &str) -> PermissionItem {
    let words = words.iter().map(|word| word.map(str::to_owned)).collect();
    PermissionItem::command(words, PermissionVerdict::Ask, cause()).suggesting(suggested)
}

fn covers(item: &PermissionItem, glob: &str) -> bool {
    let found = check_glob(item, glob, &Surroundings::default());
    assert_eq!(found.problem, None, "{glob}");
    found.covers
}

#[test]
fn a_command_glob_covers_what_it_would_allow() {
    let push = command(&[Some("git"), Some("push"), Some("origin")], "git push");
    for glob in ["git push", "git *", "git  push  origin", "g*"] {
        assert!(covers(&push, glob), "{glob}");
    }
    for glob in ["git pull", "git push origin main", "cargo"] {
        assert!(!covers(&push, glob), "{glob}");
    }
    let open = command(&[Some("rm"), None], "rm");
    assert!(covers(&open, "rm"));
    assert!(
        !covers(&open, "rm target"),
        "nobody knows what it will name"
    );
}

#[test]
fn a_short_name_covers_a_path_only_when_it_is_that_file() {
    let words = [Some("./x/cargo"), Some("test")];
    let other = command(&words, "./x/cargo test");
    assert!(!covers(&other, "cargo test"));
    assert!(covers(&other, "./x/cargo test"));
    let itself = command(&words, "cargo test");
    assert!(covers(&itself, "cargo test"));
}

#[test]
fn a_file_glob_is_read_from_the_checkout() {
    let around = Surroundings {
        checkout: "/work/repo".into(),
        ..Surroundings::default()
    };
    let file = PermissionItem::file(
        "/work/repo/config/app.env",
        PermissionAccess::Read,
        PermissionVerdict::Ask,
        cause(),
    );
    for (glob, covers) in [
        ("config/*.env", true),
        ("/work/repo/config/app.env", true),
        ("docs/*.env", false),
    ] {
        assert_eq!(
            check_glob(&file, glob, &around),
            GlobCheck::new(covers),
            "{glob}"
        );
    }
}

#[test]
fn a_glob_that_no_answer_takes_says_why() {
    let push = command(&[Some("git"), Some("push")], "git push");
    for glob in ["", "  ", "git\npush"] {
        let found = check_glob(&push, glob, &Surroundings::default());
        assert!(!found.covers && found.problem.is_some(), "{glob:?}");
    }
}
