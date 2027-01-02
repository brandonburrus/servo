use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::connection::McpViewFacts;
use servo_agent_plugin_sdk::protocol::{
    CommandFacts, CommandNews, CriticFacts, GoalFacts, NoticeKind, PlanFacts, PlanNote, PlanState,
    WorkflowFacts, WorkflowGiven, WorkflowNews,
};
use servo_agent_plugin_sdk::view::{
    BlockKind, BlockPart, BlockState, CanvasNote, CommandBlock, CommandState, NoteAbout, PullNote,
    ReplyBlock,
};
use servo_agent_plugin_sdk::{
    ErrorKind, EventPayload, GrantRequest, MemoryDid, MemoryTouch, TurnReason, WorkflowState,
    memory_annotation,
};

use super::*;

/// What a session wrote, in order. What has no `seq` is in no log.
#[derive(Default)]
pub(crate) struct Script {
    pub(crate) events: Vec<Event>,
    seq: u64,
    requests: u64,
}

impl Script {
    /// A session that has begun.
    pub(crate) fn new() -> Self {
        let mut script = Self::default();
        script.log(json!({
            "type": "session.created", "schema_version": 11, "session_id": "one", "depth": 0,
            "cwd": "/work", "model": "large", "provider": "maker", "api": "chat",
            "executor": "local", "servo_version": "0", "plugins": [],
            "system_prompt_sha256": "00", "system_prompt_blob": "00",
        }));
        script
    }

    /// The `seq` of the event it wrote.
    pub(crate) fn log(&mut self, payload: Value) -> u64 {
        self.seq += 1;
        let mut payload = payload;
        payload["seq"] = self.seq.into();
        let (minutes, seconds) = (self.seq / 60, self.seq % 60);
        payload["ts"] = format!("2026-12-28T10:{minutes:02}:{seconds:02}.000Z").into();
        let event = serde_json::from_value(payload.clone());
        self.events
            .push(event.unwrap_or_else(|error| panic!("{error}: {payload}")));
        assert!(
            !matches!(
                self.events.last().expect("one").payload,
                EventPayload::Unknown { .. }
            ),
            "{payload}"
        );
        self.seq
    }

    pub(crate) fn pass(&mut self, payload: Value) {
        let payload = serde_json::from_value(payload).expect("a transient event");
        self.events.push(Event::transient(payload));
    }

    pub(crate) fn says(&mut self, text: &str) -> u64 {
        let id = format!("m{}", self.seq);
        let content = json!([{"type": "text", "text": text}]);
        self.log(json!({"type": "user.message", "msg_id": id, "content": content}))
    }

    pub(crate) fn turn(&mut self, id: &str) -> u64 {
        self.log(json!({"type": "turn.started", "turn_id": id}))
    }

    pub(crate) fn over(&mut self, id: &str) -> u64 {
        self.log(json!({"type": "turn.finished", "turn_id": id, "reason": "completed"}))
    }

    fn asks(&mut self) -> u64 {
        self.requests += 1;
        let id = self.request();
        self.log(json!({
            "type": "model.request", "turn_id": "t", "req_id": id, "attempt": 1,
            "provider": "maker", "api": "chat", "encoder_version": 1, "model": "large",
            "cache_markers": false, "dialect": {}, "message_ids": [], "message_count": 0,
            "message_ids_hash": 0, "context_edits": 0, "params": {},
            "system_prompt_sha256": "00", "body_sha256": "00", "body_len": 0,
        }))
    }

    fn request(&self) -> String {
        format!("r{}", self.requests)
    }

    fn answers(&mut self, blocks: Value) -> u64 {
        self.answers_with(blocks, json!({}))
    }

    fn answers_with(&mut self, blocks: Value, with: Value) -> u64 {
        let mut answer = json!({
            "type": "model.response", "req_id": self.request(), "msg_id": "a",
            "blocks": blocks, "finish_reason": "stop", "latency_ms": 1, "interrupted": false,
            "usage": {"input_tokens": 10, "output_tokens": 2},
        });
        for (name, value) in with.as_object().expect("fields") {
            answer[name] = value.clone();
        }
        self.log(answer)
    }

    fn piece(&mut self, piece: Value) {
        let mut delta = json!({"type": "model.delta", "req_id": self.request()});
        for (name, value) in piece.as_object().expect("fields") {
            delta[name] = value.clone();
        }
        self.pass(delta);
    }

    fn starts(&mut self, call: &str, command: &str) -> u64 {
        self.log(json!({
            "type": "tool.started", "call_id": call, "description": "", "command": command,
            "timeout_s": 1,
        }))
    }

    fn ends(&mut self, call: &str, outcome: Value) -> u64 {
        self.ends_with(call, outcome, json!([]))
    }

    fn ends_with(&mut self, call: &str, outcome: Value, annotations: Value) -> u64 {
        let mut ended = json!({
            "timed_out": false, "interrupted": false, "duration_ms": 7, "output_inline": "",
            "output_bytes": 0, "output_lines": 0, "binary": false, "exit_code": 0,
        });
        for (name, value) in outcome.as_object().expect("fields") {
            ended[name] = value.clone();
        }
        ended["type"] = "tool.finished".into();
        ended["call_id"] = call.into();
        ended["shell_reset"] = false.into();
        ended["annotations"] = annotations;
        self.log(ended)
    }

    /// A turn that runs `command`, which ends as `outcome`, and gives the block of it.
    fn runs(&mut self, command: &str, outcome: Value) -> CommandBlock {
        self.turn("t");
        let asked = self.asks();
        self.answers(json!([call("c", command)]));
        self.starts("c", command);
        self.ends("c", outcome);
        self.over("t");
        let block = self.block(BlockId::new(asked, 0));
        command_of(&block).clone()
    }

    pub(crate) fn logged(&self) -> Vec<Event> {
        let logged = self.events.iter().filter(|event| event.seq().is_some());
        logged.cloned().collect()
    }

    /// The conversation once all of it was said, which is checked to be the same however it
    /// is read.
    fn blocks(&self) -> Vec<Block> {
        same_however_it_is_read(&self.events)
    }

    fn block(&self, id: BlockId) -> Block {
        let found = self.blocks().into_iter().find(|block| block.id == id);
        found.unwrap_or_else(|| panic!("no block {id}"))
    }

    /// Of each block, its kind and its line.
    fn lines(&self) -> Vec<String> {
        let line = |block: &Block| {
            let kind = serde_json::to_value(&block.kind).expect("JSON");
            format!("{}: {}", kind["kind"].as_str().expect("a kind"), block.text)
        };
        self.blocks().iter().map(line).collect()
    }
}

/// A session in which most things happen, and nothing is left open.
pub(crate) fn a_session() -> Script {
    let mut script = Script::new();
    script.says("Go");
    script.turn("t1");
    script.asks();
    script.piece(json!({"text": "Half a rep"}));
    script.piece(json!({"text": "ly"}));
    script.log(json!({
        "type": "model.retry", "req_id": script.request(), "attempt": 1,
        "error_kind": "overloaded", "retry_in_ms": 1,
    }));
    script.asks();
    for piece in [
        json!({"reasoning": "Let me "}),
        json!({"reasoning": "think"}),
        json!({"text": "I will"}),
        json!({"text": " look"}),
        json!({"tool_call_delta": {"index": 0, "id": "a", "name": "bash", "arguments": ""}}),
        json!({"tool_call_delta": {"index": 0, "arguments": "{\"command\": \"ls"}}),
        json!({"tool_call_delta": {"index": 0, "arguments": " -l\"}"}}),
    ] {
        script.piece(piece);
    }
    script.answers(json!([
        {"type": "reasoning", "text": "Let me think"},
        {"type": "text", "text": "I will look"},
        call("a", "ls -l"),
        call("b", "make"),
    ]));
    script.starts("a", "ls -l");
    script.pass(json!({"type": "tool.output", "call_id": "a", "data": "one\n"}));
    script.pass(json!({"type": "tool.output", "call_id": "a", "data": "two\n"}));
    script.log(json!({
        "type": "permission.requested", "permission_id": "p", "call_id": "b", "line": "make",
        "items": [],
    }));
    script.log(json!({
        "type": "permission.resolved", "permission_id": "p", "answer": "once", "by": "user",
    }));
    script.starts("b", "make");
    let printed = json!({
        "output_inline": "one\ntwo\n", "output_bytes": 8, "output_lines": 2,
    });
    script.ends("a", printed);
    script.pass(json!({"type": "tool.output", "call_id": "b", "data": "built\n"}));
    script.log(json!({
        "type": "shell.started", "shell_id": "s", "command": "pwd", "timeout_s": 1,
    }));
    script.pass(json!({"type": "shell.output", "shell_id": "s", "data": "/work\n"}));
    script.ends("b", json!({"exit_code": 2}));
    script.over("t1");
    script.log(json!({
        "type": "shell.finished", "shell_id": "s", "msg_id": "m", "command": "pwd",
        "timed_out": false, "interrupted": false, "duration_ms": 7, "exit_code": 0,
        "output_inline": "/work\n", "output_bytes": 6, "output_lines": 1, "binary": false,
    }));
    script.says("More");
    script.turn("t2");
    script.asks();
    script.piece(json!({"text": "Done"}));
    script.answers(json!([{"type": "text", "text": "Done."}]));
    script.over("t2");
    script
}

