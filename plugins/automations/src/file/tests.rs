use std::path::{Path, PathBuf};
use std::time::Duration;

use servo_agent_plugin_sdk::{PermissionMode, RunItem, SessionId};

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

const FOUND: &str = "on: [{ git: { branch: main } }]\n";

/// A file that starts a workflow, with these lines more and this text below.
fn starts(more: &str, task: &str) -> Result<Automation, String> {
    let front = "---\ndescription: Review\ncwd: ~/news\nworkflow: review\n";
    parse(&format!("{front}{more}---\n{task}"))
}

#[test]
fn a_workflow_stands_in_for_the_task() {
    let more =
        "inputs: { url: \"see {{item.url}}\", size: 3, deep: true, all: [a, 2], none: [] }\n";
    let read = starts(&format!("{FOUND}{more}"), "").expect("an automation");
    let flow = read.workflow.expect("a workflow");
    assert_eq!((flow.name.as_str(), read.task.as_str()), ("review", ""));
    let item = RunItem::new("41", "A title").with_url("https://x.y/{{item.id}}");
    let run = flow.of(Some(&item)).expect("it has all");
    let input = |name: &str| {
        let mut inputs = run.inputs.iter();
        let input = inputs.find(|input| input.name == name).expect("an input");
        (input.values.join("|"), input.from_item)
    };
    // What an item says is not looked at again.
    assert_eq!(
        input("url"),
        ("see https://x.y/{{item.id}}".to_owned(), true)
    );
    assert_eq!(input("size"), ("3".to_owned(), false));
    assert_eq!(input("deep"), ("yes".to_owned(), false));
    assert_eq!(input("all"), ("a|2".to_owned(), false));
    assert_eq!(input("none"), (String::new(), false));

    let bare = flow.of(Some(&RunItem::new("41", "A title")));
    let why = "the input url needs the url of what was found, which has none";
    assert_eq!(bare.expect_err("it has no address"), why);
    let said = flow.of(None).expect_err("there is no item");
    assert!(
        said.contains("this run is for nothing that one found"),
        "{said}"
    );
    assert!(flow.outlook().inputs.iter().any(|input| input.from_item));
}

#[test]
fn what_does_not_go_with_a_workflow_is_refused() {
    let timed = "on: [{ every: 1h }]\n";
    for (more, task, why) in [
        (timed, "Do it.", "text below the settings"),
        (
            "on: [{ every: 1h }]\ngoes_to: continue\n",
            "",
            "goes_to can only be new",
        ),
        (
            "on: [{ every: 1h }]\ngoes_to: dispatch\n",
            "",
            "goes_to can only be new",
        ),
        (
            "on: [{ every: 1h }]\ninputs: { a: \"{{item.url}}\" }\n",
            "",
            "nothing under on",
        ),
        (
            "on: [{ every: 1h }]\ninputs: [a]\n",
            "",
            "names with their values",
        ),
        (
            "on: [{ every: 1h }]\ninputs: { a: { b: 1 } }\n",
            "",
            "Put quotes around",
        ),
    ] {
        let said = starts(more, task).expect_err("refused");
        assert!(said.contains(why), "{more}: {said}");
    }
    for value in ["{{url}}", "{{item.who}}", "{{item.url"] {
        let said = starts(&format!("{FOUND}inputs: {{ a: \"{value}\" }}\n"), "");
        let said = said.expect_err("refused");
        assert!(said.contains("inputs: a can only be filled with"), "{said}");
    }
    let said = parse(&file("inputs: { a: b }\n")).expect_err("refused");
    assert_eq!(said, "inputs is only for a workflow");
}
