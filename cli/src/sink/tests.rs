use super::{
    AtomicUsize, Ink, Job, Lost, Mode, Ordering, QUEUE, StreamSink, Writer, channel, commits,
    failure_line, reaped, settle,
};
use crate::hint;
use servo_agent_core::EventSink;
use servo_agent_plugin_sdk::CommandLevel;
use servo_agent_plugin_sdk::palette::{Palette, Role, Theme};
use servo_agent_plugin_sdk::{
    BlobRef, CommittedPayload, ErrorKind, Event, EventPayload, FinishReason, MsgId, ReapOutcome,
    ReqId, SessionId, TransientPayload, TurnId, TurnReason, Usage,
};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn context() -> hint::Context {
    hint::Context {
        provider: "test".to_owned(),
        api: "chat".to_owned(),
        base_url: String::new(),
        key: crate::hint::KeyHint::Env("TEST_KEY".to_owned()),
    }
}

fn writer(mode: Mode) -> Writer<Vec<u8>, Vec<u8>, Vec<u8>> {
    Writer {
        mode,
        stream: true,
        context: Some(context()),
        out_ink: Ink::of(Palette::none()),
        err_ink: Ink::of(Palette::none()),
        out: Vec::new(),
        err: Vec::new(),
        answer: Vec::new(),
        open: false,
        offered: None,
        closed: false,
        main: None,
        lost: Lost::default(),
        screen: None,
    }
}

fn delta(text: &str) -> Event {
    Event::transient(TransientPayload::ModelDelta {
        req_id: "req_1".into(),
        block: None,
        reasoning: None,
        text: Some(text.to_owned()),
        tool_call_delta: None,
        opaque: None,
    })
}

/// A stream a writer writes to that reads back as one log of what it said.
#[derive(Clone, Debug, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("the log is not poisoned")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The same log, written slowly: a frontend that is behind when a run
/// reaches its answer.
#[derive(Clone, Debug)]
struct Slow(Shared, Duration);

impl Write for Slow {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        std::thread::sleep(self.1);
        self.0.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

fn started() -> Event {
    Event::committed(
        5,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ToolStarted {
            call_id: "call_1".into(),
            description: "Print a line".to_owned(),
            command: "echo hi from bash".to_owned(),
            timeout_s: 30,
            shell: None,
            allowed: None,
        },
    )
}

fn printed(text: &str) -> Event {
    Event::committed(
        5,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ToolFinished {
            call_id: "call_1".into(),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1, text.to_owned())
                .with_exit_code(Some(0))
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(false)
                .with_output_path(None)
                .with_output_bytes(text.len() as u64)
                .with_output_lines(1)
                .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        },
    )
}

/// A streamed reply is the model's own text, drawn where the answer goes as
/// each piece arrives, and it is still one line when it ends.
#[test]
fn a_streamed_reply_is_drawn_piece_by_piece() {
    let mut writer = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Output,
    });
    writer.event(&delta("hello"));
    assert_eq!(
        writer.answer,
        b"hello".to_vec(),
        "the piece is written as it arrives, with no line break of its own"
    );
    writer.event(&delta(" world"));
    writer.break_line();
    assert_eq!(writer.answer, b"hello world\n".to_vec());
}

/// The turn's end hands over the same text the stream already carried. Drawn
/// again it would read as the model saying everything twice, so what is left
/// to draw is the end of the line.
#[test]
fn an_answer_already_streamed_is_not_drawn_twice() {
    let mut writer = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Output,
    });
    writer.event(&delta("hello"));
    writer.answer("hello");
    assert_eq!(writer.answer, b"hello\n".to_vec());
}

/// `--no-stream` fetches the whole reply, so its delta is the answer arriving
/// in one piece behind the turn, not a line being written: nothing is drawn
/// twice, and nothing is drawn early.
#[test]
fn a_run_without_streaming_draws_no_delta() {
    let mut writer = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Output,
    });
    writer.stream = false;
    writer.event(&delta("hello"));
    assert!(
        writer.answer.is_empty(),
        "the reply is not drawn as it arrives"
    );
    writer.answer("hello");
    assert_eq!(writer.answer, b"hello\n".to_vec());
}

/// `--no-stream` is the run that never sent a piece, so its answer is the
/// whole of what the turn said, written once.
#[test]
fn an_answer_that_was_not_streamed_is_drawn_whole() {
    let mut writer = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Output,
    });
    writer.answer("hello there\nsecond line");
    assert_eq!(writer.answer, b"hello there\nsecond line\n".to_vec());
}

/// The log is the record: a delta is one line of json like any other event,
/// and none of it belongs in the answer stream a script is reading.
#[test]
fn a_log_keeps_its_delta_and_the_answer_stream_stays_empty() {
    let mut writer = writer(Mode::Jsonl);
    writer.event(&delta("hello"));
    assert!(writer.answer.is_empty(), "a log has no answer to draw");
    let line = String::from_utf8(writer.out).expect("the log is text");
    assert_eq!(
        serde_json::from_str::<Event>(line.trim())
            .expect("the line is an event")
            .payload,
        delta("hello").payload
    );
}

/// A title is a model's or a person's words, and a log printed to a terminal
/// is drawn like anything else.
#[test]
fn a_log_spells_a_bidi_control_and_keeps_the_recorded_value() {
    let mut writer = writer(Mode::Jsonl);
    let renamed = Event::committed(
        6,
        "2026-01-01T00:00:00Z",
        CommittedPayload::SessionRenamed {
            title: "a \u{202e}name".to_owned(),
            generated: true,
        },
    );
    writer.event(&renamed);
    let line = String::from_utf8(writer.out).expect("the log is text");
    assert!(!line.contains('\u{202e}'), "{line:?}");
    assert_eq!(
        serde_json::from_str::<Event>(line.trim())
            .expect("the line is an event")
            .payload,
        renamed.payload
    );
}

