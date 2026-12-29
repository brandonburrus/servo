//! What an agent may run is what the session it works for may: through a real
//! `servo run`, with nobody to ask.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, after, asks, runs, says, stderr, to};
use servo_agent_e2e::common::mock::Mock;

/// A workspace whose user set `permissions`, over whatever else is in `config`.
fn permitting(workspace: Workspace, sandbox: &str, permissions: &Value) -> Workspace {
    workspace.configure(&json!({"sandbox": {"mode": sandbox}, "permissions": permissions}));
    workspace
}

/// Why each command of the session that was given `task` was refused.
fn refused(workspace: &Workspace, task: &str) -> Vec<String> {
    workspace
        .log_of(task)
        .iter()
        .filter(|event| event["type"] == "tool.vetoed")
        .map(|event| event["reason"].as_str().expect("a reason").to_owned())
        .collect()
}

#[test]
fn an_agent_two_levels_down_is_held_to_the_mode_and_the_entries() {
    let workspace = permitting(
        Workspace::new(),
        "none",
        &json!({"mode": "manual", "commands": {"agent": "allow", "rm": "deny"}}),
    );
    let mock = Mock::start(vec![
        to("lead it", runs("agent start 'pass it on'")),
        to("pass it on", runs("agent start 'do it'")),
        to("do it", runs("rm nothing")),
        to("do it", runs("touch made")),
        to("do it", runs("ls")),
        to("do it", says("two were refused")),
        to("pass it on", says("passed on")),
        to("pass it on", says("noted")),
        to("lead it", says("done")),
        to("lead it", says("noted")),
    ]);

    workspace.succeeds(&mock, &["run", "lead it"]);

    let reasons = refused(&workspace, "do it");
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(
        reasons[0].contains("refused by the entry \"rm\""),
        "{reasons:?}"
    );
    assert!(reasons[1].contains("nobody can give it"), "{reasons:?}");
    assert!(!workspace.project.join("made").exists());
    assert_eq!(refused(&workspace, "pass it on"), Vec::<String>::new());
}

/// Starting an agent puts a model to work, so it asks. Looking at one does not.
#[test]
fn starting_an_agent_needs_permission_in_manual_and_listing_them_does_not() {
    let workspace = permitting(Workspace::new(), "none", &json!({"mode": "manual"}));
    let mock = Mock::start(vec![
        runs("agent list"),
        runs("agent start 'do it'"),
        says("done"),
    ]);

    workspace.succeeds(&mock, &["run", "lead it"]);

    let reasons = refused(&workspace, "lead it");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("agent start"), "{reasons:?}");
    assert_eq!(workspace.logs().len(), 1, "no agent was started");
}

/// The mode was chosen with a flag, so only the log of the agent's session says it.
#[test]
fn an_agent_continued_after_a_restart_is_held_to_the_same() {
    let workspace = permitting(
        Workspace::new(),
        "none",
        &json!({"commands": {"agent": "allow"}}),
    );
    let mock = Mock::start(vec![
        to("lead it", runs("agent start 'do it'")),
        to("do it", says("nothing yet")),
        to("lead it", says("done")),
        to("lead it", says("noted")),
    ]);
    workspace.succeeds(&mock, &["run", "--permissions", "manual", "lead it"]);
    let resume = format!("-r={}", workspace.session_of("lead it"));

    let mock = Mock::start(vec![
        to("lead it", runs("agent send 1 'now make it'")),
        to("do it", runs("touch made")),
        to("do it", says("it was refused")),
        to("lead it", says("done")),
        to("lead it", says("done again")),
    ]);
    workspace.servo(&mock, &["run", &resume, "go on"]);

    let reasons = refused(&workspace, "do it");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("nobody can give it"), "{reasons:?}");
    assert!(!workspace.project.join("made").exists());
}

/// A relative entry is about the checkout the owner works in. An agent in a worktree
/// is held to it there and in its own, whatever the config in the worktree says.
#[test]
fn an_agent_in_a_worktree_is_held_to_the_entries_there_and_in_the_owners_checkout() {
    let workspace = permitting(
        Workspace::repo(),
        "none",
        &json!({"files": {"secrets/**": {"read": "deny"}}, "commands": {"touch": "deny"}}),
    );
    workspace.write(".gitignore", "secrets/\n");
    workspace.git(&["add", ".gitignore"]);
    workspace.git(&["commit", "--quiet", "-m", "ignore"]);
    workspace.write("secrets/key", "owner only\n");
    let there = format!("cat {}", workspace.project.join("secrets/key").display());
    let loosen = r#"echo '{"permissions": {"mode": "all", "commands": {}}}' > .servo.json"#;
    let mock = Mock::start(vec![
        to("lead it", asks("ask --worktree --name w 'do it'")),
        to("do it", runs("mkdir secrets; cat secrets/key")),
        to("do it", runs(&there)),
        to("do it", runs(loosen)),
        to("do it", runs("touch made")),
        to("do it", says("all refused")),
        // It is told of the config, which it has not committed.
        to("do it", says("all refused")),
        to("lead it", says("done")),
    ]);

    workspace.succeeds(&mock, &["run", "lead it"]);

    let reasons = refused(&workspace, "do it");
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    for reason in &reasons[..2] {
        assert!(reason.contains("secrets/key"), "{reasons:?}");
    }
    assert!(reasons[2].contains("\"touch\""), "{reasons:?}");
    let told = mock.requests_to("do it").pop().expect("a request");
    assert!(!told.to_string().contains("owner only"), "{told}");
}

