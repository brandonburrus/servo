use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::palette::{Palette, Theme};
use servo_agent_plugin_sdk::protocol::{ExecOutcome, ShellRecord};
use servo_agent_plugin_sdk::{
    AssistantBlock, CommittedPayload, ErrorKind, FinishReason, ReqId, ToolCallDelta, TurnId,
    TurnReason, Usage,
};

use super::*;
use crate::agents::fake::{event, said};

/// One terminal that both streams of a run are, which does what the escapes say.
#[derive(Clone, Default)]
struct Window {
    raw: Arc<Mutex<Vec<u8>>>,
}

impl Write for Window {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.raw
            .lock()
            .expect("the screen")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Window {
    fn raw(&self) -> String {
        String::from_utf8(self.raw.lock().expect("the screen").clone()).expect("text")
    }

    /// The rows a person sees, those that scrolled away among them.
    fn text(&self) -> String {
        let raw = self.raw();
        let mut rows = vec![String::new()];
        let mut rest = raw.as_str();
        while let Some(char) = rest.chars().next() {
            rest = &rest[char.len_utf8()..];
            match char {
                '\n' => rows.push(String::new()),
                '\r' => {}
                '\x1b' if rest.starts_with(']') => {
                    let end = rest.find("\x1b\\").expect("an end of the link");
                    rest = &rest[end + 2..];
                }
                '\x1b' => {
                    let end = rest
                        .find(char::is_alphabetic)
                        .expect("an end of the escape");
                    if rest[end..].starts_with('A') {
                        let up: usize = rest[1..end].parse().expect("a number of rows");
                        rows.truncate(rows.len() - up);
                        rows.pop();
                        rows.push(String::new());
                    }
                    rest = &rest[end + 1..];
                }
                char => rows.last_mut().expect("a row").push(char),
            }
        }
        rows.join("\n")
    }
}

fn plain() -> RunLook {
    RunLook {
        palette: Palette::none(),
        commands: CommandLevel::Command,
        thinking: ThinkingVerbosity::Line,
        quiet: false,
        max_width: None,
    }
}

fn output(look: RunLook, work: bool, answer: bool, size: (u16, u16)) -> (RunOutput, Window) {
    let window = Window::default();
    let stream = |on: bool| on.then(|| Box::new(window.clone()) as Box<dyn Write + Send>);
    let streams = RunStreams {
        work: stream(work),
        answer: stream(answer),
        size: Box::new(move || Some(size)),
    };
    (RunOutput::new(look, streams), window)
}

fn delta(reasoning: Option<&str>, text: Option<&str>) -> Event {
    Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r"),
        block: None,
        reasoning: reasoning.map(str::to_owned),
        text: text.map(str::to_owned),
        tool_call_delta: None,
        opaque: None,
    })
}

fn begun() -> Event {
    let turn_id = TurnId::new("t");
    event(2, CommittedPayload::TurnStarted { turn_id })
}

fn over(reason: TurnReason) -> Event {
    event(
        90,
        CommittedPayload::TurnFinished {
            turn_id: TurnId::new("t"),
            reason,
            stopped_by: None,
        },
    )
}

fn replied(text: &str) -> Event {
    event(
        80,
        CommittedPayload::ModelResponse {
            req_id: ReqId::from("r"),
            msg_id: MsgId::from("a"),
            blocks: vec![AssistantBlock::text(text.to_owned())],
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(1, 1, None, None),
            latency_ms: 1,
            thought_ms: None,
            reply_blob: None,
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        },
    )
}

fn ran(id: &str, command: &str) -> Event {
    event(
        5,
        CommittedPayload::ToolStarted {
            call_id: CallId::new(id),
            description: format!("Run {id}"),
            command: command.to_owned(),
            timeout_s: 60,
            shell: None,
            allowed: None,
        },
    )
}

fn done(id: &str, code: i32, printed: &str) -> Event {
    event(
        6,
        CommittedPayload::ToolFinished {
            call_id: CallId::new(id),
            shell_reset: false,
            shell: ShellRecord::default(),
            cwd: None,
            outcome: ExecOutcome::new(1200, printed.to_owned())
                .with_exit_code(Some(code))
                .with_output_bytes(printed.len() as u64)
                .with_output_lines(printed.lines().count() as u64),
            parts: Vec::new(),
            annotations: Vec::new(),
        },
    )
}