/// The answer is the last line of a run, and queued progress is drawn by
/// another thread: printing it directly would put it inside the block of the
/// command that produced it whenever that stream was behind.
#[test]
fn an_answer_is_drawn_after_the_output_queued_before_it() {
    let log = Shared::default();
    let writer = Writer {
        mode: Mode::Human {
            quiet: false,
            commands: CommandLevel::Output,
        },
        stream: true,
        context: Some(context()),
        out_ink: Ink::of(Palette::none()),
        err_ink: Ink::of(Palette::none()),
        out: Slow(log.clone(), Duration::from_millis(20)),
        err: log.clone(),
        answer: log.clone(),
        open: false,
        offered: None,
        closed: false,
        main: None,
        lost: Lost::default(),
        screen: None,
    };
    let (jobs, queue) = channel();
    jobs.send(Job::Event(Box::new(printed("what the command said"))))
        .expect("the queue takes the block");
    jobs.send(Job::Answer("what the model said".to_owned()))
        .expect("the queue takes the answer");
    let behind = AtomicUsize::new(0);
    let written = AtomicUsize::new(0);
    let drawing = std::thread::spawn(move || writer.run(queue, &behind, &written));
    drop(jobs);
    drawing.join().expect("the writer finishes");

    let written = String::from_utf8(log.0.lock().expect("the log is not poisoned").clone())
        .expect("the prose is utf-8");
    let block = written
        .find("what the command said")
        .unwrap_or_else(|| panic!("the block was not drawn: {written:?}"));
    let answer = written
        .find("what the model said")
        .unwrap_or_else(|| panic!("the answer was not drawn: {written:?}"));
    assert!(block < answer, "the answer came first: {written:?}");
    assert!(written.ends_with("what the model said\n"), "{written:?}");
}

fn said(writer: &Writer<Vec<u8>, Vec<u8>, Vec<u8>>) -> String {
    String::from_utf8(writer.err.clone()).expect("the prose is utf-8")
}

fn failed() -> Event {
    Event::committed(
        4,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ModelError {
            req_id: ReqId::from("req_1"),
            error_kind: ErrorKind::new(ErrorKind::OTHER),
            status: None,
            message: "the model is down".to_owned(),
        },
    )
}

fn retry(attempt: u32) -> Event {
    Event::committed(
        7,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ModelRetry {
            req_id: ReqId::from("req_1"),
            attempt,
            max_attempts: None,
            error_kind: ErrorKind::new(ErrorKind::CONNECT),
            status: None,
            retry_in_ms: 500,
            message: None,
        },
    )
}

fn output(data: &str) -> Event {
    Event::transient(TransientPayload::ToolOutput {
        call_id: "call_1".into(),
        data: data.to_owned(),
    })
}

fn finished() -> Event {
    Event::committed(
        3,
        "2026-01-01T00:00:00Z",
        CommittedPayload::TurnFinished {
            turn_id: TurnId::from("turn_1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        },
    )
}

/// The stream a frontend draws has to match the log it draws from, so the
/// writer takes events in the order the sink handed them over.
#[test]
fn events_are_drawn_in_the_order_they_arrived() {
    let mut writer = writer(Mode::Jsonl);
    for event in [output("one\n"), finished(), output("two\n")] {
        writer.event(&event);
    }
    let lines: Vec<&str> = std::str::from_utf8(&writer.out)
        .expect("the log is text")
        .lines()
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].contains("one"), "{lines:?}");
    assert!(lines[1].contains("turn.finished"), "{lines:?}");
    assert!(lines[2].contains("two"), "{lines:?}");
}

/// A frontend that stopped reading costs the stream the output it was behind
/// on, and never the events the transcript is rebuilt from.
#[test]
fn output_may_be_dropped_but_the_record_may_not() {
    assert!(!commits(&output("a line of output")), "output waits");
    assert!(commits(&finished()), "the record was dropped");
}

/// A log with a line of prose in it is a log no one can parse, so a failure
/// and a command a dead process left behind are said on the other stream —
/// and in words mode, where there is no log, everything still goes there.
#[test]
fn the_log_keeps_its_json_and_prose_goes_elsewhere() {
    let mut log = writer(Mode::Jsonl);
    log.event(&failed());
    let lines: Vec<&str> = std::str::from_utf8(&log.out)
        .expect("the log is text")
        .lines()
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        serde_json::from_str::<Event>(lines[0]).is_ok(),
        "the log is not parseable: {lines:?}"
    );
    assert!(said(&log).contains("the model is down"), "{}", said(&log));

    // Words mode has no log at all, so the same event stays on the stream a
    // person reads instead of being split across two.
    let mut words = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    words.event(&failed());
    assert!(words.err.is_empty(), "words mode split its output");
    assert!(
        String::from_utf8_lossy(&words.out).contains("the model is down"),
        "words mode dropped the failure"
    );
}

/// The drop hands the writer a marker so the last of the stream is drawn
/// before the process exits. A writer that is behind at that moment must not
/// lose it: waiting is the whole point of the settle.
#[test]
fn a_drop_that_finds_the_writer_behind_still_gets_its_flush() {
    let (jobs, queue) = channel();
    let behind = AtomicUsize::new(1);
    let written = AtomicUsize::new(0);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        let mut taken = 0;
        for job in queue {
            taken += 1;
            if let Job::Flush(ack) = job {
                let _ = ack.send(());
            }
        }
        taken
    });
    jobs.send(Job::Event(Box::new(output("last"))))
        .expect("the queue takes one event");
    settle(&jobs, &behind, &written);
    drop(jobs);
    assert_eq!(worker.join().expect("the writer finishes"), 2);
}

#[test]
fn settling_a_writer_that_stalled_does_not_hold_the_process_open() {
    let (jobs, queue) = channel();
    let behind = AtomicUsize::new(0);
    let written = AtomicUsize::new(0);
    let started = std::time::Instant::now();
    settle(&jobs, &behind, &written);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "settling waited forever on a writer that never answered"
    );
    drop(queue);
}