fn call(id: &str, command: &str) -> Value {
    let arguments = json!({"command": command}).to_string();
    json!({"type": "tool_call", "call_id": id, "name": "bash", "arguments_raw": arguments})
}

fn command_of(block: &Block) -> &CommandBlock {
    match &block.kind {
        BlockKind::Command(it) | BlockKind::Shell(it) => it,
        other => panic!("not a command: {other:?}"),
    }
}

fn read(wanted: Wanted, log: &[Event]) -> BlockPage {
    let seqs = wanted.events();
    wanted.made(seqs.iter().map(|seq| &log[*seq as usize - 1]))
}

/// A surface that is there from the start and is told every change.
fn watched(events: &[Event]) -> (Fold, Vec<Block>) {
    let mut fold = Fold::default();
    let mut shown: BTreeMap<u64, Block> = BTreeMap::new();
    let mut log = Vec::new();
    for event in events {
        if event.seq().is_some() {
            log.push(event.clone());
        }
        for said in fold.watched(event) {
            match said {
                Said::Block(block) => {
                    shown.insert(block.order, Arc::unwrap_or_clone(block));
                }
                Said::Again(id) => {
                    let page = read(fold.one(id), &log);
                    shown.extend(page.blocks.into_iter().map(|block| (block.order, block)));
                }
                Said::Text { id, part, add } => {
                    let block = shown.get_mut(&id.order()).expect("it was told of");
                    grow(block, part, &add);
                }
                Said::Removed(id) => {
                    shown.remove(&id.order());
                }
                Said::Plan(_) => {}
            }
        }
    }
    (fold, shown.into_values().collect())
}

pub(crate) fn grow(block: &mut Block, part: BlockPart, add: &str) {
    match (&mut block.kind, part) {
        (BlockKind::Reply(it), BlockPart::Markdown) => it.markdown.push_str(add),
        (BlockKind::Thought(it), BlockPart::Markdown) => it.markdown.push_str(add),
        (BlockKind::Command(it), BlockPart::Command) => it.command.push_str(add),
        (BlockKind::Command(it) | BlockKind::Shell(it), BlockPart::Output) => {
            it.output.as_mut().expect("it has some").end.push_str(add);
        }
        (kind, part) => panic!("{part:?} of {kind:?}"),
    }
}

/// The blocks of `events`, after checking that these agree: what a surface was told, what the
/// log alone says, and pages of any size.
fn same_however_it_is_read(events: &[Event]) -> Vec<Block> {
    let log: Vec<Event> = events
        .iter()
        .filter(|it| it.seq().is_some())
        .cloned()
        .collect();
    let (live, shown) = watched(events);
    assert_eq!(
        read(live.page(BlocksFrom::Newest, 1_000), &log).blocks,
        shown
    );

    let mut stored = Fold::default();
    log.iter().for_each(|event| stored.apply(event));
    let whole = read(stored.page(BlocksFrom::Newest, 1_000), &log).blocks;
    let finished = shown.iter().all(|block| block.state == BlockState::Done);
    if finished {
        assert_eq!(whole, shown, "the log says the same");
        assert!(stored.held_none(), "nothing finished stays in memory");
    }
    for limit in [1, 2, 7] {
        let (mut back, mut on) = (Vec::new(), Vec::new());
        let mut from = BlocksFrom::Newest;
        loop {
            let page = read(stored.page(from, limit), &log);
            let Some(first) = page.blocks.first() else {
                break;
            };
            from = BlocksFrom::Before(first.id);
            let older = page.older;
            back.splice(0..0, page.blocks);
            if !older {
                break;
            }
        }
        assert_eq!(back, whole, "back, {limit} at a time");
        let mut from = BlocksFrom::After(BlockId::new(0, 0));
        loop {
            let page = read(stored.page(from, limit), &log);
            let newer = page.newer;
            on.extend(page.blocks);
            match on.last() {
                Some(last) if newer => from = BlocksFrom::After(last.id),
                _ => break,
            }
        }
        assert_eq!(on, whole, "on, {limit} at a time");
    }
    // Any single block, whatever stands around it.
    for block in &whole {
        assert_eq!(
            read(stored.one(block.id), &log).blocks,
            std::slice::from_ref(block)
        );
    }
    shown
}

#[test]
fn the_logs_of_every_release_read_the_same_in_every_way() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/logs");
    let mut read = 0;
    for file in std::fs::read_dir(folder).expect("the logs") {
        let path = file.expect("a file").path();
        if path.extension().is_none_or(|it| it != "jsonl") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read");
        let events = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("an event"));
        let blocks = same_however_it_is_read(&events.collect::<Vec<_>>());
        let kinds = |kind: fn(&BlockKind) -> bool| blocks.iter().any(|it| kind(&it.kind));
        assert!(kinds(|kind| matches!(kind, BlockKind::User(_))), "{path:?}");
        assert!(
            kinds(|kind| matches!(kind, BlockKind::TurnEnd(_))),
            "{path:?}"
        );
        read += 1;
    }
    assert!(read > 10, "{read}");
}

