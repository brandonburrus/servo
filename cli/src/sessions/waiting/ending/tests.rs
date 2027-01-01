use serde_json::{Value, json};
use servo_agent_plugin_sdk::Usage;
use servo_agent_plugin_sdk::protocol::AnswerError;

use super::*;

fn id() -> SessionId {
    SessionId::new("01AB")
}

/// A log with `records` after its first one.
fn log(records: &[Value]) -> Vec<Event> {
    let records = records.iter().enumerate().map(|(at, record)| {
        let mut record = record.clone();
        record["seq"] = json!(at + 2);
        record["ts"] = json!("2026-12-25T10:00:00.000Z");
        serde_json::from_value(record).expect("an event")
    });
    records.collect()
}

fn said(text: &str) -> Value {
    json!({"type": "user.message", "msg_id": "msg_1", "content": [{"type": "text", "text": text}]})
}

fn starts(turn: &str) -> Value {
    json!({"type": "turn.started", "turn_id": turn})
}

fn replies(text: &str) -> Value {
    json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_2",
        "blocks": [{"type": "text", "text": text}], "tool_calls": [],
        "finish_reason": "stop", "usage": Usage::default(), "latency_ms": 1, "interrupted": false})
}

fn ends(turn: &str, reason: &str) -> Value {
    json!({"type": "turn.finished", "turn_id": turn, "reason": reason})
}

fn stops(kind: &str) -> Value {
    json!({"type": "turn.finished", "turn_id": "turn_1", "reason": "stopped",
        "stopped_by": {"plugin": "budgeting", "reason": "the limit is reached",
            "kind": kind, "hint": "raise it"}})
}

fn queued(id: &str) -> Value {
    json!({"type": "message.queued", "queue_id": id, "text": "and this"})
}

/// A turn that answered `text`.
fn turn(turn: &str, text: &str) -> Vec<Value> {
    vec![
        said("go"),
        starts(turn),
        replies(text),
        ends(turn, "completed"),
    ]
}

fn finished(records: &[Value]) -> Ending {
    of(&id(), &log(records), &Waited::Finished(None))
}

/// The ending by the log alone, with no host.
fn left(records: &[Value]) -> Ending {
    of(&id(), &log(records), &Waited::Ended)
}

fn code(ending: &Ending) -> (&'static str, u8) {
    (ending.reason, ending.exit_code)
}

#[test]
fn a_session_ends_as_its_last_turn_did() {
    let done = turn("turn_1", "All done.");
    let ending = finished(&done);
    assert_eq!(code(&ending), ("completed", 0));
    assert_eq!(ending.answer.as_deref(), Some("All done."));
    assert_eq!(ending.lines, Vec::<String>::new());
    // The log says the same once its host is gone.
    assert_eq!(left(&done), ending);

    for (kind, exits) in [
        ("limit", 4),
        ("hook_fault", 1),
        ("permission", 5),
        ("rest", 0),
    ] {
        let ending = finished(&[
            said("go"),
            starts("turn_1"),
            replies("So far."),
            stops(kind),
        ]);
        assert_eq!(code(&ending), ("stopped", exits), "{kind}");
        assert_eq!(ending.answer.as_deref(), Some("So far."));
        let told = ending.lines.join("\n");
        assert_eq!(
            told.contains("the limit is reached"),
            kind != "rest",
            "{told}"
        );
    }
    let ending = finished(&[said("go"), starts("turn_1"), ends("turn_1", "interrupted")]);
    assert_eq!(code(&ending), ("interrupted", 3));
    assert_eq!(ending.answer, None, "nothing was said");
}

#[test]
fn a_turn_that_failed_says_why_and_has_no_answer() {
    let why = json!({"type": "session.warning", "code": "turn.failed",
        "message": "the endpoint is down"});
    let failed = [said("go"), starts("turn_1"), why, ends("turn_1", "error")];
    let ending = finished(&failed);
    assert_eq!(code(&ending), ("error", 1));
    assert_eq!(ending.answer, None);
    assert_eq!(ending.failure.as_deref(), Some("the endpoint is down"));

    // What an earlier turn failed with is not what this one did.
    let mut again = failed.to_vec();
    again.extend([said("again"), starts("turn_2"), ends("turn_2", "error")]);
    let ending = finished(&again);
    assert_eq!(ending.failure.as_deref(), Some("the turn failed"));
}