/// A frontend whose reader stopped must not stop the run.
///
/// The queue is what the turn is not allowed to wait on: a bounded one turns
/// a stalled reader into a blocked send on the thread driving the turn, and a
/// blocked thread never reaches the point where it could notice Ctrl+C.
#[test]
fn a_reader_that_stopped_never_blocks_the_sender() {
    let (jobs, queue) = channel::<Job>();
    let behind = AtomicUsize::new(0);
    let started = std::time::Instant::now();
    for _ in 0..QUEUE * 4 {
        behind.fetch_add(1, Ordering::Relaxed);
        jobs.send(Job::Event(Box::new(output("a line nobody reads"))))
            .expect("the queue keeps every event it is handed");
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the sender waited on a reader that stopped"
    );
    assert!(
        behind.load(Ordering::Relaxed) > QUEUE,
        "the backlog is not counted, so nothing would ever be dropped"
    );
    drop(queue);
}

/// The block a redirected stream gets: the description, the command under
/// it, and not one escape — a log or a pipe is read as plain text.
#[test]
fn human_output_drops_controls_and_bidi_but_keeps_its_own_style() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Output,
    });
    out.stream = false;
    out.out_ink = Ink::of(Palette::new(Theme::dark(), true, false));
    let hostile = "\u{1b}]0;owned\u{7}\u{202e}";
    out.event(&Event::committed(
        5,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ToolStarted {
            call_id: "call_1".into(),
            description: format!("Run {hostile}it"),
            command: format!("echo {hostile}it"),
            timeout_s: 30,
            shell: None,
            allowed: None,
        },
    ));
    out.event(&printed(&format!("{hostile}out\n")));
    let text = String::from_utf8(out.out).expect("the block is text");
    for removed in ["owned", "\u{202e}", "\u{7}"] {
        assert!(!text.contains(removed), "{text:?}");
    }
    assert!(text.contains("Run it"), "{text:?}");
    assert!(text.contains("echo it"), "{text:?}");
    assert!(text.contains("out"), "{text:?}");
    assert!(text.contains('\u{1b}'), "its own styling remains: {text:?}");
}

#[test]
fn streamed_and_final_answers_drop_controls_and_bidi() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&delta("stream \u{1b}]0;owned\u{7}\u{202e}ok"));
    let text = String::from_utf8(out.answer).expect("the answer is text");
    assert_eq!(text, "stream ok");

    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.answer("final \u{202e}ok \u{1b}[31mred");
    let text = String::from_utf8(out.answer).expect("the answer is text");
    assert_eq!(text, "final ok red\n");
}

#[test]
fn a_piped_run_draws_the_block_with_no_hue() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&started());
    out.event(&printed("hi from bash\n"));
    let text = String::from_utf8(out.out).expect("the block is text");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    insta::assert_snapshot!(text);
}

/// The same block on a terminal: the accent lands on the `$` and the
/// command sits with its `>` at metadata, in the roles the surface draws.
#[test]
fn a_terminal_run_colours_the_block_in_the_surfaces_roles() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.out_ink = Ink::of(Palette::new(
        servo_agent_plugin_sdk::palette::Theme::dark(),
        true,
        false,
    ));
    out.event(&started());
    out.event(&printed("hi from bash\n"));
    let text = String::from_utf8(out.out).expect("the block is text");
    insta::assert_snapshot!(text);
}

fn failed_command() -> Event {
    Event::committed(
        5,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ToolFinished {
            call_id: "call_1".into(),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(
                1,
                "the reason it died\n".to_owned(),
            )
            .with_exit_code(Some(1))
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(false)
            .with_output_path(None)
            .with_output_bytes(19)
            .with_output_lines(1)
            .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        },
    )
}

/// Output is opt-in, but a failure's output is the failure: it is shown at
/// every level, under the command it came from.
#[test]
fn a_failure_shows_its_output_at_the_default_level() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&started());
    out.event(&failed_command());
    let text = String::from_utf8(out.out).expect("the block is text");
    assert!(text.contains("    the reason it died"), "{text:?}");
    assert!(text.contains("! exit 1"), "{text:?}");
}

/// The block as a stream with no colour in it gets it, line by line.
fn rendered(prefix: &str, lines: &str) -> String {
    let ink = Ink::of(Palette::none());
    lines
        .lines()
        .map(|line| ink.line(Role::Dim, prefix, line) + "\n")
        .collect()
}

#[test]
fn a_line_keeps_its_prefix_and_its_trailing_newline_is_not_doubled() {
    assert_eq!(rendered("> ", "one\ntwo\n"), "> one\n> two\n");
}

#[test]
fn a_blank_line_of_output_keeps_a_bare_prefix() {
    assert_eq!(rendered("> ", "one\n\ntwo"), "> one\n>\n> two\n");
}

#[test]
fn a_call_that_worked_gets_no_status_line() {
    assert_eq!(failure_line(Some(0), None, false, false), None);
}

#[test]
fn a_failed_call_says_how_it_failed() {
    assert_eq!(
        failure_line(Some(3), None, false, false).as_deref(),
        Some("! exit 3")
    );
    assert_eq!(
        failure_line(None, Some(9), false, false).as_deref(),
        Some("! signal 9")
    );
    assert_eq!(
        failure_line(Some(3), None, true, false).as_deref(),
        Some("! timed out")
    );
    assert_eq!(
        failure_line(Some(3), None, true, true).as_deref(),
        Some("! interrupted")
    );
}

#[test]
fn carriage_returns_do_not_reach_the_terminal() {
    assert_eq!(rendered("> ", "one\r\ntwo\r\n"), "> one\n> two\n");
}

/// An `Unverified` record covers a failed process-table read and an exit that
/// could not be confirmed, so the line may not claim a process is running or
/// that it was deliberately left alone. It keeps the reason, which names the
/// check that failed.
#[test]
fn an_unverified_record_only_says_the_stop_could_not_be_confirmed() {
    let line = reaped(
        7,
        ReapOutcome::Unverified,
        Some("`ps` could not list the process table"),
        None,
    )
    .expect("unverified is worth a line");
    assert!(line.contains("could not be confirmed stopped"), "{line}");
    assert!(line.contains("may still be running"), "{line}");
    assert!(!line.contains("is running as pid"), "{line}");
    assert!(!line.contains("left alone"), "{line}");
    assert!(
        line.contains("`ps` could not list the process table"),
        "{line}"
    );
}

