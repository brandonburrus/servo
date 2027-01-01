//! What the surface shows across a scripted session, frame by frame.
//!
//! The snapshot pins the drawn rows (and a digest of their styles) through
//! resume, scrolling, expanding, resizing and streaming, so a change to how the
//! transcript is stored or cached cannot change what a reader sees. The
//! differential check beside it holds the transcript cache to a fresh render.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use servo_agent_plugin_sdk::palette::{Palette, Theme};
use servo_agent_plugin_sdk::{
    AssistantBlock, BlobRef, CallId, CommandLevel, CommittedPayload, ContentPart, Event,
    FinishReason, HookPoint, MsgId, ReqId, ToolCallDelta, TranscriptVerbosity, TransientPayload,
    TurnId, TurnReason, Usage,
};

use super::{Rendered, Settled, View, draw};
use crate::app::App;
use crate::history::History;

fn committed(payload: CommittedPayload) -> Event {
    Event::committed(1, "1970-01-01T00:00:00.000Z", payload)
}

fn item(event: Event) -> servo_agent_plugin_sdk::StreamItem {
    servo_agent_plugin_sdk::StreamItem::Event {
        event: Box::new(event),
        queued_at_unix_us: None,
    }
}

fn send(app: &mut App, payload: CommittedPayload) {
    app.apply(item(committed(payload)));
}

fn delta(app: &mut App, reasoning: Option<&str>, text: Option<&str>, call: Option<ToolCallDelta>) {
    app.apply(item(Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r".to_owned()),
        block: None,
        reasoning: reasoning.map(ToOwned::to_owned),
        text: text.map(ToOwned::to_owned),
        tool_call_delta: call,
        opaque: None,
    })));
}

fn said(n: usize, text: &str) -> CommittedPayload {
    CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from(format!("u{n}")),
        content: vec![ContentPart::Text {
            text: text.to_owned(),
        }],
        steered: false,
        queue_id: None,
    }
}

fn answered(n: usize, reasoning: &str, text: &str, thought_ms: Option<u64>) -> CommittedPayload {
    let mut blocks = Vec::new();
    if !reasoning.is_empty() {
        blocks.push(AssistantBlock::reasoning(reasoning.to_owned(), None));
    }
    if !text.is_empty() {
        blocks.push(AssistantBlock::text(text.to_owned()));
    }
    CommittedPayload::ModelResponse {
        req_id: ReqId::from(format!("r{n}")),
        msg_id: MsgId::from(format!("a{n}")),
        blocks,
        finish_reason: FinishReason::new(FinishReason::STOP),
        usage: Usage::new(1_200, 300, None, None),
        latency_ms: 1,
        thought_ms,
        reply_blob: Some(BlobRef::new("")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

fn ran(app: &mut App, id: &str, command: &str, exit: i32, lines: usize) {
    send(
        app,
        CommittedPayload::ToolStarted {
            call_id: CallId::new(id),
            description: format!("running {command}"),
            command: command.to_owned(),
            timeout_s: 60,
            shell: None,
            allowed: None,
        },
    );
    let output: String = (1..=lines)
        .map(|line| format!("{command} output line {line} with a tail long enough to wrap\n"))
        .collect();
    send(
        app,
        CommittedPayload::ToolFinished {
            call_id: CallId::new(id),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1_500, output.clone())
                .with_exit_code(Some(exit))
                .with_output_bytes(output.len() as u64)
                .with_output_lines(lines as u64),
            parts: Vec::new(),
            annotations: Vec::new(),
        },
    );
}

const ANSWER: &str = "## Result\n\nThe suite **passes** after the fix, with a paragraph long enough \
to wrap at every width this test draws.\n\n- first item\n- second item\n\n```rust\nfn main() {\n    \
let answer = 42; // a comment long enough to wrap when narrow\n    println!(\"{answer}\");\n}\n```\n\n\
| name | value |\n| ---- | ----- |\n| a | 1 |\n\n> quoted";

fn history() -> Vec<Event> {
    let mut app = Vec::new();
    for turn in 1..=4 {
        app.push(committed(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("t{turn}")),
        }));
        app.push(committed(said(turn, &format!("question {turn}"))));
        app.push(committed(answered(
            turn,
            "**Plan**\n\nRead the failing test first, then run it quietly.",
            "",
            Some(2_500),
        )));
        for call in 1..=3 {
            let id = CallId::new(format!("c{turn}{call}"));
            let command = format!("step-{turn}-{call}");
            app.push(committed(CommittedPayload::ToolStarted {
                call_id: id.clone(),
                description: format!("running {command}"),
                command: command.clone(),
                timeout_s: 60,
                shell: None,
                allowed: None,
            }));
            let lines = if call == 2 { 30 } else { 2 };
            let output: String = (1..=lines)
                .map(|line| format!("{command} output line {line} with a tail long enough\n"))
                .collect();
            app.push(committed(CommittedPayload::ToolFinished {
                call_id: id,
                shell_reset: false,
                shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
                cwd: None,
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1_500, output.clone())
                    .with_exit_code(Some(i32::from(turn == 3 && call == 3)))
                    .with_output_bytes(output.len() as u64)
                    .with_output_lines(lines),
                parts: Vec::new(),
                annotations: Vec::new(),
            }));
        }
        app.push(committed(answered(
            turn + 100,
            "Now summarise.",
            ANSWER,
            Some(1_200),
        )));
        app.push(committed(CommittedPayload::TurnFinished {
            turn_id: TurnId::from(format!("t{turn}")),
            reason: TurnReason::Completed,
            stopped_by: None,
        }));
    }
    app.push(committed(CommittedPayload::PluginError {
        plugin: "hooks".to_owned(),
        point: HookPoint::ToolBefore,
        message: "a hook failed".to_owned(),
    }));
    app.push(committed(CommittedPayload::ToolVetoed {
        call_id: CallId::new("vetoed"),
        plugin: "sandbox".to_owned(),
        reason: "not allowed".to_owned(),
        content: None,
    }));
    app
}

