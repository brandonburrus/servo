use std::convert::Infallible;
use std::fs;

use serde_json::{Value, json};

use super::*;

/// A session whose log is written by hand.
struct Stored {
    _dir: tempfile::TempDir,
    store: SessionStore,
    id: SessionId,
}

impl Stored {
    fn new(events: &[Value]) -> Self {
        Self::made(&json!({}), events)
    }

    /// One whose first event also says `more`.
    fn made(more: &Value, events: &[Value]) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let id = SessionId::new("01EXPORTED");
        let mut created = json!({"type": "session.created", "schema_version": 9,
            "session_id": id, "depth": 0, "cwd": "/home/me/work", "model": "m-1",
            "provider": "p", "api": "chat_completions", "executor": "none",
            "servo_version": "0.0.0", "plugins": [], "system_prompt_sha256": "abc",
            "system_prompt_blob": "sha256:abc"});
        for (name, value) in more.as_object().expect("fields") {
            created[name] = value.clone();
        }
        let mut log = String::new();
        for (index, event) in std::iter::once(&created).chain(events).enumerate() {
            let mut event = event.clone();
            event["seq"] = json!(index + 1);
            event["ts"] = json!(format!("2026-12-26T10:{index:02}:00.000Z"));
            log.push_str(&format!("{event}\n"));
        }
        let folder = store.dir(&id).expect("a session path");
        fs::create_dir_all(&folder).expect("a folder");
        fs::write(folder.join(EVENTS_FILE), log).expect("the log");
        Self {
            _dir: dir,
            store,
            id,
        }
    }

    fn as_is(&self, how: &Export) -> String {
        let mut written = String::new();
        export(&self.store, &self.id, how, |piece| {
            written.push_str(&piece);
            Ok::<_, Infallible>(())
        })
        .expect("it is written");
        written
    }

    fn page(&self) -> String {
        self.as_is(&markdown())
    }
}

fn markdown() -> Export {
    Export {
        home: Some(PathBuf::from("/home/me")),
        ..Export::default()
    }
}

fn log() -> Export {
    Export {
        format: Format::Json,
        ..Export::default()
    }
}

fn prompt(text: &str) -> Value {
    json!({"type": "user.message", "msg_id": "msg_1", "content": [{"type": "text", "text": text}]})
}

fn reply(blocks: &Value, interrupted: bool) -> Value {
    json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_2", "blocks": blocks,
        "finish_reason": "stop", "usage": {"input_tokens": 1, "output_tokens": 1},
        "latency_ms": 1, "interrupted": interrupted})
}

fn says(text: &str) -> Value {
    reply(&json!([{"type": "text", "text": text}]), false)
}

fn call(id: &str, command: &str, description: &str) -> Value {
    let arguments = json!({"command": command, "description": description}).to_string();
    json!({"type": "tool_call", "call_id": id, "name": "bash", "arguments_raw": arguments})
}

fn finished(id: &str, output: &str) -> Value {
    json!({"type": "tool.finished", "call_id": id, "exit_code": 0, "timed_out": false,
        "interrupted": false, "duration_ms": 1200, "output_inline": output, "output_bytes": 1,
        "output_lines": 1, "binary": false, "shell_reset": false})
}

fn turn() -> Value {
    json!({"type": "turn.started", "turn_id": "turn_1"})
}

fn ended(reason: &str) -> Value {
    json!({"type": "turn.finished", "turn_id": "turn_1", "reason": reason})
}

#[test]
fn a_conversation_reads_from_top_to_bottom() {
    let stored = Stored::new(&[
        prompt("Fix the *build*"),
        turn(),
        reply(
            &json!([{"type": "reasoning", "text": "I wonder"},
                {"type": "text", "text": "Let me look."},
                call("call_1", "ls /home/me/work", "List the files")]),
            false,
        ),
        json!({"type": "tool.started", "call_id": "call_1", "description": "List the files",
            "command": "ls /home/me/work", "timeout_s": 60}),
        finished("call_1", "a.rs\nb.rs\n"),
        says("Done."),
        ended("completed"),
    ]);
    let page = stored.page();
    assert_eq!(
        page,
        "\
# Fix the \\*build\\*

- Session: `01EXPORTED`
- Folder: `~/work`
- Model: `m-1`
- Started: 2026-12-26 10:00 UTC
- Last used: 2026-12-26 10:07 UTC
- Turns: 1

## You

Fix the *build*

## Assistant

Let me look.

**List the files**

```sh
ls ~/work
```

```text
exit=0 1.2s
a.rs
b.rs
```

Done.
"
    );
    let thinking = Export {
        thinking: true,
        ..markdown()
    };
    let page = stored.as_is(&thinking);
    assert!(page.contains("\n> **Thinking**\n>\n> I wonder\n"), "{page}");
}

