use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

/// A store of logs that are written by hand.
struct Home {
    _dir: tempfile::TempDir,
    store: SessionStore,
}

/// How a session came to be.
#[derive(Default)]
struct From<'a> {
    parent: Option<&'a SessionId>,
    fork: Option<(&'a SessionId, u64)>,
}

fn prompt(text: &str) -> Value {
    json!({"type": "user.message", "msg_id": "msg_1", "content": [{"type": "text", "text": text}]})
}

fn reply(text: &str) -> Value {
    json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_2",
        "blocks": [{"type": "reasoning", "text": "thinking of a zebra"},
            {"type": "text", "text": text}],
        "finish_reason": "stop", "usage": {"input_tokens": 1, "output_tokens": 1},
        "latency_ms": 1, "interrupted": false})
}

fn command(line: &str, description: &str) -> Value {
    json!({"type": "tool.started", "call_id": "call_1", "description": description,
        "command": line, "timeout_s": 60})
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        Self {
            store: SessionStore::new(dir.path()),
            _dir: dir,
        }
    }

    /// A session in `cwd` last used on `day` of December 2026, with `events` in it.
    fn session(&self, day: u8, cwd: &str, events: &[Value]) -> SessionId {
        self.stored(day, cwd, From::default(), events)
    }

    fn stored(&self, day: u8, cwd: &str, from: From<'_>, events: &[Value]) -> SessionId {
        let id = crate::id::new_session_id();
        fs::create_dir_all(self.store.root().join(id.as_str())).expect("a folder");
        let mut created = json!({"type": "session.created", "schema_version": 6,
            "session_id": id, "depth": u8::from(from.parent.is_some()), "cwd": cwd, "model": "m",
            "provider": "p", "api": "chat_completions", "executor": "none",
            "servo_version": "0.0.0", "plugins": [], "system_prompt_sha256": "abc",
            "system_prompt_blob": "sha256:abc"});
        if let Some(parent) = from.parent {
            created["parent_id"] = json!(parent);
        }
        if let Some((source, seq)) = from.fork {
            created["forked_from"] = json!({"session_id": source, "turn": 1, "seq": seq});
        }
        let mut log = String::new();
        for (index, mut event) in std::iter::once(created)
            .chain(events.iter().cloned())
            .enumerate()
        {
            event["seq"] = json!(index + 1);
            event["ts"] = json!(format!("2026-12-{day:02}T10:00:{index:02}.000Z"));
            log.push_str(&format!("{event}\n"));
        }
        fs::write(self.log(&id), log).expect("the log");
        id
    }

    fn log(&self, id: &SessionId) -> PathBuf {
        self.store
            .dir(id)
            .expect("a session path")
            .join(EVENTS_FILE)
    }

    fn all(&self, query: &Query) -> (Vec<Found>, Vec<Skipped>) {
        self.search(query, |_| false, false)
    }

    fn search(
        &self,
        query: &Query,
        here: impl Fn(&Path) -> bool,
        only_here: bool,
    ) -> (Vec<Found>, Vec<Skipped>) {
        let mut found = Vec::new();
        let stop = AtomicBool::new(false);
        let skipped = search(&self.store, query, here, only_here, &stop, |hit| {
            found.push(hit);
        })
        .expect("a search");
        (found, skipped)
    }

    fn ids(&self, text: &str) -> Vec<SessionId> {
        ids(&self.all(&query(text)).0)
    }
}

fn query(text: &str) -> Query {
    Query::new(text).expect("a word")
}

fn ids(found: &[Found]) -> Vec<SessionId> {
    found.iter().map(|found| found.meta.id.clone()).collect()
}

fn lines(found: &Found) -> Vec<(Kind, Option<u64>, &str)> {
    let lines = found.lines.iter();
    lines
        .map(|line| (line.kind, line.seq, line.text.as_str()))
        .collect()
}

#[test]
fn a_title_a_prompt_a_reply_and_a_command_are_found() {
    let home = Home::new();
    home.session(
        1,
        "/work",
        &[
            prompt("Fix the limiter"),
            prompt("Is the limiter\nfair?"),
            reply("The limiter is fair."),
            command("rg limiter src", "Look for it"),
            command("cargo test", "Test the limiter"),
            json!({"type": "shell.started", "shell_id": "shell_1", "command": "cat limiter.rs",
                "timeout_s": 60}),
        ],
    );
    let (found, skipped) = home.all(&query("LIMITER"));
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(
        lines(&found[0]),
        [
            (Kind::Title, None, "Fix the limiter"),
            (Kind::Command, Some(7), "cat limiter.rs"),
            (Kind::Command, Some(6), "Test the limiter"),
            (Kind::Command, Some(5), "rg limiter src"),
            (Kind::Reply, Some(4), "The limiter is fair."),
            (Kind::Prompt, Some(3), "Is the limiter fair?"),
            (Kind::Prompt, Some(2), "Fix the limiter"),
        ]
    );
}

