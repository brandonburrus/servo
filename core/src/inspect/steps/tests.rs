use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{AgentState, Event, InspectedStep, Inspection, StepKind};

use crate::DiscardEvents;
use crate::events::Fanout;
use crate::inspect::inspect_fanout;

/// The records of a log, numbered and dated in the order they are given, a second apart.
fn log(records: Vec<Value>) -> Vec<Event> {
    records
        .into_iter()
        .enumerate()
        .map(|(at, mut record)| {
            record["seq"] = json!(at + 1);
            record["ts"] = json!(format!("2026-12-26T10:00:{at:02}.000Z"));
            serde_json::from_value(record).expect("a record")
        })
        .collect()
}

fn write(dir: &Path, events: &[Event]) {
    std::fs::create_dir_all(dir).expect("a session directory");
    let lines: String = events
        .iter()
        .map(|event| serde_json::to_string(event).expect("an event serializes") + "\n")
        .collect();
    std::fs::write(dir.join("events.jsonl"), lines).expect("the log is written");
}

async fn inspected(events: Vec<Event>, dir: Option<&Path>) -> Inspection {
    let fanout = Fanout::new(Arc::new(DiscardEvents), Arc::new(DiscardEvents), 8, events);
    if let Some(dir) = dir {
        fanout.set_log(dir.join("events.jsonl"));
    }
    inspect_fanout(&fanout).await
}

fn created(id: &str) -> Value {
    json!({"type": "session.created", "schema_version": 8, "session_id": id, "cwd": "/work",
        "model": "m", "provider": "p", "api": "chat_completions", "executor": "none",
        "servo_version": "0", "plugins": [], "system_prompt_sha256": "aa",
        "system_prompt_blob": "sha256:aa"})
}

fn said(msg: &str, text: &str) -> Value {
    json!({"type": "user.message", "msg_id": msg, "content": [{"type": "text", "text": text}]})
}

fn request(req: &str, attempt: u32) -> Value {
    json!({"type": "model.request", "turn_id": "t1", "req_id": req, "attempt": attempt,
        "provider": "p", "api": "chat_completions", "encoder_version": 8, "model": "m",
        "params": {}, "system_prompt_sha256": "aa", "body_sha256": "bb", "body_len": 1})
}

fn response(req: &str, msg: &str, blocks: Value) -> Value {
    json!({"type": "model.response", "req_id": req, "msg_id": msg, "blocks": blocks,
        "finish_reason": "stop", "usage": {"input_tokens": 10, "output_tokens": 2},
        "latency_ms": 5, "interrupted": false})
}

fn call(id: &str, command: &str, says: &str) -> Value {
    json!({"type": "tool_call", "call_id": id, "name": "bash",
        "arguments_raw": json!({"command": command, "description": says}).to_string()})
}

fn started(call: &str) -> Value {
    json!({"type": "tool.started", "call_id": call, "description": "d", "command": "c", "timeout_s": 9})
}

fn finished(call: &str) -> Value {
    json!({"type": "tool.finished", "call_id": call, "exit_code": 0, "timed_out": false,
        "interrupted": false, "duration_ms": 3, "output_inline": "", "output_bytes": 0,
        "output_lines": 0, "binary": false, "shell_reset": false})
}

/// Each step as its kind, its text, and the `seq` of its records.
fn told(steps: &[InspectedStep]) -> Vec<(StepKind, &str, Vec<u64>)> {
    steps
        .iter()
        .map(|step| {
            let seqs = step.records.iter().map(|record| record.seq).collect();
            (step.kind, step.text.as_str(), seqs)
        })
        .collect()
}

fn of(steps: &[InspectedStep], kind: StepKind) -> Vec<&InspectedStep> {
    steps.iter().filter(|step| step.kind == kind).collect()
}

