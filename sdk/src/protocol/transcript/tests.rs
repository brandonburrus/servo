use super::*;
use crate::NoticeKind;
use crate::protocol::{ForkedFiles, TurnId, TurnReason};

#[test]
fn a_folded_tool_result_carries_the_annotations_of_its_record() {
    let annotations =
        serde_json::json!([{ "plugin": "p", "kind": "attached", "data": { "paths": [] } }]);
    let finished = serde_json::from_value::<EventPayload>(serde_json::json!({
        "type": "tool.finished",
        "call_id": "call_1",
        "duration_ms": 1,
        "exit_code": 0,
        "timed_out": false,
        "interrupted": false,
        "output_inline": "out",
        "output_bytes": 3,
        "output_lines": 1,
        "binary": false,
        "shell_reset": false,
        "annotations": annotations,
    }))
    .unwrap();
    let mut transcript = Transcript::new();

    transcript.apply(&finished);

    let message = serde_json::to_value(&transcript.snapshot().messages[0]).unwrap();
    assert_eq!(message["annotations"], annotations);
}

#[test]
fn the_turns_are_read_without_a_snapshot() {
    let mut transcript = Transcript::new();
    assert!(transcript.turns().is_empty(), "nothing has run");

    transcript.apply(&EventPayload::TurnStarted {
        turn_id: TurnId::from("t1".to_owned()),
    });
    assert_eq!(
        transcript.turns().last().and_then(|turn| turn.reason),
        None,
        "a running turn has no reason yet"
    );
    transcript.apply(&EventPayload::TurnFinished {
        turn_id: TurnId::from("t1".to_owned()),
        reason: TurnReason::Stopped,
        stopped_by: None,
    });

    assert_eq!(transcript.turns(), transcript.snapshot().turns);
    assert_eq!(
        transcript.turns().last().and_then(|turn| turn.reason),
        Some(TurnReason::Stopped)
    );
}

#[test]
fn an_owner_question_is_held_without_its_direction_overrides() {
    let mut transcript = Transcript::new();
    transcript.apply(&EventPayload::QuestionRequested {
        question_id: crate::protocol::QuestionId::from("q_1"),
        call_id: crate::protocol::CallId::from("call_1"),
        question: "delete \u{202e}it?".to_owned(),
        title: Some("\u{2066}Confirm".to_owned()),
        choices: vec!["\u{202e}No".to_owned()],
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: crate::protocol::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    });

    let asked = &transcript.snapshot().questions[0];
    assert_eq!(asked.question, "delete it?");
    assert_eq!(asked.title.as_deref(), Some("Confirm"));
    assert_eq!(asked.choices, ["No"]);
}

#[test]
fn a_notice_enters_no_transcript_or_snapshot() {
    let mut transcript = Transcript::new();
    let before = transcript.snapshot();
    transcript.apply(&EventPayload::Notice {
        kind: NoticeKind::Compaction,
        message: "compacted".to_owned(),
        models: Vec::new(),
    });
    assert!(transcript.is_empty());
    assert_eq!(transcript.snapshot().warnings, before.warnings);
}

fn moved(from: &str, to: &str) -> EventPayload {
    serde_json::from_value(serde_json::json!({"type": "session.moved", "from": from, "to": to}))
        .unwrap()
}

fn said(text: &str) -> EventPayload {
    serde_json::from_value(serde_json::json!({"type": "user.message", "msg_id": text,
        "content": [{"type": "text", "text": text}]}))
    .unwrap()
}