#[test]
fn an_answer_is_of_the_turn_that_ended() {
    let mut log = turn("turn_1", "The first.");
    log.extend([said("again"), starts("turn_2"), ends("turn_2", "completed")]);
    assert_eq!(
        finished(&log).answer,
        None,
        "nothing was said in the last one"
    );

    // One that started after the session was found finished is not waited for.
    let mut log = turn("turn_1", "The first.");
    log.extend(turn("turn_2", "The second."));
    let first = of(
        &id(),
        &self::log(&log),
        &Waited::Finished(Some("turn_1".into())),
    );
    assert_eq!(first.answer.as_deref(), Some("The first."));
    let second = of(
        &id(),
        &self::log(&log),
        &Waited::Finished(Some("turn_2".into())),
    );
    assert_eq!(second.answer.as_deref(), Some("The second."));
}

#[test]
fn an_answer_held_to_a_schema_comes_with_what_became_of_it() {
    let with = |result: AnswerResult| {
        let mut record = serde_json::to_value(result).expect("JSON");
        record["type"] = json!("run.result");
        let mut log = turn("turn_1", "{\"n\":1}");
        log.push(record);
        log
    };
    let fits = finished(&with(AnswerResult::fits(json!({"n": 1}))));
    assert_eq!(code(&fits), ("completed", 0));
    assert_eq!(fits.result, Some(AnswerResult::fits(json!({"n": 1}))));

    let why = vec![AnswerError::new("/n", "is not text")];
    let misfit = with(AnswerResult::misfit(why, "{\"n\":1}"));
    let ending = finished(&misfit);
    assert_eq!(code(&ending), ("completed", 6));
    assert_eq!(ending.answer.as_deref(), Some("{\"n\":1}"));

    // The next turn is not held to it.
    let mut later = misfit;
    later.extend(turn("turn_2", "Plain."));
    let ending = finished(&later);
    assert_eq!((ending.exit_code, ending.result), (0, None));
}

#[test]
fn a_session_with_nothing_in_it_is_finished_with_nothing() {
    for ending in [finished(&[]), left(&[])] {
        assert_eq!(code(&ending), ("completed", 0));
        assert_eq!((ending.answer, ending.lines), (None, Vec::new()));
    }
}

/// Without a host, what the log leaves open is work that was cut off.
#[test]
fn a_session_that_was_cut_off_failed() {
    let agent = |id: &str| {
        json!({"type": "agent.queued", "id": id, "label": "dig",
            "spec": {"task": "dig", "report": "answer"}})
    };
    let ended = |id: &str, reported: bool| json!({"type": "agent.ended", "id": id, "state": "finished", "reported": reported});
    let after = |more: Vec<Value>| [turn("turn_1", "The first."), more].concat();
    for (what, log) in [
        ("a turn", after(vec![said("again"), starts("turn_2")])),
        ("a message", after(vec![queued("queue_1")])),
        ("an agent", after(vec![agent("1")])),
        ("its answer", after(vec![agent("1"), ended("1", false)])),
    ] {
        let ending = left(&log);
        assert_eq!(code(&ending), ("error", 1), "{what}");
        assert_eq!(ending.answer, None, "{what}");
        assert_eq!(ending.lines.len(), 2, "{what}: {ending:?}");
        // With a host that says it is finished, it is.
        assert_eq!(finished(&log).exit_code, 0, "{what}");
        // Opened again, it has settled what was left, and owes none of it.
        let resumed = json!({"type": "session.resumed", "recovered_events": 0,
            "dropped_bytes": 0, "servo_version": "0.0.0", "system_prompt_sha256": "",
            "system_prompt_blob": ""});
        let mut settled = log;
        settled.extend([ends("turn_2", "interrupted"), resumed]);
        settled.extend(turn("turn_3", "The last."));
        assert_eq!(
            left(&settled).answer.as_deref(),
            Some("The last."),
            "{what}"
        );
    }

    let report = json!({"type": "agent.report", "msg_id": "msg_9", "content": "dug",
        "agents": [{"id": "1"}]});
    let withdrawn = json!({"type": "message.withdrawn", "queue_id": "queue_1", "why": "dropped"});
    let mut read = said("and this");
    read["queue_id"] = json!("queue_1");
    for (what, log) in [
        (
            "the call had the answer",
            vec![agent("1"), ended("1", true)],
        ),
        ("it was read", vec![agent("1"), ended("1", false), report]),
        ("it was dropped", vec![queued("queue_1"), withdrawn]),
        ("it was sent", vec![queued("queue_1"), read]),
    ] {
        assert_eq!(left(&after(log)).exit_code, 0, "{what}");
    }
    // A stop interrupts the turn, and what waited behind it is not sent.
    let stopped = [
        said("go"),
        starts("turn_1"),
        queued("queue_1"),
        ends("turn_1", "interrupted"),
    ];
    assert_eq!(code(&left(&stopped)), ("interrupted", 3));
    // So does an agent that the stop ended, whose answer nobody asked for any more.
    let cut = json!({"type": "agent.ended", "id": "1", "state": "stopped", "reported": false});
    let stopped = vec![
        said("go"),
        starts("turn_1"),
        queued("1"),
        cut,
        ends("turn_1", "interrupted"),
    ];
    assert_eq!(code(&left(&stopped)), ("interrupted", 3));
    // A host that is lost while it is waited for crashed, however its log ends.
    let lost = of(&id(), &log(&turn("turn_1", "The first.")), &Waited::Lost);
    assert_eq!(code(&lost), ("error", 1));
}