struct Surface {
    app: App,
    width: u16,
    height: u16,
    frames: String,
    /// Compare each frame against one drawn with no transcript cache.
    differential: bool,
    count: usize,
}

fn rows(buffer: &Buffer) -> (Vec<String>, u64) {
    let mut styles = DefaultHasher::new();
    let mut rows = Vec::new();
    for y in 0..buffer.area.height {
        let row: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        // The row of key hints names Alt as the platform does, which moves its
        // columns too. What is left of the hints is kept, so one snapshot holds
        // on every platform.
        match row.find(HINTS_SHARE) {
            Some(hints) => {
                let shown = row[..hints].trim_end().trim_end_matches(NEWLINE_HINT);
                rows.push(format!("{} <key hints>", shown.trim_end()));
            }
            None => {
                for x in 0..buffer.area.width {
                    format!("{:?}", buffer[(x, y)].style()).hash(&mut styles);
                }
                rows.push(row.trim_end().to_owned());
            }
        }
    }
    (rows, styles.finish())
}

/// The hint every row of key hints carries, whatever else fits beside it.
const HINTS_SHARE: &str = "Ctrl+O Browse";
/// The hint before it, when the row has room for it.
const NEWLINE_HINT: &str = "Shift+Enter Newline";

impl Surface {
    fn new(verbosity: TranscriptVerbosity, width: u16, height: u16, differential: bool) -> Self {
        let mut app = App::new("a/model".to_owned(), History::at(None));
        // Otherwise the frames name whichever directory the tests were run in.
        app.opened("/work/project");
        app.palette = Palette::new(Theme::dark(), true, false);
        app.transcript = verbosity;
        app.replay(
            history().into_iter().map(item),
            &[servo_agent_plugin_sdk::Warning::new(
                "an opening warning",
                "resolve the opening condition and retry",
            )],
        );
        Self {
            app,
            width,
            height,
            frames: String::new(),
            differential,
            count: 0,
        }
    }

    fn render(&self, cached: bool) -> (Vec<String>, u64, Settled) {
        let mut terminal =
            Terminal::new(TestBackend::new(self.width, self.height)).expect("a buffer");
        let mut settled = Settled::default();
        // A width change holds a scrolled reader on their message, which is all
        // a render with nothing built has to be told.
        let fresh = RefCell::new(Rendered::default());
        {
            let (mut clean, kept) = (fresh.borrow_mut(), self.app.rendered.borrow());
            clean.anchor = kept.anchor;
            clean.top = kept.top;
        }
        terminal
            .draw(|frame| {
                let mut view = View::from(&self.app);
                if !cached {
                    view.cache = Some(&fresh);
                }
                settled = draw(frame, &view);
            })
            .expect("the frame renders");
        let (rows, styles) = rows(terminal.backend().buffer());
        (rows, styles, settled)
    }

    fn frame(&mut self, step: &str) {
        self.count += 1;
        let fresh = self.differential.then(|| self.render(false));
        let (rows, styles, settled) = self.render(true);
        if let Some((fresh_rows, fresh_styles, fresh_settled)) = fresh {
            assert_eq!(rows, fresh_rows, "cached frame {} ({step})", self.count);
            assert_eq!(
                styles, fresh_styles,
                "cached styles {} ({step})",
                self.count
            );
            assert_eq!(
                (settled.top, settled.bottom, settled.follow, settled.newest),
                (
                    fresh_settled.top,
                    fresh_settled.bottom,
                    fresh_settled.follow,
                    fresh_settled.newest
                ),
                "cached placement {} ({step})",
                self.count
            );
        }
        let _ = writeln!(
            self.frames,
            "== {} {step} [{}x{} top={} bottom={} follow={} newest={:?} unseen={} styles={styles:016x}]",
            self.count,
            self.width,
            self.height,
            settled.top,
            settled.bottom,
            settled.follow,
            settled.newest,
            settled.unseen,
        );
        for row in &rows {
            let _ = writeln!(self.frames, "{row}");
        }
        self.app.settle(settled);
    }