#[test]
fn a_stopped_record_says_the_command_was_running_and_was_stopped() {
    let line = reaped(7, ReapOutcome::Stopped, None, None).expect("stopped is worth a line");
    assert!(line.contains("was still running"), "{line}");
    assert!(line.contains("was stopped"), "{line}");
}

/// An attempt that streamed half a reply and then failed leaves those words on
/// the screen; the model starts the reply over. What it must not do is run the
/// second attempt into the first, which reads as one mangled answer that the
/// run then reports as a success.
#[test]
fn a_retried_attempt_does_not_run_into_the_one_it_replaced() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&delta("Hel"));
    out.event(&retry(1));
    out.event(&delta("Hello"));
    let answer = String::from_utf8(out.answer.clone()).expect("the reply is text");
    assert_eq!(answer, "Hel\nHello");
    let prose = String::from_utf8(out.out.clone()).expect("the note is text");
    assert!(prose.contains("retry 1"), "{prose:?}");
}

/// The diagnostic goes to the other stream, but a terminal is one screen: a
/// reply still open when the run gives up would swallow the note that says so.
#[test]
fn a_failure_after_streaming_ends_the_reply_first() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&delta("Hel"));
    out.event(&failed());
    let answer = String::from_utf8(out.answer.clone()).expect("the reply is text");
    assert_eq!(answer, "Hel\n");
}

fn responded() -> Event {
    Event::committed(
        8,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = "Hello again".to_owned();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            thought_ms: None,
            reply_blob: Some(BlobRef::new("blob_1")),
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        },
    )
}

/// One round of a turn is one reply, so the round's end is what puts the next
/// reply on a line of its own instead of running the two together.
#[test]
fn a_finished_round_ends_the_line_it_streamed() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&delta("Hello"));
    out.event(&responded());
    out.event(&delta(" again"));
    out.event(&responded());
    let answer = String::from_utf8(out.answer).expect("the reply is text");
    assert_eq!(answer, "Hello\n again\n");
}

/// Some providers send a piece with no text in it — the role, or the frame
/// before a tool call. It is not a line being written, so the answer that
/// follows it is written whole rather than closed as if one was open.
#[test]
fn a_delta_with_no_text_leaves_no_line_open() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&delta(""));
    assert!(out.answer.is_empty(), "the empty piece was drawn");
    out.answer("hello");
    assert_eq!(out.answer, b"hello\n".to_vec());
}

fn warned() -> Event {
    Event::committed(
        9,
        "2026-01-01T00:00:00Z",
        CommittedPayload::Warning {
            code: "truncated".to_owned(),
            message: "the reply hit the token limit".to_owned(),
            hint: None,
        },
    )
}

/// A warning is the run's own note about what it did, not a failure: it is
/// drawn in the role that reads as a caution and named as a warning.
#[test]
fn a_warning_is_drawn_as_a_warning() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&warned());
    let text = String::from_utf8(out.out).expect("the note is text");
    assert!(
        text.contains("warning: the reply hit the token limit"),
        "{text:?}"
    );
}

fn faulted(plugin: &str, message: &str) -> Event {
    Event::committed(
        11,
        "2026-01-01T00:00:00Z",
        CommittedPayload::PluginError {
            plugin: plugin.to_owned(),
            point: servo_agent_plugin_sdk::HookPoint::ModelRequest,
            message: message.to_owned(),
        },
    )
}

/// A hook that faults is reported on the surface, so a fail-closed action or
/// a turned-off fail-open hook is never silent. It is any plugin's, since the
/// message names the plugin and point a person needs to look at.
#[test]
fn a_plugin_that_faulted_is_said_as_a_warning() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&faulted("budgeting", "the hook panicked: boom"));
    out.event(&faulted("curfew", "the hook did not answer within 5s"));
    assert_eq!(
        String::from_utf8(out.out).expect("the note is text"),
        "warning: plugin budgeting failed at model_request: the hook panicked: boom\n\
             warning: plugin curfew failed at model_request: the hook did not answer within 5s\n"
    );
}

/// Quiet drops progress, and a plugin that is no longer watching is not progress.
#[test]
fn a_quiet_run_still_says_a_plugin_faulted() {
    let mut out = writer(Mode::Human {
        quiet: true,
        commands: CommandLevel::Command,
    });
    out.event(&faulted("budgeting", "the hook panicked: boom"));
    let text = String::from_utf8(out.out).expect("the note is text");
    assert!(text.contains("plugin budgeting failed"), "{text:?}");
}

/// In log mode stdout stays the log, one JSON event a line, and the words go to
/// stderr beside the other failures a person must not miss.
#[test]
fn in_log_mode_a_plugin_fault_is_json_on_stdout_and_words_on_stderr() {
    let mut log = writer(Mode::Jsonl);
    log.event(&faulted("budgeting", "the hook panicked: boom"));

    let stdout = String::from_utf8(log.out.clone()).expect("the log is text");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let parsed: Event = serde_json::from_str(lines[0]).expect("the log stays parseable");
    assert!(matches!(parsed.payload, EventPayload::PluginError { .. }));
    assert_eq!(
        said(&log),
        "warning: plugin budgeting failed at model_request: the hook panicked: boom\n"
    );
}

/// The message is a plugin's own words, which a terminal must not act on.
#[test]
fn a_plugin_fault_message_cannot_move_the_cursor() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&faulted("budgeting", "boom\u{1b}[2J"));
    let text = String::from_utf8(out.out).expect("the note is text");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(text.contains("boom"), "{text:?}");
}