#[test]
fn output_thinking_and_what_came_with_a_prompt_are_not_searched() {
    let home = Home::new();
    let mut typed = prompt("Read this\n\nA zebra came along with it");
    typed["typed"] = json!("Read @notes.md");
    let mentioned = servo_agent_plugin_sdk::mention_block("notes.md", "a zebra");
    let id = home.session(
        1,
        "/work",
        &[
            typed,
            prompt(&format!("What is in it?{mentioned}")),
            prompt("<skill name=\"tidy\">\nMind the zebra\n</skill>\n\nARGUMENTS: the stable"),
            reply("Nothing."),
            json!({"type": "tool.finished", "call_id": "call_1", "exit_code": 0,
                "timed_out": false, "interrupted": false, "shell_reset": false,
                "output_inline": "zebra", "output_bytes": 5, "output_lines": 1,
                "binary": false, "duration_ms": 1}),
            json!({"type": "developer.message", "msg_id": "msg_9", "content": "zebra"}),
        ],
    );
    assert!(home.ids("zebra").is_empty());
    for typed in ["@notes.md", "\"what is in it\"", "\"/tidy the stable\""] {
        assert_eq!(home.ids(typed), std::slice::from_ref(&id), "{typed}");
    }
}

/// What came of a handoff is the message, though little of it was typed.
#[test]
fn a_message_that_was_handed_off_is_searched_whole() {
    let home = Home::new();
    let mut drafted = prompt("Finish the zebra page");
    drafted["typed"] = json!("");
    drafted["drafted"] = json!(true);
    let id = home.session(1, "/work", &[drafted, reply("Done.")]);
    assert_eq!(home.ids("zebra"), [id]);
}

#[test]
fn this_project_is_first_and_then_what_was_used_last() {
    let home = Home::new();
    let [old, here, new] = [(1, "/a"), (2, "/here"), (3, "/b")]
        .map(|(day, cwd)| home.session(day, cwd, &[prompt("needle")]));
    let is_here = |dir: &Path| dir == Path::new("/here");
    let (found, _) = home.search(&query("needle"), is_here, false);
    assert_eq!(ids(&found), [here.clone(), new, old]);
    let (found, _) = home.search(&query("needle"), is_here, true);
    assert_eq!(ids(&found), [here]);
}

#[test]
fn the_limits_and_the_day_hold() {
    let home = Home::new();
    for day in 1..=9 {
        home.session(
            day,
            "/work",
            &[prompt("a needle"), reply("needle"), reply("needle")],
        );
    }
    let mut few = query("needle");
    (few.limit, few.lines) = (2, 2);
    let (found, _) = home.all(&few);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].meta.updated_at, "2026-12-09T10:00:03.000Z");
    // The title is one of them.
    assert_eq!((found[0].lines.len(), found[0].more), (2, 2));

    let mut late = query("needle");
    late.since = Some("2026-12-08".to_owned());
    assert_eq!(home.all(&late).0.len(), 2);
    late.limit = 0;
    assert!(home.all(&late).0.is_empty());
}

#[test]
fn an_agent_is_found_in_its_session() {
    let home = Home::new();
    let top = home.session(1, "/work", &[prompt("Look around")]);
    let from = From {
        parent: Some(&top),
        ..From::default()
    };
    let agent = home.stored(2, "/work", from, &[prompt("Find the needle")]);
    let (found, _) = home.all(&query("needle"));
    assert_eq!(ids(&found), std::slice::from_ref(&top));
    // Its own title is only its task again.
    assert_eq!(found[0].lines.len(), 1);
    assert_eq!(found[0].lines[0].session, agent);

    // Without its session it stands for itself.
    fs::remove_dir_all(home.store.dir(&top).expect("a path")).expect("removed");
    assert_eq!(home.ids("needle"), [agent]);
}