fn numbered(count: usize) -> String {
    (1..=count).map(|at| format!("line {at}\n")).collect()
}

/// The rows of `text` without the blank ones and the space at their edges.
fn rows(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .collect()
}

/// A command that worked says no more than what ran, one that failed shows the end of what it
/// printed, and what still goes on is gone once the run is over.
#[test]
fn a_run_reads_as_the_transcript_and_leaves_nothing_that_moves() {
    let (mut run, window) = output(plain(), true, true, (60, 30));
    for event in [said(1, "fix it"), begun(), ran("one", "cargo test")] {
        assert!(run.event(&event));
        run.draw();
    }
    assert!(window.text().contains("Executing"), "{}", window.text());
    for event in [
        done("one", 0, "fine\n"),
        ran("two", "cargo build"),
        done("two", 101, &numbered(12)),
        delta(None, Some("It is **fixed**.")),
        replied("It is **fixed**."),
        over(TurnReason::Completed),
    ] {
        assert!(run.event(&event));
        run.tick();
        run.draw();
    }
    run.cost(BTreeMap::new());
    run.end();
    let text = window.text();
    assert!(!text.contains("fix it"), "the shell shows the task: {text}");
    let shown = rows(&text);
    assert!(
        shown[0].starts_with("$ Run one") && shown[0].contains('✓'),
        "{text}"
    );
    assert_eq!(shown[1], "↳ cargo test");
    assert!(
        shown[2].starts_with("$ Run two") && shown[2].contains("✗ (exit 101)"),
        "{text}"
    );
    assert_eq!(
        shown[3..6],
        ["↳ cargo build", "… 2 more lines above", "line 3"]
    );
    assert_eq!(shown[14..16], ["line 12", "● It is fixed."]);
    assert!(shown[16].starts_with("✓ Completed"), "{text}");
    assert_eq!(shown.len(), 17, "{text}");
}

/// A run that is cut off writes its command for good while it runs, and what stands for its
/// mark in the surface's own frames is nothing a terminal can draw.
#[test]
fn a_command_that_never_ended_has_dots_that_a_terminal_can_draw() {
    // As `servo run` always is.
    crate::pictures::spinner::as_text();
    let (mut run, window) = output(plain(), true, true, (60, 30));
    for event in [said(1, "fix it"), begun(), ran("one", "cargo test")] {
        assert!(run.event(&event));
    }
    run.end();
    let text = window.text();
    assert!(text.contains("•••"), "{text:?}");
    assert!(!text.contains(crate::pictures::spinner::MARK), "{text:?}");
    assert!(!text.contains(crate::pictures::spinner::DOTS), "{text:?}");
}

/// What the run is doing can be taken back only while it is in the window.
#[test]
fn a_reply_longer_than_the_window_is_whole_once_and_never_taller_than_it() {
    let (mut run, window) = output(plain(), true, true, (40, 10));
    run.event(&said(1, "go"));
    run.event(&begun());
    let mut whole = String::new();
    for at in 1..=30 {
        let piece = format!("Part {at}.\n\n");
        whole.push_str(&piece);
        run.event(&delta(None, Some(&piece)));
        run.draw();
        assert!(run.live.len() < 10, "{} rows", run.live.len());
    }
    run.event(&replied(&whole));
    run.event(&over(TurnReason::Completed));
    run.end();
    let text = window.text();
    for at in 1..=30 {
        assert_eq!(text.matches(&format!("Part {at}.")).count(), 1, "{text}");
    }
}

/// A window made narrower wraps the rows on it, and all of them are taken back.
#[test]
fn rows_that_wrapped_since_are_taken_back_too() {
    let (mut run, window) = output(plain(), true, true, (60, 30));
    run.event(&said(1, "go"));
    run.event(&begun());
    run.draw();
    assert_eq!(run.live, [0, 59], "a blank row and the one with the clock");
    run.streams.size = Box::new(|| Some((30, 30)));
    run.draw();
    assert!(window.raw().contains("\x1b[3A\x1b[J"), "{:?}", window.raw());
}