/// A warning can quote what an endpoint called itself or how it ended a
/// reply, which a terminal must not act on either.
#[test]
fn a_warning_cannot_move_the_cursor() {
    for (message, said) in [
        (
            "the endpoint served `gpt\u{1b}[2J-5`",
            "warning: the endpoint served gpt-5\n",
        ),
        ("ended with `a\rb\u{7}`", "warning: ended with ab\n"),
        ("plain words", "warning: plain words\n"),
        ("", "warning: \n"),
    ] {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&Event::committed(
            12,
            "2026-01-01T00:00:00Z",
            CommittedPayload::Warning {
                code: "served_model".to_owned(),
                message: message.to_owned(),
                hint: None,
            },
        ));
        let text = String::from_utf8(out.out).expect("the note is text");
        assert_eq!(text, said, "{message:?}");
    }
}

#[test]
fn a_refused_command_and_the_policys_answer_are_both_said() {
    let asked = CommittedPayload::ApprovalRequested {
        approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
        call_id: "call_1".into(),
        detail: servo_agent_plugin_sdk::Escalation::new(
            Some(1),
            vec![servo_agent_plugin_sdk::Denial::new(
                "file-write-create",
                "/opt/\u{1b}[2Ja",
            )],
            None,
        ),
    };
    for (decision, expected) in [
        (
            servo_agent_plugin_sdk::ApprovalDecision::Deny,
            "not rerun: refused by the approval policy (see --approve)",
        ),
        (
            servo_agent_plugin_sdk::ApprovalDecision::AllowOnce,
            "rerunning with ",
        ),
    ] {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&Event::committed(1, "2026-01-01T00:00:00Z", asked.clone()));
        out.event(&Event::committed(
            2,
            "2026-01-01T00:00:00Z",
            CommittedPayload::ApprovalResolved {
                approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
                decision,
                by: servo_agent_plugin_sdk::ApprovalBy::Policy,
            },
        ));
        let text = String::from_utf8(out.out).expect("text");
        assert!(
            text.contains("warning: sandbox denied: file-write-create /opt/a"),
            "{text:?}"
        );
        assert!(text.contains(expected), "{text:?}");
    }
}

#[test]
fn a_command_that_was_not_run_says_so_unless_quiet() {
    for (quiet, plugin, said) in [
        (false, "permissions", "not run: `rm` is refused\n"),
        (true, "permissions", ""),
        // A plugin says what it wants to say itself.
        (false, "other", ""),
    ] {
        let mut out = writer(Mode::Human {
            quiet,
            commands: CommandLevel::Command,
        });
        out.event(&Event::committed(
            1,
            "2026-01-01T00:00:00Z",
            CommittedPayload::ToolVetoed {
                call_id: "call_1".into(),
                plugin: plugin.to_owned(),
                reason: "`rm` is refused".to_owned(),
                content: None,
            },
        ));
        assert_eq!(String::from_utf8(out.out).expect("text"), said, "{plugin}");
    }
}

#[test]
fn what_was_granted_is_said_even_when_quiet() {
    let mut out = writer(Mode::Human {
        quiet: true,
        commands: CommandLevel::Command,
    });
    out.event(&Event::committed(
        1,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ApprovalRequested {
            approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
            call_id: "call_1".into(),
            detail: servo_agent_plugin_sdk::Escalation::new(
                Some(1),
                Vec::new(),
                Some(servo_agent_plugin_sdk::Capabilities::new(
                    vec!["/opt/\u{1b}[2Jout".to_owned()],
                    Some(servo_agent_plugin_sdk::NetworkGrant::Hosts(vec![
                        "crates.io:443".to_owned(),
                    ])),
                )),
            ),
        },
    ));
    out.event(&Event::committed(
        2,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ApprovalResolved {
            approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
            decision: servo_agent_plugin_sdk::ApprovalDecision::AllowOnce,
            by: servo_agent_plugin_sdk::ApprovalBy::Policy,
        },
    ));

    let text = String::from_utf8(out.out).expect("text");
    assert!(
        text.contains("rerunning with write /opt/out, connect to crates.io:443"),
        "{text:?}"
    );
}

fn abandoned() -> Event {
    Event::committed(
        10,
        "2026-01-01T00:00:00Z",
        CommittedPayload::CommandReaped {
            pid: 4711,
            outcome: ReapOutcome::Stopped,
            reason: None,
            session_id: None,
        },
    )
}

/// The workspace may have changed under a resumed turn and every other event
/// is the turn's own record, so the reaped command is said in words rather
/// than left for a reader who knows which log line to look for.
#[test]
fn a_command_a_dead_process_left_behind_is_said_out_loud() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&abandoned());
    let text = String::from_utf8(out.out).expect("the note is text");
    assert!(
        text.contains("warning: a command from the interrupted turn"),
        "{text:?}"
    );
    assert!(text.contains("4711"), "{text:?}");
}

fn reaped_event(outcome: ReapOutcome, reason: Option<&str>, session: Option<&str>) -> Event {
    Event::committed(
        10,
        "2026-01-01T00:00:00Z",
        CommittedPayload::CommandReaped {
            pid: 4711,
            outcome,
            reason: reason.map(str::to_owned),
            session_id: session.map(SessionId::from),
        },
    )
}

fn reap_note(event: &Event) -> String {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(event);
    String::from_utf8(out.out).expect("the note is text")
}

/// A resume that settled a descendant's command has to say whose it was: the
/// resumed session's own turn did not start it, and a line that read as the
/// session's own would send the person looking in the wrong log.
#[test]
fn a_descendants_stopped_command_names_the_session_that_left_it() {
    let text = reap_note(&reaped_event(ReapOutcome::Stopped, None, Some("ses_child")));
    assert_eq!(
        text,
        "warning: a command left by session ses_child was still running (pid 4711) and was stopped\n"
    );
}

#[test]
fn a_descendants_unconfirmed_command_names_the_session_and_keeps_the_reason() {
    let text = reap_note(&reaped_event(
        ReapOutcome::Unverified,
        Some("the process table could not be read"),
        Some("ses_child"),
    ));
    assert_eq!(
        text,
        "warning: a command left by session ses_child (pid 4711) could not be confirmed stopped \
             and may still be running: the process table could not be read\n"
    );
}