#[test]
fn a_fork_repeats_its_source_only_when_that_is_gone() {
    let home = Home::new();
    let said = [prompt("Start"), reply("a needle"), reply("another needle")];
    let source = home.session(1, "/work", &said);
    let from = From {
        fork: Some((&source, 3)),
        ..From::default()
    };
    let fork = home.stored(2, "/fork", from, &said);
    let (found, _) = home.all(&query("needle"));
    assert_eq!(ids(&found), [fork.clone(), source.clone()]);
    assert_eq!(lines(&found[0]), [(Kind::Reply, Some(4), "another needle")]);
    assert_eq!(found[1].lines.len(), 2);

    // A source that is not searched repeats nothing.
    let in_fork = |dir: &Path| dir == Path::new("/fork");
    assert_eq!(
        home.search(&query("needle"), in_fork, true).0[0]
            .lines
            .len(),
        2
    );
    fs::remove_dir_all(home.store.dir(&source).expect("a path")).expect("removed");
    assert_eq!(home.all(&query("needle")).0[0].lines.len(), 2);
}

#[test]
fn a_log_that_cannot_be_read_is_named_and_the_rest_is_searched() {
    let home = Home::new();
    let good = home.session(1, "/work", &[prompt("needle")]);
    let broken = home.session(2, "/work", &[prompt("needle")]);
    let mut log = fs::read_to_string(home.log(&broken)).expect("the log");
    log.push_str("{\"type\":\"user.message\",\"needle\n");
    fs::write(home.log(&broken), log).expect("the log");
    let newer = home.session(3, "/work", &[prompt("needle")]);
    let log = fs::read_to_string(home.log(&newer)).expect("the log");
    let log = log.replace("\"schema_version\":6", "\"schema_version\":999");
    fs::write(home.log(&newer), log).expect("the log");

    let (found, skipped) = home.all(&query("needle"));
    let mut unread: Vec<_> = skipped.iter().map(|skipped| skipped.id.clone()).collect();
    unread.sort();
    let mut expected = [broken, newer];
    expected.sort();
    assert_eq!(unread, expected);
    // Its title comes from what could be read.
    let found = ids(&found);
    assert!(found.contains(&good), "{found:?}");
}

/// A line that was being written when the process died is no part of the log.
#[test]
fn a_torn_end_is_passed_over() {
    let home = Home::new();
    let id = home.session(1, "/work", &[prompt("Start"), reply("a needle")]);
    let mut log = fs::read_to_string(home.log(&id)).expect("the log");
    log.push_str("{\"type\":\"model.response\",\"needle");
    fs::write(home.log(&id), log).expect("the log");
    let (found, skipped) = home.all(&query("needle"));
    assert_eq!((found[0].lines.len(), skipped.len()), (1, 0));
}

#[test]
fn what_is_found_holds_no_secret_and_nothing_a_terminal_acts_on() {
    let home = Home::new();
    home.session(
        1,
        "/work",
        &[
            prompt("Start"),
            reply("the needle \u{1b}[31mis hunter2hunter2"),
        ],
    );
    let query = query("needle").with_secrets(vec!["hunter2hunter2".to_owned()]);
    let (found, _) = home.all(&query);
    let text = &found[0].lines[0].text;
    assert!(text.starts_with("the needle is "), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    // Nor can one be guessed a piece at a time.
    let guess = Query::new("hunter2").expect("a word");
    let guess = guess.with_secrets(vec!["hunter2hunter2".to_owned()]);
    assert!(home.all(&guess).0.is_empty());
}

#[test]
fn a_link_is_found_and_shown() {
    let home = Home::new();
    let text = "look at https://example.com/issues/7 first";
    home.session(20, "/work", &[prompt("Start"), prompt(text)]);
    let (found, _) = home.all(&query("example.com/issues"));
    assert_eq!(lines(&found[0]), [(Kind::Prompt, Some(3), text)]);
}

#[test]
fn a_search_ends_when_nobody_waits_for_it() {
    let home = Home::new();
    for day in 1..=9 {
        home.session(day, "/work", &[prompt("needle")]);
    }
    let stop = AtomicBool::new(false);
    let mut found = 0;
    search(
        &home.store,
        &query("needle"),
        |_| false,
        false,
        &stop,
        |_| {
            found += 1;
            stop.store(true, Ordering::Relaxed);
        },
    )
    .expect("a search");
    assert_eq!(found, 1);
}

#[test]
fn an_empty_store_has_nothing() {
    let home = Home::new();
    let (found, skipped) = home.all(&query("needle"));
    assert!(found.is_empty() && skipped.is_empty());
}