#[test]
fn a_reply_that_is_written_piece_by_piece_ends_as_the_log_has_it() {
    let mut script = Script::new();
    script.says("Hello\nthere");
    script.turn("t");
    let asked = script.asks();
    script.piece(json!({"reasoning": "Let me "}));
    script.piece(json!({"reasoning": "think"}));
    script.piece(json!({"text": "\n"}));
    script.piece(json!({"text": "I will"}));
    script.piece(json!({"text": " look"}));

    let (fold, shown) = watched(&script.events);
    let kinds: Vec<_> = shown[1..].iter().map(|it| (it.id, it.state)).collect();
    let (thought, reply) = (BlockId::new(asked, 0), BlockId::new(asked, 1));
    assert_eq!(
        kinds,
        [(thought, BlockState::Done), (reply, BlockState::Live)]
    );
    assert!(
        matches!(&shown[2].kind, BlockKind::Reply(ReplyBlock { markdown, .. }) if markdown == "\nI will look")
    );
    assert_eq!(fold.position(), script.seq);

    let piece = |index: u32, id: Option<&str>, arguments: &str| {
        let name = id.map(|_| "bash");
        json!({"tool_call_delta": {"index": index, "id": id, "name": name, "arguments": arguments}})
    };
    script.piece(piece(0, Some("a"), ""));
    script.piece(piece(0, None, r#"{"command": "ls"#));
    script.piece(piece(1, Some("b"), r#"{"command": "pwd", "#));
    script.piece(piece(0, None, r#" -l", "description": "List"#));
    let (_, shown) = watched(&script.events);
    let written = command_of(&shown[3]);
    assert_eq!(written.command, "ls -l");
    assert_eq!(written.description.as_deref(), Some("List"));
    assert_eq!(written.ran, CommandState::Writing);
    assert_eq!(command_of(&shown[4]).command, "pwd");

    script.answers_with(
        json!([
            {"type": "reasoning", "text": "Let me think."},
            {"type": "text", "text": "I will look."},
            call("a", "ls -l"),
        ]),
        json!({"thought_ms": 1200, "finish_reason": "tool_calls"}),
    );
    let (_, shown) = watched(&script.events);
    assert_eq!(shown.len(), 4, "the call that is not in the reply is gone");
    assert_eq!(command_of(&shown[3]).ran, CommandState::Waiting);
    script.starts("a", "ls -l");
    script.pass(json!({"type": "tool.output", "call_id": "a", "data": "\u{1b}[31mone\u{1b}"}));
    script.pass(json!({"type": "tool.output", "call_id": "a", "data": "[0m\ntwo\n"}));
    let (_, shown) = watched(&script.events);
    let printed = command_of(&shown[3]).output.as_ref().expect("it printed");
    assert_eq!(printed.end, "one\ntwo\n");

    script.ends(
        "a",
        json!({"output_inline": "one\ntwo\n", "output_bytes": 8, "output_lines": 2}),
    );
    script.over("t");
    assert_eq!(
        script.lines(),
        [
            "user: Hello",
            "thought: Thought",
            "reply: I will look.",
            "command: ls -l",
            "turn_end: The turn ended",
        ]
    );
    let blocks = script.blocks();
    assert_eq!(blocks[1].counts.thought_ms, 1200);
    assert_eq!(blocks[3].counts.commands, 1);
    let turns: Vec<_> = blocks
        .iter()
        .map(|it| it.turn.as_ref().map(|it| it.as_str()))
        .collect();
    assert_eq!(
        turns,
        [Some("t"); 5],
        "the message that opened the turn is of it too"
    );
    let folds: Vec<bool> = blocks.iter().map(|it| it.folds).collect();
    assert_eq!(folds, [false, true, false, true, false]);
    assert_eq!(blocks[3].seq, Some(Seqs::new(asked, script.seq - 1)));
    let BlockKind::TurnEnd(end) = &blocks[4].kind else {
        panic!("{:?}", blocks[4]);
    };
    assert_eq!((end.input_tokens, end.output_tokens), (10, 2));
    assert_eq!(end.took_ms, Some(5_000));
    assert_eq!(end.messages.len(), 1);
}

#[test]
fn what_an_attempt_wrote_goes_when_the_next_one_starts() {
    let mut script = Script::new();
    script.says("Go");
    script.turn("t");
    script.asks();
    script.piece(json!({"text": "Half a"}));
    script.log(json!({
        "type": "model.retry", "req_id": script.request(), "attempt": 1,
        "error_kind": "overloaded", "retry_in_ms": 1,
    }));
    assert_eq!(script.lines(), ["user: Go"]);
    script.asks();
    script.piece(json!({"text": "Half again"}));
    script.log(json!({
        "type": "model.error", "req_id": script.request(), "error_kind": "overloaded",
        "message": "too busy",
    }));
    // The same words, which a person has read already.
    script.log(json!({"type": "session.warning", "code": "turn.failed", "message": "too busy"}));
    script.log(json!({"type": "turn.finished", "turn_id": "t", "reason": "error"}));
    assert_eq!(
        script.lines(),
        [
            "user: Go",
            "failure: the model failed: too busy",
            "turn_end: The turn failed"
        ]
    );
    let blocks = script.blocks();
    assert!(matches!(&blocks[1].kind, BlockKind::Failure(it) if it.retryable && it.hint.is_some()));
}

#[test]
fn a_failure_says_what_went_wrong_and_which_model_it_is_about() {
    let mut script = Script::new();
    script.says("Go");
    script.turn("t");
    script.asks();
    script.log(json!({
        "type": "model.error", "req_id": script.request(), "error_kind": "invalid_key",
        "status": 401, "message": "no such key",
    }));
    script.log(json!({"type": "turn.finished", "turn_id": "t", "reason": "error"}));
    let blocks = script.blocks();
    let BlockKind::Failure(failure) = &blocks[1].kind else {
        panic!("{:?}", blocks[1]);
    };
    assert_eq!(
        failure.cause.as_ref().map(ErrorKind::as_str),
        Some("invalid_key")
    );
    assert!(failure.provider.is_some() && failure.model.is_some());
    assert!(!failure.retryable);
}

#[test]
fn a_reply_that_was_cut_says_so() {
    let mut script = Script::new();
    script.turn("t");
    let asked = script.asks();
    let half = json!([{"type": "text", "text": "Half"}]);
    script.answers_with(half, json!({"interrupted": true}));
    script.log(json!({"type": "turn.finished", "turn_id": "t", "reason": "interrupted"}));
    let block = script.block(BlockId::new(asked, 0));
    assert!(
        matches!(&block.kind, BlockKind::Reply(it) if it.cut.as_deref() == Some("interrupted"))
    );
}

#[test]
fn each_way_a_command_can_end_has_a_state_of_its_own() {
    let ran = |outcome: Value| Script::new().runs("make", outcome);
    assert_eq!(ran(json!({})).ran, CommandState::Ok);
    let failed = ran(json!({"exit_code": 2, "output_inline": "no", "output_bytes": 2}));
    assert_eq!(
        (failed.ran, failed.exit_code),
        (CommandState::Failed, Some(2))
    );
    assert_eq!(failed.output.expect("it printed").end, "no");
    let stopped = ran(json!({"exit_code": null, "interrupted": true}));
    assert_eq!(stopped.ran, CommandState::Stopped);
    let job = ran(json!({"exit_code": null, "job": "3"}));
    assert_eq!(
        (job.ran, job.job.as_deref()),
        (CommandState::Job, Some("3"))
    );

    // One whose arguments made no sense was never started.
    let mut script = Script::new();
    script.turn("t");
    let asked = script.asks();
    script.answers(json!([call("c", "")]));
    script.ends(
        "c",
        json!({"exit_code": 2, "output_inline": "no command was given"}),
    );
    script.over("t");
    let block = script.block(BlockId::new(asked, 0));
    let command = command_of(&block);
    assert_eq!(
        (command.ran, &command.output),
        (CommandState::Failed, &None)
    );
    let problem = command.problem.as_ref().expect("it says why");
    assert_eq!(problem.message, "no command was given");
    assert!(!block.folds, "a failure is not folded away");
}

#[test]
fn a_refused_command_says_why_and_one_that_the_reviewer_held_back_is_not_shown() {
    let mut script = Script::new();
    script.turn("t");
    let asked = script.asks();
    script.answers(json!([
        call("a", "rm -r /"),
        call("b", "curl x"),
        call("c", "make")
    ]));
    let vetoed = |call: &str, plugin: &str| json!({"type": "tool.vetoed", "call_id": call, "plugin": plugin, "reason": "it is denied"});
    script.log(vetoed("a", "permissions"));
    script.log(json!({
        "type": "permission.reviewed", "call_id": "b", "line": "curl x", "context": "commands",
        "answers": [], "result": "flag", "wording": 1, "latency_ms": 1,
    }));
    script.log(vetoed("b", "permissions"));
    script.log(vetoed("c", "guard"));
    script.over("t");
    let blocks = script.blocks();
    let problems: Vec<_> = blocks[..2]
        .iter()
        .map(|block| {
            assert_eq!(command_of(block).ran, CommandState::Refused);
            let problem = command_of(block).problem.as_ref().expect("it says why");
            (block.id.place(), problem.message.as_str())
        })
        .collect();
    assert_eq!(
        problems,
        [
            (0, "it is denied"),
            (2, "guard refused a command: it is denied")
        ]
    );
    assert_eq!(blocks[0].id.seq(), asked);
    assert_eq!(blocks.len(), 3);
}

#[test]
fn a_command_that_loads_a_skill_becomes_that_skill() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.answers(json!([call("a", "skill review"), call("b", "skill gone")]));
    script.starts("a", "skill review");
    script.ends("a", json!({}));
    script.starts("b", "skill gone");
    script.ends("b", json!({"exit_code": 1}));
    script.over("t");
    assert_eq!(
        script.lines(),
        [
            "skill: Loaded the skill review",
            "command: skill gone",
            "turn_end: The turn ended",
        ]
    );
    assert_eq!(script.blocks()[0].counts.skills, 1);
}

#[test]
fn a_command_says_which_memories_it_loaded_and_saved() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    let lines = [
        "memory show port",
        "ls && memory show port",
        "memory rm port",
    ];
    let calls: Vec<Value> = lines.iter().map(|line| call(line, line)).collect();
    script.answers(json!(calls));
    let loaded = MemoryTouch::new(MemoryDid::Loaded, "port", "Staging is on port 8443");
    let mut said = memory_annotation(&[loaded]);
    said.plugin = "memory".to_owned();
    let said = serde_json::to_value(said).expect("an annotation");
    for (line, exit_code) in lines.into_iter().zip([0, 0, 1]) {
        script.starts(line, line);
        script.ends_with(line, json!({"exit_code": exit_code}), json!([said]));
    }
    script.over("t");
    assert_eq!(
        script.lines()[..3],
        [
            "command: Loaded 1 memory: Staging is on port 8443",
            "command: ls && memory show port",
            "command: memory rm port",
        ]
    );
    let counts: Vec<_> = script.blocks()[..3]
        .iter()
        .map(|block| (block.counts.commands, block.counts.memories.total()))
        .collect();
    assert_eq!(counts, [(0, 1), (1, 1), (0, 1)]);
}

#[test]
fn what_a_conversation_starts_with_is_no_block() {
    let mut script = Script::new();
    script.log(json!({
        "type": "hook.context", "msg_id": "m1", "event": "session_start",
        "handler": "memory", "name": "memory", "content": "notes",
    }));
    assert!(script.lines().is_empty());
}

#[test]
fn a_command_counts_what_it_did_in_the_browser() {
    let mut script = Script::new();
    script.turn("t");
    let asked = script.asks();
    script.answers(json!([call("c", "sh all.sh")]));
    script.starts("c", "sh all.sh");
    let picture = json!({
        "type": "image", "media_type": "image/jpeg", "blob": format!("sha256:{}", "a".repeat(64)),
        "name": "page.jpg",
    });
    for (id, words, decision, exit) in [
        ("i0", vec!["open", "localhost:5173"], None, 0),
        ("i1", vec!["picture"], None, 0),
        ("i2", vec!["click", "e1"], Some("once"), 0),
        ("i3", vec!["click", "e2"], Some("deny"), 1),
        ("i4", vec!["click", "e3"], None, 0),
        ("i5", vec!["read", "--help"], None, 0),
    ] {
        script.log(json!({
            "type": "command.invoked", "call_id": "c", "invocation_id": id,
            "name": "browser", "argv": words,
        }));
        if let Some(decision) = decision {
            script.log(json!({
                "type": "grant.requested", "grant_id": id, "call_id": "c",
                "request": {
                    "type": "download", "site": "a.example", "address": "https://a.example/a.zip",
                    "name": "a.zip", "size": 3,
                },
            }));
            script.log(json!({
                "type": "grant.resolved", "grant_id": id, "decision": decision, "by": "user",
            }));
        }
        script.log(json!({
            "type": "command.finished", "invocation_id": id, "exit_code": exit, "duration_ms": 1,
        }));
    }
    script.ends("c", json!({ "parts": [picture] }));
    script.over("t");
    let block = script.block(BlockId::new(asked, 0));
    let counts = block.counts;
    assert_eq!(
        (counts.browser, counts.pictures, counts.downloads),
        (2, 1, 1)
    );
    assert_eq!(counts.commands, 0);
    let BlockKind::Command(it) = &block.kind else {
        panic!("{block:?}");
    };
    assert_eq!(it.pictures.len(), 1);
}

#[test]
fn a_command_counts_what_the_commands_inside_it_did() {
    let mut script = Script::new();
    script.turn("t");
    let asked = script.asks();
    script.answers(json!([call("c", "sh all.sh")]));
    script.starts("c", "sh all.sh");
    let mut ends = Vec::new();
    let inside = |script: &mut Script, id: usize, name: &str, argv: &[&str]| {
        script.log(json!({
            "type": "command.invoked", "call_id": "c", "invocation_id": format!("i{id}"),
            "name": name, "argv": argv,
        }));
        json!({
            "type": "command.finished", "invocation_id": format!("i{id}"), "exit_code": 0,
            "duration_ms": 1,
        })
    };
    ends.push(inside(&mut script, 0, "job", &["start", "make"]));
    ends.push(inside(&mut script, 1, "job", &["start", "--help"]));
    for id in 2..30 {
        ends.push(inside(&mut script, id, "mcp-linear", &["search"]));
    }
    ends.insert(0, inside(&mut script, 30, "fetch", &["https://a.com"]));
    ends.insert(0, inside(&mut script, 31, "fetch", &["--help"]));
    script.ends("c", json!({}));
    let last = ends.pop().expect("one");
    for end in ends {
        script.log(end);
    }
    script.over("t");
    // The last one is slow, and nothing of the turn is in memory any more.
    script.log(last);
    let block = script.block(BlockId::new(asked, 0));
    let counts = block.counts;
    assert_eq!((counts.jobs, counts.mcp_calls, counts.commands), (1, 28, 0));
    assert_eq!(counts.web_pages, 1);
    let servo = &command_of(&block).servo;
    assert_eq!(servo.len(), 8, "the first are told by name");
    assert_eq!(servo[2].name, "mcp-linear");
    assert_eq!(servo[2].action.as_deref(), Some("search"));
}

#[test]
fn what_has_to_be_read_before_an_answer_comes_with_the_question() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.answers(json!([call("c", "automation")]));
    script.starts("c", "automation");
    let page = json!({
        "path": ["Proposed automation", "news"], "about": "Tell the news",
        "sections": [{"title": "Task", "lines": [{"type": "text", "text": "a \u{202e}b"}]}],
    });
    script.log(json!({
        "type": "question.requested", "question_id": "q1", "call_id": "c",
        "question": "Turn it on?", "choices": ["Save", "No"], "page": page,
    }));
    let blocks = script.blocks();
    let BlockKind::Question(asked) = &blocks[1].kind else {
        panic!("{:?}", blocks[1]);
    };
    assert_eq!(serde_json::to_value(&asked.page).unwrap(), page);
}

/// A step of a workflow asks beside the turn, so its question names no call that is there.
#[test]
fn a_question_that_no_call_asked_outlives_the_turn() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.log(json!({
        "type": "question.requested", "question_id": "q1", "call_id": "own",
        "question": "Which one?", "choices": ["a", "b"],
        "is_beside": true,
    }));
    script.log(json!({"type": "turn.finished", "turn_id": "t", "reason": "completed"}));
    let question = |script: &mut Script| {
        let blocks = script.blocks();
        let mut asked = blocks.iter();
        let asked = asked.find(|block| matches!(block.kind, BlockKind::Question(_)));
        asked.expect("a question").state
    };
    assert_eq!(question(&mut script), BlockState::Live);
    script.log(json!({
        "type": "question.resolved", "question_id": "q1", "outcome": "answered",
    }));
    assert_eq!(question(&mut script), BlockState::Done);
}

/// The model goes on without the answer, so much can follow the question.
#[test]
fn the_newest_page_has_what_waits_before_it() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.log(json!({
        "type": "question.requested", "question_id": "q1", "call_id": "own",
        "question": "What is it called?", "later": true,
    }));
    script.log(json!({"type": "turn.finished", "turn_id": "t", "reason": "completed"}));
    script.says("Go on");
    let waiting = |script: &Script, from| {
        let mut fold = Fold::default();
        script.events.iter().for_each(|event| fold.apply(event));
        let page = read(fold.page(from, 1), &script.events);
        (page.blocks.len(), page.waiting.len())
    };
    let before = |script: &mut Script| BlocksFrom::Before(script.blocks()[1].id);
    assert_eq!(waiting(&script, BlocksFrom::Newest), (1, 1));
    let older = before(&mut script);
    assert_eq!(waiting(&script, older), (1, 0));
    script.log(json!({
        "type": "question.resolved", "question_id": "q1", "outcome": "declined",
    }));
    assert_eq!(waiting(&script, BlocksFrom::Newest), (1, 0));
}

#[test]
fn a_question_ends_with_its_answer_or_with_the_turn() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.answers(json!([call("c", "ask-user")]));
    script.starts("c", "ask-user");
    let question = |id: &str| {
        json!({
            "type": "question.requested", "question_id": id, "call_id": "c",
            "question": "Which one?", "choices": ["a", "b"],
        })
    };
    script.log(question("q1"));
    let asked = script.blocks();
    assert_eq!(asked[1].state, BlockState::Live);
    script.log(json!({
        "type": "question.resolved", "question_id": "q1", "outcome": "answered",
    }));
    script.log(question("q2"));
    script.log(json!({
        "type": "permission.requested", "permission_id": "p1", "call_id": "c",
        "line": "rm \u{202e}x", "items": [],
    }));
    script.log(json!({
        "type": "permission.resolved", "permission_id": "p1", "answer": "deny", "by": "user",
    }));
    script.log(json!({
        "type": "permission.requested", "permission_id": "p2", "call_id": "c", "line": "a",
        "items": [],
    }));
    // A background job asks, and still does once the turn is over.
    script.log(json!({
        "type": "permission.requested", "permission_id": "p3", "line": "b", "items": [],
    }));
    script.log(json!({
        "type": "approval.requested", "approval_id": "s1", "call_id": "c",
        "detail": {"denials": []},
    }));
    script.log(json!({"type": "turn.finished", "turn_id": "t", "reason": "interrupted"}));
    let blocks = script.blocks();
    let states: Vec<_> = blocks[1..].iter().map(|block| block.state).collect();
    let (done, live) = (BlockState::Done, BlockState::Live);
    assert_eq!(states, [done, done, done, done, live, done, done]);
    let outcome = |block: &Block| match &block.kind {
        BlockKind::Question(it) => it.outcome.map(|it| it.as_str()),
        other => panic!("{other:?}"),
    };
    assert_eq!(outcome(&blocks[1]), Some("answered"));
    assert_eq!(outcome(&blocks[2]), Some("cancelled"));
    assert!(
        matches!(&blocks[3].kind, BlockKind::Permission(it) if it.line == "rm \u{202e}x"),
        "what would mislead stays for the surface to show"
    );
    assert_eq!(command_of(&blocks[0]).ran, CommandState::Stopped);

    script.log(json!({
        "type": "permission.resolved", "permission_id": "p3", "answer": "once", "by": "user",
    }));
    let blocks = script.blocks();
    assert!(matches!(&blocks[5].kind, BlockKind::Permission(it) if it.answer.is_some()));
}