    fn key(&mut self, code: KeyCode, modifiers: KeyModifiers, step: &str) {
        self.app.key(KeyEvent::new(code, modifiers));
        self.frame(step);
    }

    fn page_up(&mut self, step: &str) {
        self.key(KeyCode::PageUp, KeyModifiers::NONE, step);
    }

    fn page_down(&mut self, step: &str) {
        self.key(KeyCode::PageDown, KeyModifiers::NONE, step);
    }

    fn toggle(&mut self, step: &str) {
        self.key(KeyCode::Char('o'), KeyModifiers::CONTROL, step);
        self.key(KeyCode::Enter, KeyModifiers::NONE, "enter");
        self.key(KeyCode::Esc, KeyModifiers::NONE, "back");
    }

    fn resize(&mut self, width: u16, height: u16, step: &str) {
        self.width = width;
        self.height = height;
        self.frame(step);
    }
}

/// Resume, page back, expand what is there, resize, stream past the frozen
/// view, follow again.
fn journey(surface: &mut Surface) {
    surface.frame("resumed");
    surface.frame("idle");
    surface.toggle("expand at the end");
    surface.toggle("collapse at the end");
    surface.page_up("page up");
    surface.page_up("page up again");
    surface.toggle("expand while scrolled");
    surface.page_down("page down in the expanded block");
    surface.toggle("collapse while scrolled");
    surface.page_up("page up to older");
    surface.page_up("page up to older still");
    surface.toggle("expand an older block");
    surface.resize(48, 20, "narrower while scrolled");
    surface.resize(48, 32, "taller while scrolled");
    surface.resize(72, 20, "back to the first size");
    send(
        &mut surface.app,
        CommittedPayload::TurnStarted {
            turn_id: TurnId::from("live".to_owned()),
        },
    );
    send(&mut surface.app, said(9, "a live question"));
    surface.frame("turn started behind a frozen view");
    delta(&mut surface.app, Some("thinking about it\n"), None, None);
    surface.frame("thought behind");
    delta(&mut surface.app, None, Some("```rust\nfn live() {\n"), None);
    surface.frame("reply behind");
    surface.key(KeyCode::Home, KeyModifiers::CONTROL, "jump to top");
    surface.page_down("page down from top");
    surface.key(KeyCode::End, KeyModifiers::CONTROL, "follow");
    delta(
        &mut surface.app,
        None,
        Some("    one();\n    two();\n"),
        None,
    );
    surface.frame("reply grows while following");
    surface.resize(60, 16, "resize while following");
    surface.resize(72, 20, "resize back");
    send(
        &mut surface.app,
        answered(
            9,
            "thinking about it\n",
            "```rust\nfn live() {\n}\n```",
            Some(900),
        ),
    );
    surface.frame("reply settled");
    delta(
        &mut surface.app,
        None,
        None,
        Some(ToolCallDelta::new(
            0,
            Some(CallId::new("w")),
            Some("bash".to_owned()),
            Some(r#"{"description":"writing it","command":"cargo"#.to_owned()),
        )),
    );
    surface.frame("call being written");
    ran(&mut surface.app, "w", "cargo test", 1, 40);
    surface.frame("call finished");
    surface.toggle("expand the live call");
    surface.page_up("page up in it");
    surface.page_up("page up in it again");
    ran(&mut surface.app, "x", "cargo clippy", 0, 3);
    surface.frame("another call behind the frozen view");
    surface.key(KeyCode::End, KeyModifiers::CONTROL, "follow again");
    send(
        &mut surface.app,
        CommittedPayload::TurnFinished {
            turn_id: TurnId::from("live".to_owned()),
            reason: TurnReason::Completed,
            stopped_by: None,
        },
    );
    surface.frame("turn finished");
    surface.toggle("expand after the turn");
    surface.app.commands = CommandLevel::Description;
    surface.frame("descriptions only");
    surface.app.commands = CommandLevel::Command;
    surface.page_up("page up before switching verbosity");
    surface.resize(30, 12, "very narrow");
    surface.resize(72, 40, "very tall");
}

fn journey_frames(verbosity: TranscriptVerbosity) -> String {
    let mut surface = Surface::new(verbosity, 72, 20, false);
    journey(&mut surface);
    surface.frames
}

#[test]
fn a_full_transcript_journey_looks_the_same() {
    insta::assert_snapshot!(journey_frames(TranscriptVerbosity::Full));
}

#[test]
fn a_condensed_transcript_journey_looks_the_same() {
    insta::assert_snapshot!(journey_frames(TranscriptVerbosity::Condensed));
}

#[test]
fn a_cached_transcript_draws_what_a_fresh_one_would() {
    for verbosity in [TranscriptVerbosity::Full, TranscriptVerbosity::Condensed] {
        for (width, height) in [(72, 20), (40, 50)] {
            journey(&mut Surface::new(verbosity, width, height, true));
        }
    }
}