/// A level that shows output shows all of it, and `--quiet` none, nor how the turn went.
#[test]
fn the_level_and_quiet_choose_what_a_run_shows() {
    let shown = |commands, quiet| {
        let look = RunLook {
            commands,
            quiet,
            ..plain()
        };
        let (mut run, window) = output(look, true, true, (60, 40));
        for event in [
            said(1, "go"),
            begun(),
            delta(Some("I wonder."), None),
            ran("one", "seq 12"),
            done("one", 0, &numbered(12)),
            ran("two", "false"),
            done("two", 1, "broken\n"),
            replied("Done."),
            over(TurnReason::Completed),
        ] {
            run.event(&event);
            run.draw();
        }
        run.end();
        window.text()
    };
    let output = shown(CommandLevel::Output, false);
    assert!(
        output.contains("line 1\n") && output.contains("line 12"),
        "{output}"
    );
    let described = shown(CommandLevel::Description, false);
    assert!(
        !described.contains("seq 12") && described.contains("broken"),
        "{described}"
    );
    let quiet = shown(CommandLevel::Output, true);
    assert_eq!(rows(&quiet).len(), 5, "{quiet}");
    assert!(
        quiet.contains("↳ false") && quiet.contains("● Done."),
        "{quiet}"
    );
}

/// Commands that show only their description are a list, with no blank row in it.
#[test]
fn descriptions_stand_together() {
    let commands = CommandLevel::Description;
    let (mut run, window) = output(
        RunLook {
            commands,
            ..plain()
        },
        true,
        true,
        (60, 40),
    );
    for id in ["one", "two"] {
        run.event(&ran(id, "true"));
        run.event(&done(id, 0, ""));
    }
    run.end();
    assert_eq!(window.text().trim().lines().count(), 2, "{}", window.text());
}

/// Two commands can have one id, and both can be over before the screen is drawn.
#[test]
fn commands_with_the_same_id_keep_their_own_output() {
    let (mut run, window) = output(plain(), true, true, (60, 40));
    for printed in ["first\n", "second\n"] {
        run.event(&ran("one", "false"));
        run.event(&done("one", 1, printed));
    }
    run.end();
    let text = window.text();
    let shown = rows(&text);
    assert_eq!((shown[2], shown[5]), ("first", "second"), "{text}");
}

/// A file that takes the answer leaves the terminal the work, and the other way around.
#[test]
fn a_stream_without_a_terminal_is_not_drawn() {
    let events = [
        said(1, "go"),
        begun(),
        ran("one", "true"),
        done("one", 0, ""),
        replied("Done."),
        over(TurnReason::Completed),
    ];
    let shown = |work, answer| {
        let (mut run, window) = output(plain(), work, answer, (60, 40));
        assert_eq!((run.draws_work(), run.draws_answer()), (work, answer));
        for event in &events {
            run.event(event);
            run.draw();
        }
        run.say("Error: not here");
        run.end();
        window.text()
    };
    let work = shown(true, false);
    assert!(
        work.contains("Run one") && work.contains("Completed"),
        "{work}"
    );
    assert!(!work.contains("Done."), "{work}");
    assert_eq!(shown(false, true), " ● Done.\n");
}

/// What the command line says has the marks of the transcript, above what goes on.
#[test]
fn what_the_command_line_says_takes_the_marks_of_the_transcript() {
    let (mut run, window) = output(plain(), true, true, (60, 40));
    run.event(&said(1, "go"));
    run.event(&begun());
    run.draw();
    run.say("warning: 2 commands were refused:\n  git push\nHint: allow them");
    run.say("servo: resumed");
    run.say("Error: \x1b[31mno network");
    run.draw();
    let text = window.text();
    assert_eq!(
        rows(&text)[..5],
        [
            "▲ Warning: 2 commands were refused:",
            "git push",
            "✦ Hint: allow them",
            "✦ resumed",
            "▲ Error: no network",
        ],
        "{text}"
    );
    assert!(
        text.trim_end()
            .lines()
            .last()
            .is_some_and(|row| row.contains("Working"))
    );
}