#[test]
fn an_agent_that_started_long_ago_still_has_its_name() {
    let mut script = Script::new();
    script
        .log(json!({"type": "agent.queued", "id": "1", "label": "reviewer", "spec": {"task": ""}}));
    for turn in 0..50 {
        let id = format!("t{turn}");
        script.says("More");
        script.turn(&id);
        script.over(&id);
    }
    script.log(json!({"type": "agent.ended", "id": "1", "state": "finished", "reported": false}));
    let agents = json!([{"id": "1", "child_id": "child"}]);
    let content = "It is good.";
    script
        .log(json!({"type": "agent.report", "msg_id": "m", "content": content, "agents": agents}));
    let blocks = script.blocks();
    let block = blocks.last().expect("one");
    let BlockKind::Agent(agent) = &block.kind else {
        panic!("{block:?}");
    };
    assert_eq!(agent.label.as_deref(), Some("reviewer"));
    assert_eq!(agent.markdown, "It is good.");
    assert!(agent.took_ms.is_some_and(|took| took > 100_000));
    assert!(block.folds && block.counts.agents_finished == 1);
}

#[test]
fn a_message_that_was_handed_off_is_shown_whole() {
    let mut script = Script::new();
    script.log(json!({
        "type": "user.message", "msg_id": "m1", "typed": "and the tests", "drafted": true,
        "content": [{"type": "text", "text": "Finish the page and the tests"}],
    }));
    assert_eq!(script.lines(), ["user: Finish the page and the tests"]);
}