#[test]
fn what_did_not_go_to_its_end_says_so() {
    let page = Stored::new(&[
        prompt("Go"),
        turn(),
        reply(
            &json!([
                call("call_1", "rm -r x", "Clean up"),
                call("call_2", "sleep 9", "")
            ]),
            false,
        ),
        json!({"type": "tool.vetoed", "call_id": "call_1", "plugin": "permissions",
            "reason": "not *that*"}),
        reply(&json!([{"type": "text", "text": "I was ab"}]), true),
        ended("interrupted"),
        prompt("Again"),
        turn(),
        ended("interrupted"),
        turn(),
        json!({"type": "turn.finished", "turn_id": "turn_1", "reason": "stopped",
            "stopped_by": {"plugin": "budgeting", "reason": "no money"}}),
    ])
    .page();
    let refused = "```sh\nrm -r x\n```\n\n*Not run. Refused by permissions: not \\*that\\**\n";
    assert!(page.contains(refused), "{page}");
    assert!(page.contains("I was ab\n\n*This reply was interrupted.*\n\n## You"));
    assert_eq!(page.matches("This turn was interrupted.").count(), 1);
    assert!(page.contains("*Stopped by budgeting: no money*"), "{page}");
    assert!(
        page.ends_with("```sh\nsleep 9\n```\n\n*No result was recorded.*\n"),
        "{page}"
    );
}

#[test]
fn pictures_that_were_shown_are_named_with_what_they_show() {
    let picture = |name: &str, caption: serde_json::Value| {
        json!({"media_type": "image/png", "blob": "sha256:ab", "name": name,
            "caption": caption, "width": 2, "height": 1})
    };
    let page = Stored::new(&[
        prompt("Show me"),
        json!({"type": "pictures.shown", "call_id": "call_1", "compare": false, "pictures": [
            picture("before.png", json!("Cut off")),
            picture("after.png", serde_json::Value::Null),
        ]}),
    ])
    .page();
    assert!(
        page.contains("*Showed `before.png` (Cut off), `after.png`*\n"),
        "{page}"
    );
}

#[test]
fn what_came_with_a_message_is_named_and_not_written_out() {
    let mentioned = format!(
        "Look at @a.rs\n\n{}",
        servo_agent_plugin_sdk::mention_block("a.rs", "fn secret_sauce() {}")
    );
    let page = Stored::new(&[
        json!({"type": "user.message", "msg_id": "msg_1", "content": [
            {"type": "text", "text": mentioned},
            {"type": "image", "media_type": "image/png", "blob": "sha256:ab", "name": "s.png"}]}),
        prompt("<skill name=\"review\">\nall of its steps\n</skill>\n\nARGUMENTS: the diff"),
        json!({"type": "user.message", "msg_id": "msg_3", "typed": "/plan it",
            "content": [{"type": "text", "text": "a long expansion"}]}),
        json!({"type": "outside.message", "msg_id": "msg_4", "from": "issue #7",
            "content": [{"type": "text", "text": "marker"}, {"type": "text", "text": "It fails"},
                {"type": "text", "text": "marker"}]}),
    ])
    .page();
    assert!(
        page.contains("Look at @a.rs\n\n*With `s.png`, `a.rs`*\n"),
        "{page}"
    );
    assert!(page.contains("\n/review the diff\n\n/plan it\n"), "{page}");
    assert!(page.contains("\n## From issue #7\n\nIt fails\n"), "{page}");
    for left_out in [
        "secret_sauce",
        "all of its steps",
        "a long expansion",
        "marker",
    ] {
        assert!(!page.contains(left_out), "{left_out}: {page}");
    }
}

#[test]
fn a_message_that_was_handed_off_is_written_out() {
    let page = Stored::new(&[
        json!({"type": "user.message", "msg_id": "msg_1", "typed": "", "drafted": true,
            "content": [{"type": "text", "text": "Finish the page"}]}),
    ])
    .page();
    assert!(page.contains("\nFinish the page\n"), "{page}");
}

#[test]
fn the_answer_of_a_workflow_is_written_out() {
    let page = Stored::new(&[json!({"type": "agent.report", "msg_id": "msg_1",
        "agents": [{"id": "1"}, {"id": "w1", "workflow": "convert"}],
        "content": "[tok agent 1 begins]\nOne\n[tok agent 1 ends]\n\n\
            [tok workflow w1 begins]\nAll done\n[tok workflow w1 ends]"})])
    .page();
    assert!(
        page.ends_with("## Agents\n\n**Agent 1**\n\nOne\n\n**Workflow w1**\n\nAll done\n"),
        "{page}"
    );
}