/// A reply is a step for each thing in it. They share the records of the request, and each
/// command has its own records besides, however they interleave.
#[tokio::test]
async fn a_reply_is_a_step_for_each_thing_in_it() {
    let events = log(vec![
        created("s"),
        said("m1", "look"),
        json!({"type": "turn.started", "turn_id": "t1"}),
        request("r1", 1),
        response(
            "r1",
            "m2",
            json!([
                {"type": "reasoning", "text": "hm"},
                {"type": "text", "text": "I'll look"},
                call("c1", "ls", "List it"),
                call("c2", "pwd", "Say where"),
            ]),
        ),
        started("c1"),
        started("c2"),
        finished("c2"),
        finished("c1"),
        json!({"type": "turn.finished", "turn_id": "t1", "reason": "completed"}),
    ]);
    let steps = inspected(events, None).await.steps;
    let bodies: Vec<_> = told(&steps).into_iter().skip(3).collect();
    assert_eq!(
        bodies,
        [
            (StepKind::Message, "look", vec![2, 3, 10]),
            (StepKind::Thinking, "hm", vec![4, 5]),
            (StepKind::Reply, "I'll look", vec![4, 5]),
            (StepKind::Command, "List it", vec![4, 5, 6, 9]),
            (StepKind::Command, "Say where", vec![4, 5, 7, 8]),
        ]
    );
    assert_eq!(steps[0].kind, StepKind::Session);
    assert_eq!(steps[1].kind, StepKind::SystemPrompt);
    assert_eq!(steps[2].kind, StepKind::Tools);
    assert_eq!((steps[1].requests, steps[2].requests), (1, 1));
    assert!(steps[2].text.contains("\"bash\""), "{}", steps[2].text);
    for step in &steps[4..] {
        assert_eq!(step.request, Some(4));
        assert_eq!(step.under, Some(3));
    }
    assert_eq!(
        steps[4].at_ms,
        Some(steps[3].at_ms.expect("a time") + 3_000)
    );
}