#[test]
fn the_owners_words_are_told_from_those_of_others() {
    let mut script = Script::new();
    let user = script.log(json!({
        "type": "user.message", "msg_id": "m1", "typed": "/review now",
        "content": [
            {"type": "text", "text": "all of the skill"},
            {"type": "image", "media_type": "image/png", "blob": "00", "name": "a.png"},
        ],
    }));
    script.log(json!({
        "type": "developer.message", "msg_id": "m2", "quiet": true,
        "content": "Agents named:\n- @reviewer: reads code\n",
    }));
    script.turn("t");
    script.log(json!({
        "type": "outside.message", "msg_id": "m3", "from": "issue 4", "steered": true,
        "content": [
            {"type": "text", "text": "begins"},
            {"type": "text", "text": "It is broken"},
            {"type": "text", "text": "ends"},
        ],
    }));
    script.log(json!({
        "type": "hook.context", "msg_id": "m4", "event": "pre_turn_end", "handler": "command#0",
        "name": "check.sh", "content": "Run the tests.",
    }));
    script.over("t");
    assert_eq!(
        script.lines(),
        [
            "user: /review now",
            "outside: From issue 4: It is broken",
            "hook: Hook check.sh kept the turn going: Run the tests.",
            "turn_end: The turn ended",
        ]
    );
    let block = script.block(BlockId::new(user, 0));
    let BlockKind::User(user) = &block.kind else {
        panic!("{block:?}");
    };
    assert_eq!(user.agents, ["reviewer"]);
    assert_eq!(user.attachments[0].name.as_deref(), Some("a.png"));
}

#[test]
fn what_another_session_said_has_its_title_and_a_mode_that_it_brought_is_a_note() {
    let mut script = Script::new();
    script.turn("t");
    script.log(json!({
        "type": "session.held", "from": "01K3TA", "title": "Rate limiter",
        "limits": {"mode": "auto", "checkout": "/w"}, "instead_of": "all",
    }));
    script.log(json!({
        "type": "outside.message", "msg_id": "m1", "from": "session:01K3TA",
        "content": [
            {"type": "text", "text": "begins"},
            {"type": "text", "text": "The type changed."},
            {"type": "text", "text": "ends"},
        ],
    }));
    script.over("t");
    script.log(json!({
        "type": "developer.message", "msg_id": "m2",
        "content": "Session 01K3TA finished.\n\nMarked t1.\n\n[t1 text from session:01K3TA \
                    begins]\n31 tests pass.\n[t1 text from session:01K3TA ends]",
        "trigger": {"kind": "session", "id": "01K3TA", "title": "Rate limiter", "how": "finished"},
    }));
    assert_eq!(
        script.lines(),
        [
            "note: auto instead of all until you write here, because Rate limiter uses auto",
            "outside: From Rate limiter: The type changed.",
            "turn_end: The turn ended",
            "note: Servo continued after Rate limiter finished",
            "outside: Rate limiter finished: 31 tests pass.",
        ]
    );
}

#[test]
fn what_is_set_is_a_note_once_the_conversation_has_begun() {
    let mut script = Script::new();
    let changed = |to: &str, reason: &str| {
        json!({
            "type": "model.changed", "provider": "maker", "model": to, "api": "chat",
            "reason": reason, "from": {"provider": "maker", "model": "large"},
        })
    };
    script.log(json!({"type": "permission.mode_changed", "mode": "auto"}));
    assert_eq!(script.lines(), Vec::<String>::new());
    script.says("Go");
    script.log(json!({"type": "permission.mode_changed", "mode": "manual"}));
    script.log(json!({"type": "reasoning.changed", "reasoning_effort": "high"}));
    script.log(changed("small", "backup"));
    script.log(changed("large", "backup"));
    script.log(changed("huge", "owner"));
    assert_eq!(
        script.lines(),
        [
            "user: Go",
            "note: Permission mode: manual",
            "note: Effort: high",
            "note: maker/large is not answering, using maker/small as your backup for now",
            "note: maker/large is not answering, back on maker/large",
            "note: Model: maker/huge",
        ]
    );
}

#[test]
fn pictures_that_were_shown_are_a_block_of_their_own() {
    let mut script = Script::new();
    script.says("Show me");
    let picture = |name: &str, caption: Value| {
        json!({
            "media_type": "image/png", "blob": format!("sha256:{}", "a".repeat(64)),
            "name": name, "caption": caption, "width": 1280, "height": 800,
        })
    };
    script.log(json!({
        "type": "pictures.shown", "call_id": "call_1", "compare": true,
        "pictures": [
            picture("before\u{202e}.png", json!("Cut\u{202e} off")),
            picture("after.png", Value::Null),
        ],
    }));
    let blocks = script.blocks();
    let [_, block] = &blocks[..] else {
        panic!("{blocks:?}")
    };
    let BlockKind::Pictures(shown) = &block.kind else {
        panic!("{block:?}")
    };
    assert!(shown.compare);
    let [before, after] = &shown.pictures[..] else {
        panic!("{shown:?}")
    };
    assert_eq!((before.width, before.height), (1280, 800));
    assert!(!before.name.contains('\u{202e}'), "{}", before.name);
    let caption = before.caption.as_deref().expect("a caption");
    assert!(!caption.contains('\u{202e}'), "{caption}");
    assert_eq!((after.name.as_str(), &after.caption), ("after.png", &None));
}

#[test]
fn a_canvas_that_was_shown_is_a_note_with_its_name() {
    let mut script = Script::new();
    script.says("Go");
    let shown = CanvasNote::new("costs", "Costs\u{202e}", 2);
    for plugin in ["canvas", "other"] {
        script.log(json!({
            "type": "plugin.event", "plugin": plugin, "kind": "shown", "data": shown,
        }));
    }
    let blocks = script.blocks();
    let [_, block] = &blocks[..] else {
        panic!("{blocks:?}")
    };
    let BlockKind::Note(note) = &block.kind else {
        panic!("{block:?}")
    };
    let canvas = note.canvas.as_ref().expect("it is of a canvas");
    assert_eq!((canvas.name.as_str(), canvas.version), ("costs", 2));
    assert!(!canvas.title.contains('\u{202e}'), "{}", canvas.title);
    assert!(block.text.starts_with("Canvas: Costs"), "{}", block.text);
}

#[test]
fn a_view_of_an_mcp_server_is_a_note_and_so_is_what_it_had_done() {
    let mut script = Script::new();
    script.says("Go");
    let shown = McpViewFacts::new("v1", "errors", "list_errors", "Errors\u{202e}");
    for news in [
        json!({ "shown": shown }),
        json!({ "called": { "title": "Errors", "server": "errors", "tool": "resolve" } }),
        json!({ "called": {
            "title": "Errors", "server": "errors", "tool": "resolve", "problem": "no",
        } }),
        json!({ "later": {} }),
    ] {
        script.log(json!({
            "type": "plugin.event", "plugin": "mcp", "kind": "view", "data": news,
        }));
    }
    let blocks = script.blocks();
    let notes: Vec<_> = blocks
        .iter()
        .filter_map(|block| match &block.kind {
            BlockKind::Note(note) => Some((block.text.as_str(), note.mcp_view.as_ref())),
            _ => None,
        })
        .collect();
    let [shown, called, failed] = &notes[..] else {
        panic!("{notes:?}")
    };
    let view = shown.1.expect("it is of a view");
    assert_eq!(
        (view.id.as_str(), view.tool.as_str()),
        ("v1", "list_errors")
    );
    assert!(!view.title.contains('\u{202e}'), "{}", view.title);
    assert!(shown.0.ends_with("(mcp-errors)"), "{}", shown.0);
    assert_eq!(called.0, "The view Errors ran mcp-errors resolve");
    assert_eq!(
        failed.0,
        "The view Errors ran mcp-errors resolve, which failed: no"
    );
}

#[test]
fn a_pull_request_that_auto_merge_could_follow_is_a_note_with_its_number() {
    let mut script = Script::new();
    script.says("Go");
    for plugin in [PullNote::PLUGIN, "other"] {
        script.log(json!({
            "type": "plugin.event", "plugin": plugin, "kind": PullNote::KIND,
            "data": PullNote::new(644),
        }));
    }
    let blocks = script.blocks();
    let [_, block] = &blocks[..] else {
        panic!("{blocks:?}")
    };
    let BlockKind::Note(note) = &block.kind else {
        panic!("{block:?}")
    };
    assert_eq!(note.pull, Some(PullNote::new(644)));
    assert!(block.text.starts_with("Opened #644. "), "{}", block.text);
}

#[test]
fn what_a_workflow_did_is_a_note_and_other_records_of_plugins_are_not_shown() {
    let mut script = Script::new();
    for (plugin, news) in [
        (
            "workflows",
            WorkflowNews::started("review-change", 1, vec!["Look".to_owned()]),
        ),
        (
            "workflows",
            WorkflowNews::step_failed("review-change", 1, "Look", None, "no answer"),
        ),
        (
            "other",
            WorkflowNews::ended("other", 1, WorkflowState::Finished, 1),
        ),
    ] {
        let (kind, data) = news.event();
        script.log(json!({"type": "plugin.event", "plugin": plugin, "kind": kind, "data": data}));
    }
    let lines = script.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with("note: ") && lines[0].contains("Review Change workflow"),
        "{lines:?}"
    );
    assert!(lines[1].ends_with("Look failed. No answer"), "{lines:?}");
}

#[test]
fn the_answer_to_a_workflow_joins_its_question_though_its_choices_are_in_between() {
    let mut script = Script::new();
    let news = |script: &mut Script, news: WorkflowNews| {
        let (kind, data) = news.event();
        script.log(
            json!({"type": "plugin.event", "plugin": "workflows", "kind": kind, "data": data}),
        );
    };
    news(
        &mut script,
        WorkflowNews::question("a", 1, "Approve", "Go on?"),
    );
    script.log(
        json!({"type": "question.requested", "question_id": "q", "call_id": "c",
        "question": "Go on?", "choices": ["yes", "no"]}),
    );
    script.log(json!({"type": "question.resolved", "question_id": "q", "outcome": "answered"}));
    news(
        &mut script,
        WorkflowNews::answered("a", 1, "Approve", "Go on?", "yes", ""),
    );
    let lines = script.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0], "note: A workflow asks: Go on?\nyes");
}