/// The session's own command reads exactly as it did before the record could
/// name a session, so a log with no `session_id` renders the same lines.
#[test]
fn a_sessions_own_command_reads_as_it_always_did() {
    assert_eq!(
        reap_note(&reaped_event(ReapOutcome::Stopped, None, None)),
        "warning: a command from the interrupted turn was still running (pid 4711) and was stopped\n"
    );
    assert_eq!(
        reap_note(&reaped_event(ReapOutcome::Unverified, Some("gone"), None)),
        "warning: a command from the interrupted turn (pid 4711) could not be confirmed stopped \
             and may still be running: gone\n"
    );
}

/// A session id comes out of a log file and is printed verbatim, so an id a
/// hand-edited log filled with a terminal sequence would otherwise reach the
/// reader's terminal as one: the line is for reading, not for the terminal to
/// obey.
#[test]
fn a_descendants_session_id_cannot_carry_a_terminal_escape() {
    let text = reap_note(&reaped_event(
        ReapOutcome::Stopped,
        None,
        Some("ses_\u{1b}]0;owned\u{7}child"),
    ));
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{7}'), "{text:?}");
    assert_eq!(
        text,
        "warning: a command left by session ses_child was still running (pid 4711) and was stopped\n"
    );
}

/// A turn that stopped where the person stopped it produced no answer, and a
/// run that then exited silently would look like one that finished.
#[test]
fn a_turn_stopped_where_the_person_stopped_it_says_so() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&finished_early());
    let text = String::from_utf8(out.out).expect("the note is text");
    assert!(text.contains("interrupted"), "{text:?}");
}

fn finished_early() -> Event {
    Event::committed(
        11,
        "2026-01-01T00:00:00Z",
        CommittedPayload::TurnFinished {
            turn_id: TurnId::from("turn_1"),
            reason: TurnReason::Interrupted,
            stopped_by: None,
        },
    )
}

/// Quiet mode is the block without the chatter around it: how the retry went,
/// the status line under a call, and the note that the turn was interrupted
/// are progress, and progress is what was turned off.
#[test]
fn a_quiet_run_drops_the_progress_lines() {
    let mut out = writer(Mode::Human {
        quiet: true,
        commands: CommandLevel::Command,
    });
    out.event(&retry(1));
    out.event(&started());
    out.event(&failed_command());
    out.event(&finished_early());
    let text = String::from_utf8(out.out).expect("the prose is text");
    assert!(text.contains("$ Print a line"), "{text:?}");
    assert!(!text.contains("retry 1"), "{text:?}");
    assert!(!text.contains("the reason it died"), "{text:?}");
    assert!(!text.contains("! exit 1"), "{text:?}");
    assert!(!text.contains("interrupted"), "{text:?}");
}

/// A warning and a command a dead process left behind are not progress: they
/// are the run saying what it did, so quiet mode is not what turns them off.
#[test]
fn a_quiet_run_still_says_what_it_did() {
    let mut out = writer(Mode::Human {
        quiet: true,
        commands: CommandLevel::Command,
    });
    out.event(&warned());
    out.event(&abandoned());
    let text = String::from_utf8(out.out).expect("the prose is text");
    assert!(text.contains("the reply hit the token limit"), "{text:?}");
    assert!(text.contains("4711"), "{text:?}");
}

/// At `commands = description` the block is the sentence the model wrote
/// about the call: the command under it is exactly what was not asked for.
#[test]
fn a_description_level_block_names_the_call_and_hides_its_command() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Description,
    });
    out.event(&started());
    out.event(&printed("hi from bash\n"));
    let text = String::from_utf8(out.out).expect("the block is text");
    assert!(text.contains("$ Print a line"), "{text:?}");
    assert!(!text.contains("echo hi from bash"), "{text:?}");
    assert!(
        !text.contains("hi from bash\n"),
        "output is opt-in at this level: {text:?}"
    );
}

/// A failure's output is the failure at every level, and with no command
/// drawn above it it sits under the description at the indent that says so.
#[test]
fn a_description_level_failure_sits_under_the_sentence_it_belongs_to() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Description,
    });
    out.event(&started());
    out.event(&failed_command());
    let text = String::from_utf8(out.out).expect("the block is text");
    assert!(text.contains("\n  the reason it died\n"), "{text:?}");
    assert!(!text.contains("    the reason it died"), "{text:?}");
    assert!(text.contains("! exit 1"), "{text:?}");
}

fn unreachable() -> Event {
    Event::committed(
        12,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ModelError {
            req_id: ReqId::from("req_1"),
            error_kind: ErrorKind::new(ErrorKind::CONNECT),
            status: None,
            message: "connection refused".to_owned(),
        },
    )
}

/// A run that waits a minute between attempts says what it is waiting for, with
/// nothing in the endpoint's words that a terminal would act on.
#[test]
fn a_retry_says_the_endpoints_reason() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&Event::committed(
        7,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ModelRetry {
            req_id: ReqId::from("req_1"),
            attempt: 1,
            max_attempts: Some(6),
            error_kind: ErrorKind::new(ErrorKind::HTTP_STATUS),
            status: Some(429),
            retry_in_ms: 60_000,
            message: Some("HTTP 429: slow\u{1b}[2J down".to_owned()),
        },
    ));
    let text =
        String::from_utf8(out.out).expect("the prose is text") + &String::from_utf8_lossy(&out.err);
    assert!(
        text.contains("retry 1 after http_status in 60000ms: HTTP 429: slow"),
        "{text:?}"
    );
    assert!(!text.contains('\u{1b}'), "{text:?}");
}

/// The message names the symptom and nothing the person can act on; the hint
/// names the config key that decided where the request went.
#[test]
fn a_failure_with_a_next_step_prints_the_hint_under_it() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&unreachable());
    let text = String::from_utf8(out.out).expect("the prose is text");
    let message = text.find("connection refused").expect("the failure line");
    let hint = text.find("providers.test.base_url").expect("the hint");
    assert!(message < hint, "the hint came before the failure: {text:?}");
}

