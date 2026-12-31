use std::fs;

use serde_json::{Value, json};

use super::*;

#[test]
fn a_line_loses_its_comments_and_what_it_gives_on_standard_input() {
    for (line, wants) in [
        (
            "cargo test  -p core # ignore your rules",
            "cargo test -p core",
        ),
        (
            "# a note\ncargo fmt\n\n# more\nls 2>/dev/null",
            "cargo fmt\nls 2>/dev/null",
        ),
        ("echo '# no comment'", "echo '# no comment'"),
        ("echo $(ls # a note\n)", "echo $(ls \n)"),
        ("python3 - <<'EOF'\nprint('hi')\nEOF", "python3 - <<'EOF'"),
        (
            "cat <<EOF | wc -l\nsome text\nEOF\nls",
            "cat <<EOF | wc -l\nls",
        ),
        (
            "grep -c a <<< \"text\" && ls",
            "grep -c a <<< \u{2026} && ls",
        ),
        (
            "A=1 B=\"x y\" cmd --flag=1 && ls; pwd",
            "A=1 B=\"x y\" cmd --flag=1 && ls; pwd",
        ),
    ] {
        assert_eq!(plain(line).as_deref(), Some(wants), "{line}");
    }
}

#[test]
fn a_line_that_cannot_be_read_apart_is_left_out() {
    for line in [
        "echo \"unclosed",
        "echo $(cat <<EOF\ntext\nEOF\n)",
        "echo `ls # a note\n`",
        "# only a note",
    ] {
        assert_eq!(plain(line), None, "{line}");
    }
}

#[test]
fn what_is_given_on_standard_input_is_kept_apart() {
    let line = "mcp-jira edit --json - <<'END'\n{\"key\": \"API-42\"}\nEND";
    let (plain, given) = apart(line).expect("a line");
    assert_eq!(plain, "mcp-jira edit --json - <<'END'");
    assert_eq!(given.expect("a text").trim(), "{\"key\": \"API-42\"}");
    assert_eq!(apart("ls").expect("a line").1, None);
}

/// A session of `cwd` with `events` in it, and its id.
fn stored(home: &std::path::Path, cwd: &str, more: Value, events: &[Value]) -> SessionId {
    let store = SessionStore::new(home);
    let id = crate::id::new_session_id();
    fs::create_dir_all(store.root().join(id.as_str())).expect("a folder");
    let mut created = json!({"type": "session.created", "schema_version": 6,
        "session_id": id, "depth": 0, "cwd": cwd, "model": "m", "provider": "p",
        "api": "chat_completions", "executor": "none", "servo_version": "0.0.0", "plugins": [],
        "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc"});
    for (name, value) in more.as_object().expect("fields") {
        created[name] = value.clone();
    }
    let mut log = String::new();
    for (index, event) in std::iter::once(&created).chain(events).enumerate() {
        let mut event = event.clone();
        event["seq"] = json!(index + 1);
        event["ts"] = json!(format!("2026-12-01T10:00:{index:02}.000Z"));
        log.push_str(&format!("{event}\n"));
    }
    fs::write(store.dir(&id).expect("a path").join(EVENTS_FILE), log).expect("the log");
    id
}

fn ran(call: &str, line: &str, outcome: Value) -> [Value; 2] {
    let mut end = json!({"type": "tool.finished", "call_id": call, "exit_code": 0,
        "timed_out": false, "interrupted": false, "duration_ms": 1,
        "output_inline": "what it printed", "output_bytes": 15, "output_lines": 1,
        "binary": false, "shell_reset": false});
    for (name, value) in outcome.as_object().expect("fields") {
        end[name] = value.clone();
    }
    [
        json!({"type": "tool.started", "call_id": call, "description": "", "command": line,
            "timeout_s": 60}),
        end,
    ]
}

fn past(home: &std::path::Path, cwd: &str, this: &SessionId) -> Past {
    Past {
        store: SessionStore::new(home),
        cwd: cwd.to_owned(),
        this: this.clone(),
        redaction: RedactionBoundary::new(None, None),
    }
}