#[test]
fn a_plan_is_there_until_it_is_over_and_what_became_of_it_stays() {
    let mut script = Script::new();
    script.says("Move the sessions");
    let stands = |script: &mut Script, state: PlanState| {
        let mut facts = PlanFacts::new(1, state);
        facts.title = "Sessions in `SQLite`".to_owned();
        let (kind, data) = CommandNews::stands(CommandFacts::Plan(facts), false).event();
        script.log(json!({"type": "plugin.event", "plugin": "plan", "kind": kind, "data": data}));
    };
    stands(&mut script, PlanState::Waiting);
    let kind = json!(NoticeKind::Plan(PlanNote::Proposed));
    script.log(json!({
        "type": "session.notice", "kind": kind, "message": "Plan Sessions in `SQLite`  2 tasks",
    }));
    let blocks = same_however_it_is_read(&script.events);
    let BlockKind::Note(note) = &blocks[1].kind else {
        panic!("not a note: {:?}", blocks[1]);
    };
    assert_eq!(note.plan, Some(PlanNote::Proposed));
    assert_eq!(blocks[1].text, "Plan Sessions in `SQLite`  2 tasks");

    let told = |events: &[Event]| {
        let mut fold = Fold::default();
        let plans = events.iter().flat_map(|event| fold.watched(event));
        let states: Vec<PlanState> = plans
            .filter_map(|said| match said {
                Said::Plan(plan) => Some(plan.state),
                _ => None,
            })
            .collect();
        (states, fold.plan().map(|plan| plan.title.clone()))
    };
    let title = Some("Sessions in `SQLite`".to_owned());
    assert_eq!(told(&script.events), (vec![PlanState::Waiting], title));

    // One who missed it is told where it stands, once.
    let missed: Vec<_> = script.events.iter().cloned().map(Arc::new).collect();
    let caught_up = Fold::default().go_on(&missed, &[]);
    let plans = caught_up.iter().filter_map(|said| match said {
        Said::Plan(plan) => Some(plan.state),
        _ => None,
    });
    assert_eq!(plans.collect::<Vec<_>>(), [PlanState::Waiting]);
    stands(&mut script, PlanState::Completed);
    let both = vec![PlanState::Waiting, PlanState::Completed];
    assert_eq!(told(&script.events), (both, None));
}

#[test]
fn the_message_of_a_command_says_how_that_stands() {
    let mut script = Script::new();
    let ran = |script: &mut Script, plugin: &str, (kind, data): (String, serde_json::Value)| {
        script.log(json!({"type": "plugin.event", "plugin": plugin, "kind": kind, "data": data}));
    };
    let goal = |goal: &str, turns: u32| {
        let mut facts = GoalFacts::default();
        facts.goal = goal.to_owned();
        facts.turns = turns;
        CommandFacts::Goal(facts)
    };
    let stands = |facts, begins| CommandNews::stands(facts, begins).event();
    ran(&mut script, "goals", stands(goal("nobody asked", 1), false));
    script.says("The first goal");
    ran(&mut script, "goals", stands(goal("one", 1), true));
    script.says("Something else");
    ran(&mut script, "goals", stands(goal("one", 2), false));
    script.says("The second goal");
    ran(&mut script, "goals", stands(goal("two", 1), true));
    ran(&mut script, "goals", stands(goal("two", 5), false));
    let critic = CommandFacts::Critic(CriticFacts::new("maker/small", "2"));
    ran(
        &mut script,
        "agents",
        CommandNews::ran("/critic", critic.clone()).event(),
    );
    ran(
        &mut script,
        "stranger",
        CommandNews::ran("/critic", critic.clone()).event(),
    );
    let given = vec![WorkflowGiven::new("to", "async", false)];
    let asked = WorkflowNews::asked("convert", "/convert to=async").with_inputs(given.clone());
    ran(&mut script, "workflows", asked.event());
    let steps = vec!["Find".to_owned(), "Convert".to_owned()];
    ran(
        &mut script,
        "workflows",
        WorkflowNews::started("convert", 1, steps.clone()).event(),
    );
    ran(
        &mut script,
        "workflows",
        WorkflowNews::started("convert", 2, steps[1..].to_vec()).event(),
    );
    let mut convert = WorkflowFacts::new("convert", given);
    convert.steps = 2;
    let commands = script
        .blocks()
        .into_iter()
        .filter_map(|block| match block.kind {
            BlockKind::User(user) => Some((user.message, user.command)),
            _ => None,
        });
    assert_eq!(
        commands.collect::<Vec<_>>(),
        [
            ("The first goal".to_owned(), Some(goal("one", 2))),
            ("Something else".to_owned(), None),
            ("The second goal".to_owned(), Some(goal("two", 5))),
            ("/critic".to_owned(), Some(critic)),
            (
                "/convert to=async".to_owned(),
                Some(CommandFacts::Workflow(convert))
            ),
        ]
    );
}

#[test]
fn a_message_that_a_handoff_wrote_says_what_was_asked_of_it() {
    let mut script = Script::new();
    script.log(json!({
        "type": "user.message", "msg_id": "m", "typed": "the refund page", "drafted": true,
        "content": [{"type": "text", "text": "Refunds work. Build the page."}],
    }));
    let BlockKind::User(user) = script.blocks().remove(0).kind else {
        panic!("it is the owner's message");
    };
    assert_eq!(user.message, "Refunds work. Build the page.");
    assert_eq!(user.handed_off.as_deref(), Some("the refund page"));
}

#[test]
fn a_compaction_says_that_it_runs_until_it_is_over() {
    let mut script = Script::new();
    script.says("Go");
    let running =
        json!({"type": "session.progress", "kind": "compaction", "message": "Compacting"});
    script.pass(running.clone());
    let (_, shown) = watched(&script.events);
    assert_eq!(shown[1].state, BlockState::Live);
    assert!(matches!(&shown[1].kind, BlockKind::Note(it) if it.about == NoteAbout::Compaction));
    script.log(json!({"type": "session.notice", "kind": "compaction", "message": "Compacted"}));
    assert_eq!(script.lines(), ["user: Go", "note: Compacted"]);
    script.pass(running);
    script.turn("t");
    script.over("t");
    assert_eq!(
        script.lines().len(),
        3,
        "it was given up when the turn went on"
    );
}

#[test]
fn a_shell_command_of_the_owner_outlives_the_turn_beside_it() {
    let mut script = Script::new();
    script.turn("t");
    let shell = script.log(json!({
        "type": "shell.started", "shell_id": "s", "command": "make", "timeout_s": 1,
    }));
    script.over("t");
    let (_, shown) = watched(&script.events);
    assert_eq!(shown[0].state, BlockState::Live);
    script.pass(json!({"type": "shell.output", "shell_id": "s", "data": "built\n"}));
    script.log(json!({
        "type": "shell.finished", "shell_id": "s", "msg_id": "m", "command": "make",

            "timed_out": false, "interrupted": false, "duration_ms": 7, "exit_code": 0,
            "output_inline": "built\n", "output_bytes": 6, "output_lines": 1, "binary": false,
    }));
    let block = script.block(BlockId::new(shell, 0));
    assert_eq!(command_of(&block).ran, CommandState::Ok);
    assert!(!block.folds, "the owner asked to see it");
}

#[test]
fn a_log_that_stops_in_the_middle_reads_as_over() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.answers(json!([call("a", "make"), call("b", "ls")]));
    script.starts("a", "make");
    let log = script.logged();
    let mut fold = Fold::default();
    log.iter().for_each(|event| fold.apply(event));
    fold.over();
    let blocks = read(fold.page(BlocksFrom::Newest, 10), &log).blocks;
    assert_eq!(blocks.len(), 1, "the one that never started is not shown");
    assert_eq!(blocks[0].state, BlockState::Done);
    assert_eq!(command_of(&blocks[0]).ran, CommandState::Stopped);
}

#[test]
fn a_log_that_stops_while_the_owners_command_runs_reads_as_stopped() {
    let mut script = Script::new();
    script.log(json!({
        "type": "shell.started", "shell_id": "s", "command": "make", "timeout_s": 1,
    }));
    let log = script.logged();
    let mut fold = Fold::default();
    log.iter().for_each(|event| fold.apply(event));
    fold.over();
    let blocks = read(fold.page(BlocksFrom::Newest, 10), &log).blocks;
    assert_eq!(blocks[0].state, BlockState::Done);
    assert_eq!(command_of(&blocks[0]).ran, CommandState::Stopped);
}

#[test]
fn a_page_can_be_around_any_event() {
    let mut script = Script::new();
    let mut said = Vec::new();
    for turn in 0..20 {
        said.push(script.says("More"));
        let id = format!("t{turn}");
        script.turn(&id);
        script.over(&id);
    }
    let log = script.logged();
    let mut fold = Fold::default();
    log.iter().for_each(|event| fold.apply(event));
    // The one after the message starts no block.
    let page = read(
        fold.page(BlocksFrom::Around(BlockId::new(said[10] + 1, 0)), 6),
        &log,
    );
    let ids: Vec<u64> = page.blocks.iter().map(|block| block.id.seq()).collect();
    assert_eq!(ids.len(), 6);
    assert!(ids.contains(&said[10]) && ids.contains(&(said[10] + 2)));
    assert!(page.older && page.newer);
    let end = read(
        fold.page(BlocksFrom::Around(BlockId::new(9_999, 0)), 6),
        &log,
    );
    assert_eq!(end.blocks.len(), 6);
    assert!(!end.newer);
}