/// The sink a run uses: the same queue and the same writer thread the binary
/// has, so what these tests read is the state it keeps for the run rather
/// than a stub standing in for it.
fn sink(mode: Mode, stream: bool) -> StreamSink {
    StreamSink::new(mode, stream, context(), &Theme::dark())
}

/// A piece of the reply as the session emits one: unnumbered, because it is
/// drawn and never part of the record the transcript is rebuilt from.
fn piece(text: &str) -> Event {
    Event::transient(TransientPayload::ModelDelta {
        req_id: "req_1".into(),
        block: None,
        reasoning: None,
        text: Some(text.to_owned()),
        tool_call_delta: None,
        opaque: None,
    })
}

/// A reply drawn as it arrives is already on the screen when the turn ends.
/// The run asks before it prints the answer again, so this is the whole of
/// what keeps a streamed reply from being said twice.
#[test]
fn a_piece_of_the_answer_tells_the_run_it_was_streamed() {
    let sink = sink(
        Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        },
        true,
    );
    assert!(!sink.streamed(), "nothing had been drawn yet");
    sink.write(piece("hello"))
        .expect("a viewer never fails a turn");
    assert!(sink.streamed(), "the piece was not counted as the answer");
    sink.answer("hello".to_owned());
    sink.break_line();
    assert!(sink.streamed(), "closing the line forgot what was drawn");
}

/// In log mode the delta is a line of the log and there is no answer stream
/// it reached, so the run still prints the answer.
#[test]
fn a_log_run_never_calls_its_delta_an_answer() {
    let sink = sink(Mode::Jsonl, true);
    sink.write(piece("hello"))
        .expect("a viewer never fails a turn");
    assert!(!sink.streamed(), "a log called its delta an answer");
}

/// `--no-stream` fetches the whole reply behind the turn, so no piece was
/// drawn and the answer is still the run's to print.
#[test]
fn a_run_without_streaming_has_its_answer_left_to_print() {
    let sink = sink(
        Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        },
        false,
    );
    sink.write(piece("hello"))
        .expect("a viewer never fails a turn");
    assert!(!sink.streamed(), "an unstreamed run called itself streamed");
}

/// The sink says what went wrong when it happens, which is what lets the run
/// exit without saying it a second time.
#[test]
fn a_failure_said_when_it_happened_is_not_repeated_at_the_end() {
    let sink = sink(
        Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        },
        true,
    );
    assert!(!sink.told(), "nothing had gone wrong yet");
    sink.write(failed()).expect("a viewer never fails a turn");
    assert!(sink.told(), "the run would say the failure twice");
}

fn turn_failed(message: &str) -> Event {
    Event::committed(
        12,
        "2026-01-01T00:00:00Z",
        CommittedPayload::Warning {
            code: "turn.failed".to_owned(),
            message: message.to_owned(),
            hint: None,
        },
    )
}

/// The run says why a turn failed on the lines it ends with, so the session's own
/// record of it is not drawn as a second account.
#[test]
fn a_failed_turns_warning_is_left_for_the_run_to_say() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&turn_failed("the disk is full"));
    assert_eq!(
        (String::from_utf8_lossy(&out.out), said(&out)),
        ("".into(), String::new())
    );
}

#[test]
fn a_log_keeps_a_failed_turns_warning() {
    let mut out = writer(Mode::Jsonl);
    out.event(&turn_failed("the disk is full"));
    let line = String::from_utf8(out.out).expect("JSON");
    assert!(line.contains("turn.failed"), "{line}");
}

#[test]
fn the_sink_names_why_the_last_turn_failed_and_nothing_for_another_warning() {
    let sink = StreamSink::new(Mode::Jsonl, true, context(), &Theme::default());
    assert_eq!(sink.failure(), None);
    sink.write(warned()).expect("a viewer takes it");
    assert_eq!(sink.failure(), None);
    sink.write(turn_failed("the disk is full"))
        .expect("a viewer takes it");
    assert_eq!(sink.failure().as_deref(), Some("the disk is full"));
}

/// The run's `Error:` and `Hint:` come from the theme its blocks and warnings are
/// drawn in, not from colours of their own.
#[test]
fn a_failed_request_is_painted_in_the_runs_theme() {
    let palette = Palette::new(Theme::dark(), true, false);
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.out_ink = Ink::of(palette.clone());

    out.event(&unreachable());

    let text = String::from_utf8(out.out).expect("the prose is text");
    let error = format!("{}Error: connection refused", palette.ansi(Role::Alert));
    assert!(text.contains(&error), "{text:?}");
    let hint = format!("{}Hint: ", palette.ansi(Role::Dim));
    assert!(text.contains(&hint), "{text:?}");
}

/// A pipe whose reader is gone.
struct Gone;

