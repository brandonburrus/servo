use std::path::{Path, PathBuf};
use std::time::Duration;

use servo_agent_sdk::{PermissionMode, SessionId};

use super::{Asking, Automation, GoesTo, Missed, Tell, check_name};
use crate::limits::Limits;

/// A file with these lines more in its settings.
pub(crate) fn file(more: &str) -> String {
    format!(
        "---\ndescription: Read the news\ncwd: ~/news\non:\n  - cron: \"0 9 * * *\"\n{more}---\n\
         Read the news and tell me what matters.\n"
    )
}

fn parse(text: &str) -> Result<Automation, String> {
    Automation::parse("news", text, Some(Path::new("/home/me")))
}

#[test]
fn a_file_with_the_least_has_every_default() {
    let read = parse(&file("")).expect("an automation");
    assert_eq!(read.name, "news");
    assert_eq!(read.cwd, PathBuf::from("/home/me/news"));
    assert_eq!(read.on.len(), 1);
    assert_eq!(read.on_ask, Asking::After(Duration::from_secs(86_400)));
    assert_eq!(read.permissions, None);
    assert_eq!(read.limits, Limits::default());
    assert_eq!((read.missed, read.tell), (Missed::Once, Tell::Problems));
    assert!(!read.worktree);
    assert_eq!(read.task, "Read the news and tell me what matters.");
    assert_eq!(read.written, ["description", "cwd", "on"]);
}

#[test]
fn each_setting_is_read() {
    let read = parse(&file(
        "goes_to: new\nworktree: true\non_ask: refuse\nmodel: anthropic/claude-opus-5-6\n\
         effort: high\nagent: reader\npermissions: manual\nlimits: { cost: 1 }\nmissed: skip\n\
         tell: never\n",
    ))
    .expect("an automation");
    assert!(read.worktree);
    assert_eq!(read.on_ask, Asking::Refuse);
    assert_eq!(read.model.as_deref(), Some("anthropic/claude-opus-5-6"));
    assert_eq!(
        read.effort.map(|effort| effort.to_string()).as_deref(),
        Some("high")
    );
    assert_eq!(read.agent.as_deref(), Some("reader"));
    assert_eq!(read.permissions, Some(PermissionMode::Manual));
    assert_eq!(read.limits.cost_micros, 1_000_000);
    assert_eq!((read.missed, read.tell), (Missed::Skip, Tell::Never));

    let waits = parse(&file("on_ask: wait\ntell: always\nmissed: once\n")).expect("it is one");
    assert_eq!((waits.on_ask, waits.tell), (Asking::Wait, Tell::Always));
}

#[test]
fn a_setting_that_is_wrong_is_named() {
    for (more, expected) in [
        ("colour: red\n", "colour is not a setting"),
        ("worktree: yes please\n", "worktree is"),
        ("on_ask: soon\n", "on_ask is soon"),
        ("permissions: some\n", "permissions is some"),
        ("missed: never\n", "missed is never"),
        ("tell: sometimes\n", "tell is sometimes"),
        ("goes_to: nowhere\n", "goes_to is nowhere"),
        ("model: \"\"\n", "model must be text"),
        ("agent: [a]\n", "agent must be text"),
        ("limits: { cost: -1 }\n", "limits.cost is -1"),
    ] {
        let error = parse(&file(more)).expect_err(more);
        assert!(error.contains(expected), "{more}: {error}");
    }
}

#[test]
fn where_a_run_goes_is_read() {
    let to = |more: &str| parse(&file(more)).map(|read| read.goes_to);
    assert_eq!(to(""), Ok(GoesTo::New));
    assert_eq!(to("goes_to: new\n"), Ok(GoesTo::New));
    assert_eq!(to("goes_to: continue\nmodel: a/b\n"), Ok(GoesTo::Continue));
    assert_eq!(to("goes_to: dispatch\n"), Ok(GoesTo::Dispatch));
    let session = GoesTo::Session(SessionId::from("sess_1".to_owned()));
    assert_eq!(to("goes_to: continue\nsession: sess_1\n"), Ok(session));
    let auto = parse(&file("permissions: auto\n")).expect("it is one");
    assert_eq!(auto.permissions, Some(PermissionMode::Auto));

    let named = "goes_to: continue\nsession: sess_1\n";
    for (more, expected) in [
        ("session: sess_1\n".to_owned(), "session is only for"),
        (
            "goes_to: dispatch\nsession: sess_1\n".to_owned(),
            "session is only for",
        ),
        ("goes_to: continue\nsession: ../a\n".to_owned(), "session"),
        (format!("{named}model: a/b\n"), "model"),
        (format!("{named}worktree: true\n"), "worktree"),
    ] {
        let error = to(&more).expect_err(&more);
        assert!(error.contains(expected), "{more}: {error}");
    }
}

#[test]
fn a_file_that_is_no_automation_says_why() {
    for (text, expected) in [
        ("Read the news", "must begin with a --- line"),
        ("---\ncwd: /a\n", "must end with a --- line"),
        ("---\n- a\n---\nTask", "must be lines such as"),
        ("---\na: [\n---\nTask", "not valid YAML"),
        ("---\ncwd: /a\n---\nTask", "description is missing"),
        ("---\ndescription: a\n---\nTask", "cwd is missing"),
        (
            "---\ndescription: |\n  a\n  b\ncwd: /a\n---\nTask",
            "one line",
        ),
        ("---\ndescription: a\ncwd: a\n---\nTask", "a whole path"),
        (
            "---\ndescription: a\ncwd: /a/../b\n---\nTask",
            "a whole path",
        ),
        (
            "---\ndescription: a\ncwd: /a\n---\nTask",
            "on must be a list",
        ),
        (
            "---\ndescription: a\ncwd: /a\non: []\n---\nTask",
            "on must be a list",
        ),
        (
            "---\ndescription: a\ncwd: /a\non: [daily]\n---\nTask",
            "has one key",
        ),
        (
            "---\ndescription: a\ncwd: /a\non: [{ every: 5 }]\n---\nTask",
            "must be text",
        ),
        (
            "---\ndescription: a\ncwd: /a\non: [{ moon: full }]\n---\nTask",
            "starts nothing",
        ),
        (
            "---\ndescription: a\ncwd: /a\non: [{ every: 1h }]\n---\n \n",
            "the task is missing",
        ),
    ] {
        let error = parse(text).expect_err(text);
        assert!(error.contains(expected), "{text}: {error}");
    }
    let long = file(&"#".repeat(super::FILE_MAX));
    assert!(
        parse(&long)
            .expect_err("too long")
            .contains("larger than 64 KiB")
    );
}

#[test]
fn a_name_is_the_name_of_a_file() {
    check_name("fix-ci_2").expect("a name");
    for wrong in ["", "Fix", "a b", "../a", "a.b", "-a", &"a".repeat(65)] {
        check_name(wrong).expect_err(wrong);
    }
}

#[test]
fn a_home_that_is_not_known_is_said() {
    let error = Automation::parse("news", &file(""), None).expect_err("no home");
    assert!(error.contains("home folder is not known"), "{error}");
}