#[test]
fn whoever_fell_behind_ends_with_the_same_blocks() {
    let mut script = Script::new();
    script.says("Go");
    script.turn("t");
    script.asks();
    script.piece(json!({"text": "Half"}));
    let (mut fold, shown) = watched(&script.events);
    let heard = script.events.len();
    let reply = shown[1].id;

    // What was missed of a reply is told with all that is written of it.
    let so_far = |text: &str| {
        let payload = json!({"type": "model.delta", "req_id": "r1", "text": text});
        [Event::transient(
            serde_json::from_value(payload).expect("a piece"),
        )]
    };
    let told = fold.go_on(&[], &so_far("Half a reply"));
    let [Said::Block(block)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(block.id, reply);
    assert!(matches!(&block.kind, BlockKind::Reply(it) if it.markdown == "Half a reply"));

    // It was given up meanwhile, and another one ran a command.
    script.log(json!({
        "type": "model.retry", "req_id": script.request(), "attempt": 1,
        "error_kind": "overloaded", "retry_in_ms": 1,
    }));
    script.asks();
    script.answers(json!([call("c", "make")]));
    script.starts("c", "make");
    let missed: Vec<_> = script.events[heard..]
        .iter()
        .cloned()
        .map(Arc::new)
        .collect();
    let printed = json!({"type": "tool.output", "call_id": "c", "data": "built\n"});
    let printed = [Event::transient(
        serde_json::from_value(printed).expect("output"),
    )];
    let told = fold.go_on(&missed, &printed);
    let gone = told
        .iter()
        .any(|it| matches!(it, Said::Removed(id) if *id == reply));
    assert!(gone, "{told:?}");
    let ran = told.iter().find_map(|it| match it {
        Said::Block(block) => Some(command_of(block)),
        _ => None,
    });
    let output = ran.and_then(|it| it.output.as_ref()).expect("it printed");
    assert_eq!(output.end, "built\n");
}

#[test]
fn a_turn_that_a_plugin_ended_says_which_and_why() {
    let mut script = Script::new();
    script.turn("t");
    script.log(json!({
        "type": "turn.finished", "turn_id": "t", "reason": "stopped",
        "stopped_by": {"plugin": "limits", "reason": "it spent enough"},
    }));
    let blocks = script.blocks();
    assert_eq!(blocks[0].text, "limits stopped the turn: it spent enough");
    assert!(matches!(&blocks[0].kind, BlockKind::TurnEnd(it) if it.reason == TurnReason::Stopped));
}

#[test]
fn a_stored_session_reads_as_it_was_shown() {
    let folder = tempfile::tempdir().expect("a folder");
    let id = servo_agent_plugin_sdk::SessionId::new("one");
    let session = folder.path().join("one");
    std::fs::create_dir(&session).expect("created");
    let script = a_session();
    let lines: String = script
        .logged()
        .iter()
        .map(|event| serde_json::to_string(event).expect("JSON") + "\n")
        .collect();
    std::fs::write(session.join(crate::EVENTS_FILE), &lines).expect("written");
    let store = crate::SessionStore::at(folder.path());
    let stored = store.conversation(&id).expect("read");
    let shown = script.blocks();
    assert_eq!(stored.page(BlocksFrom::Newest, 1_000).blocks, shown);
    assert_eq!(stored.bytes(), store.log_bytes(&id).expect("read"));
    let page = stored.page(BlocksFrom::After(shown[3].id), 2);
    assert_eq!(page.blocks, shown[4..6]);

    // One that has written nothing yet has no log.
    std::fs::remove_file(session.join(crate::EVENTS_FILE)).expect("removed");
    let empty = store.conversation(&id).expect("read");
    assert_eq!(empty.page(BlocksFrom::Newest, 10), BlockPage::default());
    assert_eq!(store.log_bytes(&id).expect("read"), 0);
}

#[test]
fn what_a_session_says_of_itself_is_a_note_or_a_warning() {
    let mut script = Script::new();
    script.says("Go");
    let id = |name: &str| json!({"msg_id": name});
    let told = |script: &mut Script, content: &str, with: Value| {
        let mut told = id("m");
        told["type"] = "developer.message".into();
        told["content"] = content.into();
        for (name, value) in with.as_object().expect("fields") {
            told[name] = value.clone();
        }
        script.log(told)
    };
    let agents = json!({"kind": "agents", "count": 2});
    told(&mut script, "", json!({"trigger": agents}));
    script.turn("t");
    let job = json!({"kind": "job_output", "job": "4"});
    told(&mut script, "", json!({"trigger": job, "steered": true}));
    told(&mut script, "a remark", json!({}));
    for event in [
        json!({"type": "session.renamed", "title": "Sheds"}),
        json!({"type": "session.renamed", "title": "A guess", "generated": true}),
        json!({"type": "reasoning.changed"}),
        json!({
            "type": "session.resumed", "schema_version": 11, "recovered_events": 1,
            "dropped_bytes": 0, "servo_version": "0", "system_prompt_sha256": "00",
            "system_prompt_blob": "00", "plugins": [], "model": "small", "provider": "maker",
        }),
        json!({
            "type": "model.backup_skipped", "provider": "maker", "model": "tiny",
            "reason": "it has no key",
        }),
        json!({"type": "command.reaped", "pid": 7, "outcome": "stopped"}),
        json!({
            "type": "permission.remembered", "kind": "command", "pattern": "make *",
        }),
        json!({
            "type": "permission.remembered", "kind": "file", "pattern": "/etc/*",
            "access": "read",
        }),
        json!({
            "type": "permission.remembered", "kind": "file", "pattern": "/tmp/*",
            "access": "write",
        }),
        json!({"type": "session.notice", "kind": "feedback", "message": "Rated"}),
    ] {
        script.log(event);
    }
    script.over("t");
    let lines = script.lines();
    let notes = &lines[1..lines.len() - 1];
    assert!(
        notes.iter().all(|line| line.starts_with("note: ")),
        "{lines:#?}"
    );
    for said in [
        "a remark",
        "Renamed to Sheds",
        "Effort: the model's own",
        "Model: maker/small",
        "Skipped maker/tiny: it has no key",
        "stopped the command the last session left running (process group 7)",
        "Allowed for this session: make *",
        "Allowed for this session: reading /etc/*",
        "Allowed for this session: writing /tmp/*",
        "Rated",
    ] {
        assert!(
            lines.contains(&format!("note: {said}")),
            "{said}: {lines:#?}"
        );
    }
    assert!(
        !lines.iter().any(|line| line.contains("A guess")),
        "{lines:#?}"
    );

    let before = script.lines().len();
    for event in [
        json!({"type": "plugin.error", "plugin": "guard", "point": "tool_before", "message": "no"}),
        json!({
            "type": "command.reaped", "pid": 8, "outcome": "unverified", "session_id": "two",
        }),
        json!({
            "type": "session.warning", "code": "disk", "message": "it is full",
            "hint": "make room",
        }),
        json!({"type": "tool.vetoed", "call_id": "gone", "plugin": "guard", "reason": "no"}),
    ] {
        script.log(event);
    }
    let blocks = script.blocks();
    let hints = blocks[before..].iter().map(|block| match &block.kind {
        BlockKind::Warning(it) => it.hint.as_deref(),
        BlockKind::Failure(it) => it.hint.as_deref(),
        other => panic!("{other:?}"),
    });
    let hints: Vec<_> = hints.flatten().collect();
    assert_eq!(hints.len(), 4);
    assert_eq!(hints[2], "make room");
    assert!(blocks[before + 1].text.contains("session two"));
    let blocks = script.blocks();
    let about = |said: &str| {
        let block = blocks.iter().find(|block| block.text.starts_with(said));
        match &block.expect("a line").kind {
            BlockKind::Note(it) => it.about,
            other => panic!("{said} is {other:?}"),
        }
    };
    assert_eq!(about("Allowed for"), NoteAbout::Permission);
    assert_eq!(about("stopped the command"), NoteAbout::Job);
    assert_eq!(about("Rated"), NoteAbout::Other);
}

#[test]
fn what_the_sandbox_stopped_is_asked_about_and_answered() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.answers(json!([call("c", "make")]));
    script.starts("c", "make");
    let asked = script.log(json!({
        "type": "approval.requested", "approval_id": "s1", "call_id": "c",
        "detail": {"denials": []},
    }));
    script.log(json!({
        "type": "approval.resolved", "approval_id": "s1", "decision": "allow_once", "by": "user",
    }));
    // It is run anew, and its output starts from nothing.
    script.starts("c", "make");
    script.pass(json!({"type": "tool.output", "call_id": "c", "data": "built\n"}));
    script.pass(json!({"type": "tool.output", "call_id": "other", "data": "lost\n"}));
    script.ends("c", json!({}));
    script.over("t");
    let block = script.block(BlockId::new(asked, 0));
    assert!(
        matches!(&block.kind, BlockKind::Sandbox(it) if it.answer.is_some() && it.by.is_some())
    );
}