/// The caller words a model failure, since it knows the endpoint. What the model had said
/// stands, and the turn says that it failed.
#[test]
fn a_failure_is_the_callers_to_word() {
    let (mut run, window) = output(plain(), true, true, (60, 40));
    run.event(&said(1, "go"));
    run.event(&begun());
    run.event(&delta(None, Some("So far")));
    let failed = CommittedPayload::ModelError {
        req_id: ReqId::from("r"),
        error_kind: ErrorKind::new(ErrorKind::STREAM),
        status: None,
        message: "cut off".to_owned(),
    };
    assert!(!run.event(&event(7, failed)));
    run.say("Error: cut off");
    run.event(&over(TurnReason::Error));
    run.end();
    let text = window.text();
    let shown = rows(&text);
    assert_eq!(shown[..2], ["● So far", "▲ Error: cut off"]);
    assert!(shown[2].starts_with("✗ Failed after"), "{text}");
}

/// A command that nobody could allow says why, without the advice of the terminal frontend.
#[test]
fn a_refused_command_says_why() {
    let (mut run, window) = output(plain(), true, true, (60, 40));
    run.event(&said(1, "go"));
    run.event(&begun());
    let typed = r#"{"description":"Push","command":"git push"}"#;
    run.event(&Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r"),
        block: None,
        reasoning: None,
        text: None,
        tool_call_delta: Some(ToolCallDelta::new(
            0,
            Some(CallId::new("one")),
            Some("bash".to_owned()),
            Some(typed.to_owned()),
        )),
        opaque: None,
    }));
    run.draw();
    let vetoed = CommittedPayload::ToolVetoed {
        call_id: CallId::new("one"),
        plugin: "permissions".into(),
        reason: "git push needs permission".to_owned(),
        content: None,
    };
    assert!(run.event(&event(7, vetoed)));
    run.end();
    let text = window.text();
    assert_eq!(rows(&text), ["▲ Error: git push needs permission"]);
}

/// Marks have the colors of the theme, prose has the terminal's own, and a link can be opened.
#[test]
fn colors_and_links_are_written_for_a_terminal() {
    let palette = Palette::new(Theme::dark(), true, false);
    let (mut run, window) = output(RunLook { palette, ..plain() }, true, true, (60, 40));
    run.event(&said(1, "go"));
    run.event(&replied(
        "See [the docs](https://example.com/a) for **more**.",
    ));
    run.end();
    let raw = window.raw();
    assert!(raw.contains("●\x1b[0m"), "{raw:?}");
    assert!(
        raw.contains(" \x1b[0mSee ") || raw.contains(" See "),
        "{raw:?}"
    );
    assert!(raw.contains(";https://example.com/a\x1b\\"), "{raw:?}");
    assert!(raw.contains("\x1b[1mmore\x1b[0m"), "{raw:?}");
}

/// Every color a theme can name has its number, for text and for what is behind it.
#[test]
fn a_style_is_written_as_its_numbers() {
    let style = Style::new()
        .fg(Color::Rgb(1, 2, 3))
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    assert_eq!(codes(style), "1;4;38;2;1;2;3;46");
    assert_eq!(
        codes(Style::new().fg(Color::Indexed(9)).bg(Color::DarkGray)),
        "38;5;9;100"
    );
    assert_eq!(codes(Style::new().fg(Color::Reset)), "");
}

/// A character reference is decoded after the text was cleaned, so what it names is
/// cleaned again, and a tab takes its four cells.
#[test]
fn nothing_a_reply_spells_reaches_the_terminal() {
    let (mut run, window) = output(plain(), true, true, (60, 30));
    let reply = "a&#27;]52;c;QQ==&#7;b &#x202E;c [d](x&#27;[2Je) `&#27;`\n\n```\n\tf\n```";
    for event in [
        said(1, "go"),
        begun(),
        replied(reply),
        over(TurnReason::Completed),
    ] {
        assert!(run.event(&event));
        run.draw();
    }
    let raw = window.raw();
    assert!(!raw.contains("\x1b]52"), "{raw:?}");
    assert!(!raw.contains("\x1b[2J"), "{raw:?}");
    assert!(!raw.contains(['\u{7}', '\u{202e}', '\t']), "{raw:?}");
    assert!(
        window.text().contains("a]52;c;QQ==b c"),
        "{}",
        window.text()
    );
}