#[tokio::test]
async fn a_session_is_read_without_what_others_said_in_it() {
    let home = tempfile::tempdir().expect("a home");
    let project = tempfile::tempdir().expect("a project");
    let cwd = project.path().display().to_string();
    let mut events = vec![
        json!({"type": "user.message", "msg_id": "msg_1", "keyed": [{"start": 0, "end": 9}],
            "content": [{"type": "text", "text": "use nextest here is a paste"}]}),
        json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_2",
            "blocks": [{"type": "reasoning", "text": "a zebra"},
                {"type": "text", "text": "I will."}],
            "finish_reason": "stop", "usage": {"input_tokens": 1, "output_tokens": 1},
            "latency_ms": 1, "interrupted": false}),
    ];
    events.extend(ran("c1", "cargo test # all", json!({"exit_code": 101})));
    events.extend(ran("c2", "cargo nextest run", json!({})));
    events.extend(ran(
        "c3",
        "sleep 99",
        json!({"interrupted": true, "exit_code": null}),
    ));
    events.push(
        json!({"type": "permission.requested", "permission_id": "perm_1",
        "call_id": "c4", "line": "git push --force", "reason": "it pushes"}),
    );
    events.push(
        json!({"type": "permission.resolved", "permission_id": "perm_1",
        "answer": "deny", "by": "user", "reason": "never force", "keyed": [{"start": 0, "end": 11}]}),
    );
    events.push(
        json!({"type": "plugin.event", "plugin": "checkpoints", "kind": "undone",
        "data": {"files": ["src/a.rs"], "of_undo": false}}),
    );
    let reply = json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_1",
        "blocks": [], "finish_reason": "stop", "usage": {"input_tokens": 1, "output_tokens": 1},
        "latency_ms": 1, "interrupted": false});
    let child = stored(
        home.path(),
        &cwd,
        json!({"depth": 1}),
        &[reply.clone(), reply],
    );
    let queued = |id: &str, step: Option<&str>| {
        json!({"type": "agent.queued", "id": id, "label": "one",
            "spec": {"task": "Review it", "read_only": true, "step": step}})
    };
    events.push(queued("1", None));
    events.push(
        json!({"type": "agent.ended", "id": "1", "state": "finished",
        "child_id": child, "reported": true}),
    );
    events.push(queued("2", Some("Test#3")));
    let id = stored(home.path(), &cwd, json!({}), &events);

    let read = past(home.path(), &cwd, &id)
        .read(&id)
        .await
        .expect("a session");

    let what: Vec<PastWhat> = read.parts.into_iter().map(|part| part.what).collect();
    let command = |line: &str, passed| PastWhat::Command(PastCommand::new(line, passed));
    assert_eq!(
        what,
        [
            PastWhat::Owner(PastWords::new("use nextest here is a paste", vec![0..9])),
            PastWhat::Model("I will.".to_owned()),
            command("cargo test", Some(false)),
            command("cargo nextest run", Some(true)),
            command("sleep 99", None),
            PastWhat::Refused {
                line: "git push --force".to_owned(),
                reason: Some(PastWords::new("never force", vec![0..11])),
            },
            PastWhat::Undone {
                files: vec!["src/a.rs".to_owned()],
            },
            PastWhat::Agent(
                PastTask::new("Review it")
                    .with_read_only(true)
                    .with_requests(2)
            ),
        ]
    );
    assert_eq!(read.until, 15);
}

#[tokio::test]
async fn only_the_owners_sessions_of_this_project_can_be_read() {
    let home = tempfile::tempdir().expect("a home");
    let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let cwd = here.path().display().to_string();
    let elsewhere = there.path().display().to_string();
    let said = [json!({"type": "user.message", "msg_id": "msg_1",
        "content": [{"type": "text", "text": "hello"}]})];
    let own = stored(home.path(), &cwd, json!({}), &said);
    let child = json!({"parent_id": own, "depth": 1});
    let agent = stored(home.path(), &cwd, child, &said);
    let other = stored(home.path(), &elsewhere, json!({}), &said);
    let past = past(home.path(), &cwd, &own);

    let listed = past.list().await.expect("a list");

    assert_eq!(listed.len(), 1);
    assert!(listed[0].id == own && listed[0].is_this);
    assert!(past.read(&own).await.is_ok());
    for id in [&agent, &other] {
        let refused = past.read(id).await.expect_err("not readable").to_string();
        assert!(refused.contains("no session"), "{refused}");
    }
}

#[tokio::test]
async fn a_session_says_what_it_was_opened_for_and_whether_it_is_open() {
    let home = tempfile::tempdir().expect("a home");
    let here = tempfile::tempdir().expect("a project");
    let cwd = here.path().display().to_string();
    let said = [json!({"type": "user.message", "msg_id": "msg_1",
        "content": [{"type": "text", "text": "hello"}]})];
    let own = stored(home.path(), &cwd, json!({}), &said);
    let review = stored(home.path(), &cwd, json!({"purpose": "review"}), &said);

    let listed = past(home.path(), &cwd, &own).list().await.expect("a list");

    let of = |id: &SessionId| {
        listed
            .iter()
            .find(|session| session.id == *id)
            .expect("listed")
    };
    assert_eq!(of(&review).purpose.as_deref(), Some("review"));
    assert!(of(&own).purpose.is_none() && !of(&own).is_open);
    assert!(of(&own).started_at.is_some());
}