/// What the model is sent about a move, among the messages it is sent.
fn notes(transcript: &Transcript) -> Vec<String> {
    transcript
        .snapshot()
        .messages
        .into_iter()
        .filter_map(|message| match message {
            Message::Developer { content } if content.starts_with(FOLDER_MOVED_NOTE) => {
                Some(content)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_model_is_told_once_with_the_next_message_that_the_folder_changed() {
    let mut transcript = Transcript::new();
    transcript.apply(&said("before"));
    transcript.apply(&moved("/a", "/b"));
    assert!(
        notes(&transcript).is_empty(),
        "not until there is a message"
    );

    transcript.apply(&said("after"));
    transcript.apply(&said("later"));

    let told = notes(&transcript);
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("from /a to /b."), "{told:?}");
    let messages = transcript.snapshot().messages;
    assert!(
        matches!(&messages[1], Message::Developer { .. }),
        "{messages:?}"
    );
}

#[test]
fn two_moves_are_told_as_one_and_a_move_back_is_not_told() {
    let mut twice = Transcript::new();
    twice.apply(&moved("/a", "/b"));
    twice.apply(&moved("/b", "/c"));
    twice.apply(&said("after"));
    assert!(notes(&twice)[0].contains("from /a to /c."));

    let mut back = Transcript::new();
    back.apply(&moved("/a", "/b"));
    back.apply(&moved("/b", "/a"));
    back.apply(&said("after"));
    assert!(notes(&back).is_empty());
}

#[test]
fn a_message_from_elsewhere_is_read_as_one_and_never_as_the_users() {
    let mut transcript = Transcript::new();
    let said = |id: &str, text: &str, steered: bool| EventPayload::OutsideMessage {
        msg_id: MsgId::from(id),
        content: vec![ContentPart::Text {
            text: text.to_owned(),
        }],
        from: "acme/app#7".to_owned(),
        steered,
        queue_id: None,
    };
    let change = transcript.apply(&said("msg_1", "it \u{1b}[31mcrashes", false));
    assert_eq!((change.first_changed, change.appended), (Some(0), 1));
    transcript.apply(&said("msg_2", "still", true));

    let snapshot = transcript.snapshot();
    let read = |text: &str| {
        let text = text.to_owned();
        Message::outside("acme/app#7", vec![ContentPart::Text { text }])
    };
    assert_eq!(snapshot.messages, [read("it crashes"), read("still")]);
    assert!(!transcript.is_steered(&MsgId::from("msg_1")));
    assert!(transcript.is_steered(&MsgId::from("msg_2")));
}

/// The owner's words to an agent that come into a running turn do not open one.
#[test]
fn directions_after_a_steered_notice_are_steered() {
    let notice = |id: &str, steered| EventPayload::DeveloperMessage {
        msg_id: MsgId::from(id),
        content: "the user told an agent".to_owned(),
        trigger: None,
        steered,
        quiet: true,
        prompt_changes: Vec::new(),
    };
    let words = |id: &str| EventPayload::AgentDirections {
        msg_id: MsgId::from(id),
        content: vec![ContentPart::Text {
            text: "go on".to_owned(),
        }],
        directed: vec![1],
    };
    let mut transcript = Transcript::new();
    for event in [
        notice("msg_1", false),
        words("msg_2"),
        notice("msg_3", true),
        words("msg_4"),
    ] {
        transcript.apply(&event);
    }
    assert!(!transcript.is_steered(&MsgId::from("msg_2")));
    assert!(transcript.is_steered(&MsgId::from("msg_4")));
}

#[test]
fn a_message_from_elsewhere_comes_after_word_of_a_move() {
    let mut transcript = Transcript::new();
    transcript.apply(&moved("/a", "/b"));
    transcript.apply(&EventPayload::OutsideMessage {
        msg_id: MsgId::from("msg_1"),
        content: Vec::new(),
        from: "mail".to_owned(),
        steered: false,
        queue_id: None,
    });
    let messages = transcript.snapshot().messages;
    assert!(messages[0].text().starts_with(FOLDER_MOVED_NOTE));
    assert_eq!(messages[1], Message::outside("mail", Vec::new()));
}

/// A shell that saved nothing and one that is new say so where the model reads it.
#[test]
fn a_result_of_a_named_shell_says_so_on_its_first_line() {
    let result = |shell: ShellRecord, new: bool| {
        let mut transcript = Transcript::new();
        transcript.apply(&EventPayload::ToolFinished {
            call_id: "call_1".into(),
            shell_reset: new,
            cwd: None,
            shell,
            outcome: crate::protocol::ExecOutcome::new(100, "one\ntwo\n".to_owned())
                .with_exit_code(Some(0)),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
        let message = serde_json::to_value(&transcript.snapshot().messages[0]).unwrap();
        message["content"][0]["text"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        result(ShellRecord::default(), false),
        "exit=0 0.1s\none\ntwo\n"
    );
    assert_eq!(
        result(ShellRecord::new("py", "/work"), false),
        "exit=0 0.1s shell=py cwd=/work\none\ntwo\n"
    );
    let every = ShellRecord::new("py", "/a\nexit=1")
        .with_replaced(Some("old".to_owned()))
        .with_unsaved(Some("it timed out".to_owned()));
    let result = result(every, true);
    let first = result.lines().next().unwrap();
    assert!(
        first
            .starts_with("exit=0 0.1s shell=py (new; replaced old; state not saved: it timed out)"),
        "{result}"
    );
    assert!(
        first.contains("exit=1"),
        "a folder keeps to the line: {result}"
    );
}

/// A fork with its own worktree hears whose files it has, on its first message and never
/// again, and still when it is moved before that.
#[test]
fn a_fork_is_told_where_it_works_and_what_its_files_are() {
    let fork = ForkWorkspace::own(
        "/a/sub",
        "/w/otter",
        "agents/otter",
        "abc",
        ForkedFiles::Now,
    );
    let put = EventPayload::SessionMoved {
        from: "/a/sub".to_owned(),
        to: "/w/otter/sub".to_owned(),
        fork: Some(fork),
    };
    let mut transcript = Transcript::new();
    transcript.apply(&put);
    transcript.apply(&said("another way"));
    transcript.apply(&moved("/w/otter/sub", "/x"));
    transcript.apply(&said("later"));
    let told = notes(&transcript);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(
        told[0].starts_with(&format!(
            "{FOLDER_MOVED_NOTE} from /a/sub to /w/otter/sub. This session is a fork"
        )),
        "{told:?}"
    );
    assert!(told[0].contains("goes on in /a/sub."), "{told:?}");
    assert!(told[0].contains("on branch agents/otter"), "{told:?}");
    assert!(told[0].contains("ignores were not copied"), "{told:?}");
    assert!(!told[1].contains("fork"), "{told:?}");

    assert!(
        told[0].contains("as those in /a/sub, as they were when the fork was made"),
        "{told:?}"
    );

    let mut moved_on = Transcript::new();
    moved_on.apply(&put);
    moved_on.apply(&moved("/w/otter/sub", "/x"));
    moved_on.apply(&said("another way"));
    let told = notes(&moved_on);
    assert!(
        told[0].contains("from /a/sub to /x. This session is a fork"),
        "{told:?}"
    );
}

/// The names come from files, so what they could do to a screen is taken out.
#[test]
fn a_fork_is_told_which_ignored_files_it_has() {
    let fork = ForkWorkspace::own("/a", "/w", "agents/otter", "abc", ForkedFiles::Now)
        .with_included(vec![".env".to_owned(), "app/\u{1b}x".to_owned()]);
    let mut transcript = Transcript::new();
    transcript.apply(&EventPayload::SessionMoved {
        from: "/a".to_owned(),
        to: "/w".to_owned(),
        fork: Some(fork),
    });
    transcript.apply(&said("another way"));
    let told = notes(&transcript);
    assert!(
        told[0].contains("Files that git ignores were not copied, except .env and app/"),
        "{told:?}"
    );
    assert!(!told[0].contains('\u{1b}'), "{told:?}");
}

/// The first commit on its branch can be work that nobody had committed.
#[test]
fn a_fork_is_told_when_its_branch_starts_with_uncommitted_changes() {
    let told = |base: Option<&str>| {
        let fork = ForkWorkspace::own("/a", "/w", "agents/otter", "abc", ForkedFiles::Now)
            .with_base(base.map(str::to_owned));
        let mut transcript = Transcript::new();
        transcript.apply(&EventPayload::SessionMoved {
            from: "/a".to_owned(),
            to: "/w".to_owned(),
            fork: Some(fork),
        });
        transcript.apply(&said("another way"));
        notes(&transcript).remove(0)
    };
    let sentence = "starts with a commit of the changes that were not committed there";
    assert!(told(Some("def")).contains(sentence));
    assert!(!told(None).contains(sentence));
}

/// The files of an earlier turn are the ones the conversation remembers.
#[test]
fn a_fork_with_the_files_of_its_turn_is_told_so() {
    let fork = ForkWorkspace::own("/a", "/w", "agents/otter", "abc", ForkedFiles::Turn);
    let mut transcript = Transcript::new();
    transcript.apply(&EventPayload::SessionMoved {
        from: "/a".to_owned(),
        to: "/w".to_owned(),
        fork: Some(fork),
    });
    transcript.apply(&said("another way"));
    let told = notes(&transcript);
    assert!(
        told[0].contains("as those in /a, as they were at the end of the conversation above"),
        "{told:?}"
    );
}

/// Names that hold control characters are the project's, and are shown harmless.
#[test]
fn what_a_fork_is_told_has_no_control_characters() {
    let fork = ForkWorkspace::own("/a\u{1b}[31m", "/w", "b\u{1b}[2J", "abc", ForkedFiles::Now);
    let mut transcript = Transcript::new();
    transcript.apply(&EventPayload::SessionMoved {
        from: "/a".to_owned(),
        to: "/w".to_owned(),
        fork: Some(fork),
    });
    transcript.apply(&said("another way"));
    assert!(!notes(&transcript)[0].contains('\u{1b}'));
}

#[test]
fn what_a_hook_told_the_model_is_part_of_the_conversation() {
    let record = serde_json::json!({"type": "hook.context", "msg_id": "m1",
        "event": "tool_after", "handler": "command#0", "name": "a.sh", "content": "words"});
    let payload: EventPayload = serde_json::from_value(record.clone()).expect("an event");
    assert_eq!(
        serde_json::to_value(&payload).expect("it serializes"),
        record
    );

    let mut transcript = Transcript::default();
    transcript.apply(&payload);
    let content = "words".to_owned();
    assert_eq!(transcript.entries()[0].message, Message::Report { content });
    assert_eq!(transcript.entries()[0].id, Some(MsgId::from("m1")));
}

#[test]
fn a_command_that_became_a_job_is_no_error_and_says_where_it_went() {
    let finished = |output: &str| EventPayload::ToolFinished {
        call_id: crate::CallId::from("call_1"),
        shell_reset: false,
        shell: crate::protocol::ShellRecord::default(),
        cwd: None,
        outcome: ExecOutcome::new(120_000, output.to_owned()).with_job(Some("3".to_owned())),
        parts: Vec::new(),
        annotations: Vec::new(),
    };
    let note = "running job=3 120.0s\n[This command reached the default time limit, so it goes on \
                as background job 3. Nothing was stopped. A wake is armed for it, so you can \
                safely end your turn. `job logs 3` shows its output and `job kill 3` stops it.]";
    for (output, text) in [
        ("", note.to_owned()),
        ("\u{1b}[1mso far\u{1b}[0m\n", format!("{note}\nso far\n")),
    ] {
        let event = finished(output);
        let written = serde_json::to_value(&event).unwrap();
        assert_eq!(written["job"], "3");
        assert!(written.get("exit_code").is_none());
        assert_eq!(
            serde_json::from_value::<EventPayload>(written).unwrap(),
            event
        );

        let mut transcript = Transcript::new();
        transcript.apply(&event);
        let message = serde_json::to_value(&transcript.snapshot().messages[0]).unwrap();
        assert_eq!(message["content"][0]["text"], text);
        assert_ne!(message["is_error"], true);
    }
}

fn reply(id: &str, calls: &[&str], interrupted: bool) -> EventPayload {
    let calls = calls.iter().map(|call| {
        serde_json::json!({
            "type": "tool_call", "call_id": call, "name": "bash", "arguments_raw": "{}",
        })
    });
    let blocks: Vec<_> = std::iter::once(serde_json::json!({"type": "text", "text": id}))
        .chain(calls)
        .collect();
    serde_json::from_value(serde_json::json!({
        "type": "model.response", "req_id": "r", "msg_id": id, "blocks": blocks,
        "interrupted": interrupted, "finish_reason": "stop", "latency_ms": 1,
        "usage": {"input_tokens": 1, "output_tokens": 1},
    }))
    .unwrap()
}

fn result(call: &str) -> EventPayload {
    EventPayload::ToolVetoed {
        call_id: crate::CallId::from(call),
        plugin: "guard".to_owned(),
        reason: "no".to_owned(),
        content: None,
    }
}

/// How many calls each message holds, with a result as -1.
fn calls_held(events: &[EventPayload]) -> Vec<i32> {
    let mut transcript = Transcript::new();
    for event in events {
        transcript.apply(event);
    }
    let held = |message: &Message| match message {
        Message::Assistant { blocks, .. } => blocks
            .iter()
            .filter(|block| matches!(block, AssistantBlock::ToolCall(_)))
            .count()
            .try_into()
            .unwrap(),
        Message::Tool { .. } => -1,
        _ => 0,
    };
    let read = transcript.messages().iter().map(held).collect();
    assert_eq!(transcript.snapshot().messages, transcript.messages());
    assert_eq!(transcript.clone().into_snapshot(), transcript.snapshot());
    read
}

/// A log can end between a reply that was cut short and the result of its call, which
/// opening the session writes. The call has to be there then, or no provider takes it.
#[test]
fn a_result_that_comes_after_a_log_was_read_brings_its_call_back() {
    let mut cut = serde_json::to_value(reply("a", &["one", "two"], true)).unwrap();
    cut["seq"] = 1.into();
    let events = vec![serde_json::from_value::<Event>(cut).unwrap()];
    let mut transcript = Transcript::from_events(events);
    let calls = |transcript: &Transcript| match &transcript.messages()[0] {
        Message::Assistant { blocks, .. } => blocks.len() - 1,
        _ => panic!("a reply"),
    };
    assert_eq!(calls(&transcript), 0);
    let change = transcript.apply(&result("two"));
    assert_eq!(change.first_changed, Some(0));
    assert_eq!(calls(&transcript), 1);
}

/// Ids repeat in a session, so an older result of the same id answers nothing.
#[test]
fn a_result_is_paired_with_the_newest_call_of_its_id() {
    let first = [reply("a", &["x"], false), result("x")];
    let again = reply("b", &["x"], true);
    let mut events = first.to_vec();
    events.push(again);
    assert_eq!(calls_held(&events), [1, -1, 0]);
    events.push(result("x"));
    assert_eq!(calls_held(&events), [1, -1, 1, -1]);
    // Two of one id in one reply are two calls.
    let twice = [reply("c", &["x", "x"], true), result("x"), result("x")];
    assert_eq!(calls_held(&twice[..2]), [1, -1]);
    assert_eq!(calls_held(&twice), [2, -1, -1]);
}

/// What a session holds of its own does not grow with every interrupt.
#[test]
fn a_reply_is_let_go_once_all_its_calls_have_a_result() {
    let mut transcript = Transcript::new();
    transcript.apply(&reply("a", &[], true));
    transcript.apply(&reply("b", &["x"], true));
    assert_eq!(transcript.waiting.len(), 1);
    transcript.apply(&result("x"));
    assert!(transcript.waiting.is_empty());
}