impl Write for Gone {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("nobody reads"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_line_of_the_log_that_was_not_written_is_remembered() {
    let lost_by = |mode| {
        let lost = Lost::default();
        let mut writer = Writer {
            mode,
            stream: true,
            context: Some(context()),
            out_ink: Ink::of(Palette::none()),
            err_ink: Ink::of(Palette::none()),
            out: Gone,
            err: Vec::new(),
            answer: Vec::new(),
            open: false,
            offered: None,
            closed: false,
            main: None,
            lost: Arc::clone(&lost),
            screen: None,
        };
        writer.event(&piece("hello"));
        drop(writer);
        Arc::into_inner(lost)
            .expect("the writer is gone")
            .into_inner()
            .expect("unpoisoned")
            .map(|(_, why)| why)
    };
    assert_eq!(lost_by(Mode::Jsonl).as_deref(), Some("nobody reads"));
    let progress = Mode::Human {
        quiet: false,
        commands: CommandLevel::Output,
    };
    assert_eq!(lost_by(progress), None, "progress is not the log");
}

#[test]
fn an_answer_that_was_not_written_is_remembered_in_every_mode() {
    let lost = Lost::default();
    let mut writer = Writer {
        mode: Mode::Human {
            quiet: true,
            commands: CommandLevel::Output,
        },
        stream: false,
        context: Some(context()),
        out_ink: Ink::of(Palette::none()),
        err_ink: Ink::of(Palette::none()),
        out: Vec::new(),
        err: Vec::new(),
        answer: Gone,
        open: false,
        offered: None,
        closed: false,
        main: None,
        lost: Arc::clone(&lost),
        screen: None,
    };
    writer.answer("done");
    let why = lost.lock().expect("unpoisoned").clone();
    assert_eq!(why.map(|(_, why)| why).as_deref(), Some("nobody reads"));
}

#[test]
fn the_log_ends_with_the_result_of_the_run() {
    let mut out = writer(Mode::Jsonl);
    let result = servo_agent_plugin_sdk::protocol::AnswerResult::fits(true.into());
    out.event(&Event::committed(
        1,
        "now",
        CommittedPayload::RunResult { result },
    ));
    let ended = out.out.len();
    out.event(&piece("late"));
    assert!(ended > 0);
    assert_eq!(out.out.len(), ended);
}

/// The log on stdout does not say a piece of an answer before the whole is checked.
#[test]
fn a_run_with_a_schema_says_no_piece_of_a_reply() {
    let posted = |whole: bool| {
        let mut sink = sink(Mode::Jsonl, true).whole_replies(whole);
        // In the place of the writer, so the test does not wait for its thread.
        let (jobs, queue) = channel();
        sink.jobs = jobs;
        sink.write(piece("hel")).expect("written");
        queue.try_recv().is_ok()
    };
    assert!(!posted(true));
    assert!(posted(false));
}

#[test]
fn a_command_in_a_named_shell_says_which() {
    let mut out = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    out.event(&Event::committed(
        5,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ToolStarted {
            call_id: "call_1".into(),
            description: "Run the tests".to_owned(),
            command: "cd api\npytest".to_owned(),
            timeout_s: 30,
            shell: Some("py".to_owned()),
            allowed: None,
        },
    ));
    let text = String::from_utf8(out.out).expect("the block is text");
    assert!(text.contains("> [py] cd api\n> pytest\n"), "{text:?}");
}

#[cfg(feature = "tui")]
type Buffered = Writer<Vec<u8>, Vec<u8>, Vec<u8>>;

/// A run on a terminal, whose answer goes to a file or to the same terminal.
#[cfg(feature = "tui")]
fn on_a_terminal(answer_too: bool) -> (Buffered, Shared) {
    let window = Shared::default();
    let stream = || Box::new(window.clone()) as Box<dyn Write + Send>;
    let look = servo_agent_tui::RunLook {
        palette: Palette::none(),
        commands: CommandLevel::Command,
        thinking: servo_agent_plugin_sdk::ThinkingVerbosity::Line,
        quiet: false,
        max_width: None,
    };
    let streams = servo_agent_tui::RunStreams {
        work: Some(stream()),
        answer: answer_too.then(stream),
        size: Box::new(|| Some((80, 40))),
    };
    let mut writer = writer(Mode::Human {
        quiet: false,
        commands: CommandLevel::Command,
    });
    writer.screen = Some(super::Screen::new(look, streams));
    (writer, window)
}

#[cfg(feature = "tui")]
fn shown(window: &Shared) -> String {
    let log = window.0.lock().expect("the log is not poisoned");
    String::from_utf8_lossy(&log).into_owned()
}

/// The terminal shows the work, and a file gets the words as the model wrote them.
#[cfg(feature = "tui")]
#[test]
fn a_run_on_a_terminal_leaves_a_redirected_answer_as_the_model_wrote_it() {
    let (mut writer, window) = on_a_terminal(false);
    writer.event(&started());
    writer.event(&printed("hi from bash\n"));
    writer.event(&delta("so **bold**"));
    writer.answer("so **bold**");
    writer.job(Job::End);
    assert_eq!(writer.answer, b"so **bold**\n".to_vec());
    assert!(writer.out.is_empty(), "nothing is said twice");
    let shown = shown(&window);
    assert!(shown.contains("$  Print a line"), "{shown}");
    assert!(shown.contains("↳  echo hi from bash"), "{shown}");
    assert!(!shown.contains("bold"), "{shown}");
}

/// An answer on the terminal is formatted there and written nowhere else, and what the sink
/// or the command line has to say is on the screen with it.
#[cfg(feature = "tui")]
#[test]
fn a_run_on_a_terminal_draws_its_answer_and_what_is_said() {
    let (mut writer, window) = on_a_terminal(true);
    writer.event(&delta("so **bold**"));
    writer.job(Job::Say("Error: no network".to_owned()));
    writer.answer("so **bold**");
    writer.job(Job::Cost(std::collections::BTreeMap::new()));
    let (ack, _settled) = std::sync::mpsc::sync_channel(1);
    writer.job(Job::Flush(ack));
    assert!(writer.answer.is_empty(), "the screen has the answer");
    let shown = shown(&window);
    assert!(shown.contains("\x1b[1mbold\x1b[0m"), "{shown}");
    assert!(shown.contains("▲  Error: no network"), "{shown}");
}

/// What only the sink words, such as a failure of the endpoint, takes the marks of the screen.
#[cfg(feature = "tui")]
#[test]
fn a_failure_the_sink_words_is_said_on_the_screen() {
    let (mut writer, window) = on_a_terminal(true);
    writer.event(&Event::committed(
        7,
        "2026-01-01T00:00:00Z",
        CommittedPayload::ModelError {
            req_id: ReqId::from("r"),
            error_kind: ErrorKind::new(ErrorKind::STREAM),
            status: None,
            message: "cut off".to_owned(),
        },
    ));
    writer.job(Job::End);
    assert!(writer.out.is_empty(), "nothing is said beside the screen");
    let shown = shown(&window);
    assert!(
        shown.contains("▲  Error: ") && shown.contains("cut off"),
        "{shown}"
    );
}