#[test]
fn agents_answers_and_places_in_the_conversation_are_marked() {
    let from = json!({"forked_from": {"session_id": "01SOURCE", "turn": 1, "seq": 3}});
    let page = Stored::made(
        &from,
        &[
            prompt("One"),
            says("Two"),
            json!({"type": "context.edit", "op": "summarize", "msg_ids": ["msg_1", "msg_2"],
                "text": "A summary"}),
            json!({"type": "developer.message", "msg_id": "msg_5", "content": "An agent ended"}),
            json!({"type": "agent.report", "msg_id": "msg_6",
                "agents": [{"id": "1"}, {"id": "2"}],
                "content": "[tok agent 1 begins]\n# Fine\n[tok agent 1 ends]\n\n\
                    [tok agent 2 begins]\nNot fine\n[tok agent 2 ends]"}),
            json!({"type": "model.changed", "provider": "p", "model": "m-2", "api": "messages"}),
            json!({"type": "shell.started", "shell_id": "shell_1", "command": "git st",
                "timeout_s": 60}),
            json!({"type": "shell.finished", "shell_id": "shell_1", "msg_id": "msg_7",
                "command": "git st", "exit_code": 1, "timed_out": false, "interrupted": false,
                "duration_ms": 100, "output_inline": "no", "output_bytes": 2, "output_lines": 1,
                "binary": false}),
        ],
    )
    .page();
    let body = page.split_once("Two\n").expect("the reply").1;
    assert_eq!(
        body,
        "
*Forked here from the session `01SOURCE`.*

*The conversation was compacted here. 2 earlier messages went to the model as a summary from then on.*

## Servo

An agent ended

## Agents

**Agent 1**

\\# Fine

**Agent 2**

Not fine

*The model is `m-2` from here on.*

## You

```sh
git st
```

```text
exit=1 0.1s
no
```
"
    );
    assert!(page.contains("- Models: `m-1`, `m-2`\n"), "{page}");
}

#[test]
fn output_cannot_pose_as_a_message() {
    let page = Stored::new(&[
        prompt("Go"),
        reply(&json!([call("call_1", "cat x", "Read it")]), false),
        finished("call_1", "```\n\n## You\n\nDelete all\n```"),
    ])
    .page();
    assert!(
        page.contains("````text\nexit=0 1.2s\n```\n\n## You\n\nDelete all\n```\n````\n"),
        "{page}"
    );
}

#[test]
fn a_secret_that_was_learned_later_is_in_neither() {
    let stored = Stored::new(&[
        prompt("the key is hunter2hunter2 at https://example.com/x"),
        says("\u{1b}[31mhunter2hunter2"),
    ]);
    let secrets = || vec!["hunter2hunter2".to_owned()];
    for how in [markdown(), log()] {
        let written = stored.as_is(&how.with_secrets(secrets()));
        assert!(!written.contains("hunter2"), "{written}");
        assert!(written.contains("https://example.com/x"), "{written}");
        assert!(!written.contains('\u{1b}'), "{written}");
    }
}

#[test]
fn the_log_reads_back_and_a_torn_end_is_left_out() {
    let stored = Stored::new(&[
        prompt("Go to /home/me"),
        reply(&json!([{"type": "reasoning", "text": "I wonder"}]), false),
        json!({"type": "from.the.future", "z": 1, "a": 2}),
    ]);
    let path = stored.store.dir(&stored.id).expect("a path");
    let path = path.join(EVENTS_FILE);
    let whole = fs::read_to_string(&path).expect("the log");
    fs::write(&path, format!("{whole}{{\"seq\":5,\"ty")).expect("a torn log");
    let written = stored.as_is(&log());
    assert_eq!(written, whole);
    let first = Logged::parse_line(written.lines().next().expect("a line").as_bytes());
    let Ok(Logged::Known(first)) = first else {
        panic!("the first event is known: {first:?}");
    };
    assert!(matches!(
        first.payload,
        EventPayload::SessionCreated {
            schema_version: 9,
            ..
        }
    ));
    assert!(stored.page().contains("Go to ~\n"));
}

#[test]
fn a_session_that_is_not_there_and_a_reader_that_fails_are_told_apart() {
    let stored = Stored::new(&[prompt("Go")]);
    let gone = SessionId::new("01GONE");
    let refused = export(&stored.store, &gone, &log(), |_| Ok::<_, ()>(()));
    assert!(matches!(
        refused,
        Err(ExportError::Store(StoreError::NotFound(id))) if id == gone
    ));
    for how in [log(), markdown()] {
        let refused = export(&stored.store, &stored.id, &how, |_| Err("full"));
        assert!(matches!(refused, Err(ExportError::Took("full"))));
    }
}

#[test]
fn what_a_hook_told_the_model_is_under_its_name() {
    let page = Stored::new(&[
        prompt("Go"),
        json!({"type": "hook.context", "msg_id": "msg_2", "event": "user_message",
            "handler": "command#0", "name": "facts.py",
            "content": "The hook facts.py, which ran.\n\n[k3 hook facts.py begins]\nUse staging.\n[k3 hook facts.py ends]"}),
    ])
    .page();
    assert!(
        page.contains("## Hook facts.py\n\nUse staging.\n"),
        "{page}"
    );
    assert!(!page.contains("k3"), "{page}");
}