#[test]
fn what_became_of_the_goal_is_a_note() {
    let mut script = Script::new();
    script.log(
        json!({"type": "session.notice", "kind": "goal_met", "message": "Goal met in 1 turn"}),
    );
    assert_eq!(script.lines(), ["note: Goal met in 1 turn"]);
}

#[test]
fn a_port_a_job_wants_is_asked_about_and_answered() {
    let mut script = Script::new();
    script.turn("t");
    script.asks();
    script.answers(json!([call("c", "job start --port 5173 -- npm run dev")]));
    script.starts("c", "job start --port 5173 -- npm run dev");
    let wants = |id: &str, call: Option<&str>| {
        json!({
            "type": "grant.requested", "grant_id": id, "call_id": call,
            "request": {"type": "listen", "ports": [5173], "command": "npm run dev"},
        })
    };
    let answered = script.log(wants("g1", Some("c")));
    let block = script.block(BlockId::new(answered, 0));
    assert_eq!(block.state, BlockState::Live);
    assert_eq!(block.text, "Let this job listen on port 5173?");
    script.log(json!({
        "type": "grant.resolved", "grant_id": "g1", "decision": "session", "by": "user",
    }));
    let block = script.block(BlockId::new(answered, 0));
    assert_eq!(block.state, BlockState::Done);
    assert!(matches!(
        &block.kind,
        BlockKind::Grant(it) if it.request == GrantRequest::listen(vec![5173], "npm run dev")
            && it.answer == Some(servo_agent_plugin_sdk::GrantDecision::Session)
            && it.by.is_some()
    ));

    // One that the turn left open ends with it, and one from outside the turn still waits.
    let left = script.log(wants("g2", Some("c")));
    let waits = script.log(wants("g3", None));
    script.over("t");
    assert_eq!(script.block(BlockId::new(left, 0)).state, BlockState::Done);
    assert_eq!(script.block(BlockId::new(waits, 0)).state, BlockState::Live);
}

/// What `servo rpc` writes to an app that has a session open, which `task app:test`
/// holds the TypeScript types to. Run with `UPDATE_RECORDED=1` to write it again.
#[test]
fn what_an_app_is_sent_is_as_recorded() {
    use servo_agent_plugin_sdk::StreamItem;
    use servo_agent_plugin_sdk::protocol::connection::Tell;
    use servo_agent_plugin_sdk::protocol::rpc::IN_SESSION;
    use servo_agent_plugin_sdk::view::{ViewRemoved, ViewText};

    fn told<T: Tell>(lines: &mut Vec<Value>, told: &T) {
        lines.push(json!({
            "jsonrpc": "2.0", "method": format!("{IN_SESSION}{}", T::METHOD),
            "params": {"handle": "s1", "params": told},
        }));
    }

    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let released = std::fs::read_to_string(folder.join("logs/0.20.0.jsonl")).expect("read");
    let released: Vec<Event> = released
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect();
    let mut lines = Vec::new();
    for events in [released, a_session().events] {
        let mut fold = Fold::default();
        let mut log = Vec::new();
        for event in &events {
            if event.seq().is_some() {
                log.push(event.clone());
            }
            let item = StreamItem::Event {
                event: Box::new(event.clone()),
                queued_at_unix_us: event.seq(),
            };
            told(&mut lines, &item);
            for said in fold.watched(event) {
                match said {
                    Said::Block(block) => told(&mut lines, &*block),
                    Said::Again(id) => told(&mut lines, &read(fold.one(id), &log).blocks[0]),
                    Said::Text { id, part, add } => {
                        told(&mut lines, &ViewText::new(id, part, add));
                    }
                    Said::Removed(id) => told(&mut lines, &ViewRemoved::new(id)),
                    Said::Plan(plan) => told(&mut lines, &*plan),
                }
            }
        }
        let page = read(fold.page(BlocksFrom::Newest, 200), &log);
        let id = lines.len();
        lines.push(json!({"jsonrpc": "2.0", "id": id, "result": page}));
    }
    let recorded: String = lines.iter().map(|line| format!("{line}\n")).collect();

    let path = folder.join("app/conversation.jsonl");
    if std::env::var_os("UPDATE_RECORDED").is_some() {
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        std::fs::write(&path, &recorded).expect("written");
    }
    let committed = std::fs::read_to_string(&path).expect("read");
    assert!(recorded == committed, "an app is sent something else now");
}

#[test]
fn an_issue_that_a_message_names_is_no_file() {
    let mut script = Script::new();
    let number = "<github-reference number=\"12\" kind=\"pull_request\" title=\"Fix it\" state=\"merged\">\nIt was broken.\n</github-reference>";
    let user = script.says(&format!(
        "Look at #12 and a.rs\n\n{number}\n\n<file path=\"a.rs\">\none\n</file>"
    ));
    let block = script.block(BlockId::new(user, 0));
    let BlockKind::User(user) = &block.kind else {
        panic!("{block:?}");
    };
    assert_eq!(user.message, "Look at #12 and a.rs");
    assert_eq!(
        json!(user.files),
        json!([
            {"kind": "pull_request", "path": "#12", "lines": 1, "title": "Fix it", "state": "merged"},
            {"path": "a.rs", "lines": 1},
        ])
    );
}

/// What a person reads of a session is written down beside its log. The terminal, which makes
/// its lines by rules of its own, is held to the same words in `plugins/tui`, so that it and
/// an app never tell two stories. What an app only notes, such as a mode that changed, is
/// left out. `UPDATE_SAID=1` writes it again.
#[test]
fn a_session_says_what_is_written_down_of_it() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let said = fixtures.join("said");
    let logs = std::fs::read_dir(fixtures.join("logs")).expect("the logs");
    let logs = logs.map(|file| file.expect("a file").path());
    let mut logs: Vec<_> = logs.chain([said.join("each_kind.jsonl")]).collect();
    logs.retain(|path| path.extension().is_some_and(|it| it == "jsonl"));
    for log in logs {
        let text = std::fs::read_to_string(&log).expect("read");
        let mut fold = Fold::default();
        let events: Vec<Event> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("an event"))
            .collect();
        events.iter().for_each(|event| fold.apply(event));
        let blocks = fold
            .page(BlocksFrom::Newest, PAGE_MOST)
            .made(&events)
            .blocks;
        let lines: String = blocks
            .iter()
            .flat_map(read_of)
            .map(|it| it + "\n")
            .collect();
        let name = log.file_stem().expect("a name").to_string_lossy();
        let written = said.join(format!("{name}.txt"));
        if std::env::var_os("UPDATE_SAID").is_some() {
            std::fs::write(&written, &lines).expect("written");
        }
        let written = std::fs::read_to_string(&written).unwrap_or_default();
        assert_eq!(lines, written, "{name}");
    }
}

/// What a person reads of `block`, line by line.
fn read_of(block: &Block) -> Vec<String> {
    let line = |what: &str, text: &str| format!("{what}: {}", text.trim().replace('\n', "\\n"));
    match &block.kind {
        BlockKind::User(it) => vec![line("user", &it.message)],
        BlockKind::Outside(it) => vec![line(&format!("from {}", it.from), &it.message)],
        BlockKind::Reply(it) => vec![line("reply", &it.markdown)],
        BlockKind::Thought(it) => vec![line("thought", &it.markdown)],
        BlockKind::Skill(it) => vec![format!("ok: skill {}", it.name)],
        BlockKind::Agent(it) => {
            let label = it.label.as_deref().unwrap_or(&it.agent);
            vec![line(&format!("agent {label}"), &it.markdown)]
        }
        BlockKind::Command(it) | BlockKind::Shell(it) => {
            if let Some(problem) = it
                .problem
                .as_ref()
                .filter(|_| it.ran == CommandState::Refused)
            {
                return vec![line("failure", &problem.message)];
            }
            let ran = serde_json::to_value(it.ran).expect("JSON");
            vec![line(ran.as_str().expect("a word"), &it.command)]
        }
        BlockKind::Failure(_) => vec![line("failure", &block.text)],
        BlockKind::Warning(_) => vec![line("warning", &block.text)],
        BlockKind::Hook(_) => vec![line("note", &block.text)],
        BlockKind::Note(it) => match it.about {
            NoteAbout::Model
            | NoteAbout::Effort
            | NoteAbout::Mode
            | NoteAbout::Budget
            | NoteAbout::Name => Vec::new(),
            _ => vec![line("note", &block.text)],
        },
        BlockKind::TurnEnd(it) => {
            let stopped = it.stopped_by.as_ref().map(|_| line("failure", &block.text));
            let ended = serde_json::to_value(it.reason).expect("JSON");
            let ended = line("turn", ended.as_str().expect("a word"));
            stopped.into_iter().chain([ended]).collect()
        }
        BlockKind::Pictures(it) => {
            let shown = it.pictures.iter();
            shown.map(|it| line("picture", &it.name)).collect()
        }
        // Answered in a box of the terminal's, which leaves no line of the same words.
        BlockKind::Question(_)
        | BlockKind::Permission(_)
        | BlockKind::Sandbox(_)
        | BlockKind::Grant(_) => Vec::new(),
        other => panic!("{other:?} has no words here yet"),
    }
}