/// Every record of the log is on some step, whatever it is, so that nobody who reads all
/// of them has missed one.
#[tokio::test]
async fn every_record_is_on_a_step() {
    let events = log(vec![
        created("s"),
        json!({"type": "session.renamed", "title": "a name"}),
        said("m1", "go"),
        json!({"type": "turn.started", "turn_id": "t1"}),
        request("r1", 1),
        json!({"type": "model.retry", "req_id": "r1", "attempt": 1, "error_kind": "overloaded",
            "retry_in_ms": 10}),
        request("r1", 2),
        response("r1", "m2", json!([call("c1", "ls", "List it")])),
        json!({"type": "permission.requested", "permission_id": "p1", "call_id": "c1",
            "line": "ls", "items": []}),
        json!({"type": "permission.resolved", "permission_id": "p1", "answer": "once",
            "by": "user"}),
        started("c1"),
        json!({"type": "command.invoked", "call_id": "c1", "invocation_id": "i1",
            "name": "ask-user", "argv": []}),
        json!({"type": "question.requested", "question_id": "q1", "call_id": "c1",
            "question": "Which?"}),
        json!({"type": "question.resolved", "question_id": "q1", "outcome": "answered"}),
        json!({"type": "command.finished", "invocation_id": "i1", "exit_code": 0,
            "duration_ms": 2}),
        finished("c1"),
        json!({"type": "tool.vetoed", "call_id": "unheard", "plugin": "x", "reason": "no"}),
        request("r2", 1),
        json!({"type": "model.error", "req_id": "r2", "error_kind": "server", "message": "down"}),
        json!({"type": "turn.finished", "turn_id": "t1", "reason": "error"}),
        json!({"type": "shell.started", "shell_id": "h1", "command": "pwd", "timeout_s": 5}),
        json!({"type": "shell.finished", "shell_id": "h1", "msg_id": "m3", "command": "pwd",
            "exit_code": 0, "timed_out": false, "interrupted": false, "duration_ms": 1,
            "output_inline": "/work", "output_bytes": 5, "output_lines": 1, "binary": false}),
        json!({"type": "session.warning", "code": "x", "message": "careful"}),
        json!({"type": "mcp.elicitation.requested", "server": "v", "request_id": "1",
            "mode": "form", "message": "name?"}),
        json!({"type": "mcp.elicitation.resolved", "server": "v", "request_id": "1",
            "mode": "form", "action": "accept", "source": "user"}),
        json!({"type": "from.the.future", "some": "thing"}),
        json!({"type": "plugin.event", "plugin": "x", "kind": "y", "data": {}}),
        json!({"type": "session.reloaded", "system_prompt_sha256": "cc",
            "system_prompt_blob": "sha256:cc", "plugins": []}),
    ]);
    let all = events.len() as u64;
    let steps = inspected(events, None).await.steps;
    let mut seen: Vec<u64> = steps
        .iter()
        .flat_map(|step| step.records.iter().map(|record| record.seq))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, (1..=all).collect::<Vec<_>>());

    let command = of(&steps, StepKind::Command)[0];
    let seqs: Vec<u64> = command.records.iter().map(|record| record.seq).collect();
    assert_eq!(seqs, [5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    assert_eq!(command.request, Some(7), "the try that was answered");
    assert_eq!(of(&steps, StepKind::Shell)[0].records.len(), 2);
    let prompts = of(&steps, StepKind::SystemPrompt);
    assert_eq!(prompts.len(), 2, "a reload that changed it begins another");
}

/// A message that waited is one step with the record of when it was queued. One that was
/// taken back is a step of its own, and the ones around both keep pointing where they did.
#[tokio::test]
async fn a_queued_message_is_one_step_with_what_became_of_it() {
    let mut second = said("m2", "then this");
    second["queue_id"] = json!("q1");
    let events = log(vec![
        created("s"),
        said("m1", "first"),
        json!({"type": "turn.started", "turn_id": "t1"}),
        json!({"type": "message.queued", "queue_id": "q1", "text": "then this"}),
        json!({"type": "message.queued", "queue_id": "q2", "text": "never mind"}),
        json!({"type": "message.withdrawn", "queue_id": "q2", "why": "taken"}),
        request("r1", 1),
        response("r1", "m3", json!([call("c1", "ls", "List it")])),
        second,
        finished("c1"),
        json!({"type": "turn.finished", "turn_id": "t1", "reason": "completed"}),
    ]);
    let steps = inspected(events, None).await.steps;
    let bodies: Vec<_> = told(&steps).into_iter().skip(3).collect();
    assert_eq!(
        bodies,
        [
            (StepKind::Message, "first", vec![2, 3, 11]),
            (StepKind::Event, "never mind", vec![5, 6]),
            (StepKind::Command, "List it", vec![7, 8, 10]),
            (StepKind::Message, "then this", vec![4, 9]),
        ]
    );
    assert_eq!((steps[4].under, steps[5].under), (Some(3), Some(3)));
}

/// What the model is told beside a message is on that message. On its own it is a step.
#[tokio::test]
async fn a_quiet_note_belongs_to_the_message_before_it() {
    let quiet = |id: &str, text: &str| json!({"type": "developer.message", "msg_id": id, "content": text, "quiet": true});
    let events = log(vec![
        created("s"),
        quiet("m1", "an agent was started"),
        said("m2", "ask @reviewer"),
        quiet("m3", "these are agents"),
        json!({"type": "turn.started", "turn_id": "t1"}),
        request("r1", 1),
        response("r1", "m4", json!([call("c1", "ls", "List it")])),
    ]);
    let steps = inspected(events, None).await.steps;
    let bodies: Vec<_> = told(&steps).into_iter().skip(3).collect();
    assert_eq!(
        bodies,
        [
            (StepKind::Message, "an agent was started", vec![2]),
            (StepKind::Message, "ask @reviewer", vec![3, 4, 5]),
            (StepKind::Command, "List it", vec![6, 7]),
        ]
    );
    let messages: Vec<_> = steps[4].messages().map(ToString::to_string).collect();
    assert_eq!(messages, ["m2", "m3"]);
}

fn queued(id: &str, label: &str) -> Value {
    json!({"type": "agent.queued", "id": id, "label": label,
        "spec": {"task": format!("the task of {label}"), "max_depth": 1}})
}

fn spawned(id: &str, session: &str) -> Value {
    json!({"type": "child.spawned", "child_id": session, "agent_id": id, "kind": "child",
        "spec": {"task": "t", "max_depth": 1}})
}

/// An agent is one step of the log that started it, and its own log is read with the ones
/// of the agents it started, once each.
#[tokio::test]
async fn agents_are_read_from_their_own_logs() {
    let home = tempfile::tempdir().expect("a directory");
    let ended = |id: &str, state: &str| json!({"type": "agent.ended", "id": id, "state": state, "reported": true});
    let top = log(vec![
        created("top"),
        said("m1", "go"),
        queued("a1", "reader"),
        queued("a2", "lost"),
        spawned("a1", "one"),
        spawned("a2", "gone"),
        ended("a1", "finished"),
        json!({"type": "developer.message", "msg_id": "m2", "content": "an agent ended",
            "trigger": {"kind": "agents", "count": 1}}),
        json!({"type": "agent.report", "msg_id": "m3", "content": "its answer",
            "agents": [{"id": "a1"}]}),
        queued("a1", "reader"),
    ]);
    write(&home.path().join("top"), &top);
    let one = log(vec![
        created("one"),
        said("m1", "the task of reader"),
        queued("b1", "inner"),
        spawned("b1", "two"),
    ]);
    write(&home.path().join("one"), &one);
    // One that says that it started the one above it.
    let two = log(vec![
        created("two"),
        said("m1", "deeper"),
        queued("c1", "loop"),
        spawned("c1", "one"),
    ]);
    write(&home.path().join("two"), &two);

    let inspection = inspected(top, Some(&home.path().join("top"))).await;
    let agents: Vec<_> = inspection
        .agents
        .iter()
        .map(|agent| {
            let state = agent.state;
            let label = agent.label.as_str();
            (label, agent.parent, state, agent.steps.len())
        })
        .collect();
    let finished = Some(AgentState::Finished);
    assert_eq!(
        agents,
        [
            ("reader", None, finished, 4),
            ("lost", None, None, 0),
            ("inner", Some(0), None, 4),
            ("loop", Some(2), None, 0),
        ]
    );
    assert!(inspection.agents[0].unread.is_none());
    assert!(
        inspection.agents[1].unread.is_some(),
        "its log is not there"
    );

    let started = of(&inspection.steps, StepKind::Agent);
    assert_eq!(started.len(), 2);
    assert_eq!((started[0].agent, started[1].agent), (Some(0), Some(1)));
    let seqs: Vec<u64> = started[0].records.iter().map(|record| record.seq).collect();
    assert_eq!(seqs, [3, 5, 7]);
    let more = inspection.steps.last().expect("a step");
    assert_eq!((more.kind, more.agent), (StepKind::Event, Some(0)));

    let messages = of(&inspection.steps, StepKind::Message);
    assert_eq!(messages.len(), 2, "the notice and the answer are one");
    assert_eq!(messages[1].text, "its answer");
    assert_eq!(messages[1].records.len(), 2);
}

/// A request that cannot be built again fails when it is read, and not before.
#[tokio::test]
async fn a_request_is_built_only_when_it_is_read() {
    let home = tempfile::tempdir().expect("a directory");
    let events = log(vec![created("s"), said("m1", "go"), request("r1", 1)]);
    write(&home.path().join("s"), &events);
    let inspection = inspected(events.clone(), Some(&home.path().join("s"))).await;
    assert!(inspection.sent.read(3).is_err(), "its prompt is not kept");
    assert!(inspection.sent.read(2).is_err(), "it is no request");
    let none = inspected(events, None).await;
    assert!(none.sent.read(3).is_err(), "a session with no log has none");
}

/// A review and the requests it made are on the command they were about, before it ran. One
/// about no call is a step of its own that has its request.
#[tokio::test]
async fn a_review_is_on_the_command_it_was_about() {
    let asked = |req: &str| {
        json!({"type": "model.side_request", "req_id": req, "purpose": "review",
            "provider": "jev", "model": "jev-1", "finish_reason": "stop",
            "usage": {"input_tokens": 9, "output_tokens": 1}, "latency_ms": 4})
    };
    let reviewed = |call: Option<&str>, line: &str, requests: Value| {
        let mut review = json!({"type": "permission.reviewed", "line": line,
            "context": "commands", "result": "allow", "latency_ms": 5, "req_ids": requests});
        if let Some(call) = call {
            review["call_id"] = json!(call);
        }
        review
    };
    let events = log(vec![
        created("s"),
        said("m1", "go"),
        request("r1", 1),
        response("r1", "m2", json!([call("c1", "c", "Make it")])),
        asked("side_1"),
        asked("side_2"),
        reviewed(Some("c1"), "c", json!(["side_1", "side_2"])),
        started("c1"),
        asked("side_3"),
        reviewed(None, "job line", json!(["side_3"])),
        finished("c1"),
    ]);
    let dir = tempfile::tempdir().expect("a directory");
    write(dir.path(), &events);
    let kept = json!({"instructions": "Judge it", "state": "the line",
        "questions": [{"id": "harm.a", "text": "Is it bad?"}]});
    std::fs::create_dir(dir.path().join("reviews")).expect("a folder");
    std::fs::write(dir.path().join("reviews/side_1.json"), kept.to_string()).expect("written");

    let inspection = inspected(events, Some(dir.path())).await;
    let steps = told(&inspection.steps);
    assert_eq!(
        steps[steps.len() - 2..],
        [
            (StepKind::Command, "Make it", vec![3, 4, 5, 6, 7, 8, 11]),
            (StepKind::Event, "job line", vec![9, 10]),
        ]
    );

    let sent = |id: &str| {
        inspection
            .sent
            .review(&servo_agent_plugin_sdk::ReqId::from(id))
    };
    let sent_1 = sent("side_1").expect("it is kept");
    assert_eq!(sent_1.state, "the line");
    assert_eq!(
        sent_1.questions,
        [("harm.a".to_owned(), "Is it bad?".to_owned())]
    );
    assert_eq!(sent_1.kept, kept.to_string());
    for gone in ["side_2", "../events", ""] {
        let why = sent(gone).expect_err("there is none").to_string();
        assert!(why.contains("not here"), "{gone}: {why}");
    }
}

fn aside(req: &str, purpose: &str) -> Value {
    json!({"type": "model.side_request", "req_id": req, "purpose": purpose,
        "provider": "p", "model": "small", "finish_reason": "stop",
        "usage": {"input_tokens": 9, "output_tokens": 1}, "latency_ms": 4})
}

fn edit(op: &str, messages: &[&str], text: Option<&str>) -> Value {
    let mut edit = json!({"type": "context.edit", "op": op, "msg_ids": messages});
    if let Some(text) = text {
        edit["text"] = json!(text);
    }
    edit
}

fn warned(message: &str) -> Value {
    json!({"type": "session.warning", "code": "compaction", "message": message, "hint": "retry"})
}

/// Everything one compaction logged is one step, whether it asked for one summary or many,
/// and one that failed is a step of its own.
#[tokio::test]
async fn a_compaction_is_one_step() {
    let spoke = |text: &str| json!([{"type": "text", "text": text}]);
    let steps = inspected(
        log(vec![
            created("s"),
            said("m1", "one"),
            request("r1", 1),
            response("r1", "m2", spoke("first")),
            aside("side_1", "compaction"),
            warned("compaction failed and changed nothing: no route"),
            aside("side_2", "compaction"),
            json!({"type": "message.queued", "queue_id": "q1", "text": "two"}),
            aside("side_3", "compaction"),
            edit("summarize", &["m1"], Some("A")),
            edit("summarize", &["m2"], Some("B")),
            json!({"type": "session.notice", "kind": "compaction", "message": "complete"}),
            warned("the window is unknown"),
            aside("side_4", "compaction"),
            json!({"type": "turn.started", "turn_id": "t2"}),
            aside("side_5", "compaction"),
        ]),
        None,
    )
    .await
    .steps;
    let compactions: Vec<Vec<u64>> = of(&steps, StepKind::Compaction)
        .iter()
        .map(|step| step.records.iter().map(|record| record.seq).collect())
        .collect();
    assert_eq!(
        compactions,
        [
            vec![5, 6],
            vec![7, 9, 10, 11, 12],
            vec![13],
            vec![14],
            vec![16]
        ]
    );
}

/// A step says which summary took its place, and a pinned one that none did. What a
/// compaction says it took out has the earlier summary it folded in, and not the messages
/// that one stood for.
#[tokio::test]
async fn a_step_says_which_summary_took_its_place() {
    let events = log(vec![
        created("s"),
        said("m1", "one!"),
        request("r1", 1),
        response("r1", "m2", json!([call("c1", "c", "Make it")])),
        started("c1"),
        finished("c1"),
        said("m3", "keep"),
        said("m4", "four"),
        edit("pin", &["m3"], None),
        edit("summarize", &["m1", "m2", "m3"], Some("first summary")),
        json!({"type": "turn.started", "turn_id": "t2"}),
        aside("side_1", "compaction"),
        edit("summarize", &["m1", "m2", "m4"], Some("second")),
    ]);
    let steps = inspected(events, None).await.steps;
    let at = |seq: u64| {
        let has = |step: &InspectedStep| step.records.last().is_some_and(|last| last.seq == seq);
        steps.iter().rposition(has).expect("a step")
    };
    let (first, second) = (at(10), at(13));
    let by = |text: &str| {
        let step = steps.iter().find(|step| step.text == text);
        step.expect("a step").replaced_by
    };
    assert_eq!(by("one!"), Some(first));
    assert_eq!(by("Make it"), Some(first));
    assert_eq!(by("keep"), None);
    assert_eq!(by("four"), Some(second));
    assert_eq!(steps[first].replaced_by, Some(second));
    assert_eq!(steps[second].replaced_by, None);
    assert!(steps[first].replaced_bytes >= "one!".len());
    assert_eq!(
        steps[second].replaced_bytes,
        "four".len() + "first summary".len()
    );
}

fn hook(point: &str, name: &str) -> Value {
    json!({"type": "hook.completed", "event": point, "handler": name, "outcome": "continued",
        "duration_ms": 1})
}

fn over(reason: &str) -> Value {
    json!({"type": "turn.finished", "turn_id": "t1", "reason": reason})
}

fn begun() -> Value {
    json!({"type": "turn.started", "turn_id": "t1"})
}

/// A hook and a blocked host are on the command they are about, whatever ran beside it, and
/// a hook that nothing was heard of after is on the last step.
#[tokio::test]
async fn a_hook_is_on_the_step_it_was_about() {
    let denied = |call: &str| {
        json!({"type": "plugin.event", "plugin": "sandbox", "kind": "network.denied",
            "data": {"command_id": call, "host": "a.test", "port": 443, "reason": "no"}})
    };
    let events = log(vec![
        created("s"),
        hook("user_message", "command#0"),
        said("m1", "go"),
        begun(),
        hook("turn_start", "command#1"),
        request("r1", 1),
        response(
            "r1",
            "m2",
            json!([call("c1", "ls", "First"), call("c2", "pwd", "Second")]),
        ),
        hook("tool_before", "command#2"),
        started("c1"),
        hook("tool_before", "command#2"),
        started("c2"),
        denied("c1"),
        denied("nobody"),
        hook("tool_after", "command#3"),
        finished("c1"),
        finished("c2"),
        hook("tool_before", "command#2"),
        over("completed"),
    ]);
    let steps = inspected(events, None).await.steps;
    let bodies: Vec<_> = told(&steps).into_iter().skip(3).collect();
    assert_eq!(
        bodies,
        [
            (StepKind::Message, "go", vec![2, 3, 4, 5, 18]),
            (StepKind::Command, "First", vec![6, 7, 8, 9, 12, 14, 15]),
            (StepKind::Command, "Second", vec![6, 7, 10, 11, 13, 16, 17]),
        ]
    );
}

/// A try that was cut off is on the step that says what came of it.
#[tokio::test]
async fn a_try_that_was_cut_off_is_with_what_came_of_it() {
    let cut = |req_id: &str| {
        json!({"type": "model.unfinished", "req_id": req_id, "provider": "p", "model": "m",
            "usage": {"input_tokens": 5, "output_tokens": 0}})
    };
    let events = log(vec![
        created("s"),
        said("m1", "one"),
        begun(),
        request("r1", 1),
        cut("r1"),
        json!({"type": "model.retry", "req_id": "r1", "attempt": 1, "error_kind": "timeout",
            "retry_in_ms": 10}),
        request("r2", 2),
        cut("r2"),
        response("r2", "m2", json!([{"type": "text", "text": "half"}])),
        request("r3", 1),
        response("r3", "m3", json!([{"type": "text", "text": "a"}])),
        cut("r3"),
        request("r4", 1),
        cut("r4"),
        over("interrupted"),
    ]);
    let steps = inspected(events, None).await.steps;
    let bodies: Vec<_> = told(&steps).into_iter().skip(3).collect();
    assert_eq!(
        bodies,
        [
            (StepKind::Message, "one", vec![2, 3, 15]),
            (StepKind::Event, "", vec![4, 5, 6]),
            (StepKind::Reply, "half", vec![7, 8, 9]),
            (StepKind::Reply, "a", vec![10, 11, 12]),
            (StepKind::End, "", vec![14, 15]),
        ]
    );
}

/// A turn that did not come to its own end has a step that says so, under the message that
/// opened it. One that a request failed for has the tries at it.
#[tokio::test]
async fn a_turn_that_ended_early_has_a_step_for_it() {
    let retry = json!({"type": "model.retry", "req_id": "r2", "attempt": 1,
        "error_kind": "overloaded", "retry_in_ms": 10});
    let error = json!({"type": "model.error", "req_id": "r3", "error_kind": "overloaded",
        "message": "busy"});
    let events = log(vec![
        created("s"),
        said("m1", "one"),
        begun(),
        over("interrupted"),
        said("m2", "two"),
        begun(),
        request("r2", 1),
        retry,
        request("r3", 2),
        error,
        over("error"),
        json!({"type": "session.warning", "code": "turn.failed", "message": "busy"}),
        said("m3", "three"),
        begun(),
        over("completed"),
    ]);
    let steps = inspected(events, None).await.steps;
    let bodies: Vec<_> = told(&steps).into_iter().skip(3).collect();
    assert_eq!(
        bodies,
        [
            (StepKind::Message, "one", vec![2, 3, 4]),
            (StepKind::End, "", vec![4]),
            (StepKind::Message, "two", vec![5, 6, 11]),
            (StepKind::End, "", vec![7, 8, 9, 10, 11, 12]),
            (StepKind::Message, "three", vec![13, 14, 15]),
        ]
    );
    let ends = of(&steps, StepKind::End);
    assert_eq!((ends[0].under, ends[1].under), (Some(3), Some(5)));
    assert_eq!(ends[1].request, Some(9));
}

/// A message that was dropped and a thought that the provider refused say from which step on
/// they are not sent. The try that was refused is part of that step.
#[tokio::test]
async fn a_step_says_what_took_it_out_without_a_summary() {
    let thought = |text: &str| json!({"type": "reasoning", "text": text});
    let reply = |text: &str| json!({"type": "text", "text": text});
    let events = log(vec![
        created("s"),
        said("m1", "one!"),
        response("r1", "m2", json!([thought("hm"), reply("yes")])),
        edit("drop", &["m1"], None),
        json!({"type": "model.retry", "req_id": "r2", "attempt": 1,
            "error_kind": "http_status", "status": 400, "retry_in_ms": 0}),
        json!({"type": "thinking.dropped", "req_id": "r2", "through": "m2"}),
        response("r3", "m3", json!([thought("so"), reply("done")])),
        edit("summarize", &["m1", "m2"], Some("s")),
    ]);
    let steps = inspected(events, None).await.steps;
    let at = |seq: u64| {
        let has = |step: &InspectedStep| step.records.iter().any(|record| record.seq == seq);
        steps.iter().position(has).expect("a step")
    };
    let by = |text: &str| {
        let step = steps.iter().find(|step| step.text == text);
        step.expect("a step").replaced_by
    };
    let (dropped, refused, summed) = (at(4), at(5), at(8));
    assert_eq!(at(6), refused);
    assert_eq!(by("one!"), Some(dropped));
    assert_eq!(steps[dropped].replaced_bytes, "one!".len());
    assert_eq!(steps[dropped].replaced_by, None);
    assert_eq!(by("yes"), Some(summed));
    assert_eq!(by("so"), None);
    assert_eq!(by("hm"), Some(refused));
}

/// What a hook gave the model is a step where the model read it.
#[tokio::test]
async fn what_a_hook_told_the_model_is_a_step() {
    let told_by = |event: &str, words: &str| {
        json!({"type": "hook.context", "msg_id": words, "event": event, "handler": "command#0",
            "name": "h.sh", "content": format!("The hook h.sh, which ran.\n\n[k hook h.sh begins]\n{words}\n[k hook h.sh ends]")})
    };
    let reply = |text: &str| json!([{"type": "text", "text": text}]);
    let events = log(vec![
        created("s"),
        told_by("session_start", "facts"),
        said("m1", "look"),
        told_by("user_message", "a note"),
        json!({"type": "turn.started", "turn_id": "t1"}),
        request("r1", 1),
        response("r1", "m2", reply("done")),
        told_by("pre_turn_end", "not yet"),
        request("r2", 1),
        response("r2", "m3", reply("really")),
        json!({"type": "turn.finished", "turn_id": "t1", "reason": "completed"}),
    ]);
    let steps = inspected(events, None).await.steps;
    let place = |text: &str| {
        let at = steps.iter().position(|step| step.text == text);
        at.unwrap_or_else(|| panic!("no step for {text}"))
    };
    let kinds = ["facts", "look", "a note", "done", "not yet", "really"];
    let places = kinds.map(place);
    assert!(places.is_sorted(), "{places:?}");
    assert_eq!(steps[place("a note")].under, Some(place("look")));
    assert_eq!(steps[place("done")].under, Some(place("look")));
    assert_eq!(steps[place("really")].under, Some(place("not yet")));
}

/// What one of Servo's own requests said is found by the id of its record.
#[tokio::test]
async fn what_servo_asked_for_itself_is_read_from_the_session() {
    let events = log(vec![aside("side_1", "title")]);
    let dir = tempfile::tempdir().expect("a directory");
    write(dir.path(), &events);
    std::fs::create_dir(dir.path().join("requests")).expect("a folder");
    let kept = json!({"instructions": "Be short", "input": "Hello", "answer": "A greeting"});
    std::fs::write(dir.path().join("requests/side_1.json"), kept.to_string()).expect("written");
    let inspection = inspected(events, Some(dir.path())).await;
    let sent = |id: &str| {
        let found = inspection
            .sent
            .aside(&servo_agent_plugin_sdk::ReqId::from(id));
        found.expect("nothing is wrong")
    };
    let found = sent("side_1").expect("it is kept");
    assert_eq!(found.answer.as_deref(), Some("A greeting"));
    assert_eq!(sent("side_2"), None);
}