#[test]
fn an_ending_is_one_object_as_json() {
    let ending = finished(&turn("turn_1", "Done.\u{1b}[2J"));
    let json = ending.json(&id());
    let read: Value = serde_json::from_str(&json).expect("JSON");
    assert_eq!(
        read,
        json!({"session_id": "01AB", "reason": "completed", "exit_code": 0,
            "answer": "Done.\u{1b}[2J"})
    );
    assert!(!json.contains('\u{1b}'), "{json}");
    let timed_out: Value = serde_json::from_str(&Ending::timed_out().json(&id())).expect("JSON");
    assert_eq!(
        timed_out,
        json!({"session_id": "01AB", "reason": "timeout", "exit_code": 124, "answer": null})
    );
}

fn run_starts() -> Value {
    json!({"type": "run.started", "limits": {"requests": 2}})
}

fn run_ends(reason: &str, more: &Value) -> Value {
    let mut ended = json!({"type": "run.ended", "turn_id": "turn_1", "reason": reason});
    let more = more.as_object().expect("an object").clone();
    ended.as_object_mut().expect("an object").extend(more);
    ended
}

/// The records of a run whose one turn answered `text`, and that ended as `ended` says.
fn run(text: &str, ended: Value) -> Vec<Value> {
    [vec![run_starts()], turn("turn_1", text), vec![ended]].concat()
}

#[test]
fn a_run_tells_itself_how_it_ended() {
    let result = json!({"result": {"valid": true, "value": 1}});
    let done = run("1", run_ends("completed", &result));
    for ending in [finished(&done), left(&done)] {
        assert_eq!(code(&ending), ("completed", 0));
        assert_eq!(ending.answer.as_deref(), Some("1"));
        assert_eq!(ending.result, Some(AnswerResult::fits(json!(1))));
    }
    let result = json!({"result": {"valid": false, "errors": [], "answer": "1"}});
    let misfit = left(&run("1", run_ends("completed", &result)));
    assert_eq!(code(&misfit), ("completed", MISFIT));

    // Its turn was over, and its time was up while an agent still worked.
    let stopped_by = json!({"stopped_by": {"plugin": "core.run", "kind": "limit",
        "reason": "time limit reached: 5s, the limit on this run"}});
    let late = left(&run("So far.", run_ends("stopped", &stopped_by)));
    assert_eq!(code(&late), ("stopped", 4));
    assert!(
        late.lines[0].contains("time limit reached"),
        "{:?}",
        late.lines
    );
}

#[test]
fn a_run_that_ended_is_known_however_its_session_did() {
    let agent = json!({"type": "agent.queued", "id": "a1", "label": "tests", "spec": {}});
    let failed = [
        vec![run_starts(), agent, said("go"), starts("turn_1")],
        vec![ends("turn_1", "error"), run_ends("error", &json!({}))],
    ];
    let failed = log(&failed.concat());
    for waited in [Waited::Ended, Waited::Lost] {
        let ending = of(&id(), &failed, &waited);
        assert_eq!(ending.failure.as_deref(), Some("the turn failed"));
        assert_eq!(code(&ending), ("error", 1));
    }
}

#[test]
fn a_run_without_an_end_was_cut_off() {
    let open = [vec![run_starts()], turn("turn_1", "I wait for a job.")].concat();
    let ending = left(&open);
    assert_eq!(code(&ending), ("error", 1));
    assert!(ending.lines[0].contains("ended before it was finished"));
}

#[test]
fn what_came_after_a_run_is_what_counts() {
    let stopped = run("Not yet.", run_ends("interrupted", &json!({})));
    assert_eq!(code(&left(&stopped)), ("interrupted", 3));
    // So does an agent that the stop ended, whose answer nobody asked for any more.
    let cut = json!({"type": "agent.ended", "id": "1", "state": "stopped", "reported": false});
    let stopped = vec![
        said("go"),
        starts("turn_1"),
        queued("1"),
        cut,
        ends("turn_1", "interrupted"),
    ];
    assert_eq!(code(&left(&stopped)), ("interrupted", 3));
    let more = [stopped, turn("turn_2", "Now it is.")].concat();
    let ending = left(&more);
    assert_eq!(code(&ending), ("completed", 0));
    assert_eq!(ending.answer.as_deref(), Some("Now it is."));
}