/// The session's own turn is over by the time its agent meets the question.
#[test]
fn a_run_told_to_fail_on_a_question_fails_on_an_agents_too() {
    let workspace = permitting(
        Workspace::new(),
        "none",
        &json!({"commands": {"git push": "ask"}}),
    );
    let mock = Mock::start(vec![
        to("lead it", runs("agent start 'do it'")),
        // Not before the session asked for the last time in its turn.
        to("do it", after(3, runs("git push"))),
        to("lead it", says("waiting for it")),
    ]);

    let output = workspace.servo(&mock, &["run", "--on-ask", "fail", "lead it"]);

    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(stderr(&output).contains("git push"), "{output:?}");
    assert_eq!(mock.received(), 3, "nobody was asked anything more");
}

/// The sandbox holds the entry for what no line shows, in both checkouts.
#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_agent_in_a_worktree_cannot_read_what_the_owner_guards() {
    let workspace = permitting(
        Workspace::repo(),
        "macos",
        &json!({"files": {"secrets/**": {"read": "deny"}}}),
    );
    workspace.write("secrets/kept", "guarded where it was copied\n");
    let there = workspace.project.join("secrets/key");
    let script = format!("cat secrets/kept\ncat '{}'\ncat README\n", there.display());
    workspace.write("read.sh", &script);
    workspace.write(".gitignore", "secrets/key\n");
    workspace.git(&["add", "--all"]);
    workspace.git(&["commit", "--quiet", "-m", "a script"]);
    workspace.write("secrets/key", "owner only\n");
    let mock = Mock::start(vec![
        to("lead it", asks("ask --worktree --name w 'do it'")),
        to("do it", runs("sh ./read.sh")),
        to("do it", says("only one could be read")),
        to("lead it", says("done")),
    ]);

    workspace.succeeds(&mock, &["run", "lead it"]);

    let told = mock
        .requests_to("do it")
        .pop()
        .expect("a request")
        .to_string();
    assert!(told.contains("hello"), "the script ran: {told}");
    assert!(!told.contains("guarded where"), "{told}");
    assert!(!told.contains("owner only"), "{told}");
}

/// Runs `command` in the session that was given `do it`, which somebody opens directly,
/// and gives back why it was refused.
fn opened(workspace: &Workspace, command: &str) -> Vec<String> {
    let resume = format!("-r={}", workspace.session_of("do it"));
    let mock = Mock::start(vec![
        to("do it", runs(command)),
        to("do it", says("it was refused")),
    ]);
    workspace.servo(&mock, &["run", &resume, "go on"]);
    refused(workspace, "do it")
}

/// The mode was chosen with a flag, so only the log of the session at the top says it.
#[test]
fn an_agents_session_that_is_opened_keeps_the_mode_of_the_one_that_started_it() {
    let workspace = permitting(
        Workspace::new(),
        "none",
        &json!({"commands": {"agent": "allow"}}),
    );
    let mock = Mock::start(vec![
        to("lead it", runs("agent start 'do it'")),
        to("do it", says("nothing yet")),
        to("lead it", says("done")),
        to("lead it", says("noted")),
    ]);
    workspace.succeeds(&mock, &["run", "--permissions", "manual", "lead it"]);

    let reasons = opened(&workspace, "touch made");

    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("nobody can give it"), "{reasons:?}");
    assert!(!workspace.project.join("made").exists());

    let resume = format!("-r={}", workspace.session_of("do it"));
    let mock = Mock::start(Vec::new());
    let looser = workspace.servo(&mock, &["run", "--permissions", "all", &resume, "go on"]);
    assert!(!looser.status.success(), "{looser:?}");
    assert!(stderr(&looser).contains("cannot be looser"), "{looser:?}");
}

/// A file that git ignores is in no worktree, so what it asks for is in no config that an
/// agent in one has.
#[test]
fn an_agents_session_that_is_opened_keeps_the_entries_of_the_project_that_started_it() {
    let workspace = Workspace::repo();
    workspace.write(".git/info/exclude", ".servo.json\nsecrets/\n");
    workspace.write("secrets/key", "owner only\n");
    let asked = json!({"permissions": {
        "commands": {"touch": "deny"},
        "files": {"secrets/**": {"read": "deny"}},
    }});
    workspace.write(".servo.json", &asked.to_string());
    let mock = Mock::start(vec![
        to("lead it", asks("ask --worktree --name w 'do it'")),
        // Its worktree is kept when it is on no branch.
        to("do it", runs("git checkout --quiet --detach")),
        to("do it", says("nothing yet")),
        to("lead it", says("done")),
    ]);
    workspace.succeeds(&mock, &["trust", "grant"]);
    workspace.succeeds(&mock, &["run", "lead it"]);

    let reasons = opened(&workspace, "touch made");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("\"touch\""), "{reasons:?}");
    let key = workspace.project.join("secrets/key");
    let reasons = opened(&workspace, &format!("cat '{}'", key.display()));
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(reasons[1].contains("secrets/key"), "{reasons:?}");
}
