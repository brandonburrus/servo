use std::sync::LazyLock;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::CallId;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use servo_agent_plugin_sdk::PromptAdornmentSpan;
use servo_agent_plugin_sdk::protocol::TransientPayload;
use servo_agent_plugin_sdk::{Event, Page, PageRow, PickItem, ReqId, StreamItem};

use super::*;
use crate::app::ShownPicture;

static NO_WAITS: LazyLock<servo_agent_plugin_sdk::SessionWaits> = LazyLock::new(Default::default);
use crate::keymap::{ALT, Key};
use crate::menu::Kind;

/// One palette for every test, fixed rather than detected: a snapshot is the
/// rows a terminal is given, and which colours they are given in depends on
/// the terminal that is running the tests.
/// The tones a test draws in: the dark ones, so a test that checks a hue
/// checks the hue a dark terminal gets.
fn ink() -> Ink {
    Ink::new(palette())
}

/// A turn the surface ran: every turn a view test draws unless the test is
/// about a line that did not run.
fn turn(text: &str) -> Block {
    Block::User {
        text: text.to_owned(),
        ran: true,
        files: Vec::new(),
        attachments: Vec::new(),
        marks: Vec::new(),
        agents: Vec::new(),
    }
}

/// The foreground a role is drawn in.
fn hue(role: Role) -> Color {
    palette().style(role).fg.unwrap_or(Color::Reset)
}

fn palette() -> &'static Palette {
    static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false))
}

/// What the surface draws, as lines, without a terminal.
fn drawn(view: &View<'_>, height: u16) -> String {
    drawn_at(view, 64, height)
}

/// A drawn frame kept whole, so a test can ask what a cell is given rather
/// than only what it says.
struct Probe {
    symbols: Vec<String>,
    styles: Vec<Style>,
    width: usize,
}

impl Probe {
    fn row(&self, y: usize) -> &str {
        self.symbols.get(y).map(String::as_str).unwrap_or_default()
    }

    /// The cell `wanted` starts on, by the first row that says it.
    fn find(&self, wanted: &str) -> (usize, usize) {
        self.symbols
            .iter()
            .enumerate()
            .find_map(|(y, row)| row.find(wanted).map(|at| (row[..at].chars().count(), y)))
            .unwrap_or_else(|| {
                panic!(
                    "`{wanted}` is not on the screen:\n{}",
                    self.symbols.join("\n")
                )
            })
    }

    /// The background a cell is given, which is the terminal's own (`Reset`)
    /// unless something painted it.
    fn ground(&self, x: usize, y: usize) -> Color {
        self.styles
            .get(y * self.width + x)
            .and_then(|style| style.bg)
            .unwrap_or(Color::Reset)
    }

    /// All that a cell is given.
    fn style(&self, x: usize, y: usize) -> Style {
        self.styles[y * self.width + x]
    }

    /// Only the hue: the frame's reset background is not the assertion.
    fn hue(&self, x: usize, y: usize) -> Color {
        self.styles
            .get(y * self.width + x)
            .map(|style| style.fg.unwrap_or(Color::Reset))
            .unwrap_or(Color::Reset)
    }
}

fn probe_at(view: &View<'_>, width: u16, height: u16) -> Probe {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    terminal
        .draw(|frame| {
            draw(frame, view);
        })
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    let mut probe = Probe {
        symbols: Vec::new(),
        styles: Vec::new(),
        width: width as usize,
    };
    for y in 0..buffer.area.height {
        let mut line = String::new();
        for x in 0..buffer.area.width {
            line.push_str(buffer[(x, y)].symbol());
            probe.styles.push(buffer[(x, y)].style());
        }
        probe.symbols.push(line);
    }
    probe
}

fn drawn_at(view: &View<'_>, width: u16, height: u16) -> String {
    drawn_settled(view, width, height).0
}

fn drawn_settled(view: &View<'_>, width: u16, height: u16) -> (String, Settled) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    let mut settled = Settled::default();
    terminal
        .draw(|frame| {
            settled = draw(frame, view);
        })
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    let mut lines = Vec::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        for x in 0..buffer.area.width {
            line.push_str(buffer[(x, y)].symbol());
        }
        lines.push(line.trim_end().to_owned());
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    (lines.join("\n"), settled)
}

static ROWS: LazyLock<Rows> = LazyLock::new(Rows::default);
static PRINTED: LazyLock<Printed> = LazyLock::new(Printed::default);

/// What is known of the session of [`view`].
fn facts() -> Facts {
    Facts {
        cwd: "~/src/servo".to_owned(),
        branch: Some("agents/tui-visual-design".to_owned()),
        model: "Sonnet 5".to_owned(),
        ..Facts::default()
    }
}

static CLOSED: LazyLock<Arc<Opened>> = LazyLock::new(Arc::default);

/// What is open when that is the group that begins at `at`.
fn group_open(at: usize) -> Arc<Opened> {
    let mut opened = Opened::default();
    opened.set(Spot::Group(at), true);
    Arc::new(opened)
}

fn view<'a>(blocks: &'a [Block], status: &'a Status) -> View<'a> {
    queued_view(blocks, status, &[])
}

fn queued_view<'a>(blocks: &'a [Block], status: &'a Status, queued: &'a [String]) -> View<'a> {
    View {
        doubts: crate::proof::Doubts::default(),
        fades: None,
        passing: Box::leak(Box::default()),
        flash: None,
        hover: None,
        since: None,
        lights: (
            Default::default(),
            servo_agent_plugin_sdk::PromptLights::None,
        ),
        holds: false,
        written: crate::written::Looks::default(),
        blocks: blocks.into(),
        prompt: "run the tests",
        cursor: "run the tests".len(),
        marks: Vec::new(),
        shell: false,
        notice: None,
        news: &[],
        model: "claude-sonnet-5",
        on_backup: None,
        dictation: None,
        dictating: false,
        effort: None,
        agents_asking: 0,
        agents_ask_more: false,
        agents_held: false,
        waiting: None,
        cwd: "~/src/servo",
        max_width: None,
        thinking: ThinkingVerbosity::Block,
        rows: &ROWS,
        facts: facts(),
        printed: &PRINTED,
        nudge: "What's next?",
        tip: None,
        logo: None,
        sessions_waiting: 0,
        waits: &NO_WAITS,
        reviewing: false,
        reviewer_silent: false,
        status,
        plugin_status: None,
        cut_off: None,
        activity: None,
        cancellable: false,
        scroll: 0,
        window: 0,
        follow: true,
        past_end: false,
        above: Above::Nothing,
        aimed: None,
        recall: None,
        way_back: None,
        frozen: None,
        frozen_high: 0,
        unseen: 0,
        opened: &CLOSED,
        browse: None,
        spot: None,
        spot_opens: None,
        reveal: None,
        clicks: None,
        transcript: TranscriptVerbosity::Full,
        turn_start: 0,
        queued: queued.iter().map(|line| line.as_str().into()).collect(),
        steering: Vec::new(),
        unsent: Vec::new(),
        files: 0,
        open: None,
        opens: None,
        submit_while_running: SubmitWhileRunning::default(),
        enhanced_keys: true,
        pictures: None,
        alternate_held: false,
        keys: Keymap::standard(),
        keybinds: None,
        help: None,
        models: None,
        handoff: None,
        form: None,
        inputs: None,
        workflow: None,
        agents: None,
        cost: None,
        used: None,
        diff: None,
        behind: None,
        sessions: None,
        turn_ms: None,
        adornments: crate::adornments::builtin_slice(),
        background_jobs: 0,
        live_agents: 0,
        working: Vec::new(),
        force_stop: false,
        commands: CommandLevel::Command,
        widgets: &[],
        widgets_quiet: false,
        candidates: &[],
        menu: None,
        picker: None,
        aside: None,
        aside_word: None,
        page: None,
        startup: None,
        grant: None,
        question: None,
        permission: None,
        permissions: 0,
        hide_timers: false,
        approving: false,
        leaving: false,
        shown: None,
        approval: None,
        startup_pick: None,
        startup_ready: true,
        ticks: 0,
        adornment_ticks: 0,
        palette: palette(),
        cache: None,
        dirty: 0,
        touched: &[],
    }
}

/// The level the transcript is drawn at unless a test says otherwise.
fn level() -> CommandLevel {
    CommandLevel::Command
}

fn finished(output: &str) -> Tool {
    Tool {
        memories: Vec::new(),
        shell: None,
        call_id: CallId::new("call_1"),
        description: "run the tests".to_owned(),
        description_placeholder: false,
        command: "cargo test".to_owned(),
        output: output.to_owned(),
        state: ToolState::Ok,
        job: None,
        exit: Some(0),
        duration_ms: Some(1_400),
        output_bytes: Some(output.len() as u64),
        output_newlines: 0,
        output_lines: Some(output.lines().count() as u64),
        output_head: output.lines().next().unwrap_or("").to_owned(),
        output_path: Some("/tmp/servo/call_1.log".to_owned()),
        output_whole: true,
        binary: false,
        expanded: false,
        phase: 0,
        started: None,
        person: false,
        questions: 0,
        background_jobs: 0,
        mcp_calls: 0,
        web_pages: 0,
        agents_started: 0,
    }
}

/// A command that was read in full wraps: the rows a terminal clips off the
/// end of a long line are not reachable by scrolling.
#[test]
fn an_expanded_output_wraps_instead_of_being_clipped() {
    let output = format!("{}\n", "z".repeat(60));
    let mut tool = finished(&output);
    tool.expanded = true;
    let blocks = vec![Block::Tool(tool)];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 16);
    assert_eq!(
        drawn.matches('z').count(),
        60,
        "every character of the line is on the screen"
    );
}

/// A finished command takes one row and its output one row in the levels
/// that show them: the rest is counted rather than listed, and `Ctrl+O`
/// still opens every line.
#[test]
fn a_finished_command_and_output_are_compact_until_expanded() {
    let make = || {
        let mut tool = finished("first line\nsecond\nthird\n");
        tool.command = "cargo test\n  --workspace\n  --all-features".to_owned();
        tool
    };
    let compact = rendered_tool(make(), 60, CommandLevel::Output);
    let joined = compact.join("\n");
    assert!(
        compact.iter().any(|row| row.contains("(+ 2 lines)")),
        "the command counts what it does not show: {compact:?}"
    );
    assert!(
        !joined.contains("--workspace") && !joined.contains("--all-features"),
        "the remaining command lines are folded away: {joined}"
    );
    assert_eq!(
        compact
            .iter()
            .filter(|row| row.contains("first line"))
            .count(),
        1,
        "the output preview is one row: {compact:?}"
    );
    assert!(
        !joined.contains("second") && !joined.contains("third"),
        "the remaining output lines are counted: {joined}"
    );
    let at_command = rendered_tool(make(), 60, CommandLevel::Command);
    assert!(
        !at_command.join("\n").contains("first line"),
        "a command level without output does not show a successful command's preview"
    );

    let mut tool = make();
    tool.expanded = true;
    let open = rendered_tool(tool, 60, CommandLevel::Output);
    let open_joined = open.join("\n");
    for expected in ["--workspace", "--all-features", "second", "third"] {
        assert!(open_joined.contains(expected), "{expected:?} is back");
    }
    assert!(
        !open_joined.contains("(+ 2 lines)"),
        "nothing is omitted once expanded"
    );
}

/// The compact preview paints its first line through the ANSI painter, so a
/// command that coloured its result keeps that colour after it finishes.
#[test]
fn a_compact_output_preview_keeps_its_ansi_colours() {
    let output = "\x1b[31mred line\x1b[0m\nsecond\nthird\n";
    let mut tool = finished(output);
    tool.output_lines = Some(3);
    tool.output_head = "\x1b[31mred line\x1b[0m".to_owned();
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(tool),
        60,
        ink(),
        CommandLevel::Output,
        THOUGHT_ROWS,
        false,
    );
    let preview = lines
        .iter()
        .find(|line| line.to_string().contains("red line"))
        .expect("the first output line is the preview");
    assert!(
        preview
            .spans
            .iter()
            .any(|span| span.content.contains("red line")
                && span.style.fg == Some(Color::Indexed(1))),
        "the painted colour survives: {preview:?}"
    );
    let suffix = lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .find(|span| span.content.contains("(+ 2 lines)"))
        .expect("the rest is counted");
    assert_eq!(suffix.style, ink().dim, "the count is dim metadata");
}

/// A failed command's output is dim red, and its more-note ends at the row's
/// right edge rather than trailing the preview.
#[test]
fn a_failures_output_is_dim_red_and_its_more_note_is_right_aligned() {
    let make = || {
        let mut tool = finished("first failure line\nsecond\nthird\n");
        tool.state = ToolState::Failed;
        tool.exit = Some(101);
        tool
    };
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(make()),
        50,
        ink(),
        CommandLevel::Output,
        THOUGHT_ROWS,
        false,
    );
    let preview = lines
        .iter()
        .find(|line| line.to_string().contains("first failure line"))
        .expect("the first output line is the preview");
    let text = preview
        .spans
        .iter()
        .find(|span| span.content.contains("first failure line"))
        .expect("the preview text has its own span");
    assert_eq!(
        text.style,
        ink().alert.add_modifier(Modifier::DIM),
        "a failure's output is dim red"
    );
    let suffix = preview
        .spans
        .iter()
        .find(|span| span.content.contains("(+ 2 lines)"))
        .expect("the rest is counted");
    assert_eq!(suffix.style, ink().dim, "the count stays dim metadata");
    let row: String = preview
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(cells(&row), 50, "the row reaches the right edge: {row:?}");
    assert!(
        row.ends_with("(+ 2 lines)"),
        "the count is right-aligned: {row:?}"
    );

    let mut expanded = make();
    expanded.expanded = true;
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(expanded),
        50,
        ink(),
        CommandLevel::Output,
        THOUGHT_ROWS,
        false,
    );
    let second = lines
        .iter()
        .find(|line| line.to_string().contains("second"))
        .expect("the second line is expanded");
    assert!(
        second
            .spans
            .iter()
            .any(|span| span.content.contains("second")
                && span.style == ink().alert.add_modifier(Modifier::DIM)),
        "expanded failure output is dim red too: {second:?}"
    );
}

/// The count is reserved before the text is clipped, and it sits flush with
/// the row's right edge whether or not there is text before it.
#[test]
fn a_compact_rows_more_note_survives_a_narrow_row() {
    let suffix = with_more(&[], 40, 2, ink())
        .into_iter()
        .map(|span| span.content.into_owned())
        .collect::<String>();
    assert_eq!(cells(&suffix), 40, "an empty row still aligns the note");
    assert!(suffix.ends_with("(+ 2 lines)"), "{suffix:?}");

    let narrow = with_more(&[('a', Style::default())], 10, 2, ink())
        .into_iter()
        .map(|span| span.content.into_owned())
        .collect::<String>();
    assert_eq!(cells(&narrow), 10, "the note is clipped to the row");
    assert!(narrow.ends_with('…'), "the cut says so: {narrow:?}");
    assert!(
        !narrow.contains('a'),
        "the note wins over the text: {narrow:?}"
    );
}

/// Running output is bounded while it streams: the newest rows are kept and
/// the omission row counts toward the live cap.
#[test]
fn a_live_tools_output_never_draws_past_the_live_cap() {
    let output: String = (1..=30).map(|line| format!("line {line:02}\n")).collect();
    let mut tool = finished(&output);
    tool.state = ToolState::Running;
    tool.exit = None;
    tool.duration_ms = None;
    tool.output_lines = Some(30);
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(tool),
        60,
        ink(),
        CommandLevel::Output,
        THOUGHT_ROWS,
        false,
    );
    let shown: Vec<String> = lines.iter().map(ToString::to_string).collect();
    let preamble = 2;
    assert_eq!(
        shown.len() - preamble,
        THOUGHT_ROWS,
        "the omission row is inside the cap: {shown:?}"
    );
    assert!(shown[preamble].contains('…'), "{shown:?}");
    assert!(shown.last().is_some_and(|row| row.contains("line 30")));
    assert!(
        !shown.iter().any(|row| row.contains("line 01")),
        "{shown:?}"
    );
}

/// A command that colours its output for a terminal is drawn in that colour
/// rather than in the six glyphs of the sequence that asked for it: the row
/// said `ok` and reads `ok`.
#[test]
fn a_coloured_output_is_drawn_in_its_colour() {
    let mut tool = finished("\u{1b}[32;1mok\u{1b}[0m plain\n");
    tool.expanded = true;
    let blocks = vec![Block::Tool(tool)];
    let mut terminal = Terminal::new(TestBackend::new(40, 8)).expect("a buffer");
    terminal
        .draw(|frame| {
            draw(frame, &view(&blocks, &Status::Idle));
        })
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    let mut at = None;
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            if buffer[(x, y)].symbol() == "o" && buffer[(x + 1, y)].symbol() == "k" {
                at.get_or_insert((x, y));
            }
        }
    }
    let (x, y) = at.expect("the line the command printed is on the screen");
    assert_eq!(
        buffer[(x, y)].fg,
        Color::Indexed(2),
        "the green it asked for"
    );
    let rows: String = (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
        .map(|(x, y)| buffer[(x, y)].symbol().to_owned())
        .collect();
    assert!(!rows.contains("[32"), "{rows:?}");
    assert!(rows.contains("plain"));
}

/// A note cannot be expanded and the transcript does not scroll sideways, so
/// a note longer than the terminal is wrapped rather than clipped: the end of
/// a provider's complaint is the part that says what to do about it.
#[test]
fn a_note_longer_than_the_terminal_wraps() {
    let note = format!("{}end", "z".repeat(50));
    let blocks = vec![Block::Warning {
        message: note.clone(),
        hint: "check the provider configuration and retry".to_owned(),
    }];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 16);
    let shown: String = drawn
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    assert!(
        shown.contains(&note),
        "every character of the note is on the screen: {drawn:?}"
    );
}

/// The thought's clock moves every tick while its body does not. A frame that
/// only brings a later number patches the heading row and keeps the rows under
/// it, rather than laying out the whole thought again to change the clock.
#[test]
fn a_thoughts_clock_moves_without_rebuilding_its_rows() {
    let thinking = |ms| Block::Reply {
        reasoning: "- the suite is slow\n- run it quiet\n".to_owned(),
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(ms)),
        thinking: true,
    };
    let mut rendered = Rendered::default();
    let first: Vec<String> = rendered
        .lines(&[thinking(1_000)], 60, 0, ink(), level(), 20, None)
        .iter()
        .flat_map(|block| block.iter())
        .map(ToString::to_string)
        .collect();
    assert!(first.iter().any(|row| row.contains("1.0s")), "{first:?}");
    let heading = first
        .iter()
        .position(|row| row.contains("Thinking…"))
        .expect("the thought has a heading");
    let body = first[heading + 1..].to_vec();
    // Dirty past the only block means it is reused, as a clock-only frame is.
    let second: Vec<String> = rendered
        .lines(&[thinking(2_000)], 60, 1, ink(), level(), 20, None)
        .iter()
        .flat_map(|block| block.iter())
        .map(ToString::to_string)
        .collect();
    assert!(second.iter().any(|row| row.contains("2.0s")), "{second:?}");
    assert_eq!(
        second[heading + 1..],
        body[..],
        "the body was not built again"
    );
}

/// A frame that changes nothing reuses the lines the one before it built,
/// and a frame with a new block builds that block rather than every block.
#[test]
fn the_transcript_is_built_again_from_the_block_that_changed() {
    let mut rendered = Rendered::default();
    let two = vec![turn("first"), turn("second")];
    assert_eq!(
        rendered.lines(&two, 40, 0, ink(), level(), 8, None).len(),
        2
    );
    let kept = rendered.blocks[0].clone();
    let longer = vec![turn("first"), turn("second"), turn("third")];
    assert_eq!(
        rendered
            .lines(&longer, 40, 2, ink(), level(), 8, None)
            .len(),
        3
    );
    assert_eq!(
        rendered.blocks[0], kept,
        "the blocks before the one that changed are kept rather than built again"
    );
    // A transcript that lost a block cannot be kept: every row after the one
    // that went moved.
    let shorter = vec![turn("first")];
    assert_eq!(
        rendered
            .lines(&shorter, 40, 0, ink(), level(), 8, None)
            .len(),
        1
    );
    // A new width is every row over again.
    assert_eq!(
        rendered.lines(&two, 30, 0, ink(), level(), 8, None).len(),
        2
    );
}

/// A reply arrives a delta at a time. Rendering between every delta must land
/// on the same rows as rendering the finished reply in one go, and must keep
/// the work to the growing tail rather than parsing the whole reply each time.
#[test]
fn a_scripted_reply_stream_draws_each_delta_through_its_cache() {
    let script = [
        "# Heading\n\n",
        "A paragraph that ",
        "grows across several ",
        "deltas.\n\n",
        "```rust\n",
        "fn main() {\n",
        "    println!(\"hi\");\n",
        "}\n",
        "```\n\n",
        "| a | b |\n",
        "| - | - |\n",
        "| 1 | 2 |\n",
    ];
    let mut text = String::new();
    let mut rendered = Rendered::default();
    let mut blocks = Vec::new();
    let mut rows = Vec::new();
    for chunk in script {
        text.push_str(chunk);
        blocks = vec![Block::Reply {
            reasoning: String::new(),
            text: text.clone(),
            running: true,
            thought: None,
            thinking: false,
        }];
        rows = rendered
            .lines(&blocks, 40, 0, ink(), level(), 10, None)
            .iter()
            .flat_map(|block| block.iter())
            .map(ToString::to_string)
            .collect();
        assert!(!rows.is_empty(), "every delta has a row to draw");
    }
    let fresh: Vec<String> = Rendered::default()
        .lines(&blocks, 40, 0, ink(), level(), 10, None)
        .iter()
        .flat_map(|block| block.iter())
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        rows, fresh,
        "the incremental stream settles on the one-shot rendering"
    );
}

/// A large transcript keeps its earlier rows when only the tail changes.
/// Rebuilding the whole history for one opened block or one more line is the
/// cost the caches exist to avoid.
#[test]
fn a_large_transcript_reuses_its_prefix_when_the_tail_changes() {
    let make = |index: usize| Block::Reply {
        reasoning: String::new(),
        text: format!("answer {index}\n\na second paragraph\n"),
        running: false,
        thought: None,
        thinking: false,
    };
    let mut blocks: Vec<Block> = (0..3_000).map(make).collect();
    let mut rendered = Rendered::default();
    let first = rendered.lines(&blocks, 80, 0, ink(), level(), 24, None);
    let rows: usize = first.iter().map(|block| block.len()).sum();
    assert!(rows > 10_000, "the transcript is a large one: {rows} rows");
    let kept: Vec<_> = rendered.blocks.iter().map(Arc::clone).collect();
    blocks.push(make(3_000));
    rendered.lines(&blocks, 80, blocks.len(), ink(), level(), 24, None);
    for (index, kept) in kept.iter().enumerate() {
        assert!(
            Arc::ptr_eq(&rendered.blocks[index], kept),
            "block {index} was kept rather than rebuilt"
        );
    }
    let last = blocks.len() - 1;
    if let Block::Reply { text, .. } = &mut blocks[last] {
        text.push_str("and a growing tail\n");
    }
    rendered.lines(&blocks, 80, last, ink(), level(), 24, None);
    for (index, kept) in kept.iter().enumerate() {
        assert!(
            Arc::ptr_eq(&rendered.blocks[index], kept),
            "changing the tail keeps block {index}"
        );
    }
}

/// Changing a flag that only reaches the live rows rebuilds from the first
/// block it reaches, not the whole transcript above it.
#[test]
fn a_live_height_change_keeps_the_quiet_history_above_it() {
    let blocks = vec![
        Block::Reply {
            reasoning: String::new(),
            text: "an earlier answer\n".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        Block::Tool(finished("tail\n")),
    ];
    let mut rendered = Rendered::default();
    rendered.lines(&blocks, 60, 0, ink(), level(), 8, None);
    let quiet = Arc::clone(&rendered.blocks[0]);
    rendered.lines(&blocks, 60, blocks.len(), ink(), level(), 24, None);
    assert!(
        Arc::ptr_eq(&rendered.blocks[0], &quiet),
        "the earlier reply did not change with the live height"
    );
}

/// The draw is the only thing that knows how tall the transcript is, so it
/// answers which row it settled on: a page key that counted from a row past
/// the end of the transcript would never leave the bottom.
#[test]
fn the_draw_reports_where_the_transcript_settled() {
    let output: String = (1..=60).map(|line| format!("line {line}\n")).collect();
    let mut tool = finished(&output);
    tool.expanded = true;
    let blocks = vec![Block::Tool(tool)];
    let mut view = view(&blocks, &Status::Idle);
    view.scroll = usize::MAX;
    view.follow = false;
    let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("a buffer");
    let mut settled = Settled {
        top: usize::MAX,
        bottom: 0,
        window: 0,
        follow: false,
        height: 0,
        newest: None,
        stood: None,
        hits: Hits::default(),
        near_first: false,
        reached: false,
        frozen: None,
        unseen: 0,
        high: 0,
        line: 0,
        screen: 0,
        furthest: 0,
        force_stop_shown: false,
        answer_top: None,
    };
    terminal
        .draw(|frame| settled = draw(frame, &view))
        .expect("the frame renders");
    assert!(
        settled.top > 0 && settled.top < usize::MAX,
        "the scroll comes back as a row on the transcript, not as a sentinel"
    );
    assert!(
        settled.follow,
        "a scroll past the end of the transcript is at the bottom, and follows"
    );
    view.scroll = settled.top;
    view.follow = settled.follow;
    let mut again = settled.clone();
    terminal
        .draw(|frame| again = draw(frame, &view))
        .expect("the frame renders");
    assert_eq!(again, settled, "a settled row is already where it belongs");
}

/// A block streaming in lifts the transcript as it grows; when it settles
/// and folds, the rows above it stay where they reached rather than dropping
/// back down. The live block is bounded to the lower half, so the anchor
/// stays on the transcript and the folded view has room left below it.
#[test]
fn a_settled_stream_does_not_move_rows_above_it_back_down() {
    let mut blocks: Vec<Block> = (1..=12).map(|n| turn(&format!("question {n}"))).collect();
    let idle = Status::Idle;
    let thinking = Status::Thinking;
    let mut screen = view(&blocks, &idle);
    screen.transcript = TranscriptVerbosity::Condensed;
    let (_, settled) = drawn_settled(&screen, 60, 30);

    blocks.push(Block::Reply {
        reasoning: "thinking row 1\n\n".to_owned(),
        text: String::new(),
        running: true,
        thought: None,
        thinking: true,
    });
    screen = view(&blocks, &thinking);
    screen.transcript = TranscriptVerbosity::Condensed;
    screen.scroll = settled.top;
    let (_, started) = drawn_settled(&screen, 60, 30);
    assert!(started.follow);

    let long = (1..=30)
        .map(|n| format!("thinking row {n}\n\n"))
        .collect::<String>();
    if let Some(Block::Reply { reasoning, .. }) = blocks.last_mut() {
        *reasoning = long;
    }
    screen = view(&blocks, &thinking);
    screen.transcript = TranscriptVerbosity::Condensed;
    screen.scroll = started.top;
    let (growing, tall) = drawn_settled(&screen, 60, 30);
    assert!(tall.follow);
    assert!(
        tall.top > started.top,
        "the streaming block has lifted the transcript"
    );

    *blocks.last_mut().expect("a streamed block") = pure_thought(4_200, "thinking row 1");
    screen = view(&blocks, &idle);
    screen.transcript = TranscriptVerbosity::Condensed;
    screen.scroll = tall.top;
    let (folded, done) = drawn_settled(&screen, 60, 30);
    assert!(done.follow, "the view is still following");
    assert_eq!(
        done.top, tall.top,
        "the row the transcript reached is kept when the stream folds"
    );
    let row = |frame: &str, text: &str| {
        frame
            .lines()
            .position(|line| line.contains(text))
            .unwrap_or_else(|| panic!("{text} is on screen:\n{frame}"))
    };
    assert_eq!(
        row(&growing, "question 12"),
        row(&folded, "question 12"),
        "the row above the stream stays put:\n{growing}\n---\n{folded}"
    );
}

/// A thought that folds when the answer starts must not make the frozen
/// transcript look shorter than what the reader already saw: the shorter
/// answer that replaced it is still new and must be counted.
#[test]
fn a_folded_thought_does_not_hide_the_answer_that_arrived_below() {
    let mut blocks: Vec<Block> = (1..=24).map(|n| turn(&format!("question {n}"))).collect();
    let reasoning = (1..=10)
        .map(|n| format!("thought row {n}\n\n"))
        .collect::<String>();
    blocks.push(Block::Reply {
        reasoning,
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(900)),
        thinking: true,
    });
    let mut live = view(&blocks, &Status::Thinking);
    let (_, at_bottom) = drawn_settled(&live, 40, 12);
    live.scroll = at_bottom.top.saturating_sub(2);
    live.follow = false;
    let (_, scrolled) = drawn_settled(&live, 40, 12);
    let snapshot = scrolled.frozen.clone().expect("scrolling away freezes");

    let last = blocks.len() - 1;
    let Block::Reply {
        text,
        running,
        thinking,
        ..
    } = &mut blocks[last]
    else {
        panic!("the reply is the last block");
    };
    *text = "short answer".to_owned();
    *running = false;
    *thinking = false;

    let mut frozen = view(&blocks, &Status::Idle);
    frozen.scroll = scrolled.top;
    frozen.follow = false;
    frozen.frozen = Some(&snapshot);
    frozen.frozen_high = scrolled.high;
    frozen.unseen = scrolled.unseen;
    let (held, settled) = drawn_settled(&frozen, 40, 12);
    assert!(
        settled.unseen > 0,
        "the answer that folded the thought is counted: {settled:?}"
    );
    assert!(held.contains("new row"), "the counter is drawn: {held}");
}

/// A capped tool block keeps its displayed height while its tail replaces
/// old rows with new ones; the rows arriving must still be counted.
#[test]
fn a_capped_tool_tail_counts_rows_that_replace_the_tail() {
    let mut blocks: Vec<Block> = (1..=24).map(|n| turn(&format!("question {n}"))).collect();
    let output: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    let mut tool = finished(&output);
    tool.state = ToolState::Running;
    tool.output_lines = None;
    tool.output_bytes = Some(output.len() as u64);
    tool.output_newlines = 20;
    blocks.push(Block::Tool(tool));
    let mut live = view(&blocks, &Status::Executing);
    live.commands = CommandLevel::Output;
    let (_, at_bottom) = drawn_settled(&live, 40, 12);
    live.scroll = at_bottom.top.saturating_sub(2);
    live.follow = false;
    let (_, scrolled) = drawn_settled(&live, 40, 12);
    let snapshot = scrolled.frozen.clone().expect("scrolling away freezes");

    let last = blocks.len() - 1;
    let Block::Tool(tool) = &mut blocks[last] else {
        panic!("the tool is the last block");
    };
    tool.output.push_str("line 21\n");
    tool.output_newlines = 21;
    tool.output_bytes = Some(tool.output.len() as u64);

    let mut frozen = view(&blocks, &Status::Executing);
    frozen.commands = CommandLevel::Output;
    frozen.scroll = scrolled.top;
    frozen.follow = false;
    frozen.frozen = Some(&snapshot);
    frozen.frozen_high = scrolled.high;
    frozen.unseen = scrolled.unseen;
    let (held, settled) = drawn_settled(&frozen, 40, 12);
    assert!(
        settled.unseen > 0,
        "the replacing tail row is counted: {settled:?}"
    );
    assert!(held.contains("new row"), "the counter is drawn: {held}");
}

/// Appending rows below a reader who paged up does not move what they read:
/// the viewport is a row of the transcript, not a distance from its end.
#[test]
fn rows_appended_below_do_not_move_a_reader_who_paged_up() {
    let output: String = (1..=30).map(|line| format!("line {line}\n")).collect();
    let mut tool = finished(&output);
    tool.expanded = true;
    let mut blocks = vec![Block::Tool(tool)];
    let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("a buffer");
    let mut settled = Settled {
        top: 0,
        bottom: 0,
        window: 0,
        follow: true,
        height: 0,
        newest: None,
        stood: None,
        hits: Hits::default(),
        near_first: false,
        reached: false,
        frozen: None,
        unseen: 0,
        high: 0,
        line: 0,
        screen: 0,
        furthest: 0,
        force_stop_shown: false,
        answer_top: None,
    };
    terminal
        .draw(|frame| settled = draw(frame, &view(&blocks, &Status::Idle)))
        .expect("the frame renders");
    let mut scrolled = view(&blocks, &Status::Idle);
    scrolled.scroll = settled.top.saturating_sub(10);
    scrolled.follow = false;
    terminal
        .draw(|frame| settled = draw(frame, &scrolled))
        .expect("the frame renders");
    let anchor = drawn_at(&scrolled, 40, 12);
    blocks.push(Block::Note {
        kind: NoteKind::Feedback,
        text: "a note that arrived later".to_owned(),
    });
    let longer = View {
        scroll: settled.top,
        follow: false,
        ..view(&blocks, &Status::Idle)
    };
    assert_eq!(
        drawn_at(&longer, 40, 12),
        anchor,
        "the rows the reader was on did not move"
    );
}

/// Scrolling away freezes the rows on screen: a streaming reply that rewrites
/// one of them, and a turn that appends below it, leave the frozen frame alone
/// while the counter says how much arrived. Following again shows the new rows.
#[test]
fn a_frozen_reader_keeps_their_rows_and_sees_what_arrived_below() {
    let mut blocks: Vec<Block> = (1..=24).map(|n| turn(&format!("question {n}"))).collect();
    blocks.push(Block::Reply {
        reasoning: String::new(),
        text: "old answer".to_owned(),
        running: true,
        thought: None,
        thinking: false,
    });
    let mut live = view(&blocks, &Status::Thinking);
    let (_, at_bottom) = drawn_settled(&live, 40, 12);
    assert!(
        at_bottom.follow && at_bottom.top > 0,
        "the view is at the end"
    );
    live.scroll = at_bottom.top.saturating_sub(2);
    live.follow = false;
    let (anchor, scrolled) = drawn_settled(&live, 40, 12);
    let snapshot = scrolled.frozen.clone().expect("scrolling away freezes");
    assert!(!scrolled.follow);
    assert_eq!(scrolled.unseen, 0, "nothing has arrived yet");

    let last = blocks.len() - 1;
    let Block::Reply { text, thinking, .. } = &mut blocks[last] else {
        panic!("the reply is the last block");
    };
    *text = "new answer that streamed in".to_owned();
    *thinking = true;
    blocks.push(turn("a question after the freeze"));
    blocks.push(Block::Note {
        kind: NoteKind::Feedback,
        text: "a late remark".to_owned(),
    });

    let mut frozen = view(&blocks, &Status::Thinking);
    frozen.scroll = scrolled.top;
    frozen.follow = false;
    frozen.frozen = Some(&snapshot);
    frozen.frozen_high = scrolled.high;
    frozen.unseen = scrolled.unseen;
    let (held, settled) = drawn_settled(&frozen, 40, 12);
    assert!(!settled.follow, "the reader is still away from the end");
    assert!(settled.unseen > 0, "the counter counts what arrived");
    assert!(held.contains("new row"), "the counter is drawn: {held}");
    let before: Vec<&str> = anchor.lines().collect();
    let after: Vec<&str> = held.lines().collect();
    assert_eq!(before.len(), after.len());
    for (old, new) in before.iter().zip(&after) {
        if new.contains("new row") {
            continue;
        }
        assert_eq!(old, new, "a row the reader was on moved");
    }

    let mut resized = view(&blocks, &Status::Thinking);
    resized.scroll = scrolled.top;
    resized.follow = false;
    resized.frozen = Some(&snapshot);
    resized.frozen_high = scrolled.high;
    resized.unseen = settled.unseen;
    let (_, rebuilt) = drawn_settled(&resized, 30, 12);
    assert!(
        rebuilt.frozen.is_some(),
        "the new width gets its own snapshot"
    );
    assert_eq!(
        rebuilt.unseen, settled.unseen,
        "the count the reader was already shown survives the resize"
    );

    let mut following = view(&blocks, &Status::Thinking);
    following.scroll = settled.top;
    following.follow = true;
    following.frozen = Some(&snapshot);
    following.frozen_high = settled.high;
    following.unseen = settled.unseen;
    let (resumed, done) = drawn_settled(&following, 40, 12);
    assert!(done.follow, "following again is at the live end");
    assert_eq!(done.unseen, 0, "the count clears");
    assert!(done.frozen.is_none(), "the snapshot is dropped");
    assert!(resumed.contains("a question after the freeze"), "{resumed}");
    assert!(resumed.contains("a late remark"), "{resumed}");
}

/// The command a page key opens is one the reader can see. Every block is
/// drawn under a blank gap, so a window that stops inside the gap of a later
/// command holds none of it: choosing that one would open a command off the
/// bottom while an older one is on screen.
#[test]
fn the_command_a_page_opens_is_one_the_reader_can_see() {
    let blocks: Vec<Block> = (0..3)
        .map(|n| {
            let mut tool = finished(&format!("output {n}\n"));
            tool.description = format!("command {n}");
            tool.command = format!("echo {n}");
            // Expanded, so each command draws the rows the test looks for.
            tool.expanded = true;
            Block::Tool(tool)
        })
        .collect();
    let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("a buffer");
    let mut settled = Settled {
        top: 0,
        bottom: 0,
        window: 0,
        follow: true,
        height: 0,
        newest: None,
        stood: None,
        hits: Hits::default(),
        near_first: false,
        reached: false,
        frozen: None,
        unseen: 0,
        high: 0,
        line: 0,
        screen: 0,
        furthest: 0,
        force_stop_shown: false,
        answer_top: None,
    };
    let mut chosen = 0;
    for scroll in 0..40 {
        let mut view = view(&blocks, &Status::Idle);
        view.scroll = scroll;
        view.follow = false;
        terminal
            .draw(|frame| settled = draw(frame, &view))
            .expect("the frame renders");
        let Some(Spot::Block(index)) = settled.newest else {
            continue;
        };
        chosen += 1;
        let seen = drawn_at(&view, 40, 12);
        assert!(
            seen.contains(&format!("command {index}")) || seen.contains(&format!("output {index}")),
            "scroll {scroll} opens the command at {index}, which is not on screen:\n{seen}"
        );
    }
    assert!(chosen > 0, "some scroll held a command to open");
}

#[test]
fn a_reply_streams_as_markdown_beside_the_command_it_ran() {
    let blocks = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: "Running them now.\n\n```sh\ncargo test --quiet\n```\n".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        Block::Tool(finished("all tests passed\n")),
    ];
    insta::assert_snapshot!(drawn(&view(&blocks, &Status::Idle), 20));
}

/// A turn that is waiting is drawn where it is waiting: above the field it
/// will be sent from, under the heading that says so.
#[test]
fn the_turns_still_queued_wait_above_the_field() {
    let blocks = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: "Two of them fail.".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
    ];
    let queued = ["fix both, then run them again".to_owned()];
    let drawn = drawn_at(&queued_view(&blocks, &Status::Idle, &queued), 80, 24);
    insta::assert_snapshot!(drawn);
}

/// The dock stops at two turns and counts the rest, so a queue of ten does
/// not eat the transcript it is waiting to join.
#[test]
fn a_long_queue_shows_two_turns_and_counts_the_rest() {
    let blocks = vec![
        turn("run the tests"),
        Block::Tool({
            let mut tool = finished("compiling servo-agent-core\n");
            tool.state = ToolState::Running;
            tool
        }),
    ];
    let queued: Vec<String> = ["first", "second", "third", "fourth"]
        .iter()
        .map(|text| (*text).to_owned())
        .collect();
    let status = Status::Executing;
    let view = queued_view(&blocks, &status, &queued);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
    assert_eq!(
        dock_rows::<String>(&[], &[], &queued),
        4,
        "a heading, two turns and the count"
    );
}

/// A line steered into the running turn waits in a dock of its own above the
/// queue's, because the session reads it first: at the turn's next boundary
/// rather than after the turn is over.
#[test]
fn steered_lines_dock_above_the_queue_under_their_own_heading() {
    let blocks = vec![
        turn("run the tests"),
        Block::Tool({
            let mut tool = finished("compiling servo-agent-core\n");
            tool.state = ToolState::Running;
            tool
        }),
    ];
    let steering = ["use the v2 api".to_owned()];
    let queued = vec!["then update the docs".to_owned()];
    let status = Status::Executing;
    let view = View {
        steering: steering.iter().map(|line| line.as_str().into()).collect(),
        ..queued_view(&blocks, &status, &queued)
    };
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
    assert_eq!(
        dock_rows(&steering, &[], &queued),
        4,
        "two headings and a line under each"
    );
}

/// Each section is the dock's own: it shows two lines and counts the rest, so a
/// long queue does not push the lines about to be read out of sight.
#[test]
fn each_section_of_the_dock_counts_its_own_overflow() {
    let lines = |count: usize| -> Vec<String> { (0..count).map(|n| n.to_string()).collect() };
    assert_eq!(
        dock_rows::<String>(&[], &[], &[]),
        0,
        "nothing waiting, no rows"
    );
    assert_eq!(dock_rows(&lines(1), &[], &[]), 2, "a heading and one line");
    assert_eq!(
        dock_rows::<String>(&[], &[], &lines(1)),
        2,
        "the queue alone is as it was"
    );
    assert_eq!(
        dock_rows(&lines(3), &[], &[]),
        4,
        "a heading, two lines and the count"
    );
    assert_eq!(dock_rows(&lines(3), &[], &lines(5)), 8);
}

/// What was left unsent says so on each row: nothing runs it, so it has no place in the
/// queue under it and no heading that promises one.
#[test]
fn unsent_lines_dock_above_the_queue_and_each_says_so() {
    let blocks = vec![turn("run the tests")];
    let unsent = ["fix the parser", "then the docs", "and the changelog"];
    let queued = vec!["update the lockfile".to_owned()];
    let view = View {
        unsent: unsent.map(Docked::from).to_vec(),
        steering: vec!["use the v2 api".into()],
        ..queued_view(&blocks, &Status::Executing, &queued)
    };
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
    let frame = probe_at(&view, 80, 24);
    let row = (0..24)
        .find(|&y| frame.row(y).contains("fix the parser"))
        .expect("it is shown");
    let of = |word: char| frame.row(row).chars().position(|cell| cell == word);
    assert_eq!(frame.hue(of('◆').expect("a mark"), row), hue(Role::Warn));
    assert_eq!(frame.hue(of('N').expect("a label"), row), hue(Role::Warn));

    // The label is what a narrow row keeps.
    let narrow = View {
        unsent: vec!["a line that is longer than the row it is drawn on".into()],
        ..queued_view(&blocks, &Status::Idle, &[])
    };
    let drawn = drawn_at(&narrow, 30, 16);
    assert!(drawn.contains("◆ Not sent: a line"), "{drawn}");
    assert_eq!(dock_rows::<String>(&[], &["a".to_owned()], &[]), 1);
    assert_eq!(dock_rows(&["a"], &["b", "c", "d"], &["e"]), 7);
}

/// The field says that it holds a message that waits and not a new one, in the tone that
/// the message has in the dock, and what `Enter` does with it: the same with either key.
#[test]
fn a_message_that_is_open_is_named_on_the_field() {
    let blocks = vec![turn("run the tests")];
    let open = |unsent, files, emptied| {
        Some(Open {
            unsent,
            files,
            emptied,
        })
    };
    let cases = [
        // What is open, the turn, what the edge says, its tone, the word, and the keys.
        (
            open(false, 0, false),
            Status::Executing,
            "╭─ Editing queued message ─",
            Role::Queued,
            Some("Queue →"),
            "Enter Queue  Esc Cancel",
        ),
        (
            open(false, 2, false),
            Status::Idle,
            "╭─ Editing queued message with 2 files ─",
            Role::Queued,
            None,
            "Enter Send  Esc Cancel",
        ),
        (
            open(true, 1, false),
            Status::Idle,
            "╭─ Editing unsent message with 1 file ─",
            Role::Warn,
            None,
            "Enter Send  Esc Cancel",
        ),
        (
            open(true, 0, true),
            Status::Executing,
            "╭─ Editing unsent message ─",
            Role::Warn,
            Some("Drop →"),
            "Enter Drop  Esc Keep",
        ),
    ];
    for (open, status, edge, tone, word, keys) in cases {
        let emptied = open.is_some_and(|open| open.emptied);
        let view = View {
            open,
            prompt: if emptied { "" } else { "fix the parser" },
            cursor: 0,
            enhanced_keys: false,
            ..queued_view(&blocks, &status, &[])
        };
        let frame = probe_at(&view, 80, 16);
        let row = (0..16).find(|&y| frame.row(y).trim_start().starts_with(edge));
        let row = row.unwrap_or_else(|| panic!("never {edge}:\n{}", drawn_at(&view, 80, 16)));
        assert_eq!(frame.hue(1, row), hue(tone));
        assert_eq!(frame.hue(5, row), hue(tone));
        let field = frame.row(row + 1);
        let word = word.unwrap_or("  →");
        assert!(field.contains(word), "{word}: {field}");
        let status_row = frame.row(15);
        assert!(
            status_row.trim_end().ends_with(keys),
            "{keys}: {status_row}"
        );
    }

    // A field that is too narrow for the name keeps its edge.
    let narrow = View {
        open: open(false, 0, false),
        ..view(&blocks, &Status::Idle)
    };
    let frame = probe_at(&narrow, 20, 16);
    let edge = (0..16).find(|&y| frame.row(y).starts_with(" ╭"));
    let edge = frame.row(edge.expect("a field")).trim();
    assert!(!edge.contains("Editing") && edge.ends_with('╮'), "{edge}");
}

/// Files are not part of the words in the field, so its edge says that they are there, and
/// they are something to send without any.
#[test]
fn files_that_came_back_are_named_on_the_field() {
    let blocks = vec![turn("run the tests")];
    let field = |files, prompt| {
        let view = View {
            files,
            prompt,
            cursor: 0,
            ..view(&blocks, &Status::Idle)
        };
        let frame = probe_at(&view, 80, 16);
        let edge = (0..16).find(|&y| frame.row(y).starts_with(" ╭"));
        let edge = edge.expect("a field");
        assert_eq!(frame.hue(1, edge), hue(Role::Dim));
        let arrow = frame.row(edge + 1).chars().position(|cell| cell == '→');
        let arrow = frame.hue(arrow.expect("an arrow"), edge + 1);
        (frame.row(edge).trim().to_owned(), arrow)
    };
    let (edge, arrow) = field(1, "read this");
    assert!(edge.starts_with("╭─ Message with 1 file ─"), "{edge}");
    assert_eq!(arrow, hue(Role::Steer));
    let (edge, arrow) = field(2, "");
    assert!(edge.starts_with("╭─ Message with 2 files ─"), "{edge}");
    assert_eq!(arrow, hue(Role::Steer));
    let (edge, arrow) = field(0, "");
    assert!(edge.starts_with("╭───"), "{edge}");
    assert_eq!(arrow, hue(Role::Dim));
}

/// The key is only worth teaching while there is a message for it, and it takes the place of
/// one that the row always teaches.
#[test]
fn the_status_row_teaches_the_key_that_opens_a_message() {
    let blocks = vec![turn("run the tests")];
    let taught = |opens, status: &Status| {
        let view = View {
            opens,
            ..queued_view(&blocks, status, &[])
        };
        probe_at(&view, 80, 16).row(15).trim_end().to_owned()
    };
    let up = Keymap::standard().first(KeyAction::EditFirstQueued);
    let down = Keymap::standard().first(KeyAction::EditLastQueued);
    let edit = |key: Option<Key>| format!("{} Edit", key.expect("a key").caps().join("+"));
    let row = taught(Some(End::Last), &Status::Executing);
    assert!(row.ends_with(&edit(down)), "{row}");
    assert!(row.contains("Queue") && !row.contains("Newline"), "{row}");
    let row = taught(Some(End::First), &Status::Idle);
    assert!(row.ends_with(&edit(up)), "{row}");
    let row = taught(None, &Status::Idle);
    assert!(row.contains("Newline") && !row.contains("Edit"), "{row}");
}

/// The heading and the diamonds carry the section's tone, so the two docks read
/// as two things and a steered line is never mistaken for one that is waiting
/// for a turn.
#[test]
fn the_steering_dock_is_blue_and_the_queue_is_orange() {
    let blocks = vec![turn("run the tests")];
    let steering = ["use the v2 api".to_owned()];
    let queued = vec!["then update the docs".to_owned()];
    let status = Status::Executing;
    let view = View {
        steering: steering.iter().map(|line| line.as_str().into()).collect(),
        ..queued_view(&blocks, &status, &queued)
    };
    let frame = probe_at(&view, 64, 16);
    let heading = |text: &str| {
        (0..16)
            .find(|&y| frame.row(y).trim_start().starts_with(text))
            .unwrap_or_else(|| panic!("no row starts with {text:?}"))
    };
    let steered = heading("Steering Messages");
    let waiting = heading("Queued Messages");
    assert!(steered < waiting, "the steered lines are read first");
    assert_eq!(frame.hue(0, steered), hue(Role::Steer));
    assert_eq!(frame.hue(0, waiting), hue(Role::Queued));
    let mark = |y: usize| {
        frame
            .row(y + 1)
            .chars()
            .position(|cell| cell == '◆')
            .map(|x| frame.hue(x, y + 1))
    };
    assert_eq!(mark(steered), Some(hue(Role::Steer)));
    assert_eq!(mark(waiting), Some(hue(Role::Queued)));
}

/// The list a mention opens is the same box with its own name on its top edge:
/// the rows are paths with the typed part bold, and a directory ends in a slash.
#[test]
fn a_mention_lists_the_files_under_its_own_name() {
    let rows = ["README.md", "src/", "src/main.rs", "src/menu.rs"]
        .map(|path| servo_agent_plugin_sdk::Completion::new(path, ""));
    let mut files = crate::files::Files::default();
    files.offer("", servo_agent_plugin_sdk::Completions::new(rows.to_vec()));
    let mut open = view(&[], &Status::Idle);
    open.prompt = "look at @src/m";
    open.cursor = open.prompt.len();
    let menu = Menu::of(
        &[],
        &files,
        &crate::numbers::Numbers::default(),
        open.prompt,
        open.cursor,
    )
    .expect("a mention is open");
    open.menu = Some(menu.of_at_most(8));
    let drawn = drawn_at(&open, 80, 16);
    assert!(drawn.contains("╭─ Files ─"), "{drawn}");
    assert!(drawn.contains("@src/main.rs"), "{drawn}");
    insta::assert_snapshot!(drawn);
}

/// The issues of the project are listed as the files are, with what each is at the right.
#[test]
fn a_number_lists_the_issues_under_their_own_name() {
    let rows = [
        ("123", "Crash on startup", "issue"),
        ("45", "Add retry", "PR"),
        ("7", "Rename the flag", "closed PR"),
    ];
    let rows = rows.map(|(number, title, kind)| {
        let label = format!("#{number}: {title}");
        servo_agent_plugin_sdk::Completion::new(number, kind).with_label(label)
    });
    let mut numbers = crate::numbers::Numbers::default();
    numbers.offer("", servo_agent_plugin_sdk::Completions::new(rows.to_vec()));
    let mut open = view(&[], &Status::Idle);
    open.prompt = "fix #";
    open.cursor = open.prompt.len();
    let files = crate::files::Files::default();
    let menu = Menu::of(&[], &files, &numbers, open.prompt, open.cursor).expect("it is open");
    open.menu = Some(menu.of_at_most(8));
    let drawn = drawn_at(&open, 80, 16);
    assert!(drawn.contains("╭─ Issues and PRs ─"), "{drawn}");
    insta::assert_snapshot!(drawn);
}

/// The other sessions are listed by their titles, with what each is at the right, and the last
/// row says that there are more.
#[test]
fn an_and_lists_the_other_sessions() {
    use servo_agent_plugin_sdk::{Completion, CompletionKind};
    let titled = |title: &str, detail| {
        let quoted = format!("\"{title}\"");
        Completion::new(quoted.as_str(), detail).with_label(quoted.as_str())
    };
    let long = "Find out why the release for Linux on ARM takes twice as long as the others";
    let rows = vec![
        titled("Rename the flag", "working · 01K3TA"),
        titled(long, "saved · 01K3SB"),
        Completion::new("01K3RC", "idle · 01K3RC"),
        Completion::new("", "2 more").with_kind(Some(CompletionKind::Elsewhere)),
    ];
    let mut others = crate::naming::OtherSessions::default();
    others.offer("", servo_agent_plugin_sdk::Completions::new(rows));
    let mut open = view(&[], &Status::Idle);
    open.prompt = "ask &";
    open.cursor = open.prompt.len();
    let menu = Menu::sessions(&others, open.prompt, open.cursor).expect("it is open");
    open.menu = Some(menu.of_at_most(8));
    insta::assert_snapshot!(drawn_at(&open, 80, 16));
}

/// The list the field opens on a slash is part of the field: its own top edge
/// is the only rounded one left, and the field's is replaced by the seam they
/// meet on, so the two rows read as one box that grew upwards.
#[test]
fn the_completion_list_shares_the_fields_top_edge() {
    let candidates: Vec<crate::menu::Candidate> = [
        ("help", "keys and commands"),
        ("model", "show or change the model"),
        ("new", "start a fresh session"),
    ]
    .iter()
    .map(|(name, summary)| crate::menu::Candidate {
        name: (*name).to_owned(),
        summary: (*summary).to_owned(),
        aliases: Vec::new(),
        ..crate::menu::Candidate::default()
    })
    .collect();
    let mut open = view(&[], &Status::Idle);
    open.prompt = "/";
    open.cursor = 1;
    let menu = Menu::of(
        &candidates,
        &crate::files::Files::default(),
        &crate::numbers::Numbers::default(),
        open.prompt,
        1,
    )
    .expect("a command is being named")
    .of_at_most(8);
    let height = menu.height();
    open.menu = Some(menu);
    let drawn = drawn_at(&open, 80, 16);
    insta::assert_snapshot!(drawn);
    let lines: Vec<&str> = drawn.lines().collect();
    let top = lines
        .iter()
        .position(|line| line.starts_with(" ╭"))
        .expect("the list's top edge");
    assert!(lines[top + 1].starts_with(" │"), "the first row");
    assert!(
        lines[top + 1 + height].starts_with(" ├"),
        "the field's top edge is the seam, not a second rounded corner"
    );
    assert!(
        lines[top + 1 + height] == format!(" ├{}┤", "─".repeat(76)),
        "the seam is the box's edge, drawn as the boundary it became and without the \
             name the list's own top edge carries"
    );
    assert!(
        lines[top].starts_with(" ╭─ Commands and skills ─"),
        "the top edge says where the rows come from: {}",
        lines[top]
    );
}

/// Where a captured output went is the model's business: the summary says how
/// long the command took and the block says how much of the output it is not
/// showing, and neither pays a row for a session-shaped file name.
#[test]
fn a_captured_output_names_no_path_either_way() {
    let mut captured = finished("[… 3 lines / 40b omitted]\n");
    captured.output_whole = false;
    captured.output_bytes = Some(12);
    let summary = captured.summary();
    assert!(!summary.contains("/tmp/servo"), "{summary:?} names no path");
    assert_eq!(summary, "1.4s", "the duration is all the summary has left");

    let inline = finished("17b\n");
    assert_eq!(inline.summary(), "1.4s", "and it is the same either way");
}

/// A narrow terminal loses the hints from their front, because the last one
/// is the way out of a turn that will not stop on its own. The name of the
/// model stays: it is what the row is for, and it is short.
#[test]
fn a_narrow_row_keeps_the_hints_from_their_end() {
    let view = view(&[], &Status::Idle);
    let drawn = drawn_at(&view, 40, 10);
    let row = drawn.lines().last().unwrap_or_default();
    assert!(row.chars().count() <= 40, "{row:?} is past the row");
    assert!(row.contains("Sonnet 5"), "the model survives: {row:?}");
    assert!(
        row.contains("Ctrl+O Browse"),
        "the last hint survives: {row:?}"
    );
    assert!(!row.contains("Newline"), "the first hint goes: {row:?}");
}

/// The status row shows the reasoning effort the next turn asks for in the
/// same dim tone as the other qualifiers, and leaves it out when none is in
/// force so the row does not spend cells saying there is none.
#[test]
fn the_status_row_shows_the_effort_in_force_and_omits_it_when_none() {
    let status = Status::Idle;
    let mut shown = view(&[], &status);
    shown.facts.effort = Some("High".to_owned());
    let drawn = drawn_at(&shown, 80, 10);
    let row = drawn.lines().last().unwrap_or_default();
    assert!(row.contains("Sonnet 5"), "{row:?}");
    let after_model = row
        .split_once("Sonnet 5")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    assert!(
        after_model.contains("High"),
        "the capitalized effort follows the model: {row:?}"
    );
    assert!(
        !row.contains("effort"),
        "the segment does not spell out the word effort: {row:?}"
    );
    assert!(
        after_model.find("High") < after_model.find("Ctrl+"),
        "the effort sits before the keys: {row:?}"
    );

    let plain = view(&[], &status);
    let drawn = drawn_at(&plain, 80, 10);
    let row = drawn.lines().last().unwrap_or_default();
    assert!(!row.contains("High"), "no effort is not drawn: {row:?}");
}

/// A narrow status row sheds the effort before it lets go of the model, the
/// same way the other trailing details give way before the name.
#[test]
fn a_narrow_status_row_gives_up_the_effort_before_the_model() {
    let status = Status::Idle;
    let mut shown = view(&[], &status);
    shown.facts.effort = Some("High".to_owned());
    let drawn = drawn_at(&shown, 14, 10);
    let row = drawn.lines().last().unwrap_or_default();
    assert!(row.chars().count() <= 14, "{row:?} is past the row");
    assert!(row.contains("Sonnet 5"), "the model survives: {row:?}");
    assert!(!row.contains("High"), "the effort goes first: {row:?}");
}

/// The title row is drawn whatever else is on it, and the branch leaves
/// before the checkout does: a row naming a branch but not the repository
/// says where you are not.
#[test]
fn a_narrow_title_row_gives_up_the_branch_first() {
    let view = view(&[], &Status::Idle);
    let drawn = drawn_at(&view, 24, 10);
    let row = drawn.lines().next().unwrap_or_default();
    assert!(row.chars().count() <= 24, "{row:?} is past the row");
    assert!(row.starts_with(" ~/src/servo"), "{row:?}");
    assert!(!row.contains("tui-visual-design"), "{row:?}");
}

/// The status is the part that gives way: what follows it names the session,
/// and a command description long enough to reach the edge used to clip it.
#[test]
fn a_status_too_long_for_the_row_is_cut_rather_than_pushing_the_rest_off() {
    assert_eq!(clip("running cargo", 40), "running cargo");
    assert_eq!(clip("running cargo", 8), "running…");
    assert_eq!(clip("running cargo", 1), "…");
    assert_eq!(clip("running cargo", 0), "");
}

#[test]
fn a_command_that_is_running_grows_output_and_has_no_exit_yet() {
    let mut tool = finished("compiling servo-agent-core\n");
    tool.state = ToolState::Running;
    tool.exit = None;
    tool.duration_ms = None;
    let blocks = vec![Block::Tool(tool)];
    insta::assert_snapshot!(drawn(&view(&blocks, &Status::Executing), 12));
}

#[test]
fn an_expanded_command_shows_the_lines_the_preview_left_out() {
    let output: String = (1..=12).map(|line| format!("line {line}\n")).collect();
    let mut tool = finished(&output);
    tool.expanded = true;
    let blocks = vec![Block::Tool(tool)];
    insta::assert_snapshot!(drawn(&view(&blocks, &Status::Idle), 24));
}

/// A description too long for one row took the summary with it when the two
/// shared a line: the end of the summary is the exit code, and half of one is
/// a different fact.
#[test]
fn a_description_too_long_for_its_row_keeps_the_summary_it_would_have_clipped() {
    for width in [32, 20] {
        let mut tool = finished("17b\n");
        tool.description = "cargo test --workspace --all-features -- --nocapture".to_owned();
        let mut lines = Vec::new();
        block_lines(
            &mut lines,
            &Block::Tool(tool),
            width,
            ink(),
            level(),
            8,
            false,
        );
        let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert!(
            drawn.iter().all(|line| line.chars().count() <= width),
            "nothing is drawn past the row at width {width}"
        );
        let joined: String = drawn.concat().replace(' ', "");
        assert!(
            drawn.iter().any(|line| line.trim_end().ends_with("✓ 1.4s")),
            "the summary keeps its own row at width {width}: {drawn:?}"
        );
        assert!(
            joined.contains("all-features----nocapture"),
            "the description is drawn in full at width {width}"
        );
    }
}

/// The row a summary shares with the description has the mark and the
/// command's name in front of it, and those take cells: a fit check that
/// counts the description alone puts the summary past the last column, where
/// the terminal cuts off its end, which is the exit code.
#[test]
fn a_summary_beside_a_short_description_leaves_room_for_the_mark() {
    let mut tool = finished("");
    tool.output_path = None;
    let mut lines = Vec::new();
    block_lines(&mut lines, &Block::Tool(tool), 36, ink(), level(), 8, false);
    let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
    assert!(
        drawn.iter().all(|line| line.chars().count() <= 36),
        "nothing is drawn past the row: {drawn:?}"
    );
    assert!(
        drawn.concat().replace(' ', "").contains("✓1.4s"),
        "the summary is drawn in full: {drawn:?}"
    );
}

/// A summary is a duration, so it never needs a row of its own: the path that
/// used to wrap under the mark is the model's business, and the block says how
/// much of the output it is not showing.
#[test]
fn a_captured_output_keeps_its_summary_on_one_row() {
    let mut tool = finished("");
    tool.output_path = Some("/tmp/servo-calls/01M9R629G4SAM434V6H5BPR7PB/output.log".to_owned());
    tool.output_whole = false;
    tool.output_bytes = Some(200_000);
    let drawn = rendered_tool(tool, 40, level());
    assert!(
        drawn.iter().all(|line| line.chars().count() <= 40),
        "nothing is drawn past the row: {drawn:?}"
    );
    let joined = drawn.concat();
    assert_eq!(
        drawn[0].chars().filter(|ch| *ch == '✓').count(),
        1,
        "the summary stays beside the description: {drawn:?}"
    );
    assert!(
        joined.contains("1.4s"),
        "and it is still the summary: {drawn:?}"
    );
    assert!(!joined.contains("output.log"), "no path: {drawn:?}");
}

/// A command as it is being run, so a test can ask what a live block says.
fn running(phase: u8) -> Tool {
    Tool {
        shell: None,
        state: ToolState::Running,
        job: None,
        exit: None,
        duration_ms: Some(1_400),
        output_bytes: None,
        output_newlines: 0,
        output_path: None,
        phase,
        ..finished("")
    }
}

fn rendered_tool(tool: Tool, width: usize, commands: CommandLevel) -> Vec<String> {
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(tool),
        width,
        ink(),
        commands,
        8,
        false,
    );
    lines.iter().map(ToString::to_string).collect()
}

/// The window is as tall as the field needs, and the field wraps at what the
/// send control leaves.
///
/// The two numbers come from one place now: a draft counted against the whole
/// inside of the field gets one row while the field wraps it onto two, and the
/// second one is cut off at the seam — with the end of the line, and the caret,
/// somewhere the reader cannot see.
#[test]
fn the_field_is_as_tall_as_the_line_the_control_leaves() {
    let wide = "x".repeat(75);
    assert_eq!(field_room(80, false), 74, "eighty columns, no control word");
    assert_eq!(field_room(80, true), 68, "eighty columns, with the word");
    assert_eq!(
        prompt_rows(&wide, 80, false, usize::MAX),
        2,
        "seventy-five cells wrap"
    );
    assert_eq!(
        prompt_rows(&wide, 80, true, usize::MAX),
        2,
        "and wrap with the word before the arrow"
    );
    assert_eq!(prompt_rows("run the tests", 80, false, usize::MAX), 1);
    // A field is never laid out with nothing to draw on: the narrowest window
    // still gets one row and one cell.
    assert_eq!(field_room(1, true), 1);
}

/// Every row of the field is the field's own width, and only the row with the
/// control gives its cells up to it.
///
/// Only the last row draws the control, so only the last row may subtract its
/// cells from its own: a multiline draft used to end two cells (eight while
/// queueing) short of the right edge on every row but the last, which reads as
/// a field whose border is not one line.
#[test]
fn every_row_of_the_field_ends_on_its_own_border() {
    let prompt =
        "the first line of a draft that wraps onto a second line, and this one wraps again";
    let mut view = view(&[], &Status::Thinking);
    view.prompt = prompt;
    view.cursor = prompt.len();
    for width in [80u16, 60] {
        let probe = probe_at(&view, width, 24);
        let field: Vec<&str> = (0..24usize)
            .map(|y| probe.row(y).trim())
            .filter(|row| "╭│╰".contains(row.chars().next().unwrap_or(' ')))
            .collect();
        assert!(field.len() > 3, "the draft did not wrap: {field:?}");
        for row in field {
            let right = row.chars().last().unwrap_or(' ');
            assert!(
                "╮│╯".contains(right),
                "a row of a {width}-column field stops short: {row:?}"
            );
            assert_eq!(cells(row), width as usize - 2, "{row:?}");
        }
    }
}

/// A scrolled view still finds the row its moving mark is on.
///
/// The marker the window starts with is a row of the window and not of the
/// transcript, and the spawn patch counted from the transcript: a one-row
/// reply at the very bottom of the window fell one row past the slice, so the
/// wedge sat at its first frame for as long as the transcript filled the view.
#[test]
fn a_scrolled_view_still_turns_the_mark() {
    let mut blocks: Vec<Block> = (0..12)
        .map(|index| Block::Note {
            kind: NoteKind::Feedback,
            text: format!("row {index}"),
        })
        .collect();
    blocks.push(Block::Reply {
        reasoning: String::new(),
        text: "the last word".to_owned(),
        running: true,
        thought: None,
        thinking: false,
    });
    let mut view = view(&blocks, &Status::Thinking);
    for height in 8..14 {
        for ticks in [0, WEDGE, WEDGE * 3] {
            view.ticks = ticks;
            let probe = probe_at(&view, 60, height);
            // Two marks turn: the running reply's own, and the one on the
            // readout under it. Both are the transcript's, so the rows between
            // the title and the field are what this test reads, and neither
            // may sit at a frame the others are not at.
            let drawn: Vec<char> = (1..height as usize - 1)
                .filter_map(|y| probe.row(y).chars().find(|ch| SPINNER.contains(ch)))
                .collect();
            assert!(!drawn.is_empty(), "no mark at {height} rows, tick {ticks}");
            for mark in drawn {
                assert_eq!(
                    mark,
                    spinner((ticks / WEDGE) as u8),
                    "the mark at {height} rows, tick {ticks}"
                );
            }
        }
    }
}

/// The mark turns a quarter at a time and starts over, so one revolution is
/// four frames rather than eight glyphs that read as noise.
#[test]
fn the_mark_turns_a_quarter_at_a_time() {
    let frames: Vec<char> = (0..5).map(spinner).collect();
    assert_eq!(frames, ['◜', '◝', '◞', '◟', '◜']);
    for frame in SPINNER {
        assert_eq!(
            unicode_width::UnicodeWidthChar::width(frame),
            Some(1),
            "{frame} takes one cell, or the status corner shifts"
        );
    }
}

/// The only thing moving on the surface is coloured and the word that reports
/// it is not: motion is the signal, `running` is a label.
#[test]
fn a_running_command_is_a_cyan_mark_and_a_dim_clock() {
    let blocks = [Block::Tool(running(1))];
    let probe = probe_at(&view(&blocks, &Status::Executing), 40, 8);
    let y = (0..8)
        .find(|y| probe.row(*y).contains('◝'))
        .expect("the mark is drawn");
    let row = probe.row(y);
    let at = row.find('◝').expect("the mark is drawn");
    assert_eq!(probe.hue(at, y), hue(Role::Accent), "the mark is accent");
    // What it has cost so far, against the right edge and dim: the mark is the
    // signal, and the number is metadata. It is the same field a settled call
    // reports, so the row reads one number before and after the answer comes.
    let clock = row.find("1.4s").expect("the clock is drawn");
    assert_eq!(probe.hue(clock, y), hue(Role::Dim), "the clock is dim");
    assert_eq!(
        cells(&row[..clock]) + 5,
        cells(row),
        "against the right edge: {row:?}"
    );
    assert!(
        !row.contains("running"),
        "the word is not the state's: {row:?}"
    );
}

/// The level is how much of a command the transcript shows, and a failure is
/// not something the level is allowed to hide.
#[test]
fn the_level_says_how_much_of_a_command_is_drawn() {
    let shown = |level, tool: Tool| rendered_tool(tool, 40, level).join("\n");

    let description = shown(CommandLevel::Description, finished("all good\n"));
    assert!(description.contains("$ run the tests"), "{description}");
    assert!(!description.contains("↳ cargo test"), "{description}");
    assert!(!description.contains("all good"), "{description}");

    let command = shown(CommandLevel::Command, finished("all good\n"));
    assert!(command.contains("↳ cargo test"), "{command}");
    assert!(!command.contains("all good"), "{command}");

    let output = shown(CommandLevel::Output, finished("all good\n"));
    assert!(output.contains("↳ cargo test"), "{output}");
    assert!(output.contains("all good"), "{output}");

    let mut failed = finished("boom\n");
    failed.state = ToolState::Failed;
    failed.exit = Some(101);
    let failed = shown(CommandLevel::Description, failed);
    assert!(
        failed.contains("boom"),
        "a failure shows its output: {failed}"
    );
    assert!(failed.contains("✗ (exit 101)"), "{failed}");
}

/// Every mark says what happened without a word: a tick for a command that
/// worked, a cross for one that failed, a block for one that was stopped.
#[test]
fn every_outcome_has_its_own_mark() {
    let mark = |state| {
        let mut tool = finished("");
        tool.state = state;
        rendered_tool(tool, 40, level())
            .join("\n")
            .chars()
            .find(|ch| "✓✗■◜".contains(*ch))
    };
    assert_eq!(mark(ToolState::Ok), Some('✓'));
    assert_eq!(mark(ToolState::Failed), Some('✗'));
    assert_eq!(mark(ToolState::Stopped), Some('■'));
    assert_eq!(mark(ToolState::Running), Some('◜'));
}

/// A turn's band is its words, and every row around it is the page's.
#[test]
fn a_turn_is_a_band_of_its_own_with_page_rows_around_it() {
    let blocks = [
        Block::Reply {
            reasoning: String::new(),
            text: "Two of them fail.".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        turn("and check the retry budget"),
    ];
    let band = palette().style(Role::Band);
    let mut rendered = Rendered::default();
    let rows = rendered.lines(&blocks, 40, 0, ink(), level(), 8, None);
    let all: Vec<&Line<'_>> = rows.iter().flat_map(|block| block.iter()).collect();
    let mark = all
        .iter()
        .position(|row| row.to_string().contains('◆'))
        .expect("the turn is drawn");
    // The band is the row the words are on: it claims no rows above or below
    // them, because a row it claimed would be a second blank row between the
    // turn and its neighbour.
    assert_eq!(all[mark].style, band);
    assert_eq!(all[mark].spans[0].content, " ");
    assert_eq!(all[mark].spans[1].content, "◆");
    assert_eq!(all[mark].spans[1].style, palette().style(Role::User));
    assert_eq!(all.len(), mark + 1, "the band is the block's last row");
    // The row above the band is a page row: a band that reached into it would be
    // a surface, not a group. The turn closes the transcript here, so there is no
    // row below it to check.
    let page = all[mark - 1];
    assert!(page.spans.is_empty() || page.to_string().trim().is_empty());
    assert!(page.spans.iter().all(|span| span.style.bg.is_none()));
}

/// Every pair of neighbours is separated by exactly one blank row, and the turn
/// is no exception: the band adds none of it.
#[test]
fn exactly_one_blank_row_separates_any_two_blocks() {
    let reply = |text: &str, thought: Option<Duration>| Block::Reply {
        reasoning: String::new(),
        text: text.to_owned(),
        running: false,
        thought,
        thinking: false,
    };
    let cases: Vec<(&str, Vec<Block>, usize)> = vec![
        (
            "a one-line turn",
            vec![
                reply("first", None),
                turn("a turn of one line"),
                reply("second", None),
            ],
            1,
        ),
        (
            "a turn that wraps",
            vec![
                reply("first", None),
                turn("a turn whose words are long enough to wrap onto another row of the band"),
                reply("second", None),
            ],
            2,
        ),
        (
            "a turn followed by a thought",
            vec![
                reply("first", None),
                turn("a turn"),
                reply("an answer", Some(Duration::from_millis(1_500))),
            ],
            1,
        ),
        (
            "a turn followed by a tool call",
            vec![
                reply("first", None),
                turn("a turn"),
                Block::Tool(finished("all tests passed\n")),
            ],
            1,
        ),
    ];
    for (what, blocks, band_rows) in cases {
        let mut rendered = Rendered::default();
        let rows = rendered.lines(&blocks, 60, 0, ink(), level(), 8, None);
        let drawn: Vec<&Line<'_>> = rows.iter().flat_map(|block| block.iter()).collect();
        let text: Vec<String> = drawn.iter().map(|row| row.to_string()).collect();
        let banded: Vec<usize> = drawn
            .iter()
            .enumerate()
            .filter(|(_, row)| row.style == palette().style(Role::Band))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(banded.len(), band_rows, "{what}: the band is its words");
        let (first, last) = (banded[0], banded[band_rows - 1]);
        // The turn is between a reply and its neighbour in every case, so the
        // rows on both sides of it exist and the ones beyond them are blocks.
        assert!(first >= 2, "{what}: the turn has a neighbour above it");
        assert!(text[last + 2].trim() != "", "{what}: {}", text[last + 2]);
        for (side, gap) in [("above", first - 1), ("below", last + 1)] {
            assert!(
                text[gap].trim().is_empty(),
                "{what}: one blank row {side} the turn: {:?}",
                text[gap]
            );
            assert!(drawn[gap].spans.iter().all(|span| span.style.bg.is_none()));
            let beyond = if side == "above" { gap - 1 } else { gap + 1 };
            assert!(
                !text[beyond].trim().is_empty(),
                "{what}: one row {side} the turn, not two: {:?}",
                text[beyond]
            );
        }
    }
}

/// At `description`, successive calls are a list of labels rather than
/// separate evidence blocks: no blank row sits between them, while an empty
/// reply between two calls does not reset the rhythm and a reply keeps its
/// own row on either side.
#[test]
fn description_level_joins_successive_tool_calls_without_a_blank_row() {
    let reply = |text: &str| Block::Reply {
        reasoning: String::new(),
        text: text.to_owned(),
        running: false,
        thought: None,
        thinking: false,
    };
    let call = |name: &str| {
        let mut tool = finished("");
        tool.description = name.to_owned();
        Block::Tool(tool)
    };
    let blocks = vec![
        call("first"),
        reply(""),
        call("second"),
        reply("done"),
        call("third"),
    ];
    for (level, joined) in [
        (CommandLevel::Description, true),
        (CommandLevel::Command, false),
        (CommandLevel::Output, false),
    ] {
        let mut rendered = Rendered::default();
        let rows = rendered
            .lines(&blocks, 60, 0, ink(), level, 8, None)
            .iter()
            .flat_map(|block| block.iter())
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let at = |needle: &str| {
            rows.iter()
                .position(|row| row.contains(needle))
                .unwrap_or_else(|| panic!("{needle} is drawn: {rows:?}"))
        };
        let first = at("first");
        let second = at("second");
        let done = at("done");
        let third = at("third");
        assert_eq!(
            rows[second - 1].trim().is_empty(),
            !joined,
            "{level:?}: successive command rows: {rows:?}"
        );
        if joined {
            assert_eq!(second, first + 1, "{level:?}: calls touch: {rows:?}");
        }
        assert!(
            rows[done - 1].trim().is_empty(),
            "{level:?}: a reply keeps its gap: {rows:?}"
        );
        assert!(
            rows[third - 1].trim().is_empty(),
            "{level:?}: a call after a reply keeps its gap: {rows:?}"
        );
    }
}

/// The transcript does not wrap, so the prompt has to be wrapped for it.
#[test]
fn a_prompt_longer_than_the_width_is_wrapped_rather_than_clipped() {
    let prompt = "word ".repeat(40);
    let mut lines = Vec::new();
    block_lines(&mut lines, &turn(&prompt), 20, ink(), level(), 8, false);
    let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
    // The mark shares the first row with the text, and every row of the turn is
    // banded, so a wrapped turn is a wrapped band.
    let body: Vec<&String> = drawn.iter().collect();
    let joined: String = body
        .iter()
        .map(|line| line.chars().skip(MARK).collect::<String>())
        .collect();
    // The wrap breaks at words where it can, and what reads back is the text
    // in order without its spaces, and every row fits.
    let kept: String = joined.split_whitespace().collect();
    let asked: String = prompt.split_whitespace().collect();
    assert_eq!(kept, asked);
    assert!(body.len() > 1, "the prompt is wrapped: {body:?}");
    assert!(body.iter().all(|line| line.chars().count() <= 20));
}

/// A turn that carried files, drawn alone.
fn carrying(text: &str, attachments: Vec<Attachment>) -> Block {
    Block::User {
        text: text.to_owned(),
        ran: true,
        files: Vec::new(),
        attachments,
        marks: Vec::new(),
        agents: Vec::new(),
    }
}

fn file(kind: AttachmentKind, name: Option<&str>) -> Attachment {
    Attachment {
        kind,
        name: name.map(str::to_owned),
        kept: None,
    }
}

/// An image is drawn under its name in a terminal that shows them, and in any other the
/// message is as it was.
#[test]
fn an_image_is_drawn_under_its_name_where_the_terminal_shows_them() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("shot.png");
    image::RgbImage::new(200, 40).save(&path).expect("an image");
    let mut shot = file(AttachmentKind::Image, Some("shot.png"));
    shot.kept = Some(path);
    let blocks = [carrying("look", vec![shot]), turn("and now?")];
    let mut view = view(&blocks, &Status::Idle);
    let without = drawn(&view, 24);
    assert!(!without.contains('\u{10eeee}'), "{without}");

    view.pictures = Some(crate::pictures::Cell {
        width: 10,
        height: 20,
    });
    let with = drawn(&view, 24);
    let pictured: Vec<usize> = (0..)
        .zip(with.lines())
        .filter(|(_, line)| line.contains('\u{10eeee}'))
        .map(|(at, _)| at)
        .collect();
    let named = with
        .lines()
        .position(|line| line.contains("Image \u{b7} shot.png"));
    let named = named.expect("its name");
    assert_eq!(pictured, [named + 1, named + 2], "{with}");
    assert!(with.contains("and now?"));
}

/// The rows a block draws at `width`, with the padding that fills them dropped.
fn rows_of(block: &Block, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    block_lines(&mut lines, block, width, ink(), level(), 8, false);
    lines
        .iter()
        .map(|line| line.to_string().trim_end().to_owned())
        .collect()
}

/// Each file is one dim row under the words it was sent with, in the order it
/// was sent, named by its kind and its file name; an image with no name is
/// only its kind. The rows sit in the body's column and off the band, because
/// the band is the turn's own words and nothing else.
#[test]
fn a_turn_names_each_file_it_carried_on_a_dim_row_under_its_words() {
    let block = carrying(
        "look at these",
        vec![
            file(AttachmentKind::Image, Some("shot.png")),
            file(AttachmentKind::Pdf, Some("spec.pdf")),
            file(AttachmentKind::Image, None),
            file(AttachmentKind::Document, Some("notes.txt")),
        ],
    );
    assert_eq!(
        rows_of(&block, 80),
        [
            " ◆ look at these",
            "   Image · shot.png",
            "   PDF · spec.pdf",
            "   Image",
            "   Document · notes.txt",
        ]
    );

    let mut lines = Vec::new();
    block_lines(&mut lines, &block, 80, ink(), level(), 8, false);
    assert_eq!(lines[0].style, ink().band, "the words keep the band");
    for line in &lines[1..] {
        assert_eq!(line.style, Style::default(), "a file is not on the band");
        let named: Vec<&Span> = line
            .spans
            .iter()
            .filter(|span| !span.content.trim().is_empty())
            .collect();
        assert!(
            !named.is_empty() && named.iter().all(|span| span.style == ink().dim),
            "a file is metadata, in the dim tone: {line:?}"
        );
    }
}

/// A row is clipped, never wrapped, so a name too long for the terminal gives
/// up its end and the turn stays one band row and one row per file, in every
/// width, counted in display cells.
#[test]
fn a_file_name_longer_than_the_row_is_clipped_rather_than_wrapped() {
    let long = format!("{}.png", "a-very-long-file-name-".repeat(10));
    let wide = format!("{}.png", "ファイル名".repeat(10));
    for width in [80, 24, 12] {
        for name in [&long, &wide] {
            let block = carrying(
                "look",
                vec![
                    file(AttachmentKind::Image, Some(name)),
                    file(AttachmentKind::Pdf, Some("short.pdf")),
                ],
            );
            let mut lines = Vec::new();
            block_lines(&mut lines, &block, width, ink(), level(), 8, false);
            assert_eq!(lines.len(), 3, "{width}: one row per file, none wrapped");
            assert_eq!(
                cells(&lines[0].to_string()),
                width,
                "{width}: the band is as wide as it was"
            );
            let row = lines[1].to_string();
            assert!(cells(&row) <= width, "{width}: {row:?} overruns");
            assert!(row.ends_with('…'), "{width}: {row:?} says it was cut");
            assert!(row.starts_with("   Image"), "{width}: {row:?}");
        }
    }
    let rows = rows_of(
        &carrying("x", vec![file(AttachmentKind::Pdf, Some("a.pdf"))]),
        6,
    );
    assert_eq!(
        rows[1], "   PD…",
        "a row with room for its kind only is cut there"
    );
}

/// A recording is named by its kind and its file name, like the other files.
#[test]
fn a_turn_names_an_audio_file_like_any_other() {
    let block = carrying(
        "transcribe",
        vec![file(AttachmentKind::Audio, Some("memo.wav"))],
    );
    assert_eq!(
        rows_of(&block, 80),
        [" ◆ transcribe", "   Audio · memo.wav"]
    );
}

/// A name comes out of a log and can hold anything. What reaches the terminal
/// is what `plain` leaves of it: no escape, no control character, no line
/// break. A name with nothing printable in it is a file with no name.
#[test]
fn a_control_character_in_a_file_name_never_reaches_the_row() {
    let hostile = "sh\u{1b}[31mot\u{7}\u{8}.png\r\n\u{1b}]0;owned\u{7}";
    let block = carrying(
        "look",
        vec![
            file(AttachmentKind::Image, Some(hostile)),
            file(AttachmentKind::Pdf, Some("\u{1b}[0m\u{7}\t\n")),
        ],
    );
    let rows = rows_of(&block, 80);
    assert_eq!(rows[1], "   Image · shot.png");
    assert_eq!(rows[2], "   PDF", "nothing printable is no name");
    assert!(
        rows.iter()
            .flat_map(|row| row.chars())
            .all(|ch| !ch.is_control()),
        "{rows:?}"
    );
}

/// A message of files alone still draws its turn: the mark, then the files. The
/// mark is never a row with nothing under it.
#[test]
fn a_turn_of_files_alone_draws_its_mark_over_them() {
    let block = carrying(
        "",
        vec![
            file(AttachmentKind::Image, Some("shot.png")),
            file(AttachmentKind::Pdf, Some("spec.pdf")),
        ],
    );
    assert_eq!(
        rows_of(&block, 80),
        [" ◆", "   Image · shot.png", "   PDF · spec.pdf"]
    );

    let frame = probe_at(&view(&[block], &Status::Idle), 80, 16);
    let at = (0..16)
        .find(|&y| frame.row(y).trim_end() == " ◆")
        .expect("the mark is drawn");
    assert_eq!(frame.row(at + 1).trim_end(), "   Image · shot.png");
    assert_eq!(frame.row(at + 2).trim_end(), "   PDF · spec.pdf");
    assert_eq!(frame.hue(1, at), hue(Role::User), "the mark is still green");
    assert_eq!(
        frame.hue(3, at + 1),
        hue(Role::Dim),
        "the file is dim, not alert and not prose"
    );
}

/// A turn that carried nothing draws what it drew before attachments: one
/// band row per line of words, and no row under them.
#[test]
fn a_turn_with_no_files_draws_only_its_words() {
    let rows = rows_of(&turn("hello"), 80);
    assert_eq!(rows, [" ◆ hello"]);
    let mut lines = Vec::new();
    block_lines(&mut lines, &turn("hello"), 80, ink(), level(), 8, false);
    assert_eq!(cells(&lines[0].to_string()), 80, "the band is the width");
    assert_eq!(lines[0].style, ink().band);
}

#[test]
fn a_caret_at_the_end_of_a_full_row_points_at_the_row_below() {
    // The ninth character does not fit eight cells, so it is drawn on the
    // second row and the caret sits in front of it there.
    assert_eq!(prompt_cursor("12345678X", 8, 8), (1, 0));
    // At the end of the line there is nothing to move in front of.
    assert_eq!(prompt_cursor("12345678", 8, 8), (0, 8));
    // A newline after the caret is already the next row.
    assert_eq!(prompt_cursor("12345678\n", 8, 8), (0, 8));
}

#[test]
fn an_expanded_command_keeps_every_line_it_loaded() {
    let output: String = (1..=30).map(|line| format!("line {line}\n")).collect();
    let mut tool = finished(&output);
    tool.expanded = true;
    let blocks = [Block::Tool(tool)];
    let text = drawn(&view(&blocks, &Status::Idle), 40);
    assert!(text.contains("line 1\n"), "{text}");
    assert!(text.contains("line 30"), "{text}");
    assert!(!text.contains("lines not shown"), "{text}");
}

#[test]
fn a_long_transcript_keeps_the_newest_lines_and_the_prompt() {
    let blocks: Vec<Block> = (1..=40).map(|n| turn(&format!("question {n}"))).collect();
    let mut view = view(&blocks, &Status::Idle);
    view.prompt = "";
    view.cursor = 0;
    insta::assert_snapshot!(drawn(&view, 12));
}

/// A feedback message that wraps is one message: its mark is on the first row
/// only, and the rest hangs in the body column.
#[test]
fn a_wrapped_feedback_message_has_one_mark() {
    let blocks = vec![Block::Note {
        kind: NoteKind::Feedback,
        text: "the previous session is the one named here\nand a second line".to_owned(),
    }];

    let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 20);

    assert_eq!(drawn.matches(HINT).count(), 1, "{drawn}");
    assert!(drawn.contains("and a second line"), "{drawn}");
}

/// The whole surface at the width the design was drawn at: a title row, a
/// status row, and the field between them with a blank row each side.
#[test]
fn the_branch_glyph_measures_one_cell_at_every_width() {
    // `⤷` (U+2937) is Narrow, so the right group's edge stays on the edge
    // whether or not the terminal widens East Asian Ambiguous characters. The
    // field's `→` (U+2192) is the one ambiguous mark the surface still draws,
    // and it is not measured into this row.
    assert_eq!(Line::from("⤷").width(), 1);
    // The command block's glyphs, one cell each so the mark column measures the
    // same whether a command is being described, run, or stepped away from.
    assert_eq!(Line::from("↳").width(), 1);
    assert_eq!(Line::from("$").width(), 1);
    // A note's marks: `?` is ASCII, and `✦`, `↵`, and `▰` are Neutral, so each
    // is one cell in every character-width mode. The fault's `▲` is Ambiguous
    // and shares the mark column too.
    for mark in [ASKED, ACTIVATED, COMPACTED, FAULT, HINT] {
        assert_eq!(Line::from(mark.to_string()).width(), 1, "{mark:?}");
    }
    // The reply's mark is cut from the same block as the turn's `\u{25c6}` and at
    // the same size, so the gutter weighs the same whether the turn is running or
    // over, on a terminal that widens ambiguous characters or one that does not.
    assert_eq!(
        Line::from("\u{25c6}").width(),
        Line::from(FINISHED.to_string()).width(),
        "the disc and the diamond weigh the same"
    );
    for width in [80, 60] {
        let probe = probe_at(&view(&[], &Status::Idle), width, 24);
        let row = probe.row(0);
        // The row is a left group and a right group with a two-cell gap between
        // them; the cells it takes are the cells the row has, or the edge moves.
        assert_eq!(row.chars().count(), usize::from(width), "{row:?}");
        assert!(row.contains('⤷'), "{row:?}");
    }
}

#[test]
fn the_title_and_status_rows_at_80_columns() {
    let blocks = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: "Two of them fail.\n\nLooking at the second one now.\n".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        Block::Tool(finished("all tests passed\n")),
    ];
    let status = Status::Executing;
    let mut view = view(&blocks, &status);
    view.prompt = "and check the retry budget";
    view.cursor = view.prompt.len();
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// The sessions `/resume` offers, as the box is handed them.
fn sessions() -> Vec<PickItem> {
    [
        (
            "fix the flaky retry budget",
            "Mar 2 · claude-sonnet-5",
            "01JQ7ZK4X2M9V1T3B6C8D0F4GH",
        ),
        (
            "port the sandbox to bwrap",
            "Mar 1 · claude-opus-5",
            "01JQ61R8N3K5W7Y9A2C4E6G8JM",
        ),
        (
            "rebuild the spec as an OKF bundle",
            "Feb 28 · gpt-6",
            "01JPXY2D4F6H8K0M2P4R6T8VWX",
        ),
    ]
    .into_iter()
    .map(|(label, detail, id)| {
        PickItem::new(label)
            .with_detail(detail.to_owned())
            .with_trailing(id.to_owned())
    })
    .collect()
}

/// A view drawn in `theme` on a terminal with 24-bit colour.
fn themed<'a>(blocks: &'a [Block], status: &'a Status, palette: &'a Palette) -> View<'a> {
    View {
        palette,
        ..queued_view(blocks, status, &[])
    }
}

/// The page the theme names is behind every cell, the blank rows between
/// blocks and the margins included: a surface that painted only its words would
/// leave the terminal's own background showing through all of them.
#[test]
fn a_theme_that_paints_a_page_fills_every_cell_with_it() {
    let blocks = vec![turn("hello"), Block::Tool(finished("ok\n"))];
    let status = Status::Idle;
    for (name, page) in [
        ("dark", Color::Rgb(0x17, 0x15, 0x1c)),
        ("light", Color::Rgb(0xfd, 0xf6, 0xe3)),
        ("dark-high-contrast", Color::Rgb(0, 0, 0)),
        ("light-high-contrast", Color::Rgb(0xff, 0xff, 0xff)),
    ] {
        let palette = Palette::new(
            servo_agent_plugin_sdk::palette::Theme::builtin(name).expect("a built-in"),
            true,
            false,
        );
        let view = themed(&blocks, &status, &palette);
        let probe = probe_at(&view, 40, 14);
        let unpainted: Vec<(usize, usize)> = (0..14)
            .flat_map(|y| (0..40).map(move |x| (x, y)))
            .filter(|(x, y)| probe.ground(*x, *y) == Color::Reset)
            .collect();
        assert!(
            unpainted.is_empty(),
            "{name}: {unpainted:?} show the terminal"
        );
        assert_eq!(probe.ground(39, 13), page, "{name}: the corner is the page");
    }
}

/// Text that names no colour of its own takes the theme's prose ink with the
/// page: the terminal's ink was chosen for the terminal's background, and on a
/// dark terminal it would be white on a white page.
#[test]
fn unstyled_text_takes_the_themes_ink_where_the_page_is_painted() {
    let blocks = vec![
        turn("hello there"),
        Block::Reply {
            reasoning: String::new(),
            text: "the answer".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
    ];
    let status = Status::Idle;
    let theme =
        servo_agent_plugin_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in");
    let painted = Palette::new(theme.clone(), true, false);
    let view = themed(&blocks, &status, &painted);
    let probe = probe_at(&view, 60, 16);
    for wanted in ["hello", "answer", "run the tests"] {
        let (x, y) = probe.find(wanted);
        assert_eq!(probe.hue(x, y), Color::Rgb(0, 0, 0), "{wanted} is in black");
    }

    let terminals = Palette::new(theme, false, false);
    let view = themed(&blocks, &status, &terminals);
    let probe = probe_at(&view, 60, 16);
    let blank = (0..16)
        .find(|y| probe.row(*y).trim().is_empty())
        .expect("a blank row between blocks");
    assert_eq!(
        probe.hue(0, blank),
        Color::Reset,
        "with no page the terminal keeps its own ink"
    );
}

/// Nothing is painted where there is no page to paint: a theme that never
/// paints one, a terminal with sixteen colours, and no colour at all.
#[test]
fn no_page_is_painted_where_there_is_none_to_paint() {
    let blocks = vec![turn("hello")];
    let status = Status::Idle;
    let theme =
        |name: &str| servo_agent_plugin_sdk::palette::Theme::builtin(name).expect("a built-in");
    for (what, palette) in [
        ("the ansi theme", Palette::new(theme("ansi"), true, false)),
        ("sixteen colours", Palette::new(theme("dark"), false, false)),
        ("no colour", Palette::new(theme("dark"), true, true)),
    ] {
        let view = themed(&blocks, &status, &palette);
        let probe = probe_at(&view, 40, 14);
        // A turn's band is the one fill the exact palettes still carry.
        for y in 0..14 {
            for x in 0..40 {
                let ground = probe.ground(x, y);
                assert!(
                    ground == Color::Reset || ground == Color::Rgb(0x23, 0x1f, 0x29),
                    "{what}: ({x}, {y}) is {ground:?}"
                );
            }
        }
        assert_eq!(probe.ground(39, 13), Color::Reset, "{what}");
    }
}

/// The box over the transcript clears what is behind it, and clearing puts the
/// terminal's background back: the page is laid down again under it, or the box
/// would be a hole in the theme.
#[test]
fn a_picker_over_a_painted_page_leaves_no_hole_in_it() {
    let rows = sessions();
    let open = Picker::new("Resume which session?", rows, 12);
    let blocks = vec![turn("/resume")];
    let status = Status::Idle;
    let view = picking(&blocks, &status, &open);
    let probe = probe_at(&view, 80, 24);
    let holes: Vec<(usize, usize)> = (0..24)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .filter(|(x, y)| probe.ground(*x, *y) == Color::Reset)
        .collect();
    assert!(holes.is_empty(), "{holes:?} show the terminal");
}

/// A view with a command's box open over it.
fn picking<'a>(blocks: &'a [Block], status: &'a Status, open: &'a Picker) -> View<'a> {
    View {
        picker: Some(open),
        ..queued_view(blocks, status, &[])
    }
}

/// The question is on the box's edge and each row holds its id against the
/// right edge, dim, so which row this is can be read without reading the label.
#[test]
fn the_picker_names_each_row_and_holds_its_id_on_the_right() {
    let rows = sessions();
    let open = Picker::new("Resume which session?", rows, 12);
    let blocks = vec![turn("/resume")];
    let status = Status::Idle;
    let view = picking(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// The box is the field's language at a smaller size: rounded, dim, and the
/// chosen row marked by its left edge and a fill rather than by a glyph.
#[test]
fn the_picker_marks_the_chosen_row_with_its_left_edge() {
    let rows = sessions();
    let mut open = Picker::new("Resume which session?", rows, 12);
    open.step(true);
    let blocks = vec![turn("/resume")];
    let status = Status::Idle;
    let view = picking(&blocks, &status, &open);
    let frame = probe_at(&view, 80, 24);
    let row_of = |text: &str| {
        (0..24)
            .find(|y| frame.row(*y).contains(text))
            .unwrap_or_else(|| panic!("the row saying {text:?} is drawn"))
    };
    let y = row_of("port the sandbox");
    let plain = row_of("fix the flaky");
    let edges = |y: usize| {
        let row = frame.row(y);
        let left = row.find('│').expect("a left edge");
        let right = row.rfind('│').expect("a right edge");
        (left, right)
    };
    let (chosen, right) = edges(y);
    let (quiet, quiet_right) = edges(plain);
    // The mark points into the row: a brighter left edge, and a right edge
    // that is the same as every other row's.
    assert_eq!(frame.hue(chosen, y), hue(Role::Prose));
    assert_eq!(frame.hue(quiet, plain), hue(Role::Dim));
    assert_eq!(frame.hue(right, y), frame.hue(quiet_right, plain));
    assert_eq!(chosen, quiet, "every row is the same width");
}

/// A list longer than the terminal is moved through rather than cut: the row
/// the cursor is on is in the box, and the box is inside the terminal.
#[test]
fn the_picker_scrolls_a_list_that_does_not_fit() {
    let rows: Vec<PickItem> = (0..40)
        .map(|at| PickItem::new(format!("session {at}")))
        .collect();
    let mut open = Picker::new("Resume which session?", rows, 6);
    for _ in 0..9 {
        open.step(true);
    }
    assert_eq!(open.picked(), Some(9));
    assert!(open.window.first > 0, "the box moved down the list");
    let blocks = vec![turn("/resume")];
    let status = Status::Idle;
    let view = picking(&blocks, &status, &open);
    let drawn = drawn_at(&view, 80, 12);
    assert!(drawn.contains("session 9"), "the chosen row is drawn");
    assert!(!drawn.contains("session 0"), "the top of the list scrolled");
}

/// At sixty columns the id keeps its column and the label gives way, because
/// which session to resume is the id and the title is how it is recognised.
#[test]
fn the_picker_reads_at_sixty_columns() {
    let rows = sessions();
    let open = Picker::new("Resume which session?", rows, 12);
    let blocks = vec![turn("/resume")];
    let status = Status::Idle;
    let view = picking(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 60, 24));
}

/// The cell `text` starts in on `row`: the byte offset `find` gives is not one
/// when box edges, which take three bytes a cell, come before it.
fn column(row: &str, text: &str) -> Option<usize> {
    row.find(text).map(|byte| row[..byte].chars().count())
}

/// A turn with something behind it, for a box to float over.
fn conversation() -> Vec<Block> {
    vec![
        turn("what is a mutex"),
        Block::Reply {
            reasoning: String::new(),
            text: "A mutex is a lock that one thread holds at a time.".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        turn("and a semaphore"),
    ]
}

/// A view with an aside floated over it.
fn floating<'a>(blocks: &'a [Block], status: &'a Status, open: &'a Aside) -> View<'a> {
    View {
        aside: Some(open),
        ..queued_view(blocks, status, &[])
    }
}

/// A side question whose reply has not landed.
fn asked(question: &str) -> Aside {
    Aside::pending("a title", Some(format!("/btw {question}")))
}

/// One whose reply has landed.
fn answered(question: &str, text: &str) -> Aside {
    let mut open = asked(question);
    open.answer(Ok(text.to_owned()));
    open
}

/// An answer taller than the band, with a heading, a paragraph and a list: the
/// shapes a reply is drawn in, so the box is shown holding them.
fn long_answer() -> String {
    let mut text = String::from(
        "## Why the sky is blue\n\nSunlight is every colour at once, and the air scatters \
             the short blue wavelengths far more than the long red ones, so the whole sky \
             glows blue.\n\n",
    );
    for step in 1..=14 {
        text.push_str(&format!("- step {step}: the light is scattered again\n"));
    }
    text
}

/// The box clears what it floats over, and the page is laid down again under it,
/// or a theme that paints one would show the terminal through the box.
#[test]
fn an_aside_over_a_painted_page_leaves_no_hole_in_it() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why", "Because blue light scatters the most.");
    let view = floating(&blocks, &status, &open);
    let probe = probe_at(&view, 80, 24);
    let holes: Vec<(usize, usize)> = (0..24)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .filter(|(x, y)| probe.ground(*x, *y) == Color::Reset)
        .collect();
    assert!(
        holes.is_empty(),
        "{} cells show the terminal, from {:?}",
        holes.len(),
        holes.first()
    );
}

/// The reply has not landed: the box is the question and a spinner, floated over
/// a transcript with turns in it.
#[test]
fn a_pending_aside_floats_a_spinner_under_its_question() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = asked("why is the sky blue?");
    let view = floating(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// A short answer is in a sidebar of the same size as any other: from the title to the field,
/// with the transcript beside it as it was.
#[test]
fn a_short_answer_is_in_a_sidebar_of_the_usual_size() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why", "Because blue light scatters the most.");
    let view = floating(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// An answer longer than the band is scrolled through, and the window it is on
/// sits on the bottom edge. The status row teaches the scroll keys once there is
/// something to scroll.
#[test]
fn a_long_answer_shows_its_first_rows_and_where_it_is() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why is the sky blue?", &long_answer());
    let view = floating(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// Scrolled to the end, the box shows the last rows of the answer and the
/// window says so: the keys move through the rows the frame really drew.
#[test]
fn a_long_answer_scrolled_to_the_end_shows_its_last_rows() {
    let blocks = conversation();
    let status = Status::Idle;
    let mut open = answered("why is the sky blue?", &long_answer());
    // The first frame is what tells the box how many rows it has to scroll.
    drawn_at(&floating(&blocks, &status, &open), 80, 24);
    open.key(
        Keymap::standard(),
        &KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
    );
    let view = floating(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// A reply that failed is the run's failure shape in the box: the mark, the
/// problem in the failure's tone and the step under it dimmer.
#[test]
fn a_failed_aside_says_what_failed_in_the_failure_vocabulary() {
    let blocks = conversation();
    let status = Status::Idle;
    let mut open = asked("why is the sky blue?");
    open.answer(Err(servo_agent_plugin_sdk::Error::Secret {
        problem: "the keychain is locked".to_owned(),
        hint: "unlock it, then ask again".to_owned(),
    }));
    let view = floating(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
    let frame = probe_at(&view, 80, 24);
    let at = |text: &str| {
        (0..24)
            .find_map(|y| column(frame.row(y), text).map(|x| (x, y)))
            .unwrap_or_else(|| panic!("{text:?} is drawn"))
    };
    let (x, y) = at("Error:");
    assert_eq!(frame.hue(x, y), hue(Role::Alert), "the problem is ALERT");
    let (mark, _) = at("▲ ");
    assert_eq!(frame.hue(mark, y), hue(Role::Alert), "so is its mark");
    let (x, y) = at("Hint:");
    assert_eq!(frame.hue(x, y), hue(Role::Dim), "the step is DIM");
    let (hint_mark, _) = at("✦ ");
    assert_eq!(
        frame.hue(hint_mark, y),
        hue(Role::Dim),
        "so is the hint's mark"
    );
}

/// At forty columns the sidebar is as wide as the terminal, and the question wraps in it.
#[test]
fn the_aside_reads_at_forty_columns() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered(
        "what is the difference between a mutex and a semaphore?",
        "A mutex is held by one thread at a time; a semaphore counts how many may hold it.",
    );
    let view = floating(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 40, 24));
}

/// The sidebar goes from the title down to the field and covers neither, nor the status row.
#[test]
fn the_sidebar_goes_from_the_title_to_the_field() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why", &long_answer());
    let view = floating(&blocks, &status, &open);
    let frame = probe_at(&view, 80, 14);
    assert!(frame.row(0).contains("~/src/servo"), "{}", frame.row(0));
    assert!(frame.row(13).contains("Sonnet 5"), "{}", frame.row(13));
    assert!(
        frame.row(9).starts_with(" ╭"),
        "the field: {}",
        frame.row(9)
    );
    let edge = |y: usize| frame.row(y).chars().nth(29);
    assert_eq!(edge(1), Some('╭'), "{}", frame.row(1));
    assert_eq!(edge(8), Some('╰'), "{}", frame.row(8));
}

/// The size is the band's to say and not the answer's: pending, short and long are one box.
#[test]
fn the_sidebar_keeps_its_size_when_the_answer_lands() {
    let blocks = conversation();
    let status = Status::Idle;
    let edges = |open: &Aside| {
        let frame = probe_at(&floating(&blocks, &status, open), 120, 24);
        let row = |glyph| (1..20).find(|y| frame.row(*y).chars().nth(60) == Some(glyph));
        (row('╭'), row('╰'))
    };
    let usual = edges(&asked("why"));
    assert!(usual.0.is_some() && usual.1.is_some(), "{usual:?}");
    assert_eq!(edges(&answered("why", "Because.")), usual);
    assert_eq!(edges(&answered("why", &long_answer())), usual);
}

/// The field's caret is not drawn while the box is up, because the keys are the
/// box's and a caret in a field that is not taking them would say otherwise.
#[test]
fn the_field_shows_no_caret_while_the_box_is_up() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = asked("why");
    let caret = |view: &View<'_>| {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("a buffer");
        terminal
            .draw(|frame| {
                draw(frame, view);
            })
            .expect("the frame renders");
        terminal.backend().cursor_visible()
    };
    assert!(
        caret(&queued_view(&blocks, &status, &[])),
        "the field has one"
    );
    assert!(
        !caret(&floating(&blocks, &status, &open)),
        "the box has none"
    );
}

/// Nothing the box does is left on the surface: with it gone, the frame is the
/// frame there was, row for row.
#[test]
fn closing_the_box_leaves_every_row_as_it_was() {
    let blocks = conversation();
    let status = Status::Idle;
    let before = drawn_at(&queued_view(&blocks, &status, &[]), 80, 24);
    let open = answered("why", "Because it is lazy.");
    let during = drawn_at(&floating(&blocks, &status, &open), 80, 24);
    assert_ne!(before, during, "the box is drawn over it");
    let after = drawn_at(&queued_view(&blocks, &status, &[]), 80, 24);
    assert_eq!(before, after);
}

/// The box is measured again on every frame, so a resize while it is open
/// repaints at the new width, and every edge and row is the box's one width. Below sixty
/// columns that is the terminal's.
#[test]
fn every_row_of_the_box_is_one_width_at_every_terminal_width() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why is the sky blue?", &long_answer());
    // An empty field is one row at every width, so the band stays where it is.
    let view = View {
        prompt: "",
        cursor: 0,
        ..floating(&blocks, &status, &open)
    };
    for width in 12..=59u16 {
        let frame = probe_at(&view, width, 24);
        // The band is rows 1 to 17 at this height: the transcript's own rows
        // start with a mark or a space, so what starts with a box glyph in it is
        // the box.
        let boxed: Vec<&str> = (1..=17)
            .map(|y| frame.row(y).trim())
            .filter(|row| row.starts_with(['╭', '│', '╰']))
            .collect();
        assert!(!boxed.is_empty(), "a box is drawn at {width}");
        let widths: Vec<usize> = boxed.iter().map(|row| row.chars().count()).collect();
        assert!(
            widths.iter().all(|w| *w == widths[0]),
            "one width at {width}: {widths:?}"
        );
        assert!(
            widths[0] <= width as usize,
            "inside the terminal at {width}"
        );
    }
}

/// The question is in the tone of what a person sends, the heading in the prose tone over a
/// faint rule, the border dim, the window faint on the bottom edge, and the spinner in the
/// accent the readout's is drawn in.
#[test]
fn the_sidebar_is_drawn_in_the_surfaces_tones() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why is it", &long_answer());
    let frame = probe_at(&floating(&blocks, &status, &open), 80, 24);
    let find = |text: &str| {
        (0..24)
            .find_map(|y| column(frame.row(y), text).map(|x| (x, y)))
            .unwrap_or_else(|| panic!("{text:?} is drawn"))
    };
    let (heading, y) = find("Side question");
    assert_eq!(frame.hue(heading, y), hue(Role::Prose), "the heading");
    assert_eq!(frame.hue(heading - 2, y), hue(Role::Dim), "the border");
    assert_eq!(frame.hue(heading, y + 1), hue(Role::Faint), "the rule");
    let (age, y) = find("just now");
    assert_eq!(frame.hue(age, y), hue(Role::Faint), "the age");
    let (question, y) = find("why is it");
    assert_eq!(frame.hue(question, y), hue(Role::Steer), "the question");
    let (window, y) = find(" of ");
    assert_eq!(frame.hue(window, y), hue(Role::Faint), "the window");

    let pending = asked("why");
    let frame = probe_at(&floating(&blocks, &status, &pending), 80, 24);
    let (spinner, y) = (0..24)
        .find_map(|y| column(frame.row(y), "◜").map(|x| (x, y)))
        .expect("the spinner is drawn");
    assert_eq!(frame.hue(spinner, y), hue(Role::Accent), "the spinner");
}

/// What became of a side question that was closed is on the line above the status line.
#[test]
fn the_attention_line_says_what_became_of_a_closed_side_question() {
    let blocks = conversation();
    let status = Status::Idle;
    let view = View {
        aside_word: Some(("/btw has your answer".to_owned(), Role::Steer)),
        ..queued_view(&blocks, &status, &[])
    };
    let frame = probe_at(&view, 80, 24);
    let x = column(frame.row(22), "/btw has your answer").expect("it is said");
    assert_eq!(frame.hue(x, 22), hue(Role::Steer));
}

/// What ran since the last start is dim, and only what went wrong is not.
#[test]
fn the_attention_line_says_what_happened_since_the_last_start() {
    let blocks = conversation();
    let status = Status::Idle;
    let news = [
        BrowserCell::new("4 automation runs, ", Role::Dim),
        BrowserCell::new("1 did not finish", Role::Warn),
    ];
    let view = View {
        news: &news,
        ..queued_view(&blocks, &status, &[])
    };
    let frame = probe_at(&view, 80, 24);
    let x = column(frame.row(22), "4 automation runs, 1 did not finish").expect("it is said");
    assert_eq!(frame.hue(x, 22), hue(Role::Dim));
    assert_eq!(frame.hue(x + 20, 22), hue(Role::Warn));
}

/// The pending box has a spinner of its own that the tick turns, so the
/// answer is seen to be on its way whether or not a turn is running.
#[test]
fn the_pending_spinner_turns_with_the_boxes_own_ticks() {
    let blocks = conversation();
    let status = Status::Idle;
    let mut open = asked("why");
    let first = drawn_at(&floating(&blocks, &status, &open), 80, 24);
    assert!(first.contains('◜'), "{first}");
    for _ in 0..WEDGE {
        open.tick();
    }
    let next = drawn_at(&floating(&blocks, &status, &open), 80, 24);
    assert!(next.contains('◝') && !next.contains('◜'), "{next}");
}

/// The status row teaches what the next key does, so while the sidebar is up it teaches
/// the sidebar's keys for the state it is in, and not the field's.
#[test]
fn the_status_row_teaches_the_keys_of_each_state() {
    let blocks = conversation();
    let status = Status::Idle;
    let row = |open: &Aside| {
        let drawn = drawn_at(&floating(&blocks, &status, open), 100, 24);
        drawn.lines().last().unwrap_or_default().to_owned()
    };
    let pending = row(&asked("why"));
    assert!(pending.ends_with("Ctrl+C Stop  Esc Close"), "{pending}");
    assert!(!pending.contains("Newline"), "{pending}");

    let short = row(&answered("why", "Because."));
    assert!(
        short.ends_with("c Copy  p Put in prompt  Esc Close") && !short.contains("Scroll"),
        "{short}"
    );
    let long = row(&answered("why", &long_answer()));
    assert!(
        long.ends_with("↑↓ Scroll  c Copy  p Put in prompt  Esc Close"),
        "{long}"
    );
    let mut failed = asked("why");
    failed.answer(Err(servo_agent_plugin_sdk::Error::Other(
        "no route".to_owned(),
    )));
    let failed = row(&failed);
    assert!(failed.ends_with("r Ask again  Esc Close"), "{failed}");
}

/// The keymap a test gives the view: the defaults with `moved` laid over them.
fn keymap_with(moved: &[(KeyAction, &[&str])]) -> Keymap {
    let mut keys = Keymap::default_keys();
    for (action, spelled) in moved {
        keys[*action as usize] = spelled
            .iter()
            .map(|text| crate::keymap::Key::parse(text).expect("a key"))
            .collect();
    }
    Keymap::from_keys(keys)
}

/// An approval that arrives behind the box waits for it: the box takes the next
/// press, so the row teaches the box's key and not the question's.
#[test]
fn the_status_row_names_the_approval_over_the_box_and_answer_waiting_behind_it() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = asked("why");
    let question = StartupQuestion::new(
        "refused",
        "Run the whole command again?",
        vec!["Deny".to_owned(), "Allow once".to_owned()],
    );
    let mut view = floating(&blocks, &status, &open);
    view.startup = Some(&question);
    view.startup_pick = Some(0);
    view.approving = true;

    let drawn = drawn_at(&view, 80, 24);
    let row = drawn.lines().last().unwrap_or_default();

    assert!(row.contains("Choose"), "{row}");
    assert!(row.ends_with("Esc Decline"), "{row}");
    assert!(!row.contains("Close"), "{row}");
}

/// The row names the key that closes the box from the keymap, so a key a person
/// moved is the one it teaches, and a box nothing can close teaches none.
#[test]
fn the_status_row_names_the_key_that_closes_the_box() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = asked("why");
    let last = |keys: &Keymap| {
        let view = View {
            keys,
            ..floating(&blocks, &status, &open)
        };
        drawn_at(&view, 80, 24)
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned()
    };

    let usual = last(Keymap::standard());
    assert!(usual.ends_with("Esc Close"), "{usual}");

    let moved = keymap_with(&[
        (KeyAction::AsideCancel, &[]),
        (KeyAction::AsideClose, &["q"]),
    ]);
    let row = last(&moved);
    assert!(row.ends_with("q Close"), "{row}");

    let none = keymap_with(&[(KeyAction::AsideCancel, &[]), (KeyAction::AsideClose, &[])]);
    let row = last(&none);
    assert!(!row.contains("Close"), "no key, nothing taught: {row}");
    assert!(!row.contains("Newline"), "and not the field's: {row}");
}

/// The frame an app is in carries its box, so what is drawn is the app's own.
#[test]
fn the_view_of_an_app_carries_the_box_it_has_open() {
    let mut app = crate::app::App::new(
        "claude-sonnet-5".to_owned(),
        crate::history::History::at(None),
    );
    assert!(View::from(&app).aside.is_none());
    app.float("btw");
    assert_eq!(
        View::from(&app).aside.map(|open| open.question.as_str()),
        Some("btw")
    );
}

/// A view with a command's page open over it.
fn reading<'a>(blocks: &'a [Block], status: &'a Status, open: &'a Pager) -> View<'a> {
    View {
        page: Some(open),
        ..queued_view(blocks, status, &[])
    }
}

/// What `/inspect` hands the page: a row per message, and the stored records of
/// each behind it.
fn inspected() -> Pager {
    let rows = vec![
        PageRow::new(["msg_1", "user", "~12", "user.message", "-"])
            .with_detail("seq 2 user.message\n{\"seq\":2,\"type\":\"user.message\"}"),
        PageRow::new(["msg_2", "assistant", "~1.2k", "model.response", "3 · cargo test"])
            .with_detail(
                "seq 6 model.response\n{\"seq\":6,\"type\":\"model.response\",\"text\":\"Running the tests\"}",
            ),
        PageRow::new(["msg_3", "user", "~8", "user.message", "-"]),
    ];
    Pager::new(
        Page::table(
            "Session · 3 messages",
            ["Message", "Role", "Tokens", "Record", "Commands"],
            rows,
        ),
        24,
    )
}

/// Open the row the cursor of `open` is on.
fn open_row(open: &mut Pager) {
    let enter = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    let crate::pager::Control::Open(row, detail) = open.key(Keymap::standard(), enter) else {
        panic!("the row has nothing to open");
    };
    open.read(row, &detail.text());
}

/// A page is the whole band between the title and the status row: the table is
/// in the picker's frame with its headings above the rows, the chosen row marked
/// the way the picker marks one, and the conversation's own rows are under it.
#[test]
fn a_table_page_fills_the_band_between_the_title_and_the_status_row() {
    let open = inspected();
    let blocks = vec![turn("/inspect")];
    let status = Status::Idle;
    let view = reading(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// An opened row shows what is behind it, and the heading says which row.
#[test]
fn an_opened_row_shows_its_detail_under_the_row_it_belongs_to() {
    let mut open = inspected();
    let blocks = vec![turn("/inspect")];
    let status = Status::Idle;
    drawn_at(&reading(&blocks, &status, &open), 80, 24);
    open.key(
        Keymap::standard(),
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ),
    );
    open_row(&mut open);
    insta::assert_snapshot!(drawn_at(&reading(&blocks, &status, &open), 80, 24));
}

/// At sixty columns the commands column gives way first, because the rest of the
/// row is what a message is recognised by.
#[test]
fn a_table_page_reads_at_sixty_columns() {
    let open = inspected();
    let blocks = vec![turn("/inspect")];
    let status = Status::Idle;
    let view = reading(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 60, 24));
}

/// Text is wrapped to the page and not cut, and a prompt longer than the page
/// says which of its lines are in view.
#[test]
fn a_text_page_wraps_to_the_width_and_says_where_it_is() {
    let text = (1..=30)
        .map(|at| format!("Line {at} of a prompt that is long enough to wrap around the edge of a narrow page."))
        .collect::<Vec<_>>()
        .join("\n");
    let open = Pager::new(Page::text("System prompt", text), 16);
    let blocks = vec![turn("/long-page")];
    let status = Status::Idle;
    let view = reading(&blocks, &status, &open);
    insta::assert_snapshot!(drawn_at(&view, 60, 16));
}

/// The page covers the field and the conversation, and leaves the title row and
/// the status row, which say where the surface is and what the keys do.
#[test]
fn a_page_leaves_the_title_and_the_status_row_and_covers_the_rest() {
    let open = inspected();
    let blocks = vec![turn("/inspect"), turn("a line of the conversation")];
    let status = Status::Idle;
    let covered = drawn_at(&reading(&blocks, &status, &open), 80, 24);
    let plain = drawn_at(&view(&blocks, &status), 80, 24);
    assert!(plain.contains("a line of the conversation"));
    assert!(plain.contains("run the tests"), "the field holds a line");
    assert!(!covered.contains("a line of the conversation"), "{covered}");
    assert!(!covered.contains("run the tests"), "{covered}");
    let rows = |drawn: &str| drawn.lines().map(str::to_owned).collect::<Vec<_>>();
    let (covered, plain) = (rows(&covered), rows(&plain));
    assert_eq!(covered[0], plain[0], "the title row is the surface's own");
    assert!(covered[1].starts_with(" ╭"), "{}", covered[1]);
    assert!(covered[22].starts_with(" ╰"), "{}", covered[22]);
    assert!(covered[23].contains("Esc Close"), "{}", covered[23]);
}

/// The row teaches the keys of what has the keyboard: a table's rows are moved
/// through and opened, text is scrolled, and an opened detail is left with `Esc`
/// as a way back rather than a way out.
#[test]
fn a_page_teaches_the_keys_it_answers_to() {
    let blocks = vec![turn("/inspect")];
    let status = Status::Idle;
    let status_row = |open: &Pager| {
        let drawn = drawn_at(&reading(&blocks, &status, open), 100, 14);
        drawn.lines().last().unwrap_or_default().to_owned()
    };
    let mut open = inspected();
    let row = status_row(&open);
    for key in ["↑↓ Move", "Enter Open", "Esc Close"] {
        assert!(row.contains(key), "{key:?} is off the row: {row}");
    }
    assert!(
        !row.contains("Newline"),
        "the field's keys step back: {row}"
    );

    open_row(&mut open);
    let row = status_row(&open);
    for key in ["↑↓ Scroll", "PgUp/PgDn Page", "Esc Back"] {
        assert!(row.contains(key), "{key:?} is off the row: {row}");
    }

    let text = Pager::new(Page::text("System prompt", "one"), 24);
    let row = status_row(&text);
    for key in ["↑↓ Scroll", "Esc Close"] {
        assert!(row.contains(key), "{key:?} is off the row: {row}");
    }
}

/// The view is the app's own page, so a frame cannot show a page the app has
/// already closed.
#[test]
fn the_view_of_an_app_holds_the_page_the_app_has_open() {
    let mut app = crate::app::App::new(
        "claude-sonnet-5".to_owned(),
        crate::history::History::at(None),
    );
    assert!(View::from(&app).page.is_none());
    let (heard, closed) = tokio::sync::mpsc::unbounded_channel();
    app.show_modal(crate::app::modal::Shown::Page {
        id: crate::app::modal::PageId::next(),
        pager: Box::new(inspected()),
        heard,
    });
    assert!(View::from(&app).page.is_some());
    drop(closed);
    assert!(app.close_abandoned());
    assert!(View::from(&app).page.is_none());
}

/// A turn is one object down one column: the user's `◆`, the reply's wedge
/// while it is being written, and the dot it settles into are all the cell
/// after the turn's own leading cell.
#[test]
fn a_reply_is_marked_in_the_column_the_turn_is_marked_in() {
    let blocks = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: "looking".to_owned(),
            running: true,
            thought: None,
            thinking: false,
        },
    ];
    let status = Status::Working;
    let frame = probe_at(&view(&blocks, &status), 80, 16);
    let column = |mark: char| {
        (0..16)
            .find_map(|y| frame.row(y).find(mark).map(|x| (x, y)))
            .unwrap_or_else(|| panic!("{mark:?} is drawn"))
    };
    let (band, _) = column('◆');
    let (wedge, _) = column('◜');
    assert_eq!(wedge, band, "the reply starts where the turn's mark is");

    let done = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: "looking".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
    ];
    // Cut from the same block as the turn's `◆` and at the same size, so the
    // gutter weighs the same whether the turn is turning or over.
    assert_eq!(
        Line::from("◆").width(),
        Line::from(FINISHED.to_string()).width(),
        "the disc and the diamond measure the same"
    );
    let frame = probe_at(&view(&done, &Status::Idle), 80, 16);
    let (settled, line) = (0..16)
        .find_map(|y| frame.row(y).find(FINISHED).map(|x| (x, y)))
        .expect("a finished reply closes with a dot");
    assert_eq!(settled, band, "the dot takes the same column");
    assert!(
        frame.row(line).contains("looking"),
        "the mark shares the reply's first line: {}",
        frame.row(line)
    );
    // The disc is the spinner's resting state, so it is the spinner's own
    // ink: the accent the wedge turns in, and the one `$` is drawn with.
    assert_eq!(frame.hue(settled, line), hue(Role::Accent));
}

/// A failure is the command line's shape, not a second vocabulary: the `▲`
/// and `Error:` say what went wrong in the alert tone, and `Hint:` says what
/// to do about it in the dim one, so the fix steps back behind the problem.
#[test]
fn a_failure_reads_as_an_error_and_a_hint() {
    // `▲` is one cell in the default width mode; its East Asian Ambiguous
    // width can take two on terminals that widen ambiguous characters.
    assert_eq!(Line::from("▲").width(), 1);
    let blocks = vec![
        turn("/nonesuch"),
        Block::Failure {
            problem: "there is no /nonesuch".to_owned(),
            hint: "/help lists what this build has".to_owned(),
        },
    ];
    let frame = probe_at(&view(&blocks, &Status::Idle), 80, 16);
    let fault = (0..16)
        .find(|y| frame.row(*y).contains('▲'))
        .expect("the failure is marked");
    let error = (0..16)
        .find(|y| frame.row(*y).contains("Error:"))
        .expect("the problem is said");
    let hint = (0..16)
        .find(|y| frame.row(*y).contains("Hint:"))
        .expect("the next step is offered");
    assert_eq!(fault, error, "the mark is on the problem's line");
    assert_eq!(
        frame.row(error).trim_end(),
        " ▲ Error: there is no /nonesuch",
        "the words are the command line's: {}",
        frame.row(error)
    );
    assert_eq!(
        frame.row(hint).trim_end(),
        " ✦ Hint: /help lists what this build has",
        "the hint hangs under the problem, in the body's column: {}",
        frame.row(hint)
    );
    assert_eq!(frame.hue(MARK - 2, error), hue(Role::Alert), "the `▲`");
    assert_eq!(frame.hue(0, error), hue(Role::Prose), "the margin is bare");
    let body = frame.row(error).find("Error:").expect("the word is there");
    assert_eq!(frame.hue(body, error), hue(Role::Alert));
    assert_eq!(frame.hue(body, hint), hue(Role::Dim));
}

/// The mark names the kind of note and the tone says how much it matters, so a
/// reader never has to infer either from the words: a remark is dim, a question
/// the surface is waiting on takes the accent, and a warning is amber. Amber is
/// spent on nothing else — information the surface carried on past is not news.
#[test]
fn a_note_says_its_kind_by_its_mark_and_its_tone() {
    let blocks = vec![
        Block::Note {
            kind: NoteKind::Feedback,
            text: "started session 01JQ".to_owned(),
        },
        Block::Note {
            kind: NoteKind::Question,
            text: "which model?".to_owned(),
        },
        Block::Warning {
            message: "the log has a gap".to_owned(),
            hint: "check the session log and retry".to_owned(),
        },
        Block::Note {
            kind: NoteKind::Wake,
            text: "Servo continued after 1 background job finished".to_owned(),
        },
    ];
    let frame = probe_at(&view(&blocks, &Status::Idle), 80, 20);
    let at = |words: &str| {
        let y = (0..20)
            .find(|y| frame.row(*y).contains(words))
            .unwrap_or_else(|| {
                panic!(
                    "{words:?} is drawn: {}",
                    drawn_at(&view(&blocks, &Status::Idle), 80, 20)
                )
            });
        let mark = frame
            .row(y)
            .chars()
            .nth(MARK - 2)
            .expect("the mark's cell is drawn");
        let body = frame.row(y).find(words).expect("the words are there");
        (mark, y, body)
    };

    let (mark, y, body) = at("started session");
    assert_eq!(mark, HINT, "a feedback message's mark");
    assert_eq!(frame.hue(MARK - 2, y), hue(Role::Dim), "a remark is dim");
    assert_eq!(frame.hue(body, y), hue(Role::Dim));

    let (mark, y, body) = at("which model?");
    assert_eq!(mark, ASKED, "a question's mark");
    assert_eq!(
        frame.hue(MARK - 2, y),
        hue(Role::Accent),
        "a question the surface waits on takes the accent"
    );
    assert_eq!(frame.hue(body, y), hue(Role::Accent));

    let (mark, y, body) = at("the log has a gap");
    assert_eq!(mark, FAULT, "a warning's mark is `▲`");
    assert_eq!(
        frame.hue(MARK - 2, y),
        hue(Role::Warn),
        "a warning is amber"
    );
    assert_eq!(frame.hue(body, y), hue(Role::Warn));

    let (mark, y, body) = at("Servo continued");
    assert_eq!(mark, ACTIVATED, "a wake's mark");
    assert_eq!(
        frame.hue(MARK - 2, y),
        hue(Role::Accent),
        "a wake's mark is primary cyan"
    );
    assert_eq!(frame.hue(body, y), hue(Role::Dim), "a wake's words are dim");
    assert!(
        frame.styles[y * frame.width + body]
            .add_modifier
            .contains(Modifier::ITALIC),
        "a wake's words are italic"
    );
}

#[test]
fn a_wrapped_warning_breaks_between_words_and_keeps_its_icon_and_label_once() {
    let blocks = [Block::Warning {
        message: "the transcript.page_up command was refused".into(),
        hint: "run `servo help` for the available keys".into(),
    }];
    let rows = rows_of(&blocks[0], 32);
    assert_eq!(
        rows,
        [
            " ▲ Warning: the",
            "   transcript.page_up command",
            "   was refused",
            " ✦ Hint: run servo help for the",
            "   available keys",
        ]
    );
    assert_eq!(rows.iter().filter(|row| row.contains(FAULT)).count(), 1);
    assert_eq!(
        rows.iter().filter(|row| row.contains("Warning:")).count(),
        1
    );
    assert_eq!(rows.iter().filter(|row| row.contains(HINT)).count(), 1);
    assert_eq!(rows.iter().filter(|row| row.contains("Hint:")).count(), 1);
}

#[test]
fn wrapped_warning_rows_cover_the_whole_message_in_order() {
    let message = "a warning with a transcript.page_up token that cannot fit on a narrow row";
    let hint = "a hint whose words also wrap cleanly";
    let rows = rows_of(
        &Block::Warning {
            message: message.into(),
            hint: hint.into(),
        },
        18,
    );
    assert!(rows.iter().all(|row| cells(row) <= 18), "{rows:?}");
    let shown: String = rows.iter().flat_map(|row| row.split_whitespace()).collect();
    let expected: String = format!("▲ Warning: {message} ✦ Hint: {hint}")
        .split_whitespace()
        .collect();
    assert_eq!(shown, expected);
}

#[test]
fn the_wrapped_prompt_cursor_follows_the_word_aware_rows() {
    let prompt = "hello world";
    assert_eq!(prompt_lines(prompt, 8), ["hello ", "world"]);
    assert_eq!(prompt_offsets(prompt, 8), [0, 6]);
    assert_eq!(prompt_cursor(prompt, 6, 8), (1, 0));
    assert_eq!(prompt_cursor(prompt, 8, 8), (1, 2));
    assert_eq!(prompt_cursor("hello world\nnext", 17, 8), (2, 4));
}

#[test]
fn wrap_keeps_every_cell_when_words_and_wide_characters_exceed_the_width() {
    for line in ["ab 世界 cd", "averyveryverylongword", " x  y ", "12345678"] {
        for width in [2, 3, 4, 8] {
            let rows = wrap(line, width);
            assert_eq!(rows.concat(), line, "{line:?} at {width}");
            assert!(
                rows.iter().all(|row| cells(row) <= width),
                "{line:?} at {width}: {rows:?}"
            );
            assert_eq!(prompt_lines(line, width), rows);
            let starts = prompt_offsets(line, width);
            let shown: Vec<&str> = starts
                .iter()
                .enumerate()
                .map(|(i, &start)| &line[start..starts.get(i + 1).copied().unwrap_or(line.len())])
                .collect();
            assert_eq!(shown, rows);
        }
    }
}

#[test]
fn a_wrapped_warning_keeps_one_mark_and_has_its_hint_under_it() {
    let message = format!("{}end", "m".repeat(70));
    let hint = format!("{}done", "h".repeat(60));
    let blocks = vec![Block::Warning {
        message: message.clone(),
        hint: hint.clone(),
    }];
    let frame = probe_at(&view(&blocks, &Status::Idle), 40, 24);
    let rows: Vec<&str> = (0..24).map(|y| frame.row(y)).collect();
    let fault_rows: Vec<usize> = (0..24).filter(|y| rows[*y].contains(FAULT)).collect();
    assert_eq!(
        fault_rows.len(),
        1,
        "a wrapped warning has one `▲`: {rows:#?}"
    );
    let warning_rows: Vec<usize> = (0..24).filter(|y| rows[*y].contains("Warning:")).collect();
    assert_eq!(warning_rows, vec![fault_rows[0]]);
    assert!(
        rows[fault_rows[0]].starts_with(" ▲ Warning: "),
        "{}",
        rows[fault_rows[0]]
    );
    let hint_rows: Vec<usize> = (0..24).filter(|y| rows[*y].contains("Hint:")).collect();
    assert_eq!(hint_rows.len(), 1, "the hint has one label: {rows:#?}");
    let hint_y = hint_rows[0];
    assert_eq!(
        rows[hint_y].find(HINT),
        Some(MARK - 2),
        "the hint shares the mark column: {}",
        rows[hint_y]
    );
    assert!(rows[hint_y].starts_with(" ✦ Hint: "), "{}", rows[hint_y]);
    assert_eq!(
        frame.hue(MARK - 2, hint_y),
        hue(Role::Dim),
        "the hint's mark"
    );
    assert_eq!(
        frame.hue(rows[hint_y].find("Hint:").expect("the label"), hint_y),
        hue(Role::Dim),
        "the hint is dim"
    );

    let message_end = hint_y;
    let shown_message: String = rows[fault_rows[0]..message_end]
        .iter()
        .map(|row| {
            let row = row.trim();
            row.split_once(": ").map_or(row, |(_, body)| body)
        })
        .collect();
    assert_eq!(shown_message, message, "the wrapped message is complete");
    for row in &rows[fault_rows[0] + 1..message_end] {
        assert!(
            row.starts_with(&" ".repeat(MARK)),
            "a continuation hangs in the body column: {row:?}"
        );
        assert!(!row.contains(FAULT), "one mark only: {row}");
        assert!(!row.contains("Warning:"), "one label only: {row}");
    }

    let hint_end = (hint_y + 1..24)
        .find(|y| rows[*y].trim().is_empty())
        .unwrap_or(24);
    let shown_hint: String = rows[hint_y..hint_end]
        .iter()
        .map(|row| {
            let row = row.trim();
            row.split_once(": ").map_or(row, |(_, body)| body)
        })
        .collect();
    assert_eq!(shown_hint, hint, "the wrapped hint is complete");
    for row in &rows[hint_y + 1..hint_end] {
        assert!(
            row.starts_with(&" ".repeat(MARK)),
            "a hint continuation hangs in the body column: {row:?}"
        );
        assert!(!row.contains(HINT), "one hint mark only: {row}");
        assert!(!row.contains("Hint:"), "one hint label only: {row}");
    }

    let drawn = drawn_at(&view(&blocks, &Status::Idle), 40, 24);
    assert_eq!(
        drawn.chars().filter(|c| *c == FAULT).count(),
        1,
        "the warning's `▲` is drawn once: {drawn}"
    );
    assert_eq!(
        drawn.chars().filter(|c| *c == HINT).count(),
        1,
        "the hint's `✦` is drawn once: {drawn}"
    );
    assert_eq!(
        drawn.matches("Hint:").count(),
        1,
        "the hint is labelled once: {drawn}"
    );
}

#[test]
fn a_wrapped_compaction_note_has_one_mark_in_the_dim_tone() {
    let text = format!("{}end", "c".repeat(60));
    let blocks = vec![Block::Note {
        kind: NoteKind::Compaction,
        text: text.clone(),
    }];
    let frame = probe_at(&view(&blocks, &Status::Idle), 30, 20);
    let rows: Vec<&str> = (0..20).map(|y| frame.row(y)).collect();
    let marked: Vec<usize> = (0..20).filter(|y| rows[*y].contains(COMPACTED)).collect();
    assert_eq!(
        marked.len(),
        1,
        "wrapped compaction keeps one `▰`: {rows:#?}"
    );
    assert!(
        rows[marked[0]].starts_with(" ▰ "),
        "the mark leads the note: {}",
        rows[marked[0]]
    );
    assert_eq!(
        frame.hue(MARK - 2, marked[0]),
        hue(Role::Dim),
        "the compaction mark is dim"
    );
    assert!(!rows.iter().any(|row| row.contains("Warning:")));
    assert!(!rows.iter().any(|row| row.contains("Hint:")));
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 20);
    assert_eq!(
        drawn.chars().filter(|c| *c == COMPACTED).count(),
        1,
        "one mark: {drawn}"
    );
    let end = (marked[0]..20)
        .find(|y| rows[*y].trim().is_empty())
        .unwrap_or(20);
    let shown: String = rows[marked[0]..end]
        .iter()
        .map(|row| {
            let row = row.trim();
            row.strip_prefix("▰ ").unwrap_or(row)
        })
        .collect();
    assert_eq!(shown, text, "complete text: {drawn}");
}

/// A row cannot be recoloured after it is written, so the failure is decided
/// on the turn's own state: the band the line was submitted from turns red in
/// the same call that prints the failure, and a turn that ran keeps its green.
#[test]
fn a_line_that_did_not_run_takes_the_alert_tone_on_its_mark() {
    let frame = probe_at(&view(&[turn("run the tests")], &Status::Idle), 80, 16);
    let (x, y) = (0..16)
        .find_map(|y| frame.row(y).find('◆').map(|x| (x, y)))
        .expect("the turn is drawn");
    assert_eq!(frame.hue(x, y), hue(Role::User), "a turn that ran");

    let failed = vec![Block::User {
        text: "run the tests".to_owned(),
        ran: false,
        files: Vec::new(),
        attachments: Vec::new(),
        marks: Vec::new(),
        agents: Vec::new(),
    }];
    let frame = probe_at(&view(&failed, &Status::Idle), 80, 16);
    let (x, y) = (0..16)
        .find_map(|y| frame.row(y).find('◆').map(|x| (x, y)))
        .expect("the turn is drawn");
    assert_eq!(frame.hue(x, y), hue(Role::Alert), "a line that did not run");
    assert_eq!(
        frame.row(y).trim_end(),
        " ◆ run the tests",
        "the band itself is where it was: {}",
        frame.row(y)
    );
}

/// The marks that are the surface's own chrome are one tone: the `$`'s, the
/// branch glyph's, and the ring the spinner rests as. The title row is
/// otherwise metadata, so the glyph is the only saturated cell in it.
#[test]
fn the_chrome_marks_are_one_tone() {
    let frame = probe_at(&view(&[], &Status::Idle), 80, 24);
    let row = frame.row(0);
    let branch = row.find(BRANCH).expect("the branch is named");
    assert_eq!(frame.hue(branch, 0), hue(Role::Accent));
    let name = row.find("agents/tui-visual-design").expect("the branch");
    assert_eq!(
        frame.hue(name, 0),
        hue(Role::Dim),
        "the name stays metadata"
    );
    let cwd = row.find("~/src/servo").expect("where the session runs");
    assert_eq!(frame.hue(cwd, 0), hue(Role::Dim));

    let blocks = vec![turn("run the tests"), Block::Tool(finished("ok\n"))];
    let frame = probe_at(&view(&blocks, &Status::Idle), 80, 24);
    let (x, y) = (0..24)
        .find_map(|y| frame.row(y).find(CALL).map(|x| (x, y)))
        .expect("the command is drawn");
    assert_eq!(frame.hue(x, y), hue(Role::Accent), "the `$` and the branch");
}

/// A turn that said nothing draws nothing: no lone ring floating on a blank row
/// and no second blank row where its neighbours asked for one. A turn that only
/// ran commands keeps the commands.
#[test]
fn a_reply_with_no_words_draws_no_mark() {
    let status = Status::Idle;
    // A tool-only turn: the reply block is there and empty, so the command is
    // the next thing the reader sees and the gap between them is one row.
    let blocks = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: String::new(),
            running: false,
            thought: None,
            thinking: false,
        },
        Block::Tool(finished("ok\n")),
    ];
    let frame = probe_at(&view(&blocks, &status), 80, 16);
    assert_eq!(
        (0..16).filter(|y| frame.row(*y).contains(FINISHED)).count(),
        0,
        "a reply with no words has no mark"
    );
    let band = (0..16)
        .find(|y| frame.row(*y).contains('◆'))
        .expect("the turn is drawn");
    let command = (0..16)
        .find(|y| frame.row(*y).contains('$'))
        .expect("the command is drawn");
    assert_eq!(
        command,
        band + 2,
        "one blank row separates the turn from the command: {}",
        drawn_at(&view(&blocks, &status), 80, 16)
    );

    // A turn with words keeps its mark, and an empty reply after it adds
    // neither a mark nor a row.
    let mixed = vec![
        Block::Reply {
            reasoning: String::new(),
            text: "the retry budget was never reset".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        Block::Reply {
            reasoning: String::new(),
            text: "  \n".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
    ];
    let frame = probe_at(&view(&mixed, &status), 80, 16);
    let marked: Vec<usize> = (0..16)
        .filter(|y| frame.row(*y).contains(FINISHED))
        .collect();
    assert_eq!(
        marked.len(),
        1,
        "only the reply with words is marked: {}",
        drawn_at(&view(&mixed, &status), 80, 16)
    );
    assert!(frame.row(marked[0]).contains("retry budget"));

    // The wait is still worth saying: the aside is the turn's own report, and it
    // is drawn whether or not any words followed it.
    let waited = vec![Block::Reply {
        reasoning: String::new(),
        text: String::new(),
        running: false,
        thought: Some(Duration::from_millis(1_500)),
        thinking: false,
    }];
    let drawn = drawn_at(&view(&waited, &status), 80, 16);
    assert!(drawn.contains("Thought for 1.5s"), "{drawn}");
    assert!(!drawn.contains(FINISHED), "{drawn}");
}

/// A thinking model used to look like a surface that had stopped: the thought
/// is drawn under the row that reports it, and it goes when the turn does. The
/// row says what is happening for as long as it is happening — a `Thought for`
/// above a thought still being written reported a finished turn over its own
/// unfinished work.
#[test]
fn a_thought_is_drawn_while_the_model_is_having_it() {
    let mut blocks = vec![Block::Reply {
        reasoning: "The suite is slow, so run it quiet.".to_owned(),
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(1_200)),
        thinking: true,
    }];
    let thinking = Status::Thinking;
    let drawn = drawn_at(&view(&blocks, &thinking), 60, 14);
    assert!(drawn.contains("Thinking"), "{drawn}");
    assert!(drawn.contains("1.2s"), "the clock has moved: {drawn}");
    assert!(
        !drawn.contains("Thought for"),
        "the turn has not finished thinking: {drawn}"
    );
    assert!(
        drawn.contains("The suite is slow, so run it quiet."),
        "{drawn}"
    );
    // A settled turn keeps what it said. The reasoning is the turn's own
    // working, and working that has stopped is not part of the record.
    let Block::Reply { running, .. } = &mut blocks[0] else {
        panic!("a reply");
    };
    *running = false;
    let idle = Status::Idle;
    let drawn = drawn_at(&view(&blocks, &idle), 60, 14);
    assert!(drawn.contains("Thought for 1.2s"), "{drawn}");
    assert!(!drawn.contains("Thinking"), "{drawn}");
    assert!(!drawn.contains("The suite is slow"), "{drawn}");
}

/// A thought is a block, so it is drawn with a mark like one: `◌` in the column
/// the turn's `◆` and the reply's disc sit in, dimmed because the row is the
/// model's aside over its own words. It is never a turning row — the wedge is
/// the answer's — so nothing replaces it and the spinner never lands here.
#[test]
fn a_thought_is_drawn_with_a_mark_of_its_own() {
    let blocks = vec![Block::Reply {
        reasoning: "The suite is slow.".to_owned(),
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(1_200)),
        thinking: true,
    }];
    let blocks = [blocks];
    let mut rendered = Rendered::default();
    let rows = rendered.lines(&blocks[0], 40, 0, ink(), level(), 8, None);
    let all: Vec<&Line<'_>> = rows.iter().flat_map(|block| block.iter()).collect();
    let head = all
        .iter()
        .position(|row| row.to_string().contains("Thinking"))
        .expect("the thought is drawn");
    assert_eq!(all[head].spans[1].content, "◌");
    assert_eq!(all[head].spans[1].style, ink().dim);
    assert_eq!(
        all[head].spans[2].content, " ",
        "the words keep the body column"
    );
    // The reasoning rows start in the body's column, under the words rather than
    // under the mark: one mark heads the block and the aside hangs from it.
    let reason = all
        .iter()
        .position(|row| row.to_string().contains("The suite is slow."))
        .expect("the reasoning is drawn");
    assert_eq!(all[reason].to_string().trim_start(), "The suite is slow.");
}

/// The thought is over the moment the answer starts, so the row stops saying it
/// is happening: what is left is the window it took, and no clock ticking over
/// an answer the model has already begun.
#[test]
fn a_thought_the_answer_followed_reports_its_window_and_stops_ticking() {
    let blocks = vec![Block::Reply {
        reasoning: "The suite is slow, so run it quiet.".to_owned(),
        text: "Running it quiet now.".to_owned(),
        running: true,
        thought: Some(Duration::from_millis(1_200)),
        thinking: false,
    }];
    let working = Status::Working;
    let drawn = drawn_at(&view(&blocks, &working), 60, 14);
    assert!(drawn.contains("Thought for 1.2s"), "{drawn}");
    assert!(
        !drawn.contains("Thinking"),
        "the model is answering, not thinking: {drawn}"
    );
    assert_eq!(
        drawn.matches("1.2s").count(),
        1,
        "one clock, on the row that measured the thought: {drawn}"
    );
    assert!(
        !drawn.contains("The suite is slow, so run it quiet."),
        "a finished thought folds away at once: {drawn}"
    );
    assert!(drawn.contains("Running it quiet now."), "{drawn}");
}

/// The finished thought says how long it took.
#[test]
fn a_finished_thought_reports_its_duration() {
    let blocks = vec![Block::Reply {
        reasoning: "The suite is slow.".to_owned(),
        text: "Running it quiet now.".to_owned(),
        running: false,
        thought: Some(Duration::from_millis(1_200)),
        thinking: false,
    }];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 70, 12);
    assert!(drawn.contains("Thought for 1.2s"), "{drawn}");
}

/// A finished thought is one heading until the reader asks for it; opening
/// the reply brings the whole reasoning back, not a live-clamped tail.
#[test]
fn an_expanded_reply_brings_back_the_whole_finished_thought() {
    let reasoning: String = (1..=20).map(|line| format!("step {line:02}\n")).collect();
    let block = Block::Reply {
        reasoning,
        text: String::new(),
        running: false,
        thought: Some(Duration::from_millis(1_200)),
        thinking: false,
    };
    let folded = |expanded| {
        let mut lines = Vec::new();
        block_lines(
            &mut lines,
            &block,
            60,
            ink(),
            level(),
            THOUGHT_ROWS,
            expanded,
        );
        lines.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let shut = folded(false);
    assert_eq!(shut.len(), 1, "only the heading is left: {shut:?}");
    assert!(shut[0].contains("Thought for 1.2s"), "{shut:?}");
    let open = folded(true);
    assert!(open.iter().any(|row| row.contains("step 01")), "{open:?}");
    assert!(open.iter().any(|row| row.contains("step 20")), "{open:?}");
    assert!(
        open.iter().all(|row| !row.contains('…')),
        "the full thought has nothing omitted: {open:?}"
    );
}

/// A thought streaming into a running reply is drawn no taller than the live
/// cap, and the omission row is inside that count, so a fast model cannot
/// push the reply it is working on off the transcript.
#[test]
fn a_live_thought_never_draws_past_the_live_cap() {
    let reasoning: String = (1..=100).map(|line| format!("step {line:03}\n")).collect();
    let block = Block::Reply {
        reasoning,
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(1_200)),
        thinking: true,
    };
    let mut lines = Vec::new();
    block_lines(&mut lines, &block, 60, ink(), level(), THOUGHT_ROWS, false);
    assert_eq!(
        lines.len(),
        THOUGHT_ROWS + 1,
        "the heading plus a body the live cap bounds: {lines:?}"
    );
    assert_eq!(lines[1].to_string().trim(), "…", "the cut says so");
    assert!(
        lines
            .iter()
            .any(|line| line.to_string().contains("step 100")),
        "the newest row is kept"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.to_string().contains("step 001")),
        "the oldest rows are dropped: {lines:?}"
    );
}

/// A turn thinks again after it has answered, and the second thought is made of
/// the same event the first one was. A row that only says `Thinking…` while the
/// reply is silent reports the first thought's number over the second one as it
/// streams, so the row above the reasoning has to be the one that says the model
/// is thinking, whatever it has already said.
#[test]
fn a_second_thought_after_the_answer_is_still_thinking() {
    let blocks = vec![Block::Reply {
        reasoning: "The suite is slow. Hm, quiet hides the failures.".to_owned(),
        text: "Running it quiet now.".to_owned(),
        running: true,
        thought: Some(Duration::from_millis(900)),
        thinking: true,
    }];
    let working = Status::Working;
    let drawn = drawn_at(&view(&blocks, &working), 60, 14);
    assert!(drawn.contains("Thinking"), "{drawn}");
    assert!(
        !drawn.contains("Thought for"),
        "the model is thinking again, so the window is open: {drawn}"
    );
    assert!(drawn.contains("Running it quiet now."), "{drawn}");
}

/// A thought is markdown, laid out with the reply's structure, but it keeps
/// the thought's `DIM` italic instead of taking the reply's role colours or
/// its syntax highlighting.
#[test]
fn a_thought_is_markdown_without_the_reply_palette() {
    let reasoning = "# Plan\n\n- **run** `cargo test`\n\n```rust\nlet x = 1;\n```\n";
    let (lines, _) = thought_rows(reasoning, 60, ink(), None);
    let drawn = lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        drawn.contains("Plan") && !drawn.contains("# Plan"),
        "{drawn}"
    );
    assert!(drawn.contains("• run cargo test"), "{drawn}");
    assert!(!drawn.contains("**run**"), "{drawn}");
    assert!(!drawn.contains("`cargo test`"), "{drawn}");
    assert!(
        drawn.contains('╭') && drawn.contains("let x = 1;"),
        "a fenced block keeps its outline: {drawn}"
    );
    let dim = ink().dim.fg.expect("the thought's tone is a colour");
    for span in lines.iter().flat_map(|line| &line.spans) {
        if span.content.trim().is_empty() {
            continue;
        }
        assert_eq!(
            span.style.fg,
            Some(dim),
            "markdown keeps its shapes but not a reply hue: {span:?}"
        );
        assert!(span.style.bg.is_none(), "{span:?}");
    }
    let style_of = |needle: &str| {
        lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains(needle))
            .unwrap_or_else(|| panic!("no span containing {needle:?}"))
            .style
    };
    assert!(style_of("Plan").add_modifier.contains(Modifier::BOLD));
    assert!(style_of("run").add_modifier.contains(Modifier::BOLD));
    assert!(style_of("Plan").add_modifier.contains(Modifier::ITALIC));
}

/// A thought runs long, and this block is built again on every frame of it: the
/// newest rows are the ones that are moving, and a thought that starts mid
/// sentence without saying so reads as the model losing its place.
#[test]
fn a_thought_too_long_for_the_transcript_keeps_its_newest_rows() {
    let reasoning: String = (1..=20).map(|line| format!("- step {line:02}\n")).collect();
    let blocks = vec![Block::Reply {
        reasoning,
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(4_000)),
        thinking: true,
    }];
    let thinking = Status::Thinking;
    let drawn = drawn_at(&view(&blocks, &thinking), 60, 24);
    assert!(drawn.contains("step 20"), "{drawn}");
    assert!(drawn.contains('…'), "the cut says so: {drawn}");
    assert!(!drawn.contains("step 01"), "{drawn}");
}

/// A thought that runs to thousands of rows stays clamped to the live cap,
/// keeping the newest markdown rows and marking the cut rather than parsing
/// its way past what the transcript can show.
#[test]
fn a_thought_that_runs_to_thousands_of_rows_keeps_its_newest_rows() {
    let reasoning: String = (1..=5_000)
        .map(|line| format!("- step {line:04}\n"))
        .collect();
    let blocks = vec![Block::Reply {
        reasoning,
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(4_000)),
        thinking: true,
    }];
    let thinking = Status::Thinking;
    let drawn = drawn_at(&view(&blocks, &thinking), 60, 40);
    let rows: Vec<&str> = drawn
        .lines()
        .filter_map(|row| {
            let row = row.trim_start();
            (row.starts_with("• step") || row.starts_with('…')).then_some(row)
        })
        .collect();
    assert_eq!(rows.len(), 20, "the live cap bounds the block: {rows:?}");
    assert!(rows[0].contains('…'), "the cut says so: {rows:?}");
    assert!(
        rows[1..].iter().any(|row| row.contains("step 5000")),
        "{rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("step 0001")),
        "the oldest rows are dropped: {rows:?}"
    );
}

/// A long thought is laid out from a bounded tail, and that tail can begin
/// inside a fenced block. The fence it was cut inside is put back in front of
/// the window, so the rows that are still arriving stay code instead of
/// turning into prose because their opener is above the cut.
#[test]
fn a_long_fenced_thought_keeps_the_fence_it_was_cut_inside() {
    let mut reasoning = String::from("```rust\n");
    for line in 0..1_000 {
        reasoning.push_str(&format!("let value_{line} = {line};\n"));
    }
    let blocks = vec![Block::Reply {
        reasoning,
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(4_000)),
        thinking: true,
    }];
    let drawn = drawn_at(&view(&blocks, &Status::Thinking), 80, 30);
    let rows: Vec<&str> = drawn.lines().filter(|row| row.contains("value_")).collect();
    assert!(!rows.is_empty(), "the newest code is drawn: {drawn}");
    assert!(
        rows.iter().all(|row| row.contains('│')),
        "the tail is still a code block: {rows:?}"
    );
}

/// The live thought's source is a window, not the whole thought: appending
/// thousands of rows leaves a bounded tail that still ends where the thought
/// does, and a thought that is replaced rather than extended starts over.
#[test]
fn a_thought_stream_keeps_a_bounded_window_of_the_newest_reasoning() {
    let mut stream = ThoughtStream::default();
    let mut reasoning = String::new();
    for line in 0..2_000 {
        reasoning.push_str(&format!("- step {line:04}\n"));
        stream.update(&reasoning, 80, ink());
    }
    assert!(
        stream.window.len() <= THOUGHT_SOURCE * 2,
        "the window is bounded: {}",
        stream.window.len()
    );
    assert!(stream.window.contains("step 1999"), "{}", stream.window);
    assert!(stream.hidden);
    assert_eq!(stream.seen, reasoning.len());
    stream.update("a shorter thought", 80, ink());
    assert_eq!(stream.window, "a shorter thought");
    assert!(!stream.hidden, "a replaced thought starts its window over");
}

/// A wrapped thought has many more rows than source lines, so dropping a
/// prefix must account for rendered rows, not newlines. The rows that leave
/// the window stay counted while the tail keeps growing.
#[test]
fn a_wrapped_thought_tail_keeps_every_dropped_row_counted() {
    let mut stream = ThoughtStream::default();
    let mut reasoning = "x".repeat(THOUGHT_SOURCE * 6);
    let (_, first) = thought_rows_stream(&reasoning, 20, ink(), Some(20), &mut stream);
    reasoning.push_str(&"y".repeat(THOUGHT_SOURCE + 512));
    let (_, second) = thought_rows_stream(&reasoning, 20, ink(), Some(20), &mut stream);
    assert!(stream.dropped_rows > 0, "rows left the bounded window");
    assert!(
        second > first,
        "the new wrapped rows are counted beyond the old tail: {first} -> {second}"
    );
}

/// A reply keeps its block through a retry but loses its reasoning. The next
/// thought must start a new window rather than append to the one the failed
/// attempt left, even when it grows past the old thought's length.
#[test]
fn a_reused_reply_starts_its_thought_window_over() {
    let old: String = (0..1_000)
        .map(|line| format!("- old sentinel {line:04}\n"))
        .collect();
    let new: String = (0..1_000)
        .map(|line| format!("- new step {line:04}\n"))
        .collect();
    let reply = |reasoning: &str| Block::Reply {
        reasoning: reasoning.to_owned(),
        text: String::new(),
        running: true,
        thought: Some(Duration::from_millis(1_000)),
        thinking: true,
    };
    let showing = Showing {
        width: 80,
        ink: ink(),
        commands: level(),
        live: 20,
        expanded: false,
        suppress_thought: false,
        hide_timers: false,
        thinking: ThinkingVerbosity::Block,
    };
    let mut stream = ThoughtStream::default();
    let mut rows = Vec::new();
    block_lines_stream(
        &mut rows,
        &reply(&old),
        showing,
        &mut stream,
        &mut MarkdownCache::default(),
    );
    rows.clear();
    block_lines_stream(
        &mut rows,
        &reply(""),
        showing,
        &mut stream,
        &mut MarkdownCache::default(),
    );
    rows.clear();
    block_lines_stream(
        &mut rows,
        &reply(&new),
        showing,
        &mut stream,
        &mut MarkdownCache::default(),
    );
    assert!(
        stream.window.contains("new step"),
        "the new thought is drawn"
    );
    assert!(
        !stream.window.contains("old sentinel"),
        "the retry did not inherit the old window: {}",
        stream.window.len()
    );
}

/// A cut can land after the fence that held the old code has closed. The
/// stream follows that closing marker, so it does not put a fence back in
/// front of prose that was never inside one.
#[test]
fn a_fence_closed_above_the_window_is_not_put_back() {
    let mut reasoning = String::from("```rust\n");
    for line in 0..300 {
        reasoning.push_str(&format!("let value_{line} = {line};\n"));
    }
    reasoning.push_str("```\n");
    for line in 0..1_000 {
        reasoning.push_str(&format!("plain line {line}\n"));
    }
    let mut stream = ThoughtStream::default();
    stream.update(&reasoning, 80, ink());
    assert!(stream.opening.is_none());
    assert!(!stream.source().starts_with("```"));
}

/// The call the model is writing is on the transcript before the executor has
/// it, because that is the wait the surface used to draw as nothing at all.
#[test]
fn a_call_is_drawn_while_it_is_being_written() {
    let blocks = vec![Block::Tool(Tool {
        memories: Vec::new(),
        shell: None,
        state: ToolState::Composing,
        job: None,
        command: "cargo test --quiet".to_owned(),
        description: "run the tests".to_owned(),
        description_placeholder: false,
        exit: None,
        duration_ms: None,
        output: String::new(),
        output_bytes: None,
        output_newlines: 0,
        output_lines: None,
        output_head: String::new(),
        output_path: None,
        output_whole: true,
        binary: false,
        expanded: false,
        call_id: CallId::new("c1"),
        phase: 0,
        started: None,
        person: false,
        questions: 0,
        background_jobs: 0,
        mcp_calls: 0,
        web_pages: 0,
        agents_started: 0,
    })];
    let executing = Status::Executing;
    let drawn = drawn_at(&view(&blocks, &executing), 60, 14);
    assert!(drawn.contains("run the tests"), "{drawn}");
    assert!(drawn.contains("cargo test --quiet"), "{drawn}");
    // Nothing has run, so there is nothing to report about how it went.
    assert!(!drawn.contains("0.0s"), "{drawn}");
    // The mark turns while the model writes the call: the row is on the screen
    // for the whole wait, and a mark standing still through it said nothing was
    // happening in it. The dot it used to take is gone — this is the same mark
    // a call that is out takes, because both are the model at work.
    let row = drawn
        .lines()
        .find(|row| row.contains("run the tests"))
        .expect("the call is on the transcript");
    assert!(row.contains('◜'), "{row}");
    assert!(!row.contains('·'), "no dot on a row that is moving: {row}");
}

/// While the model is still writing a bash call its head is a placeholder,
/// dim and italic, and the model's own sentence replaces it in prose.
#[test]
fn a_streaming_bash_placeholder_is_dim_italic_until_the_description_arrives() {
    let mut tool = finished("");
    tool.state = ToolState::Composing;
    tool.command.clear();
    tool.description = "Writing bash command...".to_owned();
    tool.description_placeholder = true;
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(tool),
        60,
        ink(),
        CommandLevel::Description,
        THOUGHT_ROWS,
        false,
    );
    let placeholder = lines[0]
        .spans
        .iter()
        .find(|span| span.content.contains("Writing bash command..."))
        .expect("the placeholder is on the row");
    assert_eq!(
        placeholder.style,
        ink().dim.add_modifier(Modifier::ITALIC),
        "a placeholder reads as dim italic"
    );

    let mut tool = finished("");
    tool.state = ToolState::Composing;
    tool.description = "Run the tests".to_owned();
    let mut lines = Vec::new();
    block_lines(
        &mut lines,
        &Block::Tool(tool),
        60,
        ink(),
        CommandLevel::Description,
        THOUGHT_ROWS,
        false,
    );
    let said = lines[0]
        .spans
        .iter()
        .find(|span| span.content.contains("Run the tests"))
        .expect("the model's description is on the row");
    assert_eq!(
        said.style,
        ink().prose,
        "the real description is prose, not a placeholder"
    );
}

/// The clock over the transcript is the turn's, at the right end of the row
/// that says what the turn is doing: a wait without a number is the same wait
/// whether it is one second or forty minutes, and the number ends in the column
/// every other clock on the surface ends in.
#[test]
fn the_readout_clocks_the_turn_at_its_right_end() {
    let blocks = vec![turn("run the tests")];
    let thinking = Status::Thinking;
    let mut clocked = view(&blocks, &thinking);
    clocked.turn_ms = Some(65_000);
    let frame = probe_at(&clocked, 80, 24);
    let readout = (1..23)
        .map(|y| frame.row(y))
        .find(|row| row.contains("Thinking"))
        .unwrap_or_else(|| panic!("the readout says what it is doing"));
    assert!(readout.contains("1m 05s"), "{readout}");
    let clock = readout.find("1m 05s").unwrap_or_default();
    let end = cells(&readout[..clock]) + cells("1m 05s");
    assert_eq!(end, 78, "the clock ends the row: {readout}");
    // The row under the prompt names the model and teaches the keys. A clock
    // there said how long the session had been open as much as how long
    // anything was taking, so it is not there.
    let status = frame.row(23);
    assert!(status.contains("Sonnet 5"), "{status}");
    assert!(
        !status.contains("1m 05s"),
        "no clock on the status row: {status}"
    );
    // Nothing is running when the surface is at rest, so a clock would be the
    // time since the last turn rather than this one.
    let idle = Status::Idle;
    let mut clocked = view(&blocks, &idle);
    clocked.turn_ms = None;
    let frame = probe_at(&clocked, 80, 24);
    assert!(!frame.row(23).contains("1m 05s"), "{}", frame.row(23));
}

/// Background jobs keep a count before the turn clock, which always ends the
/// readout, with a spinner of their own that turns with the surface's ticks.
/// With no turn running the pane still shows the count above the field.
#[test]
fn background_jobs_show_before_the_turn_clock_and_while_idle() {
    let blocks = vec![turn("run the tests")];
    let thinking = Status::Thinking;
    let mut running = view(&blocks, &thinking);
    running.turn_ms = Some(65_000);
    running.background_jobs = 2;
    running.ticks = 0;
    running.adornment_ticks = 0;
    let frame = probe_at(&running, 80, 24);
    let readout = (1..23)
        .map(|y| frame.row(y))
        .find(|row| row.contains("Thinking"))
        .unwrap_or_else(|| panic!("the readout says what it is doing"));
    assert!(
        readout.contains("Background Jobs: 2"),
        "the count is on the readout: {readout}"
    );
    let clock = readout.find("1m 05s").expect("the clock is on the row");
    let jobs = readout
        .find("Background Jobs: 2")
        .expect("the count is on the row");
    assert!(jobs < clock, "the count sits before the clock: {readout}");
    assert_eq!(
        cells(readout),
        80,
        "the clock ends the row at the right edge: {readout}"
    );
    let mark = spinner(0);
    assert!(readout.contains(&format!("{mark} Background Jobs: 2")));

    running.adornment_ticks = WEDGE;
    let turned = probe_at(&running, 80, 24);
    let readout = (1..23)
        .map(|y| turned.row(y))
        .find(|row| row.contains("Thinking"))
        .expect("the readout is still drawn");
    let mark = spinner(1);
    assert!(readout.contains(&format!("{mark} Background Jobs: 2")));

    // The job count stays when the clock is shed to fit a narrow screen.
    let narrow = probe_at(&running, 36, 24);
    let readout = (1..23)
        .map(|y| narrow.row(y))
        .find(|row| row.contains("Background Jobs: 2"))
        .expect("the count stays on a narrow row");
    assert!(
        !readout.contains("1m 05s"),
        "the clock is shed first: {readout}"
    );

    let idle = Status::Idle;
    let mut resting = view(&blocks, &idle);
    resting.background_jobs = 3;
    let frame = probe_at(&resting, 80, 24);
    let readout = (1..23)
        .map(|y| frame.row(y))
        .find(|row| row.contains("Background Jobs: 3"))
        .unwrap_or_else(|| panic!("the idle row shows the count"));
    assert!(!readout.contains("Thinking"), "{readout}");
    assert_eq!(cells(readout), 80, "{readout}");
    assert!(readout.contains(&format!("{} Background Jobs: 3", spinner(0))));
}

struct TestAdornment<F> {
    id: &'static str,
    slot: PromptAdornmentSlot,
    order: i32,
    draw: F,
}

impl<F> PromptAdornment for TestAdornment<F>
where
    F: Fn(&PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> + Send + Sync,
{
    fn id(&self) -> &str {
        self.id
    }

    fn slot(&self) -> PromptAdornmentSlot {
        self.slot
    }

    fn order(&self) -> i32 {
        self.order
    }

    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        (self.draw)(env)
    }
}

fn test_adornment<F>(
    id: &'static str,
    slot: PromptAdornmentSlot,
    order: i32,
    draw: F,
) -> Arc<dyn PromptAdornment>
where
    F: Fn(&PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> + Send + Sync + 'static,
{
    Arc::new(TestAdornment {
        id,
        slot,
        order,
        draw,
    })
}

fn text_adornment(
    id: &'static str,
    slot: PromptAdornmentSlot,
    order: i32,
    text: &'static str,
    role: Role,
) -> Arc<dyn PromptAdornment> {
    test_adornment(id, slot, order, move |_| {
        Some(vec![PromptAdornmentSpan::new(text, role)])
    })
}

/// Every prompt slot draws on its own edge and row, with lower orders first
/// and registration order breaking ties. The clock and status stay last.
#[test]
fn prompt_adornments_fill_all_four_slots_in_order() {
    let blocks = vec![turn("run the tests")];
    let thinking = Status::Thinking;
    let mut running = view(&blocks, &thinking);
    running.turn_ms = Some(65_000);
    let list = vec![
        text_adornment("al-b", PromptAdornmentSlot::AboveLeft, 0, "AL-b", Role::Dim),
        text_adornment(
            "al-z",
            PromptAdornmentSlot::AboveLeft,
            -1,
            "AL-z",
            Role::Faint,
        ),
        text_adornment(
            "al-a",
            PromptAdornmentSlot::AboveLeft,
            0,
            "AL-a",
            Role::Accent,
        ),
        text_adornment(
            "ar-b",
            PromptAdornmentSlot::AboveRight,
            0,
            "AR-b",
            Role::Dim,
        ),
        text_adornment(
            "ar-z",
            PromptAdornmentSlot::AboveRight,
            -1,
            "AR-z",
            Role::Faint,
        ),
        text_adornment(
            "ar-a",
            PromptAdornmentSlot::AboveRight,
            0,
            "AR-a",
            Role::Accent,
        ),
        text_adornment("bl-b", PromptAdornmentSlot::BelowLeft, 0, "BL-b", Role::Dim),
        text_adornment(
            "bl-a",
            PromptAdornmentSlot::BelowLeft,
            0,
            "BL-a",
            Role::Accent,
        ),
        text_adornment(
            "br-b",
            PromptAdornmentSlot::BelowRight,
            0,
            "BR-b",
            Role::Dim,
        ),
        text_adornment(
            "br-z",
            PromptAdornmentSlot::BelowRight,
            -1,
            "BR-z",
            Role::Faint,
        ),
    ];
    running.adornments = &list;
    let frame = probe_at(&running, 100, 24);
    let (above_y, above) = (0..23)
        .map(|y| (y, frame.row(y)))
        .find(|(_, row)| row.contains("Thinking"))
        .expect("the activity row is drawn");
    let positions: Vec<usize> = [
        "Thinking", "AL-z", "AL-b", "AL-a", "AR-z", "AR-b", "AR-a", "1m 05s",
    ]
    .into_iter()
    .map(|label| {
        above
            .find(label)
            .unwrap_or_else(|| panic!("{label} is on the activity row: {above}"))
    })
    .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "the activity row is ordered: {above}"
    );
    assert_eq!(
        cells(above),
        100,
        "the clock ends the row at the right edge"
    );
    let style_at = |y: usize, x: usize| frame.styles[y * frame.width + x].fg;
    assert_eq!(
        style_at(above_y, positions[1]),
        palette().style(Role::Faint).fg
    );
    assert_eq!(
        style_at(above_y, positions[3]),
        palette().style(Role::Accent).fg
    );

    let (below_y, below) = (0..23)
        .map(|y| (y, frame.row(y)))
        .find(|(_, row)| row.contains("BL-a"))
        .expect("the below row is drawn");
    assert_eq!(below_y, 22, "the below row sits between prompt and status");
    for label in ["AL-z", "AR-z", "Thinking"] {
        assert!(!below.contains(label), "{label} stays above: {below}");
    }
    for label in ["BL-b", "BL-a", "BR-z", "BR-b"] {
        assert!(!above.contains(label), "{label} stays below: {above}");
    }
    let below_positions: Vec<usize> = ["BL-b", "BL-a", "BR-z", "BR-b"]
        .into_iter()
        .map(|label| {
            below
                .find(label)
                .unwrap_or_else(|| panic!("{label} is on the below row: {below}"))
        })
        .collect();
    assert!(
        below_positions.windows(2).all(|pair| pair[0] < pair[1]),
        "the below row is ordered: {below}"
    );
    assert_eq!(cells(below), 100, "the right adornment ends at the edge");
}

/// What lists things leaves out the last of them where the row is short, and says how many.
/// Each can lead somewhere, and one can turn.
#[test]
fn an_adornment_that_lists_things_counts_what_it_leaves_out() {
    let blocks = vec![turn("run the tests")];
    let idle = Status::Idle;
    let mut screen = view(&blocks, &idle);
    let numbers = |_: &PromptAdornmentEnv<'_>| {
        let mut spans = vec![PromptAdornmentSpan::new("PRs:", Role::Dim)];
        for number in 301..=308 {
            let link = format!("https://github.com/o/r/pull/{number}");
            spans.push(PromptAdornmentSpan::new(" ", Role::Dim).with_item(true));
            let text = format!("#{number}");
            spans.push(PromptAdornmentSpan::new(text, Role::GithubOpen).with_link(Some(link)));
        }
        spans.push(PromptAdornmentSpan::new("", Role::Dim).with_turning(true));
        Some(spans)
    };
    let list = vec![test_adornment(
        "prs",
        PromptAdornmentSlot::BelowRight,
        0,
        numbers,
    )];
    screen.adornments = &list;
    let row = |width: u16| {
        let frame = probe_at(&screen, width, 24);
        let row = (0..24).map(|y| frame.row(y).to_owned());
        let found = row.into_iter().find(|row| row.contains("PRs:"));
        found.unwrap_or_else(|| panic!("no list at {width}"))
    };
    assert!(row(100).contains("#308"), "{}", row(100));
    let short = row(24);
    assert!(short.contains("#301") && !short.contains("#308"), "{short}");
    assert!(short.trim_end().contains(" +"), "{short}");
    let frame = probe_at(&screen, 100, 24);
    let (x, y) = frame.find("#301");
    assert_eq!(frame.hue(x, y), hue(Role::GithubOpen));
    let first = &frame.styles[y * frame.width + x];
    assert!(first.add_modifier.contains(Modifier::UNDERLINED));
}

/// Adornments render from the live environment, and empty renders, empty
/// spans, and control characters never leak onto the surface as layout.
#[test]
fn prompt_adornments_read_the_environment_and_sanitize_text() {
    let blocks = vec![turn("run the tests")];
    let idle = Status::Idle;
    let mut resting = view(&blocks, &idle);
    resting.effort = Some("high");
    resting.background_jobs = 4;
    let dynamic = test_adornment("env", PromptAdornmentSlot::AboveLeft, 0, |env| {
        (env.cwd == "~/src/servo"
            && env.model == "claude-sonnet-5"
            && env.effort == Some("high")
            && env.busy
            && env.turn_ms == Some(1_500)
            && env.background_jobs == 4
            && env.tick == 7)
            .then(|| vec![PromptAdornmentSpan::new("ENV-OK", Role::Accent)])
    });
    let never = test_adornment("never", PromptAdornmentSlot::AboveLeft, 1, |_| None);
    let empty_vec = test_adornment("empty-vec", PromptAdornmentSlot::AboveLeft, 2, |_| {
        Some(Vec::new())
    });
    let blank = test_adornment("blank", PromptAdornmentSlot::AboveLeft, 3, |_| {
        Some(vec![PromptAdornmentSpan::new("", Role::Dim)])
    });
    let control = test_adornment("control", PromptAdornmentSlot::AboveLeft, 4, |_| {
        Some(vec![
            PromptAdornmentSpan::new("", Role::Dim),
            PromptAdornmentSpan::new("A\nB\tC", Role::Warn),
            PromptAdornmentSpan::new("", Role::Dim),
        ])
    });
    let list = vec![dynamic, never, empty_vec, blank, control];
    resting.adornments = &list;

    let resting_pieces = prompt_adornment_pieces(&resting, PromptAdornmentSlot::AboveLeft);
    assert_eq!(
        resting_pieces.len(),
        1,
        "only the non-empty render becomes a piece: {resting_pieces:?}"
    );
    let text: String = resting_pieces[0]
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(text, "A B C");
    assert_eq!(
        resting_pieces[0][0].style.fg,
        palette().style(Role::Warn).fg
    );

    let thinking = Status::Thinking;
    let mut running = view(&blocks, &thinking);
    running.effort = Some("high");
    running.background_jobs = 4;
    running.turn_ms = Some(1_500);
    running.adornment_ticks = 7;
    running.adornments = &list;
    let pieces = prompt_adornment_pieces(&running, PromptAdornmentSlot::AboveLeft);
    assert_eq!(pieces.len(), 2);
    let env_text: String = pieces[0].iter().map(|span| span.content.as_ref()).collect();
    assert_eq!(env_text, "ENV-OK");
    assert_eq!(pieces[0][0].style.fg, palette().style(Role::Accent).fg);
}

/// The parts over the prompt read as one line where there is room, and what turns stands
/// before all of it.
#[test]
fn what_goes_on_is_one_line() {
    let blocks = vec![turn("run the tests")];
    let thinking = Status::Thinking;
    let mut running = view(&blocks, &thinking);
    running.background_jobs = 1;
    running.live_agents = 2;
    let list = crate::adornments::merged(vec![text_adornment(
        "goal",
        PromptAdornmentSlot::AboveRight,
        -1,
        "Goal: Working",
        Role::Dim,
    )]);
    running.adornments = &list;
    let row = |width| {
        let drawn = drawn_at(&running, width, 24);
        let mut rows = drawn.lines().filter(|line| line.contains("Thinking"));
        rows.next().expect("the row").trim_end().to_owned()
    };
    let one = format!(
        "{} Goal: Working / Agents: 2 / Background Jobs: 1",
        spinner(0)
    );
    assert!(row(80).ends_with(&one), "{}", row(80));
    let narrow = row(50);
    assert!(
        narrow.contains("Agents: 2") && !narrow.contains("Goal"),
        "{narrow}"
    );
}

/// Each line of the goal says how it stands in the color of that, and the rest is quiet unless
/// the owner has to read it.
#[test]
fn the_goals_lines_say_how_it_stands() {
    for (note, text, head, rest) in [
        (
            GoalNote::Set,
            "Goal set. Servo goes on",
            Role::Accent,
            Role::Dim,
        ),
        (
            GoalNote::GoesOn,
            "Goal goes on, for more",
            Role::Accent,
            Role::Dim,
        ),
        (
            GoalNote::Changed,
            "Goal changed: more",
            Role::Accent,
            Role::Prose,
        ),
        (
            GoalNote::NotMet,
            "Goal not met: 2 fail",
            Role::Warn,
            Role::Prose,
        ),
        (
            GoalNote::NeedsInput,
            "Goal needs input: a or b?",
            Role::Warn,
            Role::Prose,
        ),
        (
            GoalNote::Paused,
            "Goal paused at its limit",
            Role::Warn,
            Role::Dim,
        ),
        (GoalNote::Met, "Goal met in 3 turns", Role::User, Role::Dim),
        (
            GoalNote::Ended,
            "Goal ended. It stays",
            Role::Dim,
            Role::Dim,
        ),
        (
            GoalNote::Replaced,
            "Goal replaced by the new one",
            Role::Dim,
            Role::Dim,
        ),
    ] {
        let blocks = vec![Block::Note {
            kind: NoteKind::Goal(note),
            text: text.to_owned(),
        }];
        let frame = probe_at(&view(&blocks, &Status::Idle), 80, 20);
        let y = (0..20).find(|y| frame.row(*y).contains(text)).expect(text);
        let row: Vec<char> = frame.row(y).chars().collect();
        assert_eq!(row[MARK - 2], GOAL);
        assert_eq!(frame.hue(MARK - 2, y), hue(head), "{text}");
        assert_eq!(frame.hue(MARK, y), hue(head), "{text}");
        assert_eq!(
            frame.hue(MARK + note.head().len() - 1, y),
            hue(head),
            "{text}"
        );
        assert_eq!(frame.hue(MARK + text.len() - 1, y), hue(rest), "{text}");
    }
}

#[test]
fn a_long_line_of_the_goal_wraps_at_every_width() {
    let text = "Goal needs input: The export for the shop still uses `old_price`. May it break?";
    let blocks = vec![Block::Note {
        kind: NoteKind::Goal(GoalNote::NeedsInput),
        text: text.to_owned(),
    }];
    for width in [6, 9, 12, 20, 40] {
        drawn_at(&view(&blocks, &Status::Idle), width, 40);
    }
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 40, 20);
    assert_eq!(drawn.matches(GOAL).count(), 1, "one mark: {drawn}");
    assert!(drawn.contains("`old_price`"), "as it was said: {drawn}");
}

#[test]
fn what_becomes_of_a_plan_is_a_line_each() {
    use servo_agent_plugin_sdk::protocol::PlanNote;
    let said = [
        (
            PlanNote::Mode,
            "Plan mode: Creating a plan with tasks for you to review before making any changes\n\
             Still able to change files: job 2",
        ),
        (
            PlanNote::NotEnforced,
            "Not enforced, because the sandbox is off",
        ),
        (
            PlanNote::Proposed,
            "Plan Keep sessions in SQLite  7 tasks, 2 files",
        ),
        (PlanNote::Kept, "Plan sent back\nsmaller steps"),
        (
            PlanNote::Approved,
            "Plan approved with notes Keep sessions in SQLite  7 tasks, 2 files\nmind the docs",
        ),
        (
            PlanNote::TaskDone,
            "Task: Write the schema in `schema.sql`  1 of 7",
        ),
        (
            PlanNote::TaskFailed,
            "Task: Report when the two differ  12 of 2,000 sessions differ",
        ),
        (
            PlanNote::TaskWaits,
            "Task: Read from SQLite  waits for your word",
        ),
        (PlanNote::Completed, "Plan completed  7 tasks, 1 failed"),
        (PlanNote::Off, "Plan canceled Keep sessions in SQLite"),
        (PlanNote::Off, "Plan mode is off"),
    ];
    let blocks: Vec<Block> = said
        .iter()
        .map(|(note, text)| Block::Note {
            kind: NoteKind::Plan(*note),
            text: (*text).to_owned(),
        })
        .collect();
    insta::assert_snapshot!(drawn_at(&view(&blocks, &Status::Idle), 64, 44));
    let frame = probe_at(&view(&blocks, &Status::Idle), 100, 44);
    let hue_of = |start: &str, at: usize| {
        let y = (0..44)
            .find(|y| frame.row(*y).contains(start))
            .expect(start);
        let x = frame.row(y).find(start).expect(start);
        let x = frame.row(y)[..x].chars().count();
        frame.hue(x + at, y)
    };
    assert_eq!(hue_of("Plan approved with", 0), hue(Role::User));
    assert_eq!(hue_of("Keep sessions", 0), hue(Role::Prose));
    assert_eq!(hue_of("7 tasks, 2", 0), hue(Role::Dim));
    assert_eq!(hue_of("Task: Write", 0), hue(Role::Accent));
    assert_eq!(hue_of("Write the schema", 0), hue(Role::Prose));
    assert_eq!(hue_of("schema.sql", 0), hue(Role::Accent));
    assert_eq!(hue_of("1 of 7", 0), hue(Role::Dim));
    assert_eq!(hue_of("Task: Report", 0), hue(Role::Alert));
    assert_eq!(hue_of("Task: Read", 0), hue(Role::Warn));
}

struct Waits;

impl PromptAdornment for Waits {
    fn id(&self) -> &str {
        "waits"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    fn render(&self, _: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        None
    }

    fn waits(&self) -> Option<servo_agent_plugin_sdk::Waiting> {
        let says = "A plan waits for your answer";
        Some(servo_agent_plugin_sdk::Waiting::new(
            says, "Review", "/plan",
        ))
    }
}

#[test]
fn what_a_plugin_has_waiting_is_named_with_its_key() {
    let list: Vec<Arc<dyn PromptAdornment>> = vec![Arc::new(Waits)];
    let mut waiting = view(&[], &Status::Idle);
    waiting.adornments = &list;
    let drawn = drawn_at(&waiting, 80, 12);
    assert!(
        drawn.contains("A plan waits for your answer  Ctrl+Y Review"),
        "{drawn}"
    );
}

/// Right-edge adornments give way after the clock and from the front, then
/// the left row clips rather than vanishing.
#[test]
fn prompt_adornments_shed_after_the_clock_and_keep_the_left_row() {
    let blocks = vec![turn("run the tests")];
    let thinking = Status::Thinking;
    let mut running = view(&blocks, &thinking);
    running.turn_ms = Some(65_000);
    let list = vec![
        text_adornment(
            "jobs",
            PromptAdornmentSlot::AboveRight,
            0,
            "JOB=2",
            Role::Dim,
        ),
        text_adornment(
            "branch",
            PromptAdornmentSlot::AboveRight,
            1,
            "branch",
            Role::Accent,
        ),
    ];
    running.adornments = &list;

    let row = |width| {
        drawn_at(&running, width, 24)
            .lines()
            .find(|line| {
                line.contains("Thinking")
                    || line.contains("Think")
                    || line.contains("branch")
                    || line.contains("JOB=2")
            })
            .unwrap_or_default()
            .trim_end()
            .to_owned()
    };
    let roomy = row(80);
    assert!(
        roomy.contains("JOB=2") && roomy.contains("branch") && roomy.ends_with("1m 05s"),
        "{roomy}"
    );
    let without_clock = row(34);
    assert!(
        without_clock.contains("JOB=2") && without_clock.contains("branch"),
        "{without_clock}"
    );
    assert!(!without_clock.contains("1m 05s"), "{without_clock}");
    let front_shed = row(27);
    assert!(front_shed.contains("branch"), "{front_shed}");
    assert!(!front_shed.contains("JOB=2"), "{front_shed}");
    let right_gone = row(20);
    assert!(right_gone.contains("Thinking"), "{right_gone}");
    assert!(!right_gone.contains("branch"), "{right_gone}");
    let clipped = row(13);
    assert!(clipped.contains("Thinkin"), "{clipped}");
    assert!(!clipped.contains("Thinking"), "{clipped}");
}

/// The force-stop question takes the place of the field, and the status row carries the
/// keys that answer it.
#[test]
fn the_force_stop_popup_asks_and_offers_its_keys() {
    let blocks = vec![turn("run the tests")];
    let idle = Status::Idle;
    let mut view = view(&blocks, &idle);
    view.background_jobs = 2;
    view.force_stop = true;
    let frame = probe_at(&view, 80, 24);
    let text = frame.symbols.join("\n");
    assert!(text.contains("Stop background jobs?"), "{text}");
    assert!(text.contains("2 background jobs still running"), "{text}");
    assert!(text.contains("╭"), "it has a rounded top: {text}");
    assert!(text.contains("╰"), "it has a rounded bottom: {text}");
    let status = frame.row(23);
    assert!(status.contains("Force-stop"), "{status}");
    assert!(status.contains("Cancel"), "{status}");
    let (_, settled) = drawn_settled(&view, 80, 24);
    assert!(settled.force_stop_shown, "it reports that it was shown");
}

/// Draw just the force-stop question over a band of `band`, returning what
/// the buffer says and whether the question was reported as shown.
fn force_stop_frame(band: ratatui::layout::Rect, view: &View<'_>) -> (String, bool) {
    let mut terminal =
        Terminal::new(TestBackend::new(band.width.max(1), band.height.max(1))).expect("a buffer");
    let mut shown = false;
    terminal
        .draw(|frame| {
            shown = draw_force_stop(frame, band, view);
        })
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    let mut lines = Vec::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        for x in 0..buffer.area.width {
            line.push_str(buffer[(x, y)].symbol());
        }
        lines.push(line.trim_end().to_owned());
    }
    (lines.join("\n"), shown)
}

/// The keys are taken only while the question can be read: a room too small for the
/// question or for its keys says that it was not shown.
#[test]
fn a_force_stop_question_that_does_not_fit_is_not_shown() {
    let blocks = vec![turn("run the tests")];
    let mut view = view(&blocks, &Status::Idle);
    view.background_jobs = 2;
    view.force_stop = true;

    let band = |width, height| ratatui::layout::Rect::new(0, 0, width, height);
    let (text, shown) = force_stop_frame(band(80, 3), &view);
    assert!(shown, "{text}");
    assert!(text.contains("Stop background jobs?"), "{text}");
    assert!(text.contains("2 background jobs still running"), "{text}");
    for (width, height) in [(80, 2), (16, 3), (0, 0)] {
        let (text, shown) = force_stop_frame(band(width, height), &view);
        assert!(!shown, "{width}x{height}: {text}");
    }
}

/// The page of a question is over the conversation, down to the status row, which says the
/// keys that it takes.
#[test]
fn a_question_with_a_page_has_the_screen_until_it_is_answered() {
    use servo_agent_plugin_sdk::{QuestionLine, QuestionPage, QuestionSection};

    let field = |name: &str, value: &str, warns| QuestionLine::Field {
        name: name.to_owned(),
        value: value.to_owned(),
        warns,
    };
    let when = vec![
        field("Runs", "Monday to Friday at 09:00", false),
        field(
            "Next",
            "Mon Dec 28, Tue Dec 29, Wed Dec 30, at 09:00",
            false,
        ),
    ];
    let text = "Look at the issues that were opened since yesterday.".to_owned();
    let may = vec![
        field("Folder", "~/servo", false),
        field("Commands", "Runs every command without asking", true),
    ];
    let page = QuestionPage::new(
        vec!["Proposed automation".to_owned(), "triage".to_owned()],
        "Tell me which new issues need me",
        vec![
            QuestionSection::new("When", when),
            QuestionSection::new("Task", vec![QuestionLine::text(text)]),
            QuestionSection::new("What it may do", may),
        ],
    );
    let choices = ["Save and turn on", "Save", "No"].map(str::to_owned);
    let mut question = crate::app::Question::new(
        servo_agent_plugin_sdk::QuestionId::from("q1".to_owned()),
        "Save this automation?".to_owned(),
        None,
        choices.to_vec(),
        false,
        false,
    );
    question.reading = Some(ReadFirst::of(page, choices.to_vec()));
    let blocks = vec![turn("every weekday, tell me what needs me")];
    let mut view = view(&blocks, &Status::Thinking);
    view.question = Some(&question);
    insta::assert_snapshot!(drawn_at(&view, 80, 24));
}

/// Every mark on the surface sits in one column, on every block type: a fourth
/// kind of block cannot hang its mark off the left edge, and no body starts in a
/// column of its own.
#[test]
fn every_mark_shares_one_column() {
    let blocks = vec![
        turn("run the tests"),
        Block::Reply {
            reasoning: String::new(),
            text: "the retry budget was never reset".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
        Block::Tool(finished("ok\n")),
        Block::Warning {
            message: "the provider said no".to_owned(),
            hint: "check the provider status and retry".to_owned(),
        },
    ];
    let status = Status::Idle;
    let mut commands = view(&blocks, &status);
    commands.commands = CommandLevel::Output;
    let held = view(&blocks, &status);
    let frame = probe_at(&held, 80, 20);
    // A mark is found on the row that holds the block's own words, so the note
    // is read from its sentence rather than from the mark it happens to share
    // with a failure.
    let column = |mark: char, words: &str| {
        (0..20)
            .filter(|y| frame.row(*y).contains(words))
            .find_map(|y| frame.row(y).find(mark))
            .unwrap_or_else(|| panic!("{mark:?} is drawn: {}", drawn_at(&held, 80, 20)))
    };
    let turn = column('◆', "run the tests");
    assert_eq!(column(FINISHED, "retry budget"), turn, "the reply's mark");
    assert_eq!(column(CALL, "run the tests"), turn, "the command's `$`");
    assert_eq!(column(FAULT, "provider said no"), turn, "the warning's `▲`");
    // The stepped row only exists once the surface was asked for the command.
    let stepped = probe_at(&commands, 80, 20);
    let found = (0..20)
        .find_map(|y| stepped.row(y).find(COMMAND))
        .unwrap_or_else(|| panic!("the command is drawn: {}", drawn_at(&commands, 80, 20)));
    assert_eq!(found, turn, "the command's `↳`");
    // The body starts one cell after the mark, whichever block drew it.
    assert_eq!(MARK, turn + 2, "the body's column");
}

/// What a command said hangs off the column a body starts in, under the `\u{21b3}`
/// that asked for it, rather than running back to the edge as a block of its own.
#[test]
fn a_command_output_starts_where_a_body_starts() {
    let blocks = vec![
        turn("/model"),
        Block::Output("Model is currently set to `anthropic/claude-sonnet-5`".to_owned()),
    ];
    let status = Status::Idle;
    let held = view(&blocks, &status);
    let frame = probe_at(&held, 80, 12);
    let y = (0..12)
        .find(|y| frame.row(*y).contains("Model is"))
        .expect("the output is drawn");
    assert_eq!(
        frame.row(y).find("Model is"),
        Some(MARK),
        "the output's column: {}",
        frame.row(y)
    );
}

/// The reply says how long it waited, in one dim italic line above it, and says
/// nothing when the wait was too short to be worth a sentence.
#[test]
fn a_reply_reports_the_wait_once_it_is_over() {
    let brief = vec![Block::Reply {
        reasoning: String::new(),
        text: "the retry budget was never reset".to_owned(),
        running: false,
        thought: Some(Duration::from_millis(50)),
        thinking: false,
    }];
    let none = vec![Block::Reply {
        reasoning: String::new(),
        text: "the retry budget was never reset".to_owned(),
        running: false,
        thought: None,
        thinking: false,
    }];
    let waited = vec![Block::Reply {
        reasoning: String::new(),
        text: "the retry budget was never reset".to_owned(),
        running: false,
        thought: Some(Duration::from_millis(1_500)),
        thinking: false,
    }];
    let status = Status::Idle;
    let view_waited = view(&waited, &status);
    let drawn = drawn_at(&view_waited, 80, 12);
    assert!(drawn.contains("Thought for 1.5s"), "{drawn}");
    let frame = probe_at(&view_waited, 80, 12);
    let y = (0..12)
        .find(|y| frame.row(*y).contains("Thought for"))
        .expect("the line is drawn");
    let x = frame.row(y).find("Thought").expect("a word");
    assert_eq!(frame.hue(x, y), hue(Role::Dim));

    for blocks in [&brief, &none] {
        let drawn = drawn_at(&view(blocks, &status), 80, 12);
        assert!(!drawn.contains("Thought for"), "{drawn}");
    }
}

/// The wait is an aside above the reply rather than its first line: one blank
/// row separates the sentence from the body it is about.
#[test]
fn the_wait_is_separated_from_the_reply_by_one_blank_row() {
    let blocks = vec![Block::Reply {
        reasoning: String::new(),
        text: "the retry budget was never reset".to_owned(),
        running: false,
        thought: Some(Duration::from_millis(1_500)),
        thinking: false,
    }];
    let frame = probe_at(&view(&blocks, &Status::Idle), 80, 12);
    let waited = (0..12)
        .find(|y| frame.row(*y).contains("Thought for"))
        .expect("the wait is drawn");
    let body = (0..12)
        .find(|y| frame.row(*y).contains("the retry budget"))
        .expect("the reply is drawn");
    assert_eq!(body, waited + 2, "one blank row between the two");
    assert!(frame.row(waited + 1).trim().is_empty());
}

#[test]
fn the_startup_question_replaces_the_prompt_field() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let question = StartupQuestion::new(
        "Project `/tmp/x` is not trusted.",
        "Trust this project?",
        vec!["Trust".to_owned(), "Decline and quit".to_owned()],
    );
    let mut view = view(&blocks, &status);
    view.startup = Some(&question);
    view.startup_pick = Some(1);
    let drawn = drawn_at(&view, 80, 24);
    assert!(
        drawn.contains("Project `/tmp/x` is not trusted."),
        "{drawn}"
    );
    assert!(drawn.contains("Trust this project?"), "{drawn}");
    assert!(drawn.contains("│ Decline"), "{drawn}");
    assert!(drawn.contains('╭') && drawn.contains('╰'), "{drawn}");
    assert!(!drawn.contains('→'), "no prompt is drawn: {drawn}");
    assert!(
        !drawn.contains("Shift+Enter"),
        "the prompt's hints are gone: {drawn}"
    );
    assert!(drawn.contains("Enter Choose"), "{drawn}");
    assert!(drawn.contains("Esc Decline"), "{drawn}");
}

#[test]
fn a_long_detail_gives_up_rows_before_the_question_and_choices_do() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let question = StartupQuestion::new(
        "refused ".repeat(400),
        "Run the whole command again?",
        vec![
            "Deny".to_owned(),
            "Allow once".to_owned(),
            "Unsandboxed".to_owned(),
        ],
    );
    let mut view = view(&blocks, &status);
    view.startup = Some(&question);
    view.approving = true;
    view.startup_pick = Some(0);
    let drawn = drawn_at(&view, 80, 24);
    assert!(drawn.contains("Run the whole command again?"), "{drawn}");
    for choice in ["│ Deny", "Allow once", "Unsandboxed"] {
        assert!(drawn.contains(choice), "{choice}: {drawn}");
    }
    assert!(drawn.contains("↑↓ Move"), "{drawn}");
    assert!(drawn.contains("Esc Decline"), "{drawn}");
}

/// Rows the box gives up are said to be: nobody must take what is left for the whole.
#[test]
fn a_detail_that_gives_up_rows_says_so() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let question = StartupQuestion::new(
        format!("Its config sets {}.", "word ".repeat(400)),
        "Trust this project?",
        vec!["Trust".to_owned(), "Decline and quit".to_owned()],
    );
    let mut view = view(&blocks, &status);
    view.startup = Some(&question);
    let row_above = |drawn: &str| {
        let rows: Vec<&str> = drawn.lines().collect();
        let asked = rows
            .iter()
            .position(|row| row.contains("Press"))
            .expect("how to choose");
        rows[asked - 1].trim_matches(['│', ' ']).to_owned()
    };
    for height in [24, 12] {
        let drawn = drawn_at(&view, 80, height);
        assert!(row_above(&drawn).ends_with('\u{2026}'), "{drawn}");
        assert!(drawn.contains("│ Decline"), "{drawn}");
    }
    // No row of the detail is left to say it, so the title does.
    let drawn = drawn_at(&view, 80, 9);
    assert!(drawn.contains("\u{2026} Trust this project?"), "{drawn}");
    assert!(drawn.contains("│ Decline"), "{drawn}");

    let whole = StartupQuestion::new("Its config sets x.", "Trust this project?", Vec::new());
    view.startup = Some(&whole);
    assert!(!drawn_at(&view, 80, 24).contains('\u{2026}'));
}

/// The trust question says what would run a program first, and relies on this: rows are
/// given up from the end of a detail, so what it opens with outlasts whatever follows.
#[test]
fn what_a_detail_opens_with_stays_when_rows_are_given_up() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let question = StartupQuestion::new(
        format!(
            "This config sets hooks.handlers, mcp.servers. Project {} is not trusted ({}).",
            "/a-long-directory".repeat(8),
            "word ".repeat(80)
        ),
        "Trust this project and load its config?",
        vec!["Trust".to_owned(), "Decline and quit".to_owned()],
    );
    let mut view = view(&blocks, &status);
    view.startup = Some(&question);

    for (width, height) in [(80, 24), (80, 16), (40, 16), (80, 12)] {
        let drawn = drawn_at(&view, width, height);
        for wanted in ["hooks.handlers,", "mcp.servers.", "Decline"] {
            assert!(drawn.contains(wanted), "{width}x{height} {wanted}: {drawn}");
        }
    }
}

#[test]
fn the_box_says_how_many_choices_it_could_draw() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let question = StartupQuestion::new(
        "refused",
        "Run the whole command again?",
        vec![
            "Deny".to_owned(),
            "Allow once".to_owned(),
            "Unsandboxed".to_owned(),
        ],
    );
    for (rows, wanted) in [(24, 3), (6, 1)] {
        let shown = std::cell::Cell::new(0);
        let mut view = view(&blocks, &status);
        view.startup = Some(&question);
        view.approving = true;
        view.shown = Some(&shown);

        let drawn = drawn_at(&view, 80, rows);
        // Without the status row, whose `Esc Deny` hint is the same word as the
        // first choice and says nothing about whether the box drew it.
        let boxed = drawn
            .lines()
            .take(drawn.lines().count().saturating_sub(1))
            .collect::<Vec<_>>()
            .join("\n");

        // What was drawn is what was counted.
        for (index, choice) in question.choices.iter().enumerate() {
            assert_eq!(
                boxed.contains(choice.as_str()),
                index < shown.get(),
                "{choice} at {rows} rows with {} shown: {drawn}",
                shown.get()
            );
        }
        // Nothing is promised past what the layout could lend: refusing is
        // what a box with no room for its choices still answers.
        assert_eq!(shown.get(), wanted, "{drawn}");
    }
}

#[test]
fn a_short_terminal_still_shows_the_startup_question() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let question = StartupQuestion::new(
        "Project `/tmp/x` is not trusted.",
        "Trust this project?",
        vec!["Trust".to_owned(), "Decline and quit".to_owned()],
    );
    let mut view = view(&blocks, &status);
    view.startup = Some(&question);
    let drawn = drawn_at(&view, 64, 12);
    assert!(drawn.contains("Trust this project?"), "{drawn}");
    assert!(drawn.contains("│ Trust"), "{drawn}");
    assert!(drawn.contains("│ Decline"), "{drawn}");
}

/// The surface with the project trust question up, and `pick` marked.
fn trusting(pick: Option<usize>) -> App {
    let mut app = App::new(
        "claude-sonnet-5".to_owned(),
        crate::history::History::at(None),
    );
    app.cwd = "~/src/servo".to_owned();
    app.branch = Some("main".to_owned());
    app.asking(StartupQuestion::new(
        "Project /Users/ada/src/servo is not trusted.",
        "Trust this project?",
        vec!["Trust".to_owned(), "Decline and quit".to_owned()],
    ));
    app.startup_pick = pick;
    app
}

/// How the box says that an arrow comes before `Enter`.
const HOW: &str = "Press ↑ or ↓ to choose, then Enter";

/// With nothing marked `Enter` does nothing, so the box says what has to come before it
/// and the status row does not offer it. With a choice marked the row says so instead.
#[test]
fn the_startup_question_says_how_to_answer_it_at_every_width() {
    for (width, height) in [(120, 24), (80, 24), (60, 20), (50, 20), (40, 16)] {
        let drawn = drawn_at(&View::from(&trusting(None)), width, height);
        assert!(drawn.contains(HOW), "{width}:\n{drawn}");
        assert!(!drawn.contains("Enter Choose"), "{width}:\n{drawn}");
        let row = drawn.lines().last().expect("the status row");
        assert!(row.ends_with("  ↑↓ Move  Esc Decline"), "{width}: {row}");

        let marked = drawn_at(&View::from(&trusting(Some(0))), width, height);
        assert!(!marked.contains("Press"), "{width}:\n{marked}");
        let row = marked.lines().last().expect("the status row");
        assert!(row.ends_with("  Esc Decline"), "{width}: {row}");
        assert!(row.contains("Enter Choose"), "{width}: {row}");
    }
}

/// The keys it names are the ones the person has, and the first of each as in any other
/// hint. A key that is not bound is not named.
#[test]
fn the_startup_question_names_the_keys_that_were_moved() {
    for (bindings, said) in [
        (
            r#"{ "approval": { "previous": ["ctrl+p", "up"], "next": "ctrl+n" } }"#,
            "Press Ctrl+P or Ctrl+N to choose, then Enter",
        ),
        (
            r#"{ "approval": { "previous": [] } }"#,
            "Press ↓ to choose, then Enter",
        ),
    ] {
        let mut app = trusting(None);
        let (keys, warnings) = crate::keymap_file::from_text(bindings);
        assert!(warnings.is_empty(), "{warnings:?}");
        app.keymap = std::sync::Arc::new(keys);
        let drawn = drawn_at(&View::from(&app), 80, 24);
        assert!(drawn.contains(said), "{said}:\n{drawn}");
    }
    let mut app = trusting(None);
    let (keys, _) =
        crate::keymap_file::from_text(r#"{ "approval": { "previous": [], "next": [] } }"#);
    app.keymap = std::sync::Arc::new(keys);
    let drawn = drawn_at(&View::from(&app), 80, 24);
    assert!(!drawn.contains("Press"), "nothing marks a choice:\n{drawn}");
    assert!(drawn.contains("Decline and quit"), "{drawn}");
}

/// A terminal too short for the whole box keeps what says how to answer it longer than
/// what the question is about, and the choices longer than that.
#[test]
fn a_short_terminal_keeps_how_to_answer_the_startup_question() {
    let drawn = drawn_at(&View::from(&trusting(None)), 80, 9);
    assert!(!drawn.contains("not trusted"), "{drawn}");
    assert!(drawn.contains(HOW), "{drawn}");
    let drawn = drawn_at(&View::from(&trusting(None)), 80, 8);
    assert!(drawn.contains("Decline and quit"), "{drawn}");
}

/// Until the question takes keys its choices are dim, so an arrow that does nothing is
/// not one pressed at a list that looked ready for it.
#[test]
fn the_startup_choices_are_dim_until_they_can_be_marked() {
    let mut app = trusting(None);
    app.palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    let tones = |app: &App| {
        let frame = probe_at(&View::from(app), 80, 24);
        ["│ Trust ", "│ Decline and quit"].map(|choice| {
            let (x, y) = frame.find(choice);
            frame.hue(x + 2, y)
        })
    };
    assert_eq!(tones(&app), [hue(Role::Dim); 2]);
    app.read_the_startup_question();
    assert_eq!(tones(&app), [hue(Role::Prose); 2]);
}

/// What is typed under the question goes into the prompt, which the question covers, so
/// a dim line says that it is there, and nothing moves when it comes and goes.
#[test]
fn a_line_typed_under_the_startup_question_is_said_to_be_kept() {
    const KEPT: &str = "Your message is kept";
    for (width, height) in [(80, 24), (60, 20), (40, 16)] {
        let mut app = trusting(None);
        app.palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
        let empty = drawn_at(&View::from(&app), width, height);
        assert!(!empty.contains(KEPT), "{empty}");

        for typed in "fix it".chars() {
            let key = KeyEvent::from(KeyCode::Char(typed));
            app.answer_startup(&crossterm::event::Event::Key(key));
        }
        let drawn = drawn_at(&View::from(&app), width, height);
        assert_eq!(drawn.matches(KEPT).count(), 1, "{drawn}");
        assert_eq!(
            drawn.replace(&format!("  {KEPT}"), ""),
            empty,
            "nothing else moved"
        );
        let frame = probe_at(&View::from(&app), width, height);
        let (x, y) = frame.find(KEPT);
        assert_eq!(frame.hue(x, y), hue(Role::Dim));

        app.input.clear();
        app.input.insert(" \n");
        let drawn = drawn_at(&View::from(&app), width, height);
        assert!(!drawn.contains(KEPT), "a blank is no message:\n{drawn}");
    }
}

/// The notices of lines that came back wrap rather than lose a word.
#[test]
fn what_came_back_is_said_whole_at_every_width() {
    for (width, height) in [(80, 24), (60, 24), (40, 24)] {
        let mut app = trusting(None);
        app.startup = None;
        for line in ["!cargo test --workspace --locked", "fix it", "!ls"] {
            app.waiting.push(crate::held::Line {
                draft: crate::input::Draft {
                    text: line.to_owned(),
                    ..crate::input::Draft::default()
                },
                alternate: false,
            });
        }
        let _ = app.release(true);
        app.give_back_after(crate::held::Work::Shell, crate::held::Ending::Unsaid);

        let drawn = drawn_at(&View::from(&app), width, height);
        let words = drawn.split_whitespace().collect::<Vec<_>>().join(" ");
        for said in [
            "1 message was not sent because !cargo test --workspace… did not report success; it \
             is back in the prompt",
            "1 command was not run because !cargo test --workspace… did not report success; Up \
             brings it back from input history",
        ] {
            assert!(words.contains(said), "{width}:\n{drawn}");
        }
    }
}

/// The prompt is on screen again after the answer, and the other boxes take no typing.
#[test]
fn only_the_startup_question_says_that_a_line_is_kept() {
    let mut app = trusting(Some(0));
    app.input.insert("fix it");
    app.startup = None;
    let drawn = drawn_at(&View::from(&app), 80, 24);
    assert!(!drawn.contains("is kept"), "{drawn}");

    app.leaving = Some(crate::leaving::Leaving::new(
        crate::leaving::Going::default(),
    ));
    let drawn = drawn_at(&View::from(&app), 80, 24);
    assert!(!drawn.contains("is kept"), "{drawn}");
}

/// The marked row has the fill, which is a reversed row where there are no exact colours, and
/// nothing moves under the reader's eye.
#[test]
fn marking_a_startup_choice_adds_its_mark_and_moves_nothing() {
    for (width, height) in [(80, 24), (40, 16)] {
        // Without the status row, which has other keys to say once one is marked.
        let boxed = |pick| {
            let drawn = drawn_at(&View::from(&trusting(pick)), width, height);
            drawn.rsplit_once('\n').expect("a status row").0.to_owned()
        };
        // The row that says how to mark one is clear once one is marked.
        let unmarked = boxed(None).replace(HOW, &" ".repeat(HOW.chars().count()));
        for (pick, choice) in [(0, "│ Trust"), (1, "│ Decline and quit")] {
            assert_eq!(boxed(Some(pick)), unmarked);
            for palette in [
                palette().clone(),
                Palette::new(palette().theme().clone(), true, true),
            ] {
                let mut app = trusting(Some(pick));
                app.palette = palette;
                let fill = app.palette.style(Role::Selected);
                let frame = probe_at(&View::from(&app), width, height);
                let (x, y) = frame.find(choice);
                let filled = |y: usize| frame.style(x + 2, y).patch(fill) == frame.style(x + 2, y);
                assert!(filled(y), "{choice}");
                assert!(!filled(y + 1 - 2 * pick), "{choice}");
            }
        }
    }
}

#[test]
fn the_startup_question_opens_with_no_choice_marked() {
    insta::assert_snapshot!(drawn_at(&View::from(&trusting(None)), 80, 24));
}

#[test]
fn a_marked_startup_choice_carries_the_pointer() {
    insta::assert_snapshot!(drawn_at(&View::from(&trusting(Some(0))), 80, 24));
}

#[test]
fn the_startup_question_opens_with_no_choice_marked_at_forty_columns() {
    insta::assert_snapshot!(drawn_at(&View::from(&trusting(None)), 40, 16));
}

#[test]
fn the_startup_question_opens_with_no_choice_marked_at_sixty_columns() {
    insta::assert_snapshot!(drawn_at(&View::from(&trusting(None)), 60, 20));
}

#[test]
fn a_marked_startup_choice_carries_the_pointer_at_forty_columns() {
    insta::assert_snapshot!(drawn_at(&View::from(&trusting(Some(0))), 40, 16));
}

/// What declining does is said at the end of its choice, so a narrow terminal has to show
/// all of it.
#[test]
fn the_longer_way_to_decline_is_whole_at_forty_columns() {
    let mut app = trusting(Some(1));
    app.asking(StartupQuestion::new(
        "Project /Users/ada/src/servo is not trusted.",
        "Trust this project?",
        vec![
            "Trust".to_owned(),
            "Decline and open without its config".to_owned(),
        ],
    ));
    app.startup_pick = Some(1);
    insta::assert_snapshot!(drawn_at(&View::from(&app), 40, 16));
}

#[test]
fn the_composer_draws_a_dim_rounded_field_with_a_steer_arrow() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let view = view(&blocks, &status);
    let frame = probe_at(&view, 64, 12);
    // The frame recedes: its corners and edges are the same dim ink.
    let dim = hue(Role::Dim);
    assert_eq!(frame.hue(1, 7), dim);
    assert_eq!(frame.hue(1, 8), dim);
    assert_eq!(frame.hue(62, 8), dim);
    // The action speaks: the control is the field's only colour.
    let arrow = frame.row(8).chars().position(|cell| cell == '→');
    assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(Role::Steer)));
    assert_ne!(hue(Role::Steer), dim);
    // The corners are rounded and the edges straight.
    assert!(frame.row(7).trim().starts_with('╭') && frame.row(7).trim().ends_with('╮'));
    assert!(frame.row(9).trim().starts_with('╰') && frame.row(9).trim().ends_with('╯'));
}

/// A command the person ran is headed by itself and shows what it printed at
/// the level that hides a model's output: both are what they asked for, so the
/// command is said once and the output is not behind a key.
#[test]
fn a_command_the_person_ran_is_said_once_and_shows_its_output() {
    let mut ran = finished("src\nCargo.toml\nREADME.md");
    ran.description = "ls".to_owned();
    ran.command = "ls".to_owned();
    ran.person = true;
    ran.expanded = true;
    let blocks = vec![Block::Tool(ran)];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 48, 20);
    assert_eq!(drawn.matches("ls").count(), 1, "{drawn}");
    for line in ["src", "Cargo.toml", "README.md"] {
        assert!(drawn.contains(line), "{line} is shown\n{drawn}");
    }
    assert!(
        !drawn.contains('↳'),
        "no second row for the command\n{drawn}"
    );
    insta::assert_snapshot!(drawn);

    // The model's own command at the same level shows neither.
    let blocks = vec![Block::Tool(finished("src\nCargo.toml\nREADME.md"))];
    let quiet = drawn_at(&view(&blocks, &Status::Idle), 48, 20);
    assert!(
        quiet.contains("cargo test") && !quiet.contains("README.md"),
        "{quiet}"
    );
}

/// The files a line named are a row each under the turn, in the way a skill the
/// person loaded is a row and not the skill: the reader is told what the model
/// was given, not handed all of it.
#[test]
fn the_files_a_line_named_are_a_row_each_under_it() {
    let blocks = vec![Block::User {
        text: "explain the entrypoint".to_owned(),
        ran: true,
        files: vec![
            servo_agent_plugin_sdk::MentionedFile::new("src/main.rs", 120),
            servo_agent_plugin_sdk::MentionedFile::new("notes.txt", 1),
            servo_agent_plugin_sdk::MentionedFile::new("src/limit.rs", 5)
                .with_range(Some(servo_agent_plugin_sdk::LineRange::new(22, 26))),
            servo_agent_plugin_sdk::MentionedFile::new("#123", 4)
                .with_kind(MentionKind::Issue)
                .with_title(Some("Crash on \u{202e}startup".to_owned())),
            servo_agent_plugin_sdk::MentionedFile::new("#45", 0)
                .with_kind(MentionKind::PullRequest)
                .with_title(Some("Add a retry to every request that fails".to_owned())),
            servo_agent_plugin_sdk::MentionedFile::new(
                "a/very/deep/directory/tree/that/goes/on/and/on/file.rs",
                7,
            ),
        ],
        attachments: Vec::new(),
        marks: Vec::new(),
        agents: Vec::new(),
    }];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 48, 17);
    assert!(drawn.contains("◆ explain the entrypoint"), "{drawn}");
    assert!(drawn.contains("File · src/main.rs, 120 lines"), "{drawn}");
    assert!(drawn.contains("File · notes.txt, 1 line\n"), "{drawn}");
    assert!(
        drawn.contains("File · src/limit.rs, lines 22-26"),
        "{drawn}"
    );
    assert!(drawn.contains("Issue · #123 Crash on"), "{drawn}");
    assert!(!drawn.contains('\u{202e}'), "{drawn}");
    assert!(drawn.contains("PR · #45 Add a retry"), "{drawn}");
    assert!(
        drawn.contains("File · a/very/deep/di…nd/on/file.rs, 7 lines"),
        "{drawn}"
    );
    insta::assert_snapshot!(drawn);
}

/// An issue is marked in the color of how it stands, or as a file is until that is known, in a
/// project that has some. Elsewhere it is plain text.
#[test]
fn an_issue_is_marked_where_there_are_issues() {
    let draft = crate::input::Draft {
        text: "fix #123 with @a.rs, #7, #0".to_owned(),
        ..crate::input::Draft::default()
    };
    let file = (within(14, 20), Role::Steer);
    let marks = |numbers: &crate::numbers::Numbers| {
        let mut marks = prompt_marks(&draft, &[], &[], numbers);
        marks.sort_by_key(|(range, _)| range.start);
        marks
    };
    let mut numbers = crate::numbers::Numbers::default();
    assert_eq!(marks(&numbers), std::slice::from_ref(&file));
    let row = servo_agent_plugin_sdk::Completion::new("123", "merged PR");
    let row = row.with_state(Some(GithubState::Merged));
    numbers.offer("", servo_agent_plugin_sdk::Completions::new(vec![row]));
    assert_eq!(
        marks(&numbers),
        [
            (within(4, 8), Role::GithubMerged),
            file,
            (within(21, 23), Role::Steer)
        ]
    );
}

/// The number of an issue has the color of how it stood when it was sent, in the words of the
/// turn and in its row. The rest of the row stays dim.
#[test]
fn a_sent_number_has_the_color_of_its_state() {
    let file = |path: &str, state| {
        servo_agent_plugin_sdk::MentionedFile::new(path, 1)
            .with_kind(MentionKind::PullRequest)
            .with_title(Some("Add retry".to_owned()))
            .with_state(state)
    };
    let mut block = turn("see #45 and #7, not #8");
    if let Block::User { files, .. } = &mut block {
        files.push(file("#45", Some(GithubState::Merged)));
        files.push(file("#7", Some(GithubState::Closed)));
        files.push(file("#8", None));
    }
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    let ink = Ink::new(&palette);
    let mut drawn = Vec::new();
    block_lines(
        &mut drawn,
        &block,
        60,
        ink,
        CommandLevel::default(),
        0,
        false,
    );
    let said = |role: Role| {
        let tone = palette.style(role).fg;
        let spans = drawn.iter().flat_map(|line| &line.spans);
        let spans = spans.filter(|span| span.style.fg == tone);
        spans.map(|span| span.content.as_ref()).collect::<Vec<_>>()
    };
    assert_eq!(said(Role::GithubMerged), ["#45", "#45"]);
    assert_eq!(said(Role::GithubClosed), ["#7", "#7"]);
    let dim = said(Role::Dim);
    assert!(
        dim.contains(&"PR · ") && dim.contains(&" Add retry"),
        "{dim:?}"
    );
}

/// A byte range, spelled so that a list of one is not mistaken for a range of
/// indexes.
fn within(start: usize, end: usize) -> Range<usize> {
    start..end
}

/// A paste stands out from what was typed around it: the placeholder too large
/// to show is purple, as is any text that arrived as a paste.
#[test]
fn a_paste_is_drawn_purple_among_the_words_typed_around_it() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let mut view = view(&blocks, &status);
    view.prompt = "read [Pasted 42 lines] now";
    view.cursor = view.prompt.len();
    view.marks = vec![(within(5, 22), Role::Paste)];
    let frame = probe_at(&view, 64, 12);
    let row = frame.row(8);
    let at = |word: &str| {
        row.chars()
            .position(|cell| cell == word.chars().next().unwrap())
    };
    let label = row.find("[Pasted").expect("the label is drawn");
    let label = row[..label].chars().count();
    assert_eq!(frame.hue(label, 8), hue(Role::Paste));
    assert_eq!(
        frame.hue(label + 16, 8),
        hue(Role::Paste),
        "its last character"
    );
    let typed = at("r").expect("the words before it are drawn");
    assert_eq!(
        frame.hue(typed, 8),
        hue(Role::Prose),
        "typed text keeps the prose ink"
    );
    assert_eq!(
        frame.hue(label + 17 + 1, 8),
        hue(Role::Prose),
        "and so do the words after"
    );
}

/// Only the syntax the surface acts on is marked, and a paste is opaque text:
/// a slash or an `@` that arrived in one means nothing.
#[test]
fn prompt_marks_follow_typed_syntax_and_treat_pastes_as_text() {
    let draft = |text: &str, pasted: Vec<Range<usize>>| crate::input::Draft {
        text: text.to_owned(),
        pasted,
        ..crate::input::Draft::default()
    };
    assert_eq!(
        prompt_marks(
            &draft("/help jobs", Vec::new()),
            &[],
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(0, 5), Role::Accent)]
    );
    assert_eq!(
        prompt_marks(
            &draft("read @src/main.rs now", Vec::new()),
            &[],
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(5, 17), Role::Steer)]
    );
    assert_eq!(
        prompt_marks(
            &draft("!rg @src", Vec::new()),
            &[],
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(0, 1), Role::Shell)],
        "only the typed `!` is syntax; the `@` after it is a shell argument"
    );
    assert_eq!(
        prompt_marks(
            &draft("@src /help", vec![within(0, 4), within(5, 10)]),
            &[],
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(0, 4), Role::Paste), (within(5, 10), Role::Paste),]
    );
    assert_eq!(
        prompt_marks(
            &draft("hi @src/x", vec![within(3, 9)]),
            &[],
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(3, 9), Role::Paste)]
    );
}

/// A mid-prompt slash word takes the accent role only when it names a skill,
/// and only while it was typed: a path or a paste is ordinary text.
#[test]
fn prompt_marks_colour_a_mid_prompt_skill() {
    let draft = |text: &str, pasted: Vec<Range<usize>>| crate::input::Draft {
        text: text.to_owned(),
        pasted,
        ..crate::input::Draft::default()
    };
    let candidates = vec![
        Candidate {
            name: "okf".to_owned(),
            kind: Kind::Skill,
            ..Candidate::default()
        },
        Candidate {
            name: "review".to_owned(),
            aliases: vec!["rev".to_owned()],
            kind: Kind::Skill,
            ..Candidate::default()
        },
        Candidate {
            name: "help".to_owned(),
            kind: Kind::Command,
            ..Candidate::default()
        },
    ];
    assert_eq!(
        prompt_marks(
            &draft("Load the /okf asd", Vec::new()),
            &candidates,
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(9, 13), Role::Accent)]
    );
    assert_eq!(
        prompt_marks(
            &draft("use /rev and /okf now", Vec::new()),
            &candidates,
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(4, 8), Role::Accent), (within(13, 17), Role::Accent)],
        "a skill answers by alias too"
    );
    assert_eq!(
        prompt_marks(
            &draft("open /tmp/okf or /ok", Vec::new()),
            &candidates,
            &[],
            &crate::numbers::Numbers::default()
        ),
        Vec::new(),
        "a path and an unfinished skill are plain text"
    );
    assert_eq!(
        prompt_marks(
            &draft("Load /okf", vec![within(5, 10)]),
            &candidates,
            &[],
            &crate::numbers::Numbers::default()
        ),
        vec![(within(5, 10), Role::Paste)],
        "a pasted skill is text"
    );
}

#[test]
fn the_typed_slash_command_and_mentions_are_drawn_in_their_roles() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let mut view = view(&blocks, &status);
    view.prompt = "read @src/main.rs now";
    view.cursor = view.prompt.len();
    view.marks = vec![(within(5, 17), Role::Steer)];
    let frame = probe_at(&view, 64, 12);
    let row = frame.row(8);
    let col = |needle: &str| row[..row.find(needle).unwrap()].chars().count();
    let mention = col("@src/main.rs");
    assert_eq!(frame.hue(col("read"), 8), hue(Role::Prose));
    assert_eq!(frame.hue(mention, 8), hue(Role::Steer), "the `@`");
    assert_eq!(
        frame.hue(mention + "@src/main.rs".len() - 1, 8),
        hue(Role::Steer),
        "the whole mention"
    );
    assert_eq!(frame.hue(col("now"), 8), hue(Role::Prose));

    view.prompt = "/help jobs";
    view.cursor = view.prompt.len();
    view.marks = vec![(within(0, 5), Role::Accent)];
    let frame = probe_at(&view, 64, 12);
    let row = frame.row(8);
    let slash = row[..row.find("/help").unwrap()].chars().count();
    assert_eq!(frame.hue(slash, 8), hue(Role::Accent), "the command");
    assert_eq!(frame.hue(slash + "/help".len() - 1, 8), hue(Role::Accent));
    assert_eq!(
        frame.hue(slash + "/help jobs".len() - 1, 8),
        hue(Role::Prose),
        "the argument is ordinary text"
    );
}

/// A paste the field cuts off keeps its purple through the ellipsis.
#[test]
fn a_truncated_paste_is_still_purple() {
    let palette = palette();
    let marks = [(within(0, 18), palette.style(Role::Paste))];
    assert_eq!(
        style_at(14, &marks),
        Some(palette.style(Role::Paste)),
        "the ellipsis takes the ink of the character it stands in for"
    );
    assert_eq!(
        style_at(18, &marks),
        None,
        "text past the paste keeps the plain ink"
    );
}

/// Shell mode turns the field's outline and its action orange.
#[test]
fn shell_mode_colours_the_field_and_the_arrow() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let mut view = view(&blocks, &status);
    view.prompt = "!ls";
    view.cursor = view.prompt.len();
    view.marks = vec![(within(0, 1), Role::Shell)];
    view.shell = true;
    let frame = probe_at(&view, 64, 12);
    let orange = hue(Role::Shell);
    assert_eq!(frame.hue(1, 7), orange, "the top corner");
    assert_eq!(frame.hue(1, 8), orange, "the left edge");
    assert_eq!(frame.hue(62, 8), orange, "the right edge");
    let arrow = frame.row(8).chars().position(|cell| cell == '→');
    assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(orange));
    let bang = frame.row(8).chars().position(|cell| cell == '!');
    assert_eq!(
        bang.map(|x| frame.hue(x, 8)),
        Some(orange),
        "the `!` itself"
    );
    assert!(!frame.row(8).contains("Steer"));
    assert!(!frame.row(8).contains("Queue"));
}

/// A placeholder cut across rows by the wrap is dim on every row, because each
/// row is asked which of its bytes the placeholder covers.
#[test]
fn the_rows_of_a_wrapped_prompt_know_where_they_start() {
    assert_eq!(prompt_offsets("abcdef\nxy", 4), vec![0, 4, 7]);
    assert_eq!(prompt_offsets("", 4), vec![0]);
    let dim = Style::default().add_modifier(Modifier::DIM);
    let styled = |spans: Vec<Span<'static>>| {
        spans
            .into_iter()
            .map(|span| (span.content.into_owned(), span.style == dim))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        styled(marked("abcd", 0, &[within(2, 9)], dim)),
        vec![("ab".to_owned(), false), ("cd".to_owned(), true)]
    );
    assert_eq!(
        styled(marked("ef", 4, &[within(2, 9)], dim)),
        vec![("ef".to_owned(), true)]
    );
    assert_eq!(
        styled(marked("xy", 7, &[within(2, 9)], dim)),
        vec![("xy".to_owned(), true)]
    );
    assert_eq!(
        styled(marked("abcd", 0, &[], dim)),
        vec![("abcd".to_owned(), false)]
    );
    assert_eq!(
        styled(marked("", 0, &[], dim)),
        vec![(String::new(), false)]
    );
}

#[test]
fn an_empty_field_offers_a_dim_send_control() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let mut view = view(&blocks, &status);
    view.prompt = "";
    view.cursor = 0;
    let frame = probe_at(&view, 64, 12);
    let arrow = frame.row(8).chars().position(|cell| cell == '→');
    assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(Role::Dim)));
}

#[test]
fn a_turn_in_flight_offers_a_steer_arrow_when_enter_steers() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    let view = view(&blocks, &status);
    let frame = probe_at(&view, 64, 12);
    // A line sent now joins the running turn, and the control says so in blue.
    let row = frame.row(8);
    let arrow = row.chars().position(|cell| cell == '→');
    assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(Role::Steer)));
    assert!(row.contains("Steer →"), "{row}");
    // The other key only shows on the status row while it means something, and
    // it names what `Enter` does not.
    assert!(frame.row(11).contains("Ctrl+Enter Queue"));
}

#[test]
fn a_turn_in_flight_offers_a_queue_arrow_when_enter_queues() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    let view = View {
        submit_while_running: SubmitWhileRunning::Queue,
        ..view(&blocks, &status)
    };
    let frame = probe_at(&view, 64, 12);
    // A line sent now waits its turn, and the control says so in orange.
    let row = frame.row(8);
    let arrow = row.chars().position(|cell| cell == '→');
    assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(Role::Queued)));
    assert!(row.contains("Queue →"), "{row}");
    assert!(frame.row(11).contains("Ctrl+Enter Steer"));
}

/// A terminal that cannot tell Ctrl+Enter from Enter never delivers it, so the
/// hint names the key it can: Alt+Enter (Option+Enter on a Mac), which is sent as
/// an escape and an Enter.
#[test]
fn the_alternate_key_hint_names_alt_enter_where_ctrl_enter_cannot_be_sent() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    let view = View {
        enhanced_keys: false,
        ..view(&blocks, &status)
    };
    let frame = probe_at(&view, 64, 12);
    let row = frame.row(11);
    assert!(row.contains(&format!("{ALT}+Enter Queue")), "{row}");
    assert!(!row.contains("Ctrl+Enter"), "{row}");
}

/// On a terminal that reports a held modifier the control follows the key: with
/// Ctrl or Option down the line does the other thing, and the word and the tone
/// say so, in each setting.
#[test]
fn the_arrow_shows_the_other_mode_while_the_modifier_is_held() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    for (mode, held, word, role) in [
        (
            SubmitWhileRunning::Steer,
            false,
            "Steer \u{2192}",
            Role::Steer,
        ),
        (
            SubmitWhileRunning::Steer,
            true,
            "Queue \u{2192}",
            Role::Queued,
        ),
        (
            SubmitWhileRunning::Queue,
            false,
            "Queue \u{2192}",
            Role::Queued,
        ),
        (
            SubmitWhileRunning::Queue,
            true,
            "Steer \u{2192}",
            Role::Steer,
        ),
    ] {
        let view = View {
            submit_while_running: mode,
            alternate_held: held,
            ..view(&blocks, &status)
        };
        let frame = probe_at(&view, 64, 12);
        let row = frame.row(8);
        let arrow = row.chars().position(|cell| cell == '\u{2192}');
        assert!(row.contains(word), "{mode} held={held}: {row}");
        assert_eq!(
            arrow.map(|x| frame.hue(x, 8)),
            Some(hue(role)),
            "{mode} held={held}"
        );
    }
}

/// A terminal that does not report keys in full never says a modifier is held,
/// so a word on the control could not follow the key: it draws the arrow in
/// `Enter`'s tone and nothing else, and the field keeps the room the word
/// would have taken.
#[test]
fn a_terminal_that_cannot_report_a_held_modifier_gets_the_arrow_and_no_word() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    for (mode, role) in [
        (SubmitWhileRunning::Steer, Role::Steer),
        (SubmitWhileRunning::Queue, Role::Queued),
    ] {
        let view = View {
            submit_while_running: mode,
            enhanced_keys: false,
            ..view(&blocks, &status)
        };
        let frame = probe_at(&view, 64, 12);
        let row = frame.row(8);
        assert!(
            !row.contains("Steer") && !row.contains("Queue"),
            "{mode}: {row}"
        );
        let arrow = row.chars().position(|cell| cell == '\u{2192}');
        assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(role)), "{mode}");
    }
}

/// With nothing running the line starts a turn, so the mode has nothing to say:
/// the arrow is a plain blue one and the status row has no alternate key.
#[test]
fn an_idle_surface_has_no_word_for_what_enter_will_do() {
    for mode in SubmitWhileRunning::ALL {
        let blocks = vec![turn("run the tests")];
        let status = Status::Idle;
        let view = View {
            submit_while_running: mode,
            ..view(&blocks, &status)
        };
        let frame = probe_at(&view, 64, 12);
        let row = frame.row(8);
        let arrow = row.chars().position(|cell| cell == '→');
        assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(Role::Steer)));
        assert!(!row.contains("Steer") && !row.contains("Queue"), "{row}");
        assert!(!frame.row(11).contains("Ctrl+Enter"), "{mode}");
    }
}

/// A surface at work says so on its own reserved row directly above the
/// field, beside the mark, and the status row at 60 columns is free to spend
/// itself on the model and the keys.
#[test]
fn a_running_surface_says_so_above_the_field() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    let frame = probe_at(&view(&blocks, &status), 60, 12);
    let row = frame.row(11);
    assert!(row.contains("Sonnet 5"), "the model leads: {row}");
    for key in ["Ctrl+O Browse", "Ctrl+Enter Queue"] {
        assert!(row.contains(key), "{key:?} is off the row: {row}");
    }
    // What a row that names the model cannot pay for is a key, not the name.
    assert!(
        !row.contains("Shift+Enter Newline"),
        "the first hint to go stays on the row: {row}"
    );
    assert!(!row.contains("ready"), "no word for idle: {row}");
    let prompt = (0..12)
        .find(|&y| frame.row(y).contains('╭'))
        .expect("the field has a top border");
    let readout = frame.row(prompt - 1);
    assert!(
        readout.contains("Executing") && readout.contains('◜'),
        "the word is the mark's and sits directly above the field: {readout:?}"
    );
    for y in 1..prompt - 1 {
        assert!(
            !frame.row(y).contains("Executing"),
            "the transcript does not carry the activity row: {:?}",
            frame.row(y)
        );
    }
}

/// The activity row is chrome, not a transcript block: scrolling away freezes
/// the transcript above it while the turn's word stays directly over the field.
#[test]
fn the_activity_row_stays_above_the_field_while_the_transcript_scrolls() {
    let blocks: Vec<Block> = (1..=30).map(|n| turn(&format!("question {n}"))).collect();
    let mut view = view(&blocks, &Status::Executing);
    view.scroll = 6;
    view.follow = false;
    let (drawn, settled) = drawn_settled(&view, 60, 14);
    let rows: Vec<&str> = drawn.lines().collect();
    let prompt = rows
        .iter()
        .position(|row| row.contains('╭'))
        .expect("the field has a top border");
    let readout = rows[prompt - 1];
    assert!(
        readout.contains("Executing") && readout.contains('◜'),
        "the activity row stays directly above the field: {readout:?}"
    );
    assert!(settled.frozen.is_some(), "the reader was scrolled away");
    let following = self::view(&blocks, &Status::Executing);
    let following_frame = drawn_at(&following, 60, 14);
    let following_rows: Vec<&str> = following_frame.lines().collect();
    let following_prompt = following_rows
        .iter()
        .position(|row| row.contains('╭'))
        .expect("the field has a top border");
    assert_eq!(
        prompt, following_prompt,
        "following does not move the field or its activity row"
    );
    assert!(following_rows[following_prompt - 1].contains("Executing"));
}

/// The row teaches the keys of whatever has the keyboard, so a picker holding
/// the whole surface says how to move through it and how to leave it.
#[test]
fn a_picker_teaches_the_keys_it_answers_to() {
    let status = Status::Idle;
    let mut view = view(&[], &status);
    let open = crate::picker::Picker::new("Resume which session?", vec![PickItem::new("one")], 3);
    view.picker = Some(&open);
    let drawn = drawn_at(&view, 80, 10);
    let row = drawn.lines().last().unwrap_or_default();
    for key in ["↑↓ Move", "Enter Choose", "Esc Close"] {
        assert!(row.contains(key), "{key:?} is off the row: {row}");
    }
    assert!(
        !row.contains("Newline"),
        "the field's keys step back: {row}"
    );
}

#[test]
fn the_idle_status_row_leaves_the_queue_key_out() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let frame = probe_at(&view(&blocks, &status), 64, 12);
    let row = frame.row(11);
    assert!(!row.contains("Ctrl+Enter"), "{row}");
    assert!(row.contains("Shift+Enter Newline"), "{row}");
    assert!(row.contains("Ctrl+O Browse"), "{row}");
}

#[test]
fn a_token_count_reads_at_a_glance() {
    assert_eq!(count(999), "999");
    assert_eq!(count(1_000), "1.0k");
    assert_eq!(count(34_567), "34.6k");
    assert_eq!(count(345_678), "346k");
}

/// The frame is drawn from the app rather than from a second copy of its
/// state: every field the surface reads is the app's own, so a draw cannot
/// show a line or a status the app has already moved past.
#[test]
fn the_view_of_an_app_is_the_state_the_app_is_in() {
    let mut app = crate::app::App::new(
        "claude-sonnet-5".to_owned(),
        crate::history::History::at(None),
    );
    app.input.insert("run the tests");
    app.status = Status::Stopping;
    app.plugin_status = Some("Waiting for you to unlock the keychain".to_owned());
    let view = View::from(&app);
    assert_eq!(
        view.plugin_status,
        Some("Waiting for you to unlock the keychain")
    );
    assert!(
        view.hide_timers,
        "the view withholds clocks while the keychain waits"
    );
    assert_eq!(view.prompt, "run the tests");
    assert_eq!(
        view.cursor,
        "run the tests".len(),
        "the caret comes with it"
    );
    assert_eq!(view.model, "claude-sonnet-5");
    assert_eq!(
        view.cwd, app.cwd,
        "the title names the session's own directory"
    );
    assert_eq!(view.facts, Facts::of(&app));
    assert_eq!(view.status.activity().as_deref(), Some("Stopping"));
    assert_eq!(view.scroll, 0);
    assert!(view.follow, "a fresh app follows the newest row");
    assert!(view.queued.is_empty());
    assert_eq!(view.commands, app.commands);
    assert!(
        view.menu.is_none(),
        "a line that is not a command has no list"
    );
    assert!(view.picker.is_none());
    assert_eq!(view.ticks, 0);
    assert_eq!(
        view.palette.style(Role::Accent),
        app.palette.style(Role::Accent),
        "the frame is drawn in the app's own palette"
    );
    assert!(
        view.cache.is_some(),
        "the app keeps the transcript it drew last"
    );
    assert_eq!(view.dirty, app.dirty);
}

/// The second attempt at a request, sent `wait` from now.
fn retrying(of: Option<u32>, wait: Option<Duration>, reason: Option<&str>) -> Status {
    Status::Retrying(crate::app::Retry {
        attempt: 2,
        of,
        at: wait.map(|wait| std::time::Instant::now() + wait),
        reason: reason.map(str::to_owned),
    })
}

/// The activity row, which is the one with `Retrying` in it.
fn retry_row(status: &Status, width: u16) -> String {
    let mut view = view(&[], status);
    view.turn_ms = Some(72_000);
    let drawn = drawn_at(&view, width, 14);
    drawn
        .lines()
        .find(|row| row.contains("Retrying"))
        .unwrap_or_else(|| panic!("the retry is drawn: {drawn:?}"))
        .trim()
        .to_owned()
}

/// What Servo is doing and when it will do it come first; the reason follows, and
/// is what a narrower terminal cuts and then leaves out. The clock outlasts it.
#[test]
fn a_retry_counts_down_and_says_why_in_the_room_there_is() {
    // Half a second under the minute, so a slow run still rounds up to it.
    let wait = Some(Duration::from_millis(59_900));
    let status = retrying(Some(6), wait, Some("slow down, too many requests"));
    let doing = "Retrying in 60s, attempt 2 of 6";

    let wide = retry_row(&status, 90);
    assert!(
        wide.contains(&format!("{doing}: slow down, too many requests")),
        "{wide:?}"
    );
    assert!(wide.ends_with("1m 12s"), "{wide:?}");

    let cut = retry_row(&status, 60);
    assert!(cut.contains(&format!("{doing}: slow down,")), "{cut:?}");
    assert!(cut.contains('…'), "{cut:?}");
    assert!(cut.ends_with("1m 12s"), "{cut:?}");

    let bare = retry_row(&status, 50);
    assert!(bare.contains(doing), "{bare:?}");
    assert!(!bare.contains("slow"), "{bare:?}");
    assert!(bare.ends_with("1m 12s"), "{bare:?}");
}

/// Once the wait is over the attempt is out, and there is nothing to count.
#[test]
fn a_retry_that_was_sent_or_has_no_known_time_counts_nothing() {
    for wait in [Some(Duration::ZERO), None] {
        let row = retry_row(&retrying(Some(6), wait, Some("HTTP 503")), 90);
        assert!(
            row.contains("Retrying, attempt 2 of 6: HTTP 503"),
            "{row:?}"
        );
    }
}

/// A box or a plugin that takes the row over takes all of it: the reason for a
/// retry is not said after someone else's words.
#[test]
fn a_reason_is_not_said_after_another_label() {
    let status = retrying(Some(6), None, Some("slow down, too many requests"));
    let mut view = view(&[], &status);
    view.plugin_status = Some("Waiting for you to unlock the keychain");
    let drawn = drawn_at(&view, 100, 14);
    assert!(
        drawn.contains("Waiting for you to unlock the keychain"),
        "{drawn:?}"
    );
    assert!(!drawn.contains("slow down"), "{drawn:?}");
}

/// A retry and a stop are states of the turn, and the transcript is where the
/// surface says which one it is in: it says them under the newest block, in the
/// column the marks hang in, and the status row goes on naming the model and
/// the keys that act on the turn.
#[test]
fn a_retry_and_a_stop_say_themselves_above_the_field() {
    for (status, said) in [
        (retrying(None, None, None), "Retrying, attempt 2"),
        (Status::Stopping, "Stopping"),
    ] {
        let view = view(&[], &status);
        let drawn = drawn_at(&view, 80, 14);
        let rows: Vec<&str> = drawn.lines().collect();
        let prompt = rows
            .iter()
            .position(|row| row.contains('╭'))
            .expect("the field has a top border");
        let at = rows
            .iter()
            .position(|row| row.contains(said))
            .unwrap_or_else(|| panic!("{said:?} is drawn: {drawn:?}"));
        assert_eq!(
            at,
            prompt - 1,
            "{said:?} is the activity row directly above the field: {drawn:?}"
        );
        assert!(
            !rows.last().is_some_and(|row| row.contains(said)),
            "{said:?} is the turn's word rather than the status row's: {drawn:?}"
        );
    }
}

/// Output the surface printed on the model's behalf is markdown like a reply,
/// because it is prose rather than a command's result.
#[test]
fn an_output_block_is_drawn_as_markdown() {
    let blocks = vec![Block::Output(
        "# Heading\n\n```\nlet x = 1;\n```\n".to_owned(),
    )];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 60, 14);
    assert!(drawn.contains("Heading"), "{drawn}");
    assert!(drawn.contains("let x = 1;"), "{drawn}");
}

/// A command's aside is read at a glance, so a short one is said in
/// milliseconds and a long one does not ask the reader to divide.
#[test]
fn a_command_says_what_it_cost_in_the_unit_a_person_would_use() {
    let mut tool = finished("");
    tool.exit = Some(0);
    tool.output_path = None;
    tool.duration_ms = Some(900);
    assert_eq!(tool.summary(), "900ms");
    tool.duration_ms = Some(1_400);
    assert_eq!(tool.summary(), "1.4s");
    tool.duration_ms = Some(65_000);
    assert_eq!(tool.summary(), "1m 05s");
    // A command with nothing to report — it worked, and it was not timed —
    // leaves no empty aside beside its mark.
    tool.duration_ms = None;
    assert_eq!(tool.summary(), "");
    let drawn = rendered_tool(tool, 40, level());
    let mark = drawn.first().expect("the command is drawn");
    assert!(
        !mark.ends_with(' '),
        "nothing is left dangling after the mark: {mark:?}"
    );
}

/// A command's output is clipped to its row, so the end of a line that does
/// not fit is said with an ellipsis rather than dropped in silence.
#[test]
fn an_output_line_too_long_for_its_row_is_cut_with_an_ellipsis() {
    let long = format!("{}\n", "z".repeat(120));
    let mut tool = finished(&long);
    tool.state = ToolState::Failed;
    tool.exit = Some(101);
    let drawn = rendered_tool(tool, 30, level());
    let said = drawn.join("\n");
    let cut = drawn
        .iter()
        .find(|line| line.contains('…'))
        .unwrap_or_else(|| panic!("the line is cut, and says so: {said:?}"));
    assert!(
        cut.ends_with('…'),
        "the cut is at the end of the row: {cut:?}"
    );
    assert!(
        !said.contains(&"z".repeat(60)),
        "the line is cut rather than wrapped: {said:?}"
    );
}

/// A problem wider than the row keeps hanging in the body's column: the rows
/// under the first are the same object as it, not new marks.
#[test]
fn a_failure_wider_than_the_row_hangs_in_the_body_column() {
    let problem = "the provider answered with something that is not a stream, \
                       and the session cannot go on until it does";
    let blocks = vec![Block::Failure {
        problem: problem.to_owned(),
        hint: "try the same turn again".to_owned(),
    }];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 40, 20);
    let rows: Vec<&str> = drawn.lines().collect();
    let first = rows
        .iter()
        .position(|row| row.contains("Error:"))
        .expect("the problem is said");
    assert!(
        rows[first + 1].starts_with(&" ".repeat(MARK)),
        "the next row is the same problem: {:?}",
        rows[first]
    );
    assert!(
        !rows[first + 1].contains(FAULT),
        "one mark for one failure: {:?}",
        rows[first + 1]
    );
    assert_eq!(
        rows.iter().filter(|row| row.contains("Hint:")).count(),
        1,
        "{drawn}"
    );
}

/// A command written on two lines keeps its second line under the mark
/// column rather than in it, so the mark column stays one mark wide.
#[test]
fn a_command_that_spans_two_lines_hangs_the_second_under_the_first() {
    let mut tool = finished("ok\n");
    tool.command = "cargo test\n  --workspace".to_owned();
    tool.expanded = true;
    let drawn = rendered_tool(tool, 40, level());
    let continued = drawn
        .iter()
        .find(|line| line.contains("--workspace"))
        .unwrap_or_else(|| panic!("the second line is drawn: {drawn:?}"));
    assert_eq!(
        continued.chars().take(MARK).collect::<String>(),
        " ".repeat(MARK),
        "the continuation is indented to the body's column: {continued:?}"
    );
}

fn pure_thought(ms: u64, reasoning: &str) -> Block {
    Block::Reply {
        reasoning: reasoning.to_owned(),
        text: String::new(),
        running: false,
        thought: Some(Duration::from_millis(ms)),
        thinking: false,
    }
}

fn running_tool() -> Tool {
    let mut tool = finished("");
    tool.state = ToolState::Running;
    tool.exit = None;
    tool.output.clear();
    tool.output_head.clear();
    tool.output_path = None;
    tool.expanded = false;
    tool.started = None;
    tool
}

/// What a failed command printed is in the way of a reader who has the answer. It is one
/// key away.
#[test]
fn a_failed_command_folds_and_opens_as_one_that_failed() {
    let mut failed = finished("no such file\n");
    failed.state = ToolState::Failed;
    failed.exit = Some(2);
    let blocks = vec![pure_thought(1_200, "Look first."), Block::Tool(failed)];
    let status = Status::Idle;
    let mut screen = view(&blocks, &status);
    screen.transcript = TranscriptVerbosity::Condensed;
    let closed = drawn_at(&screen, 80, 16);
    assert!(
        closed.contains("Thought for 1.2s, then: run the tests"),
        "{closed}"
    );
    assert!(!closed.contains("no such file"), "{closed}");
    let first = group_open(0);
    screen.opened = &first;
    let open = drawn_at(&screen, 80, 16);
    for part in ["✗", "(exit 2)", "no such file"] {
        assert!(open.contains(part), "{part}: {open}");
    }
}

/// A closed group of pure thinking and clean commands is one line in the
/// condensed transcript: the detail is folded, and the sentence says what it
/// added up to.
#[test]
fn a_closed_group_folds_into_one_summary_row() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
    ];
    let status = Status::Idle;
    let mut screen = view(&blocks, &status);
    screen.transcript = TranscriptVerbosity::Condensed;
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 1.2s, then: run the tests"),
        "one row reports both halves: {drawn}"
    );
    assert!(!drawn.contains("cargo test"), "{drawn}");
    assert!(!drawn.contains("The suite is slow"), "{drawn}");
    assert_eq!(
        drawn.matches("Thought for").count(),
        1,
        "the summary is the only row: {drawn}"
    );
}

#[test]
fn a_folded_group_counts_the_background_jobs_it_started() {
    let mut call = finished("job-1\njob-2\n");
    call.background_jobs = 2;
    let blocks = vec![
        pure_thought(1_200, "Run both suites in the background."),
        Block::Tool(call),
    ];
    let status = Status::Idle;
    let mut screen = view(&blocks, &status);
    screen.transcript = TranscriptVerbosity::Condensed;
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 1.2s and started 2 background jobs"),
        "{drawn}"
    );
    assert!(!drawn.contains("ran 1 command"), "{drawn}");
    assert!(!drawn.contains("cargo test"), "{drawn}");
}

/// A group in the turn still in flight keeps its newest action drawn
/// normally, and folds only the action before it; when the turn ends the
/// whole group settles into the one line.
#[test]
fn a_group_keeps_the_current_action_visible_until_the_turn_ends() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(running_tool()),
    ];
    let executing = Status::Executing;
    let mut screen = view(&blocks, &executing);
    screen.transcript = TranscriptVerbosity::Condensed;
    let active = drawn_at(&screen, 80, 16);
    assert!(active.contains("Thought for 1.2s"), "{active}");
    assert!(
        !active.contains("and ran"),
        "the running call is not settled: {active}"
    );
    assert!(
        active.contains("cargo test"),
        "the current action is normal: {active}"
    );
    assert!(!active.contains("The suite is slow"), "{active}");

    let settled = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
    ];
    let idle = Status::Idle;
    let mut screen = view(&settled, &idle);
    screen.transcript = TranscriptVerbosity::Condensed;
    let closed = drawn_at(&screen, 80, 16);
    assert!(
        closed.contains("Thought for 1.2s, then: run the tests"),
        "{closed}"
    );
    assert!(!closed.contains("cargo test"), "{closed}");
}

/// A finished turn's tail group is history as soon as the next turn starts,
/// even before that turn has streamed its first action. Only the turn in
/// flight has a current action to show.
#[test]
fn a_prior_turns_group_folds_when_the_next_turn_starts() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
    ];
    let working = Status::Working;
    let mut screen = view(&blocks, &working);
    screen.transcript = TranscriptVerbosity::Condensed;
    screen.turn_start = blocks.len();
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 1.2s, then: run the tests"),
        "the prior turn is folded before the next action: {drawn}"
    );
    assert!(!drawn.contains("cargo test"), "{drawn}");

    let next = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
        Block::Tool(running_tool()),
    ];
    let mut screen = view(&next, &working);
    screen.transcript = TranscriptVerbosity::Condensed;
    screen.turn_start = blocks.len();
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 1.2s, then: run the tests"),
        "the prior turn folds into the new group's summary: {drawn}"
    );
    assert!(
        drawn.contains("cargo test"),
        "the new action is normal: {drawn}"
    );
}

/// Opening a folded group replaces nothing: the summary stays and every
/// member comes back in the normal full layout.
#[test]
fn an_expanded_group_shows_the_summary_and_its_members() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
    ];
    let status = Status::Idle;
    let mut screen = view(&blocks, &status);
    screen.transcript = TranscriptVerbosity::Condensed;
    let first = group_open(0);
    screen.opened = &first;
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 1.2s, then: run the tests"),
        "the summary heads the group: {drawn}"
    );
    assert!(
        drawn.contains("Thought for 1.2s") && drawn.contains("cargo test"),
        "the members are drawn normally: {drawn}"
    );
}

/// The summary's wording is one sentence per half, with the count agreeing
/// with the number of commands.
#[test]
fn a_summary_names_only_the_halves_it_has() {
    let said = |thought: Option<u64>, commands, questions, skills| {
        summary_text(
            Summary {
                memories: servo_agent_plugin_sdk::MemoryCounts::default(),
                thought: thought.map(Duration::from_millis),
                commands,
                questions,
                skills,
                background_jobs: 0,
                mcp_calls: 0,
                web_pages: 0,
                agents_started: 0,
                agents_completed: 0,
            },
            false,
        )
    };
    assert_eq!(said(Some(1_200), 0, 0, 0), "Thought for 1.2s");
    assert_eq!(said(None, 1, 0, 0), "Ran 1 command");
    assert_eq!(said(None, 3, 0, 0), "Ran 3 commands");
    assert_eq!(
        said(Some(1_200), 2, 0, 0),
        "Thought for 1.2s and ran 2 commands"
    );
    assert_eq!(said(None, 0, 0, 1), "Loaded 1 skill");
    assert_eq!(said(None, 0, 0, 2), "Loaded 2 skills");
    assert_eq!(said(None, 0, 1, 0), "Asked 1 question");
    assert_eq!(said(None, 0, 2, 0), "Asked 2 questions");
    assert_eq!(said(None, 4, 2, 0), "Ran 4 commands and asked 2 questions");
    assert_eq!(said(None, 4, 0, 2), "Ran 4 commands and loaded 2 skills");
    assert_eq!(
        said(Some(1_200), 0, 0, 1),
        "Thought for 1.2s and loaded 1 skill"
    );
    assert_eq!(
        said(Some(10_000), 4, 2, 2),
        "Thought for 10.0s, ran 4 commands, asked 2 questions, loaded 2 skills"
    );
    assert_eq!(
        said(Some(6_600), 6, 2, 0),
        "Thought for 6.6s, ran 6 commands, asked 2 questions"
    );
    assert_eq!(said(None, 0, 0, 0), "");

    let said_jobs = |thought: Option<u64>, commands, background_jobs, questions, skills| {
        summary_text(
            Summary {
                memories: servo_agent_plugin_sdk::MemoryCounts::default(),
                thought: thought.map(Duration::from_millis),
                commands,
                questions,
                background_jobs,
                skills,
                mcp_calls: 0,
                web_pages: 0,
                agents_started: 0,
                agents_completed: 0,
            },
            false,
        )
    };
    let called = |thought: Option<u64>, skills, mcp_calls| {
        summary_text(
            Summary {
                thought: thought.map(Duration::from_millis),
                skills,
                mcp_calls,
                ..Summary::default()
            },
            false,
        )
    };
    assert_eq!(
        called(Some(500), 1, 2),
        "Thought for 500ms, loaded 1 skill, called 2 MCP tools"
    );
    assert_eq!(called(None, 0, 1), "Called 1 MCP tool");
    let read = |commands, web_pages| {
        let summary = Summary {
            commands,
            web_pages,
            ..Summary::default()
        };
        summary_text(summary, false)
    };
    assert_eq!(read(2, 1), "Ran 2 commands and read 1 web page");
    assert_eq!(read(0, 2), "Read 2 web pages");

    let with_agents = |thought: Option<u64>, commands, agents_started, agents_completed| {
        summary_text(
            Summary {
                thought: thought.map(Duration::from_millis),
                commands,
                agents_started,
                agents_completed,
                ..Summary::default()
            },
            false,
        )
    };
    assert_eq!(with_agents(None, 0, 1, 0), "Started 1 agent");
    assert_eq!(with_agents(None, 0, 0, 2), "2 agents completed");
    assert_eq!(
        with_agents(Some(320), 2, 0, 1),
        "Thought for 320ms, ran 2 commands, 1 agent completed"
    );
    assert_eq!(
        with_agents(Some(200), 0, 3, 1),
        "Thought for 200ms, started 3 agents, 1 agent completed"
    );

    assert_eq!(said_jobs(None, 0, 1, 0, 0), "Started 1 background job");
    assert_eq!(said_jobs(None, 0, 2, 0, 0), "Started 2 background jobs");
    assert_eq!(
        said_jobs(Some(1_200), 0, 1, 0, 0),
        "Thought for 1.2s and started 1 background job"
    );
    assert_eq!(
        said_jobs(None, 4, 2, 1, 0),
        "Ran 4 commands, started 2 background jobs, asked 1 question"
    );
    assert_eq!(
        said_jobs(Some(10_000), 4, 2, 1, 3),
        "Thought for 10.0s, ran 4 commands, started 2 background jobs, asked 1 question, loaded 3 skills"
    );
}

/// A skill is one dim row saying which, drawn the way a finished thought is,
/// and the skill's own text is nowhere in it.
#[test]
fn a_skill_the_person_loaded_is_one_row() {
    let mut lines = Vec::new();
    let block = Block::Skill {
        name: "fix".to_owned(),
    };
    block_lines(
        &mut lines,
        &block,
        60,
        ink(),
        CommandLevel::Output,
        8,
        false,
    );
    let rows: Vec<String> = lines.iter().map(ToString::to_string).collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("Loaded 1 skill: fix"), "{rows:?}");
}

/// The row is cut to the width rather than running off it.
#[test]
fn a_skill_row_is_cut_to_the_width() {
    let mut lines = Vec::new();
    let block = Block::Skill {
        name: "a".repeat(60),
    };
    block_lines(
        &mut lines,
        &block,
        30,
        ink(),
        CommandLevel::Output,
        8,
        false,
    );
    assert_eq!(lines.len(), 1);
    assert!(lines[0].width() <= 30, "{}", lines[0]);
    assert!(lines[0].to_string().contains('…'), "{}", lines[0]);
}

/// A skill the model loaded is the same row, in place of the command and the
/// skill's text, at every command level. A running one says it is loading.
#[test]
fn a_skill_the_model_loaded_replaces_the_command_and_its_output() {
    for level in [
        CommandLevel::Description,
        CommandLevel::Command,
        CommandLevel::Output,
    ] {
        let mut done = finished("the skill's whole text\n");
        done.command = "skill fix".to_owned();
        let rows = rendered_tool(done, 60, level);
        assert_eq!(rows.len(), 1, "{level:?}: {rows:?}");
        assert!(rows[0].contains("Loaded 1 skill: fix"), "{rows:?}");
    }
    let mut loading = running(0);
    loading.command = "skill fix".to_owned();
    let rows = rendered_tool(loading, 60, CommandLevel::Output);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("Loading 1 skill: fix"), "{rows:?}");
}

/// A skill load that failed is the command it is, with what it said, and `Ctrl+O`
/// opens one that worked back into the command and its output.
#[test]
fn a_skill_load_that_failed_or_was_opened_is_drawn_as_a_command() {
    let mut failed = finished("error: no skill named `fix`\n");
    failed.command = "skill fix".to_owned();
    failed.state = ToolState::Failed;
    failed.exit = Some(1);
    let rows = rendered_tool(failed, 60, CommandLevel::Output).join("\n");
    assert!(rows.contains("error: no skill named `fix`"), "{rows}");
    assert!(!rows.contains("Loaded 1 skill"), "{rows}");

    let mut opened = finished("the skill's whole text\n");
    opened.command = "skill fix".to_owned();
    opened.expanded = true;
    let rows = rendered_tool(opened, 60, CommandLevel::Output).join("\n");
    assert!(rows.contains("the skill's whole text"), "{rows}");
}

/// A streaming thought stays on screen while it is the current action, and
/// keeps growing across cached draws until a newer action folds it.
#[test]
fn a_streaming_action_stays_visible_across_cached_draws() {
    let cache = std::cell::RefCell::new(Rendered::default());
    let status = Status::Thinking;
    let mut blocks = vec![Block::Reply {
        reasoning: "first thought".to_owned(),
        text: String::new(),
        running: true,
        thought: Some(Duration::ZERO),
        thinking: true,
    }];
    let draw = |blocks: &[Block], status: &Status, cache| {
        let mut screen = view(blocks, status);
        screen.transcript = TranscriptVerbosity::Condensed;
        screen.cache = Some(cache);
        screen.turn_start = 0;
        drawn_at(&screen, 80, 16)
    };
    let first = draw(&blocks, &status, &cache);
    assert!(first.contains("first thought"), "{first}");

    if let Block::Reply { reasoning, .. } = &mut blocks[0] {
        reasoning.push_str(" and more");
    }
    let second = draw(&blocks, &status, &cache);
    assert!(second.contains("first thought and more"), "{second}");

    blocks[0] = Block::Reply {
        reasoning: "first thought and more".to_owned(),
        text: String::new(),
        running: false,
        thought: Some(Duration::from_millis(1_200)),
        thinking: false,
    };
    blocks.push(Block::Tool(running_tool()));
    let executing = Status::Executing;
    let third = draw(&blocks, &executing, &cache);
    assert!(third.contains("Thought for 1.2s"), "{third}");
    assert!(third.contains("cargo test"), "{third}");
    assert!(!third.contains("first thought and more"), "{third}");
}

/// A settled thought at the tail of a working group folds into the group's
/// one line instead of leaving a second thought row beneath the summary.
#[test]
fn a_settled_tail_thought_folds_into_the_group_summary() {
    let mut blocks = vec![pure_thought(6_000, "weigh the change")];
    for _ in 0..5 {
        blocks.push(Block::Tool(finished("ok\n")));
    }
    blocks.push(pure_thought(576, "check the result"));
    let working = Status::Working;
    let mut screen = view(&blocks, &working);
    screen.transcript = TranscriptVerbosity::Condensed;
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 6.6s and ran 5 commands"),
        "{drawn}"
    );
    assert_eq!(drawn.matches("Thought for").count(), 1, "{drawn}");
    assert!(!drawn.contains("576ms"), "{drawn}");
    assert!(!drawn.contains("weigh the change"), "{drawn}");
    assert!(!drawn.contains("check the result"), "{drawn}");
}

/// A condensed transcript folds the skills loaded into the group's one line,
/// whoever loaded them, and counts them apart from the commands run.
#[test]
fn a_condensed_group_says_how_many_skills_were_loaded() {
    let skill_load = |name: &str| {
        let mut tool = finished("the skill's whole text\n");
        tool.command = format!("skill {name}");
        Block::Tool(tool)
    };
    let mut blocks = vec![
        Block::Skill {
            name: "fix".to_owned(),
        },
        pure_thought(10_000, "weigh the change"),
    ];
    for _ in 0..4 {
        blocks.push(Block::Tool(finished("ok\n")));
    }
    blocks.push(skill_load("review"));
    let idle = Status::Idle;
    let mut screen = view(&blocks, &idle);
    screen.transcript = TranscriptVerbosity::Condensed;
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 10.0s, ran 4 commands, loaded 2 skills"),
        "{drawn}"
    );
    assert!(!drawn.contains("the skill's whole text"), "{drawn}");
    assert!(!drawn.contains("skill review"), "{drawn}");

    // In the full transcript each is a row of its own, so the names show.
    let named = vec![
        Block::Skill {
            name: "fix".to_owned(),
        },
        skill_load("review"),
    ];
    let mut full = view(&named, &idle);
    full.transcript = TranscriptVerbosity::Full;
    let drawn = drawn_at(&full, 80, 16);
    assert!(drawn.contains("Loaded 1 skill: fix"), "{drawn}");
    assert!(drawn.contains("Loaded 1 skill: review"), "{drawn}");
}

/// A group that did one thing to one memory says what the memory holds, and one that did
/// more counts them after the commands.
#[test]
fn a_condensed_group_says_what_was_loaded_and_saved() {
    use servo_agent_plugin_sdk::{MemoryDid, MemoryTouch};

    let did = |did, everywhere| {
        let mut tool = finished("ok\n");
        tool.command = "memory show port".to_owned();
        let mut touch = MemoryTouch::new(did, "port", "Staging is on port 8443");
        touch.everywhere = everywhere;
        tool.memories = vec![touch];
        Block::Tool(tool)
    };
    let says = |blocks: Vec<Block>, transcript| {
        let idle = Status::Idle;
        let mut screen = view(&blocks, &idle);
        screen.transcript = transcript;
        drawn_at(&screen, 100, 16)
    };
    let condensed = TranscriptVerbosity::Condensed;
    let one = says(vec![did(MemoryDid::Loaded, false)], condensed);
    assert!(
        one.contains("Loaded 1 memory: Staging is on port 8443"),
        "{one}"
    );
    let everywhere = "Saved 1 memory for every project: Staging is on port 8443";
    let one = says(vec![did(MemoryDid::Saved, true)], TranscriptVerbosity::Full);
    assert!(one.contains(everywhere), "{one}");
    let two = says(
        vec![did(MemoryDid::Loaded, false), did(MemoryDid::Loaded, false)],
        condensed,
    );
    assert!(two.contains("Loaded 2 memories"), "{two}");
    let mut blocks = vec![pure_thought(4_200, "weigh the change")];
    for _ in 0..3 {
        blocks.push(Block::Tool(finished("ok\n")));
    }
    blocks.push(did(MemoryDid::Loaded, false));
    blocks.push(did(MemoryDid::Saved, true));
    let all = says(blocks, condensed);
    assert!(
        all.contains("Thought for 4.2s, ran 3 commands, loaded 1 memory, saved 1 memory"),
        "{all}"
    );
}

/// A prose reply's own closed thought folds into the work group above it, so
/// the answer is not preceded by a duplicate `Thought for` row.
#[test]
fn a_prose_replys_thought_folds_into_the_preceding_group() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
        Block::Reply {
            reasoning: "The result is clear.".to_owned(),
            text: "the answer".to_owned(),
            running: false,
            thought: Some(Duration::from_millis(576)),
            thinking: false,
        },
    ];
    let working = Status::Working;
    let mut screen = view(&blocks, &working);
    screen.transcript = TranscriptVerbosity::Condensed;
    let drawn = drawn_at(&screen, 80, 16);
    assert!(
        drawn.contains("Thought for 1.8s, then: run the tests"),
        "{drawn}"
    );
    assert_eq!(drawn.matches("Thought for").count(), 1, "{drawn}");
    assert!(!drawn.contains("576ms"), "{drawn}");
    assert!(drawn.contains("the answer"), "{drawn}");
}

/// A prose reply gaining a thought changes the summary above it even though
/// the layout did not move, so the cached summary is rebuilt.
#[test]
fn a_carried_thought_invalidates_the_cached_group_summary() {
    let cache = std::cell::RefCell::new(Rendered::default());
    let working = Status::Working;
    let mut blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
        Block::Reply {
            reasoning: String::new(),
            text: "the answer".to_owned(),
            running: false,
            thought: None,
            thinking: false,
        },
    ];
    let draw = |blocks: &[Block], dirty: usize, cache| {
        let mut screen = view(blocks, &working);
        screen.transcript = TranscriptVerbosity::Condensed;
        screen.cache = Some(cache);
        screen.turn_start = 0;
        screen.dirty = dirty;
        drawn_at(&screen, 80, 16)
    };
    let first = draw(&blocks, 0, &cache);
    assert!(
        first.contains("Thought for 1.2s, then: run the tests"),
        "{first}"
    );

    if let Block::Reply { thought, .. } = &mut blocks[2] {
        *thought = Some(Duration::from_millis(576));
    }
    let second = draw(&blocks, 2, &cache);
    assert!(
        second.contains("Thought for 1.8s, then: run the tests"),
        "{second}"
    );
}

/// A streaming thought after a command stays open and visible; once it
/// settles, the cached group refreshes into its summary without the thought
/// body lingering underneath.
#[test]
fn a_streaming_thought_settles_from_live_to_the_group_summary() {
    let cache = std::cell::RefCell::new(Rendered::default());
    let blocks = vec![
        Block::Tool(finished("ok\n")),
        Block::Reply {
            reasoning: "checking the output".to_owned(),
            text: String::new(),
            running: true,
            thought: Some(Duration::ZERO),
            thinking: true,
        },
    ];
    let draw = |blocks: &[Block], status: &Status, dirty: usize, cache| {
        let mut screen = view(blocks, status);
        screen.transcript = TranscriptVerbosity::Condensed;
        screen.cache = Some(cache);
        screen.turn_start = 0;
        screen.dirty = dirty;
        drawn_at(&screen, 80, 16)
    };
    let thinking = Status::Thinking;
    let live = draw(&blocks, &thinking, 0, &cache);
    assert!(live.contains("◌ run the tests"), "{live}");
    assert!(live.contains("Thinking…"), "{live}");
    assert!(live.contains("checking the output"), "{live}");

    let settled = vec![
        Block::Tool(finished("ok\n")),
        Block::Reply {
            reasoning: "checking the output".to_owned(),
            text: String::new(),
            running: false,
            thought: Some(Duration::from_millis(576)),
            thinking: false,
        },
    ];
    let working = Status::Working;
    let folded = draw(&settled, &working, settled.len(), &cache);
    assert!(
        folded.contains("Thought for 576ms, then: run the tests"),
        "{folded}"
    );
    assert_eq!(folded.matches("Thought for").count(), 1, "{folded}");
    assert!(!folded.contains("Thinking"), "{folded}");
    assert!(!folded.contains("checking the output"), "{folded}");
}

/// A group opened taller than the viewport and then closed leaves the
/// summary visible instead of clamping the follow anchor past the content.
#[test]
fn collapsing_an_oversized_group_leaves_its_summary_visible() {
    let mut blocks = vec![pure_thought(1_200, "weigh the change")];
    for _ in 0..30 {
        blocks.push(Block::Tool(finished("ok\n")));
    }
    let idle = Status::Idle;
    let mut screen = view(&blocks, &idle);
    screen.transcript = TranscriptVerbosity::Condensed;
    let first = group_open(0);
    screen.opened = &first;
    let (_, expanded) = drawn_settled(&screen, 60, 10);
    assert!(
        expanded.top > 0,
        "the expanded group is taller than the view"
    );

    screen.scroll = expanded.top;
    screen.window = expanded.window;
    screen.follow = expanded.follow;
    screen.opened = &CLOSED;
    let (collapsed, done) = drawn_settled(&screen, 60, 10);
    assert!(done.follow, "the view is still following");
    assert!(
        collapsed.contains("Thought for 1.2s and ran 30 commands"),
        "the closed group's summary is not blanked out:\n{collapsed}"
    );
}

/// A viewport that shrinks and then grows rebases the follow anchor instead
/// of keeping the shorter viewport's higher row and blanking the bottom.
#[test]
fn a_viewport_change_rebases_the_follow_anchor() {
    let blocks: Vec<Block> = (1..=30).map(|n| turn(&format!("question {n}"))).collect();
    let idle = Status::Idle;
    let mut screen = view(&blocks, &idle);
    let (_, tall) = drawn_settled(&screen, 60, 20);
    assert!(tall.follow);
    screen.scroll = tall.top;
    screen.window = tall.window;
    screen.follow = tall.follow;
    let (_, short) = drawn_settled(&screen, 60, 10);
    assert!(short.follow);
    assert_ne!(short.window, tall.window, "the transcript area shrank");
    assert!(short.top > tall.top, "the smaller viewport moved down");

    screen.scroll = short.top;
    screen.window = short.window;
    screen.follow = short.follow;
    let (_, restored) = drawn_settled(&screen, 60, 20);
    assert!(restored.follow);
    assert_eq!(
        restored.top, restored.bottom,
        "the restored viewport is anchored to its live bottom"
    );
}

/// Opening a condensed group keeps the prose reply's carried `Thought for`
/// row beneath it, while closing the group folds that thought into the
/// summary.
#[test]
fn an_expanded_group_keeps_the_carried_thought_visible() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
        Block::Reply {
            reasoning: "The result is clear.".to_owned(),
            text: "the answer".to_owned(),
            running: false,
            thought: Some(Duration::from_millis(576)),
            thinking: false,
        },
    ];
    let working = Status::Working;
    let mut screen = view(&blocks, &working);
    screen.transcript = TranscriptVerbosity::Condensed;
    let collapsed = drawn_at(&screen, 80, 16);
    assert!(
        !collapsed.contains("576ms"),
        "a closed group folds the carried thought away:\n{collapsed}"
    );

    let first = group_open(0);
    screen.opened = &first;
    let expanded = drawn_at(&screen, 80, 16);
    assert!(
        expanded.contains("Thought for 576ms"),
        "the expanded group shows the reply's carried thought:\n{expanded}"
    );
    assert!(expanded.contains("the answer"), "{expanded}");
}

/// An update to the live tail of a condensed group reuses settled hidden
/// members' cached arrival counts instead of re-rendering their layout.
#[test]
fn a_live_update_does_not_re_render_hidden_folded_members() {
    let cache = std::cell::RefCell::new(Rendered::default());
    let mut blocks = vec![
        pure_thought(1_200, "first hidden thought"),
        Block::Tool(finished("ok\n")),
        Block::Tool(running_tool()),
    ];
    let executing = Status::Executing;
    let draw = |blocks: &[Block], dirty: usize, cache: &std::cell::RefCell<Rendered>| {
        let mut screen = view(blocks, &executing);
        screen.transcript = TranscriptVerbosity::Condensed;
        screen.cache = Some(cache);
        screen.turn_start = 0;
        screen.dirty = dirty;
        drawn_at(&screen, 80, 16)
    };
    let first = draw(&blocks, 0, &cache);
    assert!(first.contains("cargo test"), "{first}");
    {
        let mut rendered = cache.borrow_mut();
        assert!(
            rendered.folded[0].is_some() && rendered.folded[1].is_some(),
            "both settled members were folded and cached"
        );
        rendered.streams[0].seen = 999;
    }

    if let Block::Tool(tool) = &mut blocks[2] {
        tool.output.push_str("still running\n");
    }
    let second = draw(&blocks, 2, &cache);
    assert!(second.contains("cargo test"), "{second}");
    assert_eq!(
        cache.borrow().streams[0].seen,
        999,
        "the hidden thought was not laid out again"
    );
}

/// Full verbosity draws the same transcript as before: no summary row and
/// every thought and command in its own place.
#[test]
fn full_verbosity_keeps_a_group_unfolded() {
    let blocks = vec![
        pure_thought(1_200, "The suite is slow, so run it quiet."),
        Block::Tool(finished("ok\n")),
    ];
    let status = Status::Idle;
    let drawn = drawn_at(&view(&blocks, &status), 80, 16);
    assert!(drawn.contains("Thought for 1.2s"), "{drawn}");
    assert!(drawn.contains("cargo test"), "{drawn}");
    assert!(!drawn.contains("and ran"), "{drawn}");
}

/// The status row teaches the keys the keymap holds: where a person moved a key
/// it names the new one, and an action with no key is left out rather than
/// taught as a key that does nothing.
#[test]
fn the_status_row_teaches_the_keys_a_person_gave_the_actions() {
    let (keys, warnings) = crate::keymap_file::from_text(
        r#"{ "prompt": { "newline": "alt+j" }, "transcript": { "browse": [] } }"#,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let view = View {
        keys: &keys,
        ..view(&blocks, &status)
    };
    let frame = probe_at(&view, 64, 12);
    let row = frame.row(11);
    assert!(row.contains(&format!("{ALT}+J Newline")), "{row}");
    assert!(!row.contains("Shift+Enter"), "{row}");
    assert!(!row.contains("Browse"), "{row}");
}

/// While a command that can be cancelled runs, the one key that does anything is the
/// only one taught, and it is `Esc` wherever a person moved their own cancel key.
#[test]
fn a_command_that_can_be_cancelled_teaches_escape_and_nothing_else() {
    let blocks = vec![turn("/compact")];
    let status = Status::Idle;
    let running = View {
        cancellable: true,
        plugin_status: Some("Compacting"),
        ..view(&blocks, &status)
    };

    let drawn = drawn_at(&running, 80, 16);

    let row = drawn.lines().last().expect("a status row");
    assert!(row.ends_with("Esc Cancel"), "{row}");
    assert!(!row.contains("Newline") && !row.contains("Browse"), "{row}");
    assert!(drawn.contains("Compacting"), "{drawn}");
}

#[test]
fn the_alternate_hint_names_the_key_the_alternate_submit_was_moved_to() {
    let (keys, warnings) =
        crate::keymap_file::from_text(r#"{ "prompt": { "submit_alternate": "alt+s" } }"#);
    assert!(warnings.is_empty(), "{warnings:?}");
    let blocks = vec![turn("run the tests")];
    let status = Status::Executing;
    let view = View {
        keys: &keys,
        ..view(&blocks, &status)
    };
    let frame = probe_at(&view, 64, 12);
    let row = frame.row(11);
    assert!(row.contains(&format!("{ALT}+S Queue")), "{row}");
}

#[test]
fn a_picker_teaches_the_keys_it_was_moved_to() {
    let (keys, warnings) = crate::keymap_file::from_text(
        r#"{ "picker": { "next": "ctrl+n", "previous": "ctrl+p" } }"#,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let status = Status::Idle;
    let mut view = View {
        keys: &keys,
        ..view(&[], &status)
    };
    let open = crate::picker::Picker::new("Resume which session?", vec![PickItem::new("one")], 3);
    view.picker = Some(&open);
    let drawn = drawn_at(&view, 80, 10);
    let row = drawn.lines().last().unwrap_or_default();
    assert!(row.contains("Ctrl+N/Ctrl+P Move"), "{row}");
    assert!(!row.contains("j+k"), "{row}");
}

fn screen(filter: &str, height: u16) -> crate::keybinds::Editor {
    crate::keybinds::Editor::open(std::sync::Arc::new(Keymap::default()), None, filter, height)
}

/// The screen clears the band it takes, and the page is laid down again under
/// it, or a theme that paints one would show the terminal through it.
#[test]
fn the_keybinds_screen_over_a_painted_page_leaves_no_hole_in_it() {
    let blocks = vec![turn("/keybinds")];
    let status = Status::Idle;
    let editor = screen("", 24);
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let probe = probe_at(&view, 80, 24);
    let holes: Vec<(usize, usize)> = (0..24)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .filter(|(x, y)| probe.ground(*x, *y) == Color::Reset)
        .collect();
    assert!(
        holes.is_empty(),
        "{} cells show the terminal, from {:?}",
        holes.len(),
        holes.first()
    );
}

/// The `/keybinds` screen is the whole band between the title and the status
/// row: the field and the transcript under it are not drawn, and the status
/// row teaches the screen's own keys.
#[test]
fn the_keybinds_screen_takes_the_band_and_the_status_row_teaches_its_keys() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let editor = screen("", 27);
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let drawn = drawn_at(&view, 80, 27);
    let rows: Vec<&str> = drawn.lines().collect();
    assert!(
        rows[1].starts_with(" ╭") && rows[1].contains("Keybinds"),
        "{drawn}"
    );
    assert!(rows[3].contains("/ to search"), "{drawn}");
    assert!(
        rows[5].contains("Prompt") && rows[6].contains("Shift+Enter"),
        "the place its keys work in is the heading over them: {drawn}"
    );
    assert!(
        !drawn.contains("run the tests"),
        "the transcript is covered: {drawn}"
    );
    let status_row = rows.last().copied().unwrap_or_default();
    for taught in ["Enter Rebind", "Ctrl+R Reset", "Esc Close"] {
        assert!(status_row.contains(taught), "{taught}: {status_row}");
    }
    assert!(
        !status_row.contains("Newline"),
        "the field's keys step back: {status_row}"
    );
    assert!(
        rows[rows.len() - 3].starts_with(" ╰"),
        "the box ends above the blank row: {drawn}"
    );
}

/// Below-prompt adornments stay hidden while `/keybinds` takes the band;
/// their row is the blank line the keybinds box leaves above the status.
#[test]
fn below_prompt_adornments_are_hidden_under_keybinds() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let list = vec![text_adornment(
        "below",
        PromptAdornmentSlot::BelowLeft,
        0,
        "BELOW-ADORNMENT",
        Role::Dim,
    )];
    let mut view = view(&blocks, &status);
    view.adornments = &list;
    assert!(drawn_at(&view, 80, 24).contains("BELOW-ADORNMENT"));
    let editor = screen("", 24);
    view.keybinds = Some(&editor);
    let drawn = drawn_at(&view, 80, 24);
    assert!(!drawn.contains("BELOW-ADORNMENT"), "{drawn}");
    assert!(drawn.lines().nth(22).is_some_and(str::is_empty), "{drawn}");
}

#[test]
fn a_narrowed_screen_lists_only_what_matches_and_counts_it() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let editor = screen("scroll", 24);
    let narrowed = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let drawn = drawn_at(&narrowed, 80, 24);
    assert!(
        drawn.contains("Transcript") && drawn.contains("Answer sidebar"),
        "each match is under its place: {drawn}"
    );
    assert!(!drawn.contains("Prompt"), "with no empty headings: {drawn}");
    let status_row = drawn.lines().last().unwrap_or_default();
    assert!(status_row.contains("Esc Back"), "{status_row}");
    // The four of the transcript and the two of the floated answer.
    assert!(
        drawn.contains(&format!("6 of {}", crate::keymap::DEFS.len())),
        "the count: {drawn}"
    );
    assert!(drawn.contains("Scroll half page up"), "{drawn}");
    assert!(!drawn.contains("New line"), "{drawn}");

    let nothing = screen("zzz", 24);
    let view = View {
        keybinds: Some(&nothing),
        ..view(&blocks, &status)
    };
    assert!(drawn_at(&view, 80, 24).contains("Nothing matches"));
}

/// The floated answer's keys are on the screen like every other binding: each
/// action with its keys and the place it works in, and the ones that cannot be
/// moved say so.
#[test]
fn the_screen_lists_the_keys_of_the_floated_answer() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let editor = screen("aside", 24);
    let listed = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let drawn = drawn_at(&listed, 100, 24);
    assert!(
        drawn.contains(&format!("12 of {}", crate::keymap::DEFS.len())),
        "the count: {drawn}"
    );
    for label in [
        "Close",
        "Alternate close",
        "Scroll up",
        "Scroll down",
        "Page up",
        "Page down",
        "Jump to top",
        "Jump to bottom",
    ] {
        assert!(drawn.contains(label), "{label}: {drawn}");
    }
    assert!(
        drawn.contains("Copy the answer") && drawn.contains("Put the answer in the prompt"),
        "what can be done with it: {drawn}"
    );
    assert!(
        drawn.contains("Fixed"),
        "and they say they are fixed: {drawn}"
    );
}

#[test]
fn a_long_list_names_the_window_it_is_showing() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let editor = screen("", 14);
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let drawn = drawn_at(&view, 80, 14);
    assert!(
        drawn.contains(&format!("1–6 of {}", crate::keymap::DEFS.len())),
        "{drawn}"
    );
}

/// What the screen is waiting for is said on the line under the list, and the
/// status row follows it.
#[test]
fn the_screen_says_what_it_is_waiting_for() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut editor = screen("new line", 24);
    editor.key(&crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    ));
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let drawn = drawn_at(&view, 100, 24);
    assert!(
        drawn.contains("Press the new key for New line, replacing Shift+Enter"),
        "{drawn}"
    );
    let status_row = drawn.lines().last().unwrap_or_default();
    assert!(
        status_row.contains("Esc Cancel") && !status_row.contains("Rebind"),
        "{status_row}"
    );
}

/// A short terminal still draws the screen: the box gives up rows, not the
/// frame, and a terminal too small for it draws the surface as it was.
#[test]
fn the_keybinds_screen_survives_a_short_terminal() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let editor = screen("", 9);
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    for height in [4, 6, 9, 12] {
        let drawn = drawn_at(&view, 60, height);
        // A terminal too short for the box draws the surface as it was; one that
        // has the room draws the box exactly between the title and the blank row
        // over the status line.
        if height >= 9 {
            let rows: Vec<&str> = drawn.lines().collect();
            assert!(rows[1].starts_with(" ╭"), "{height}: {drawn}");
            assert!(
                rows[height as usize - 3].starts_with(" ╰"),
                "{height}: {drawn}"
            );
        }
    }
    // And one too narrow for it draws nothing of it, and does not panic.
    for width in [1, 8, 11] {
        let drawn = drawn_at(&view, width, 12);
        assert!(!drawn.contains("Keybinds"), "{width}: {drawn}");
    }
}

/// A narrow box keeps what a row is for. The columns give way for the name of
/// the action before a row leaves the box, so every row keeps its edges and the
/// name, and the mark of a fixed row is what a narrow box goes without.
#[test]
fn a_narrow_screen_keeps_the_name_of_each_action_and_the_edges_of_its_rows() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let editor = screen("", 40);
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    for width in 14..=80u16 {
        let drawn = drawn_at(&view, width, 40);
        let boxed: Vec<&str> = drawn
            .lines()
            .filter_map(|row| row.strip_prefix(' '))
            .filter(|row| row.starts_with('│'))
            .collect();
        assert!(boxed.len() > 10, "{width}: {drawn}");
        for row in boxed {
            assert_eq!(
                crate::list::cells(row),
                width as usize - 2,
                "{width}: a row is the width of the box: {row:?}"
            );
            assert!(
                row.ends_with('│'),
                "{width}: a row keeps its right edge: {row:?}"
            );
        }
    }
    let narrow = drawn_at(&view, 28, 40);
    assert!(
        narrow.contains("New line") && narrow.contains("Shift+Ent"),
        "the name and the keys stay: {narrow}"
    );
    assert!(
        !narrow.contains("Fixed"),
        "the mark is what a narrow box goes without: {narrow}"
    );
    assert!(drawn_at(&view, 80, 40).contains("Fixed"));
}

/// What is typed gives up its front when the box is too narrow for it, so the row
/// keeps its right edge and the count.
#[test]
fn a_filter_wider_than_the_box_keeps_the_row_and_its_count() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let editor = screen("scroll up and then some more text that is long", 24);
    let view = View {
        keybinds: Some(&editor),
        ..view(&blocks, &status)
    };
    let drawn = drawn_at(&view, 40, 24);
    let row = drawn
        .lines()
        .find(|row| row.contains(" of "))
        .expect("the search line");
    assert!(row.starts_with(" │") && row.ends_with('│'), "{row}");
    assert!(row.contains('…') && row.contains("long"), "{row}");
    assert_eq!(crate::list::cells(row), 39, "{row}");
}

mod asked;

fn owner_question(text: &str, title: Option<&str>, choices: &[&str], multiple: bool) -> Question {
    Question::new(
        servo_agent_plugin_sdk::QuestionId::from("q1".to_owned()),
        text.to_owned(),
        title.map(str::to_owned),
        choices.iter().map(|choice| (*choice).to_owned()).collect(),
        multiple,
        false,
    )
}

/// The owner question is titled `Question` unless the model named it, strips
/// terminal controls from that name, and never shows the old question mark
/// or the disclaimer that said an answer was not permission.
#[test]
fn a_question_box_titles_itself_and_drops_the_disclaimer() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let q = owner_question("Which environment should deploy", None, &[], false);
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let top = (0..24).find(|y| frame.row(*y).contains("╭─ Question ─"));
    assert!(top.is_some(), "{}", frame.row(10));
    let drawn = drawn_at(&screen, 80, 24);
    assert!(!drawn.contains('?'), "{drawn}");
    assert!(drawn.contains("Which environment should deploy"), "{drawn}");
    assert!(drawn.contains("Type an answer."), "{drawn}");
    assert!(!drawn.contains("Question from model"), "{drawn}");
    assert!(!drawn.contains("information"), "{drawn}");
    assert!(!drawn.contains("approval"), "{drawn}");
    let hints = frame.row(23);
    assert!(hints.contains("Enter Submit"), "{hints}");
    assert!(hints.contains("Shift+Enter Newline"), "{hints}");
    assert!(hints.contains("Esc Decline"), "{hints}");

    let named = owner_question(
        "Which environment should deploy",
        Some("Deploy\x1b[31m target"),
        &[],
        false,
    );
    let mut screen = view(&blocks, &status);
    screen.question = Some(&named);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let named_title = (0..24).find(|y| frame.row(*y).contains("╭─ Deploy target ─"));
    assert!(named_title.is_some(), "{}", frame.row(10));
    assert!(
        !(0..24).any(|y| frame.row(y).contains("Question")),
        "the model title replaces the default"
    );

    let bare = probe_at(&screen, 12, 24);
    let bare_row = (0..24)
        .find(|y| bare.row(*y).contains("╭"))
        .expect("a box edge in the frame");
    assert!(
        !bare.row(bare_row).contains("Deploy"),
        "{}",
        bare.row(bare_row)
    );
    assert!(
        !(0..24).any(|y| bare.row(y).contains("Question")),
        "the default title is dropped when it cannot fit"
    );
}

/// An owner question replaces the activity word with a waiting message
/// directly above the field, whatever the turn was doing before it paused.
#[test]
fn an_owner_question_says_it_is_waiting_for_input_above_the_field() {
    for status in [Status::Idle, Status::Executing] {
        let blocks = vec![turn("run the tests")];
        let q = owner_question("Which target", None, &["Staging"], false);
        let mut screen = view(&blocks, &status);
        screen.question = Some(&q);
        screen.hide_timers = true;
        let frame = probe_at(&screen, 80, 24);
        let prompt = (0..24)
            .find(|&y| frame.row(y).contains('╭'))
            .expect("the field has a top border");
        let readout = frame.row(prompt - 1);
        assert!(
            readout.contains("Waiting for your answer") && readout.contains('◜'),
            "the waiting message sits above the field: {readout:?}"
        );
        assert!(!readout.contains("Executing"), "{readout:?}");
        assert!(
            !(0..24).any(|y| frame.row(y).contains("Waiting for your answer") && y != prompt - 1),
            "the transcript does not carry the waiting row"
        );
    }
}

/// A keychain wait sits in the same row and outranks an owner question:
/// the question is still on screen, but what is blocking it is the keychain.
#[test]
fn a_keychain_wait_is_announced_above_the_field_and_outranks_a_question() {
    let blocks = vec![turn("run the tests")];
    let status = Status::Idle;
    let q = owner_question("Which target", None, &["Staging"], false);
    let mut screen = view(&blocks, &status);
    screen.plugin_status = Some("Waiting for you to unlock the keychain");
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let prompt = (0..24)
        .find(|&y| frame.row(y).contains('╭'))
        .expect("the field has a top border");
    let readout = frame.row(prompt - 1);
    assert!(
        readout.contains("Waiting for you to unlock the keychain") && readout.contains('◜'),
        "the keychain wait sits above the field: {readout:?}"
    );
    let (x, y) = frame.find("Waiting for you to unlock the keychain");
    assert_eq!(
        frame.hue(x - 2, y),
        hue(Role::Accent),
        "the mark has its hue"
    );

    screen.question = Some(&q);
    let frame = probe_at(&screen, 80, 24);
    assert!(
        (0..24).any(|y| frame
            .row(y)
            .contains("Waiting for you to unlock the keychain")),
        "the keychain wait keeps its row while the question is up"
    );
    assert!(
        !(0..24).any(|y| frame.row(y).contains("Waiting for your answer")),
        "the owner question does not replace the keychain wait"
    );

    screen.plugin_status = None;
    let frame = probe_at(&screen, 80, 24);
    assert!(
        (0..24).any(|y| frame.row(y).contains("Waiting for your answer")),
        "resolving the keychain wait hands the row back to the question"
    );
    screen.question = None;
    let frame = probe_at(&screen, 80, 24);
    assert!(
        !(0..24).any(|y| frame.row(y).contains("Waiting")),
        "nothing waits once both clear"
    );
}

/// Timers in the transcript and on the activity row are withheld while the
/// keychain waits, as they are while an owner question blocks the turn.
#[test]
fn a_keychain_wait_withholds_every_elapsed_readout() {
    let mut running = running_tool();
    running.duration_ms = Some(2_000);
    let blocks = vec![
        pure_thought(1_200, "the quiet reasoning"),
        Block::Tool(running),
    ];
    let status = Status::Working;
    let mut screen = view(&blocks, &status);
    screen.turn_ms = Some(65_000);
    screen.plugin_status = Some("Waiting for you to unlock the keychain");
    screen.hide_timers = true;
    let hidden = drawn_at(&screen, 100, 30);
    assert!(
        hidden.contains("Waiting for you to unlock the keychain"),
        "{hidden}"
    );
    assert!(!hidden.contains("1m 05s"), "{hidden}");
    assert!(!hidden.contains("1.2s"), "{hidden}");
    assert!(!hidden.contains("2.0s"), "{hidden}");
    assert!(hidden.contains("Thought"), "{hidden}");

    screen.plugin_status = None;
    screen.hide_timers = false;
    let restored = drawn_at(&screen, 100, 30);
    assert!(restored.contains("1m 05s"), "{restored}");
    assert!(restored.contains("Thought for 1.2s"), "{restored}");
    assert!(restored.contains("2.0s"), "{restored}");
}

/// A single-choice question highlights only the picked row, has no mark,
/// and teaches moving, choosing, and declining rather than typing a newline.
#[test]
fn a_single_choice_question_draws_its_pick_and_teaches_choose() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = owner_question("Which target", None, &["Staging", "Production"], false);
    q.pick = 1;
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let drawn = drawn_at(&screen, 80, 24);
    assert!(drawn.contains("Staging"), "{drawn}");
    assert!(
        !drawn.contains(['✓', '○']),
        "a single choice has no mark: {drawn}"
    );
    for (choice, fill) in [("Production", true), ("Staging", false)] {
        let (x, y) = frame.find(choice);
        assert_eq!(frame.hue(x, y), hue(Role::Prose));
        let selected = palette().style(Role::Selected).bg;
        assert_eq!(frame.style(x, y).bg == selected, fill, "{choice}");
    }
    let hints = frame.row(23);
    assert!(hints.contains("↑↓ Move"), "{hints}");
    assert!(hints.contains("Tab Context"), "{hints}");
    assert!(hints.contains("Enter Choose"), "{hints}");
    assert!(hints.contains("Esc Decline"), "{hints}");
    assert!(!hints.contains("Newline"), "{hints}");
    assert!(!hints.contains("Toggle"), "{hints}");
}

/// A question can say what is not as usual about it, and take nothing but its choices.
#[test]
fn a_question_shows_its_warning_and_offers_no_context_with_only_choices() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = owner_question("Merge it", Some("Merge?"), &["Merge", "Not yet"], false);
    q.look.warning = Some("Two of its commits are not yours".to_owned());
    q.look.only_choices = true;
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let drawn = drawn_at(&screen, 80, 24);
    let (x, y) = frame.find("Two of its commits");
    assert_eq!(frame.hue(x, y), hue(Role::Warn));
    assert!(frame.find("Merge it").1 < y && y < frame.find("Not yet").1);
    assert!(!drawn.contains("context"), "{drawn}");
    let hints = frame.row(23);
    assert!(hints.contains("Enter Choose"), "{hints}");
    assert!(!hints.contains("Context"), "{hints}");
}

/// The field of a secret shows how long it is and never what it is, and the box has the words
/// of whoever asks for what its keys do.
#[test]
fn a_question_for_a_secret_shows_only_how_long_it_is() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let text = "Make a key at https://a.com and paste it here.\nThe model never sees it.";
    let mut q = owner_question(text, Some("Set up web search: Tavily"), &[], false);
    q.look.secret = true;
    q.look.one_line = true;
    q.look.submit = Some("Check".to_owned());
    q.look.decline = Some("Back".to_owned());
    q.look.refused = true;
    q.look.warning = Some("Tavily did not accept this key.".to_owned());
    for key in ["", "k", "secret-key-123"] {
        q.answer = crate::input::Input::default();
        q.answer.insert(key);
        let mut screen = view(&blocks, &status);
        screen.question = Some(&q);
        screen.hide_timers = true;
        let frame = probe_at(&screen, 80, 24);
        let drawn = drawn_at(&screen, 80, 24);
        let shown = match key.len() {
            0 => "Paste it here",
            1 => "1 character ",
            _ => "14 characters",
        };
        assert!(drawn.contains(shown), "{drawn}");
        assert!(!drawn.contains("secret-key"), "{drawn}");
        let (x, y) = frame.find("Tavily did not accept");
        assert_eq!(frame.hue(x, y), hue(Role::Alert));
        let hints = frame.row(23);
        assert!(hints.contains("Enter Check"), "{hints}");
        assert!(hints.contains("Esc Back"), "{hints}");
        assert!(!hints.contains("Newline"), "{hints}");
    }
}

/// The space that a row of a question was broken at does not indent the next row.
#[test]
fn a_question_that_wraps_starts_each_row_at_the_edge() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let q = owner_question(
        "Exa, Tavily, Firecrawl, or your own server.",
        None,
        &[],
        false,
    );
    for width in 24..60 {
        let mut screen = view(&blocks, &status);
        screen.question = Some(&q);
        screen.hide_timers = true;
        let drawn = drawn_at(&screen, width, 24);
        let indented = drawn.lines().find(|row| {
            row.split_once("│  ")
                .is_some_and(|(_, rest)| rest.starts_with(char::is_alphabetic))
        });
        assert_eq!(indented, None, "at {width}: {drawn}");
    }
}

/// What each choice does stands beside it, and the cursor is where the question wants it.
#[test]
fn a_question_about_a_workflow_explains_its_choices() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let choices = ["Run anyway", "Fix it"];
    let q = owner_question(
        "It has a problem",
        Some("Fix Tests workflow"),
        &choices,
        false,
    );
    let mut look = q.look.clone();
    look.only_choices = true;
    look.workflow = Some("Fix Tests".to_owned());
    look.about = vec!["Only this time".to_owned(), "Servo changes it".to_owned()];
    look.first = 1;
    let q = q.with_look(look);
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    let frame = probe_at(&screen, 80, 24);
    let (x, y) = frame.find("Fix Tests");
    assert_eq!(frame.hue(x, y), hue(Role::Workflow));
    assert_eq!(frame.hue(x + 10, y), hue(Role::Prose));
    let (first, y) = frame.find("Only this time");
    assert_eq!(frame.hue(first, y), hue(Role::Dim));
    assert_eq!(frame.find("Servo changes it").0, first);
    assert_eq!(frame.hue(first, y + 1), hue(Role::Dim));
    let selected = palette().style(Role::Selected).bg;
    let (x, y) = frame.find("Fix it");
    assert_eq!(frame.style(x, y).bg, selected);
    assert_ne!(frame.style(x, y - 1).bg, selected);
}

fn question_that_says_more() -> Question {
    let q = owner_question(
        "Which model should look for mistakes?",
        Some("Critic"),
        &["one", "two", "three", "+ Another"],
        false,
    );
    let mut look = q.look.clone();
    look.only_choices = true;
    look.groups = ["Acme", "Acme", "Other", ""].map(str::to_owned).to_vec();
    look.details = ["Acme gets it.", "Acme gets it.", "Other gets it.", ""]
        .map(str::to_owned)
        .to_vec();
    q.with_look(look)
}

/// Choices stand under what they have in common, and the text below them is about the
/// selected one. The box keeps its height when that one has no text.
#[test]
fn a_question_groups_its_choices_and_says_more_of_the_selected_one() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = question_that_says_more();
    let draw = |q: &Question| {
        let mut screen = view(&blocks, &status);
        screen.question = Some(q);
        screen.hide_timers = true;
        drawn_at(&screen, 60, 24)
    };
    let inside = |drawn: &str| {
        let boxed = drawn.lines().skip_while(|row| !row.contains("─ Critic"));
        let boxed = boxed.skip(1).take_while(|row| !row.contains('╰'));
        let rows = boxed.map(|row| row.replace('│', "").trim().to_owned());
        rows.collect::<Vec<_>>()
    };
    let head = [
        "Which model should look for mistakes?",
        "",
        "Acme",
        "one",
        "two",
        "",
        "Other",
        "three",
        "",
        "+ Another",
        "",
    ];
    for (pick, detail) in [(0, "Acme gets it."), (2, "Other gets it."), (3, "")] {
        q.pick = pick;
        let mut rows = head.to_vec();
        rows.push(detail);
        assert_eq!(inside(&draw(&q)), rows);
    }
}

/// In a small terminal the choices scroll before the text about the selected one goes.
#[test]
fn a_question_in_a_small_terminal_keeps_what_it_says_of_the_selected_choice() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = question_that_says_more();
    for height in 10..24 {
        for (pick, choice, detail) in [(0, "one", "Acme gets it."), (2, "three", "Other gets it.")]
        {
            q.pick = pick;
            let mut screen = view(&blocks, &status);
            screen.question = Some(&q);
            screen.hide_timers = true;
            let drawn = drawn_at(&screen, 60, height);
            assert!(drawn.contains(choice), "{height}: {drawn}");
            assert!(drawn.contains(detail), "{height}: {drawn}");
        }
    }
}

/// What a question picks beforehand is ticked, and the rest is not.
#[test]
fn a_multi_select_question_starts_with_what_it_picked() {
    let q = owner_question("What should be fixed?", None, &["A", "B", "C"], true);
    let mut look = q.look.clone();
    look.picked = vec![0, 2];
    assert_eq!(q.with_look(look).selected, [true, false, true]);
}

/// A multi-select question marks its choices like a Markdown task list, keeps the
/// pointer apart from a check, requires a selection, and teaches Space and Submit.
#[test]
fn a_multi_select_question_draws_checks_and_its_empty_alert() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = owner_question("Which checks", None, &["Lint", "Docs", "Format"], true);
    q.selected = vec![true, false, true];
    q.blank = true;
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let drawn = drawn_at(&screen, 80, 24);
    assert!(drawn.contains("│ ✓ Lint"), "{drawn}");
    assert!(drawn.contains("│ ○ Docs"), "{drawn}");
    assert!(drawn.contains("│ ✓ Format"), "{drawn}");
    assert!(drawn.contains("Select at least one choice."), "{drawn}");
    let (x, y) = frame.find("✓ Lint");
    assert_eq!(frame.hue(x, y), hue(Role::Accent));
    let (x, y) = frame.find("○ Docs");
    assert_eq!(frame.hue(x, y), hue(Role::Dim));
    assert_eq!(frame.hue(x + 2, y), hue(Role::Prose));
    let (x, y) = frame.find("✓ Format");
    assert_eq!(frame.hue(x, y), hue(Role::Accent));
    let alert_row = (0..24)
        .find(|y| frame.row(*y).contains("Select at least one choice."))
        .expect("the empty alert is drawn");
    let alert_x = frame.row(alert_row).find("Select").unwrap_or_default();
    assert_eq!(frame.hue(alert_x, alert_row), hue(Role::Alert));
    let hints = frame.row(23);
    assert!(hints.contains("↑↓ Move"), "{hints}");
    assert!(hints.contains("Space Toggle"), "{hints}");
    assert!(hints.contains("Tab Context"), "{hints}");
    assert!(hints.contains("Enter Submit"), "{hints}");
    assert!(hints.contains("Esc Decline"), "{hints}");
    assert!(!hints.contains("Newline"), "{hints}");
}

/// Choice questions include an optional context field. It starts unfocused
/// with a dim placeholder, and Tab moves the caret and hints into it while
/// keeping the choices visible.
#[test]
fn a_choice_question_offers_optional_context_and_focus_hints() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = owner_question("Which target", None, &["Staging", "Production"], false);
    q.pick = 1;
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    screen.hide_timers = true;

    let frame = probe_at(&screen, 80, 24);
    let drawn = drawn_at(&screen, 80, 24);
    assert!(drawn.contains("Tab to add additional context."), "{drawn}");
    assert!(!drawn.contains("Additional context"), "{drawn}");
    let (x, y) = frame.find("Tab to add additional context.");
    assert_eq!(frame.hue(x, y), hue(Role::Dim));
    let (_, last_choice) = frame.find("│ Production");
    assert_eq!(
        y,
        last_choice + 2,
        "a blank row separates the choices from the context hint:\n{drawn}"
    );
    let spacer = frame.row(y - 1);
    assert!(
        spacer
            .trim_matches(|cell| cell == '│' || cell == ' ')
            .is_empty(),
        "the row above the context hint is blank: {spacer:?}"
    );
    let hints = frame.row(23);
    assert!(hints.contains("↑↓ Move"), "{hints}");
    assert!(hints.contains("Tab Context"), "{hints}");
    assert!(hints.contains("Enter Choose"), "{hints}");
    assert!(hints.contains("Esc Decline"), "{hints}");

    let mut focused = owner_question("Which target", None, &["Staging", "Production"], false);
    focused.pick = 1;
    focused.context_focused = true;
    focused.context.insert("before release\nneeds sign-off");
    let mut screen = view(&blocks, &status);
    screen.question = Some(&focused);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let drawn = drawn_at(&screen, 80, 24);
    assert!(drawn.contains("before release"), "{drawn}");
    assert!(drawn.contains("needs sign-off"), "{drawn}");
    assert!(!drawn.contains("Tab to add additional context."), "{drawn}");
    assert!(!drawn.contains("Additional context"), "{drawn}");
    let hints = frame.row(23);
    assert!(hints.contains("Shift+Enter Newline"), "{hints}");
    assert!(hints.contains("Tab Choices"), "{hints}");
    assert!(hints.contains("Enter Submit"), "{hints}");
    assert!(hints.contains("Esc Decline"), "{hints}");
    assert!(!hints.contains("↑↓ Move"), "{hints}");
}

/// The empty-selection alert needs room for itself beside a choice; a tiny
/// terminal hides the alert rather than the choice the person chooses from.
#[test]
fn a_tiny_question_box_keeps_the_choice_before_the_alert() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let mut q = owner_question("Pick", None, &["Staging"], true);
    q.blank = true;
    let mut screen = view(&blocks, &status);
    screen.question = Some(&q);
    screen.hide_timers = true;

    let roomy = drawn_at(&screen, 40, 10);
    assert!(roomy.contains("Staging"), "{roomy}");
    assert!(roomy.contains("Select at least one choice."), "{roomy}");

    let tiny = drawn_at(&screen, 40, 8);
    assert!(tiny.contains("Staging"), "{tiny}");
    assert!(
        !tiny.contains("Select at least one choice."),
        "the alert gives way before the only choice: {tiny}"
    );
}

/// An empty free-form question explains itself, and a blank submit says the
/// answer cannot be empty in the alert tone instead.
#[test]
fn a_free_form_question_shows_its_placeholder_and_blank_alert() {
    let blocks = Vec::new();
    let status = Status::Idle;
    let q = owner_question("What changed", None, &[], false);
    {
        let mut screen = view(&blocks, &status);
        screen.question = Some(&q);
        screen.hide_timers = true;
        assert!(drawn_at(&screen, 80, 24).contains("Type an answer."));
    }

    let mut answered = q;
    answered.blank = true;
    let mut screen = view(&blocks, &status);
    screen.question = Some(&answered);
    screen.hide_timers = true;
    let frame = probe_at(&screen, 80, 24);
    let drawn = drawn_at(&screen, 80, 24);
    assert!(drawn.contains("Type a non-blank answer."), "{drawn}");
    let (x, y) = frame.find("Type a non-blank answer.");
    assert_eq!(frame.hue(x, y), hue(Role::Alert));
}

/// Every elapsed readout is withheld while an owner question is visible, and
/// the cached transcript brings them back once the question is resolved.
#[test]
fn a_question_withholds_timers_and_resolving_it_restores_them() {
    let mut failed = finished("bad\n");
    failed.state = ToolState::Failed;
    failed.exit = Some(101);
    let mut running = running_tool();
    running.duration_ms = Some(2_000);
    let blocks = vec![
        pure_thought(1_200, "the quiet reasoning"),
        Block::Tool(failed),
        Block::Report {
            title: "reviewer agent completed".to_owned(),
            words: "Fine.".to_owned(),
            state: Some(AgentState::Finished),
            took_ms: Some(3_240),
            program: None,
            is_session: false,
            expanded: false,
        },
        Block::Reply {
            reasoning: "more working".to_owned(),
            text: "working on it".to_owned(),
            running: true,
            thought: Some(Duration::from_millis(1_200)),
            thinking: false,
        },
        Block::Tool(running),
    ];
    let status = Status::Working;
    let cache = RefCell::new(Rendered::default());
    let mut screen = view(&blocks, &status);
    screen.turn_ms = Some(65_000);
    screen.cache = Some(&cache);
    screen.dirty = 0;

    let before = drawn_at(&screen, 100, 30);
    assert!(before.contains("1m 05s"), "{before}");
    assert!(before.contains("Thought for 1.2s"), "{before}");
    assert!(before.contains("(exit 101) 1.4s"), "{before}");
    assert!(before.contains("2.0s"), "{before}");
    assert!(before.contains("✓ 3.2s"), "{before}");
    // Nothing in the transcript changes from here on, only what may be shown of it.
    screen.dirty = blocks.len();

    let q = owner_question("Which target", None, &["Staging"], false);
    screen.question = Some(&q);
    screen.hide_timers = true;
    let hidden = drawn_at(&screen, 100, 30);
    assert!(hidden.contains("Question"), "{hidden}");
    assert!(!hidden.contains("1m 05s"), "{hidden}");
    assert!(!hidden.contains("1.2s"), "{hidden}");
    assert!(!hidden.contains("1.4s"), "{hidden}");
    assert!(!hidden.contains("2.0s"), "{hidden}");
    assert!(!hidden.contains("3.2s"), "{hidden}");
    assert!(hidden.contains("Thought"), "{hidden}");
    assert!(!hidden.contains("Thought for"), "{hidden}");
    assert!(hidden.contains("(exit 101)"), "{hidden}");
    assert!(hidden.contains("working on it"), "{hidden}");

    screen.question = None;
    screen.hide_timers = false;
    let restored = drawn_at(&screen, 100, 30);
    assert!(restored.contains("1m 05s"), "{restored}");
    assert!(restored.contains("Thought for 1.2s"), "{restored}");
    assert!(restored.contains("(exit 101) 1.4s"), "{restored}");
    assert!(restored.contains("2.0s"), "{restored}");
}

/// A reply holding one fenced block, so a draw has code to highlight.
fn fenced_reply(index: usize) -> Block {
    Block::Reply {
        reasoning: String::new(),
        text: format!("answer {index}\n\n```rust\nfn main_{index}() {{\n    let x = 1;\n}}\n```"),
        running: false,
        thought: None,
        thinking: false,
    }
}

/// A surface holding `blocks`, drawn the way the loop draws it: through its own
/// transcript cache, settling what each frame reports.
fn surface_of(blocks: Vec<Block>) -> crate::app::App {
    let mut app = crate::app::App::new("a/model".to_owned(), crate::history::History::at(None));
    app.palette = palette().clone();
    app.transcript = TranscriptVerbosity::Full;
    app.blocks = blocks.into();
    app
}

fn shown(app: &mut crate::app::App) -> Probe {
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).expect("a buffer");
    let mut settled = Settled::default();
    terminal
        .draw(|frame| settled = draw(frame, &View::from(&*app)))
        .expect("the frame renders");
    app.settle(settled);
    let buffer = terminal.backend().buffer();
    let mut probe = Probe {
        symbols: Vec::new(),
        styles: Vec::new(),
        width: 60,
    };
    for y in 0..buffer.area.height {
        let mut line = String::new();
        for x in 0..buffer.area.width {
            line.push_str(buffer[(x, y)].symbol());
            probe.styles.push(buffer[(x, y)].style());
        }
        probe.symbols.push(line);
    }
    probe
}

fn highlighted() -> usize {
    crate::highlight::HIGHLIGHTED.with(std::cell::Cell::get)
}

/// Whether the `fn` of the first code row on screen is drawn in a hue.
fn code_is_coloured(probe: &Probe) -> bool {
    let (x, y) = probe.find("fn main_");
    probe.hue(x, y) != Color::Reset
}

/// Highlighting is what a transcript costs, so a draw pays it for the rows it
/// shows and not for the history above them.
#[test]
fn only_the_code_a_window_shows_is_highlighted() {
    let mut app = surface_of((0..200).map(fenced_reply).collect());
    let before = highlighted();

    let probe = shown(&mut app);

    assert!(code_is_coloured(&probe), "{}", probe.symbols.join("\n"));
    let lines = highlighted() - before;
    assert!(
        lines <= 30,
        "a 20-row window highlighted {lines} lines of 600"
    );
}

/// A reader who scrolled away keeps rows that froze before they were ever on
/// screen, and they are coloured when the reader reaches them.
#[test]
fn a_frozen_view_colours_the_code_a_reader_scrolls_to() {
    let mut app = surface_of((0..60).map(fenced_reply).collect());
    shown(&mut app);
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    shown(&mut app);
    assert!(app.frozen.is_some(), "scrolling away freezes");
    app.blocks.push(turn("a later question"));
    app.dirty = app.blocks.len() - 1;

    for _ in 0..8 {
        app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        shown(&mut app);
    }
    let probe = shown(&mut app);

    assert!(code_is_coloured(&probe), "{}", probe.symbols.join("\n"));
    let after = highlighted();
    shown(&mut app);
    assert_eq!(
        highlighted(),
        after,
        "a frozen row is coloured once, not on every frame"
    );
}

/// `Ctrl+O` on a block far back changes that block's rows and nobody else's.
#[test]
fn opening_a_block_far_above_the_tail_rebuilds_only_its_unit() {
    let mut blocks = vec![Block::Tool(finished("one\ntwo\nthree\nfour\nfive\n"))];
    blocks.extend((0..20).map(fenced_reply));
    let mut app = surface_of(blocks);
    shown(&mut app);
    app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    shown(&mut app);
    let kept: Vec<_> = app.rendered.borrow().blocks.clone();

    app.sets_open(Spot::Block(0), true);
    shown(&mut app);

    let rendered = app.rendered.borrow();
    assert!(!Arc::ptr_eq(&rendered.blocks[0], &kept[0]), "it opened");
    for (index, kept) in kept.iter().enumerate().skip(1).take(10) {
        assert!(
            Arc::ptr_eq(&rendered.blocks[index], kept),
            "unit {index} was rebuilt"
        );
    }
}

/// The live cap follows the terminal's height, and only commands and streaming
/// thoughts read it.
#[test]
fn a_height_change_rebuilds_only_the_units_that_read_it() {
    let blocks = vec![
        Block::Tool(finished("tail\n")),
        fenced_reply(1),
        fenced_reply(2),
    ];
    let mut rendered = Rendered::default();
    rendered.lines(&blocks, 60, 0, ink(), level(), 8, None);
    let kept = rendered.blocks.clone();

    rendered.lines(&blocks, 60, blocks.len(), ink(), level(), 24, None);

    assert!(Arc::ptr_eq(&rendered.blocks[1], &kept[1]));
    assert!(Arc::ptr_eq(&rendered.blocks[2], &kept[2]));
}

/// A transcript is measured uncoloured and coloured as it is read, so the two
/// layouts have to be the same rows of the same words at every width, both for
/// a finished reply and for one still arriving.
#[test]
fn code_takes_the_same_rows_with_and_without_its_colours() {
    let replies = [
        "```rust\nfn main() {\n\n\tlet 名前 = \"こんにちは世界、長い行は折り返す\"; // tail\n}\n```",
        "- item\n\n  ```python\n  def a_function_with_a_name_too_long_to_fit(one, two):\n      return one\n  ```\n\n> ```toml\n> [package]\n>\n> name = \"x\"\n> ```",
        "text\n\n    indented code block that is much longer than the row it sits on\n\nafter",
        "```json\n{\"open\": \"fence that never closes\",\n\n   \n",
        "```\n\n\n```\n\n```nosuchlanguage\nplain words here\n```",
    ];
    let coloured = ink().chrome;
    let mut plain = coloured;
    plain.unhighlighted = true;
    let words = |rows: &[Line<'static>]| rows.iter().map(ToString::to_string).collect::<Vec<_>>();
    for reply in replies {
        for width in [1, 4, 6, 9, 13, 24, 60] {
            let mut streaming = [MarkdownCache::default(), MarkdownCache::default()];
            let ends = reply.char_indices().map(|(at, _)| at).chain([reply.len()]);
            for end in ends {
                let [with, without] = &mut streaming;
                let with = words(with.render(&reply[..end], width, coloured, Style::new(), 2));
                let without = words(without.render(&reply[..end], width, plain, Style::new(), 2));
                assert_eq!(with, without, "{reply:?} to {end} at {width}");
            }
            let whole = crate::markdown::render(reply, width, coloured);
            let bare = crate::markdown::render(reply, width, plain);
            assert_eq!(words(&whole), words(&bare), "{reply:?} at {width}");
        }
    }
}

/// Rows are coloured from the live blocks only while those still hold the words
/// that froze: a frozen view never shows what was written after it.
#[test]
fn a_frozen_view_keeps_the_words_it_froze_where_they_changed_since() {
    let mut app = surface_of((0..60).map(fenced_reply).collect());
    shown(&mut app);
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    shown(&mut app);
    app.blocks[0] = fenced_reply(999);
    app.touch(0);

    app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    let screen = shown(&mut app).symbols.join("\n");

    assert!(screen.contains("main_0"), "{screen}");
    assert!(!screen.contains("main_999"), "{screen}");
}

/// Replies of one shape, whose row count depends on the width.
fn wrapped_replies(count: usize) -> Vec<Block> {
    (0..count)
        .map(|index| Block::Reply {
            reasoning: String::new(),
            text: format!("answer {index:03} {}", "and more words ".repeat(8)),
            running: false,
            thought: None,
            thinking: false,
        })
        .collect()
}

/// The rows one of the [`wrapped_replies`] takes at `width`.
fn reply_height(blocks: &[Block], width: usize) -> usize {
    Rendered::default().lines(&blocks[..1], width, 0, ink(), level(), 8, None)[0].len()
}

/// The rows of a frame `width` columns wide, drawn the way the loop draws it.
fn screen_rows(app: &mut crate::app::App, width: u16) -> Vec<String> {
    let (rows, _, _) = framed(app, (width, 20));
    rows.iter().map(|row| row.trim_end().to_owned()).collect()
}

/// The width can change between any two pieces of a reply, and each frame shows every
/// word that has arrived, once and in order, wrapped for the width it is drawn at.
#[test]
fn a_resize_in_the_middle_of_a_reply_reflows_it_without_losing_a_word() {
    let mut app = surface_of(Vec::new());
    let mut said = String::new();
    for (index, width) in [60, 24, 100, 31, 60, 24].into_iter().enumerate() {
        let piece = format!("piece {index} of a reply that wraps. ");
        app.apply(StreamItem::Event {
            event: Box::new(Event::transient(TransientPayload::ModelDelta {
                req_id: ReqId::from("r1".to_owned()),
                block: None,
                reasoning: None,
                text: Some(piece.clone()),
                tool_call_delta: None,
                opaque: None,
            })),
            queued_at_unix_us: None,
        });
        said.push_str(&piece);

        let screen = screen_rows(&mut app, width).join(" ");
        let words: Vec<&str> = screen.split_whitespace().collect();
        assert!(
            words.join(" ").contains(said.trim_end()),
            "at {width} columns: {words:?}"
        );
    }
}

/// Counting the rows above the window means laying out all of them, so the
/// marker says only that there is something to scroll back to.
#[test]
fn rows_above_the_window_are_marked_without_a_count() {
    let mut app = surface_of(wrapped_replies(200));
    let rows = screen_rows(&mut app, 60);
    assert_eq!(rows[1], " ⋯", "{rows:#?}");

    app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    let top = screen_rows(&mut app, 60);
    assert!(!top.iter().any(|row| row == " ⋯"), "{top:#?}");
    assert!(top.iter().any(|row| row.contains("answer 000")), "{top:#?}");

    let fits = screen_rows(&mut surface_of(wrapped_replies(1)), 60);
    assert!(!fits.iter().any(|row| row.contains('⋯')), "{fits:#?}");
}

/// A new width rewraps everything above a scrolled reader, so they are held on
/// the message and the row within it they were reading.
#[test]
fn a_width_change_keeps_a_scrolled_reader_on_the_same_message_and_row() {
    let blocks = wrapped_replies(200);
    let wide = reply_height(&blocks, 60);
    assert!(reply_height(&blocks, 40) > wide, "the width has to matter");
    let mut app = surface_of(blocks);
    screen_rows(&mut app, 60);
    // A page up, then a row at a time until a reply's first words are at the top.
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    let mut before = screen_rows(&mut app, 60);
    let line_up = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
    for _ in 0..wide {
        if before[2].contains("answer ") {
            break;
        }
        app.key(KeyEvent::new(KeyCode::Up, line_up));
        before = screen_rows(&mut app, 60);
    }
    let head = before[2].split(" and").next().expect("a reply").to_owned();
    assert!(head.contains("answer 19"), "{before:#?}");

    let narrowed = screen_rows(&mut app, 40);
    let restored = screen_rows(&mut app, 60);

    assert!(narrowed[2].starts_with(&head), "{narrowed:#?}");
    assert_eq!(restored, before);
}

/// The other verbosity folds the work between messages, which moves every row
/// number; the reader stays on the message they were reading.
#[test]
fn a_verbosity_change_keeps_a_scrolled_reader_on_the_same_message() {
    let blocks: Vec<Block> = wrapped_replies(60)
        .into_iter()
        .flat_map(|reply| [Block::Tool(finished("one\ntwo\n")), reply])
        .collect();
    let mut rendered = Rendered::default();
    let above: usize = rendered
        .lines(&blocks, 60, 0, ink(), level(), 8, None)
        .iter()
        .take(2 * 30 + 1)
        .map(|unit| unit.len())
        .sum();
    let mut app = surface_of(blocks);
    screen_rows(&mut app, 60);
    app.follow = false;
    app.scroll = above + 1;
    let before = screen_rows(&mut app, 60);
    assert!(before[2].contains("answer 030"), "{before:#?}");

    app.transcript = TranscriptVerbosity::Condensed;
    app.refresh_frozen();
    let after = screen_rows(&mut app, 60);

    assert!(after[2].contains("answer 030"), "{after:#?}");
}

/// The cost of a first frame, a new width, and a new verbosity follows the
/// window, not the transcript.
#[test]
fn only_the_units_a_window_needs_are_laid_out() {
    let mut app = surface_of(wrapped_replies(2_000));
    let laid = |app: &crate::app::App| app.rendered.borrow().laid_units();

    screen_rows(&mut app, 60);
    assert!(laid(&app) <= 30, "first frame laid out {}", laid(&app));

    screen_rows(&mut app, 40);
    assert!(laid(&app) <= 30, "a new width laid out {}", laid(&app));

    app.transcript = TranscriptVerbosity::Condensed;
    screen_rows(&mut app, 40);
    assert!(laid(&app) <= 30, "a new verbosity laid out {}", laid(&app));

    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    screen_rows(&mut app, 40);
    assert!(laid(&app) <= 40, "a page up laid out {}", laid(&app));

    screen_rows(&mut app, 60);
    assert!(
        laid(&app) <= 40,
        "a new width while scrolled laid out {}",
        laid(&app)
    );

    app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    let top = screen_rows(&mut app, 40);
    assert!(top[2].contains("answer 000"), "{top:#?}");
    assert!(
        laid(&app) <= 60,
        "a jump to the top laid out {}",
        laid(&app)
    );
}

/// Rows a reader is far from take memory for nothing. Coming back to them shows what a
/// surface shows that always held them.
#[test]
fn rows_far_above_the_newest_are_let_go_of() {
    let mut app = surface_of(wrapped_replies(2_000));
    let mut held = surface_of(wrapped_replies(2_000));
    let laid = |app: &crate::app::App| app.rendered.borrow().laid_units();
    let before = screen_rows(&mut app, 60);
    screen_rows(&mut held, 60);
    {
        let view = View::from(&app);
        let mut rendered = app.rendered.borrow_mut();
        for unit in 0..2_000 {
            rendered.measure(view.blocks, unit);
        }
    }
    assert_eq!(laid(&app), 2_000);
    // The row it was at has another number now, which only a draw may change.
    app.scroll = 0;

    assert_eq!(screen_rows(&mut app, 60), before);
    let kept = laid(&app);
    assert!((100..1_500).contains(&kept), "it keeps {kept}");
    for key in [
        KeyCode::PageUp,
        KeyCode::PageUp,
        KeyCode::Up,
        KeyCode::PageDown,
    ] {
        for app in [&mut app, &mut held] {
            app.key(KeyEvent::new(key, KeyModifiers::NONE));
        }
        assert_eq!(screen_rows(&mut app, 60), screen_rows(&mut held, 60));
    }
    app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    let top = screen_rows(&mut app, 60);
    assert!(top[2].contains("answer 000"), "{top:#?}");
}

/// An empty transcript has no unit to lay out and nothing above it.
#[test]
fn an_empty_transcript_scrolls_nowhere() {
    let mut app = surface_of(Vec::new());
    screen_rows(&mut app, 60);
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));

    let rows = screen_rows(&mut app, 60);

    assert!(!rows.iter().any(|row| row.contains('⋯')), "{rows:#?}");
    assert!(app.follow);
}

/// Turns of every shape a transcript holds, far more than one window of them.
fn long_transcript(turns: usize) -> Vec<Block> {
    let reply = |text: &str, reasoning: &str, thought: Option<u64>| Block::Reply {
        text: text.to_owned(),
        reasoning: reasoning.to_owned(),
        running: false,
        thought: thought.map(Duration::from_millis),
        thinking: false,
    };
    (0..turns)
        .flat_map(|n| {
            let printed: String = (0..n % 7 * 4)
                .map(|line| format!("turn {n} output line {line}\n"))
                .collect();
            [
                turn(&format!("question {n}")),
                reply("", "look before leaping", Some(2_000)),
                Block::Tool(finished(&format!("first {n}\n"))),
                // A reply that draws nothing sits between two commands.
                reply("", "", None),
                Block::Tool(finished(&printed)),
                reply(
                    &format!(
                        "answer {n} {}\n\n- item\n\n```rust\nfn f_{n}() {{}}\n```",
                        "and more words ".repeat(n % 5)
                    ),
                    "then say so",
                    Some(1_000 + n as u64),
                ),
            ]
        })
        .collect()
}

/// One frame of `app`: what is on the screen, its styles, and where it settled.
fn framed(
    app: &mut crate::app::App,
    (width, height): (u16, u16),
) -> (Vec<String>, Vec<Style>, Settled) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    let mut settled = Settled::default();
    terminal
        .draw(|frame| settled = draw(frame, &View::from(&*app)))
        .expect("the frame renders");
    app.settle(settled.clone());
    let buffer = terminal.backend().buffer();
    let mut rows = vec![String::new(); usize::from(height)];
    let mut styles = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rows[usize::from(y)].push_str(buffer[(x, y)].symbol());
            styles.push(buffer[(x, y)].style());
        }
    }
    (rows, styles, settled)
}

/// Laying out a window at a time draws what laying out the whole transcript
/// draws, through every way of moving about in it.
#[test]
fn a_windowed_transcript_draws_what_a_whole_one_would() {
    use KeyCode::{Char, Down, End, Home, PageDown, PageUp, Up};
    let (none, ctrl, shift) = (
        KeyModifiers::NONE,
        KeyModifiers::CONTROL,
        KeyModifiers::SHIFT,
    );
    enum Step {
        Key(KeyCode, KeyModifiers),
        Size(u16, u16),
        Arrive(&'static str),
        Fold(TranscriptVerbosity),
    }
    use Step::{Arrive, Fold, Key, Size};
    let steps = [
        Key(PageUp, none),
        Key(PageUp, none),
        Key(Char('o'), ctrl),
        Key(Up, shift),
        Key(Up, ctrl | shift),
        Key(PageDown, none),
        Key(Char('o'), ctrl),
        Arrive("arrived while away"),
        Key(PageUp, none),
        Size(44, 20),
        Key(PageUp, none),
        Arrive("arrived after the new width"),
        Size(44, 30),
        Key(Down, shift),
        Size(72, 20),
        Key(Home, ctrl),
        Key(PageDown, none),
        Key(PageDown, none),
        Key(Char('o'), ctrl),
        Key(PageUp, none),
        Key(PageUp, none),
        Key(PageUp, none),
        Key(End, ctrl),
        Key(Char('o'), ctrl),
        Arrive("arrived while following"),
        Key(Char('o'), ctrl),
        Size(100, 20),
        Size(36, 20),
        Key(PageUp, none),
        Fold(TranscriptVerbosity::Condensed),
        Key(PageUp, none),
        Fold(TranscriptVerbosity::Full),
        Key(PageDown, none),
        Size(36, 4),
        Key(PageUp, none),
        Key(Down, ctrl | shift),
    ];
    for verbosity in [TranscriptVerbosity::Full, TranscriptVerbosity::Condensed] {
        for commands in [CommandLevel::Command, CommandLevel::Description] {
            let mut windowed = surface_of(long_transcript(60));
            windowed.transcript = verbosity;
            windowed.commands = commands;
            let mut whole = surface_of(long_transcript(60));
            whole.transcript = verbosity;
            whole.commands = commands;
            whole.rendered.borrow_mut().lay_out_whole();
            let mut size = (72, 20);
            let resumed = framed(&mut windowed, size);
            let reference = framed(&mut whole, size);
            assert_eq!(resumed.0, reference.0, "{verbosity:?} {commands:?}");

            for (count, step) in steps.iter().enumerate() {
                for app in [&mut windowed, &mut whole] {
                    match step {
                        Key(code, held) => {
                            app.key(KeyEvent::new(*code, *held));
                        }
                        Size(..) => {}
                        Arrive(said) => {
                            app.push_block(turn(said));
                            app.push_block(Block::Tool(finished("late\noutput\n")));
                        }
                        Fold(other) => {
                            app.transcript = *other;
                            app.refresh_frozen();
                        }
                    }
                }
                if let Size(width, height) = step {
                    size = (*width, *height);
                }
                let (rows, styles, settled) = framed(&mut windowed, size);
                let (all, plain, expected) = framed(&mut whole, size);
                let at = format!("{verbosity:?} {commands:?} step {count}");
                assert_eq!(rows, all, "{at}");
                assert_eq!(styles, plain, "{at}");
                assert_eq!(
                    (
                        settled.follow,
                        settled.newest,
                        settled.stood,
                        settled.unseen,
                        settled.height
                    ),
                    (
                        expected.follow,
                        expected.newest,
                        expected.stood,
                        expected.unseen,
                        expected.height
                    ),
                    "{at}"
                );
            }
        }
    }
}

/// A unit the reader has not reached is laid out when they do, and still shows
/// what it held when the view froze.
#[test]
fn a_frozen_view_keeps_the_mark_a_later_failure_takes_from_an_unreached_turn() {
    let mut blocks = wrapped_replies(300);
    blocks.insert(1, turn("an early question"));
    let mut app = surface_of(blocks);
    screen_rows(&mut app, 60);
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    screen_rows(&mut app, 60);

    app.failed("that did not run", "check the command and try again");
    app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    let (rows, styles, _) = framed(&mut app, (60, 20));

    let row = rows
        .iter()
        .position(|row| row.contains("an early question"))
        .unwrap_or_else(|| panic!("the early turn is on screen:\n{rows:#?}"));
    let column = rows[row].chars().position(|c| c == '◆').expect("its mark");
    assert_eq!(styles[row * 60 + column].fg, Some(hue(Role::User)));
}

/// Keeping an unreached turn's frozen rows lays it out, which renumbers every
/// row under it; a page key still moves a page from where the reader is.
#[test]
fn a_page_key_still_moves_a_page_after_an_unreached_turn_is_kept() {
    let scrolled = || {
        let mut blocks = wrapped_replies(300);
        blocks.insert(1, turn("an early question"));
        let mut app = surface_of(blocks);
        screen_rows(&mut app, 60);
        app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        screen_rows(&mut app, 60);
        app
    };
    let (mut kept, mut control) = (scrolled(), scrolled());

    kept.failed("that did not run", "check the command and try again");
    kept.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    control.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    let after = screen_rows(&mut kept, 60);
    let expected = screen_rows(&mut control, 60);

    assert!(!kept.follow, "{after:#?}");
    // The question that did not run is not one that these rows answer.
    assert_eq!(after[2..6], expected[2..6]);
}

/// A transcript that loses a unit and becomes small enough to be laid out whole
/// renumbers its rows, and a following view stays on the newest ones.
#[test]
fn losing_a_unit_at_the_whole_layout_limit_leaves_a_following_view_at_the_end() {
    let mut app = surface_of(wrapped_replies(129));
    screen_rows(&mut app, 60);

    app.remove_block(128);
    let rows = screen_rows(&mut app, 60);

    let screen = rows.join("\n");
    assert!(screen.contains("answer 127"), "{screen}");
    assert!(screen.contains("answer 126"), "{screen}");
}

/// The gap between two commands is decided by what draws between them, asked
/// without laying it out, so it has to agree with what laying it out draws.
#[test]
fn only_what_draws_rows_counts_as_between_two_commands() {
    let mut shapes = Vec::new();
    for (text, reasoning) in [("", ""), ("  ", "why"), ("words", ""), ("words", "why")] {
        for thought in [None, Some(Duration::ZERO), Some(THOUGHT_FLOOR)] {
            for (running, thinking) in [(false, false), (true, false), (true, true)] {
                shapes.push(Block::Reply {
                    text: text.to_owned(),
                    reasoning: reasoning.to_owned(),
                    running,
                    thought,
                    thinking,
                });
            }
        }
    }
    shapes.extend(["", "  ", "printed"].map(|text| Block::Output(text.to_owned())));
    shapes.push(turn("a question"));
    shapes.push(Block::Tool(finished("")));
    shapes.push(Block::Skill {
        name: "a".to_owned(),
    });
    for (at, shape) in shapes.iter().enumerate() {
        for expanded in [false, true] {
            let mut rows = Vec::new();
            block_lines(&mut rows, shape, 40, ink(), level(), 8, expanded);
            assert_eq!(
                super::cache::draws(shapes[..].into(), at, expanded),
                !rows.is_empty(),
                "shape {at}, expanded {expanded}"
            );
        }
    }
    assert!(!super::cache::draws(shapes[..].into(), shapes.len(), false));
}

/// A new width while following shows the newest rows, not the row number the
/// old width happened to leave the view on.
#[test]
fn widening_while_following_stays_on_the_newest_rows() {
    let mut app = surface_of(wrapped_replies(200));
    screen_rows(&mut app, 40);

    let wider = screen_rows(&mut app, 100);

    assert!(app.follow);
    let screen = wider.join("\n");
    assert!(screen.contains("answer 199"), "{screen}");
    assert!(screen.contains("answer 196"), "{screen}");
}

/// A call above the window can grow while a unit between it and the window has
/// not been laid out, which moves the row numbers under it.
#[test]
fn a_call_growing_above_unreached_units_leaves_a_following_view_at_the_end() {
    let call = |lines: usize| {
        let output: String = (0..lines).map(|line| format!("line {line}\n")).collect();
        Block::Tool(Tool {
            shell: None,
            state: ToolState::Running,
            expanded: true,
            ..finished(&output)
        })
    };
    let mut blocks = wrapped_replies(200);
    blocks.push(call(1));
    blocks.extend(wrapped_replies(12));
    let at = 200;
    let mut app = surface_of(blocks);
    screen_rows(&mut app, 60);
    let before = screen_rows(&mut app, 61);

    app.blocks[at] = call(20);
    app.touch(at);
    let after = screen_rows(&mut app, 61);

    assert_eq!(after, before);
}

/// An answer is a command's block without the command: the same mark, the same edge for
/// how it went, and one row of what came back.
#[test]
fn an_agents_answer_is_drawn_as_a_commands_output_is() {
    let ended = |title: &str, words: &str, state, expanded| Block::Report {
        title: title.to_owned(),
        words: words.to_owned(),
        state,
        took_ms: Some(3_240),
        program: None,
        is_session: false,
        expanded,
    };
    let report = |expanded| {
        ended(
            "reviewer agent completed",
            "## Findings\n\n- an overflow in `lex`\n- a leak",
            Some(AgentState::Finished),
            expanded,
        )
    };
    let blocks = vec![
        turn("review the parser"),
        Block::Note {
            kind: NoteKind::Wake,
            text: "Servo continued after 1 agent finished".to_owned(),
        },
        report(false),
        report(true),
        ended("Agent 2 failed", "no key", Some(AgentState::Failed), false),
        ended("Agent 3 was stopped", "", Some(AgentState::Stopped), false),
        ended("Agent 4 answered", "Fine.", None, false),
    ];
    let drawn = drawn_at(&view(&blocks, &Status::Idle), 60, 30);
    insta::assert_snapshot!(drawn);

    let hidden = View {
        hide_timers: true,
        ..view(&blocks, &Status::Idle)
    };
    let drawn = drawn_at(&hidden, 60, 30);
    assert!(drawn.contains('✓') && !drawn.contains("3.2s"), "{drawn}");
    for width in [1, 6, 20] {
        drawn_at(&view(&blocks, &Status::Idle), width, 24);
    }
}

#[test]
fn a_message_of_another_session_follows_its_title_and_folds() {
    let message = |words: &str, expanded| Block::Report {
        title: "Billing export".to_owned(),
        words: words.to_owned(),
        state: None,
        took_ms: None,
        program: None,
        is_session: true,
        expanded,
    };
    let long = "one two three four five six seven ".repeat(12);
    let blocks = vec![
        message("RetryPolicy::new now takes a Duration, not seconds.", false),
        Block::Note {
            kind: NoteKind::Feedback,
            text: servo_agent_plugin_sdk::held_line(
                Some("Billing export"),
                PermissionMode::All,
                PermissionMode::Auto,
            ),
        },
        message(&long, false),
        message(&long, true),
    ];
    insta::assert_snapshot!(drawn_at(&view(&blocks, &Status::Idle), 60, 34));
    for width in [1, 6, 20] {
        drawn_at(&view(&blocks, &Status::Idle), width, 24);
    }
}

/// The surface behind the question about leaving, with that question up.
fn leaving() -> App {
    let mut app = App::new(
        "claude-sonnet-5".to_owned(),
        crate::history::History::at(None),
    );
    app.cwd = "~/src/servo".to_owned();
    app.branch = Some("main".to_owned());
    app.leaving = Some(crate::leaving::Leaving::new(crate::leaving::Going {
        turns: 1,
        commands: 0,
        agents: 2,
        jobs: 1,
        workflows: 0,
    }));
    app
}

#[test]
fn the_question_about_leaving_takes_the_fields_place() {
    insta::assert_snapshot!(drawn_at(&View::from(&leaving()), 80, 24));
}

/// A short terminal gives up the air before the choices, and a choice that is not on
/// screen cannot be taken.
#[test]
fn a_short_terminal_shows_the_choices_about_leaving_it_can() {
    for (height, shown) in [(24, 2), (9, 2), (8, 1), (7, 0)] {
        let app = leaving();
        let frame = drawn_at(&View::from(&app), 80, height);
        assert!(frame.contains("Still running: 1 turn"), "{height}: {frame}");
        let leaving = app.leaving.as_ref().expect("the question");
        assert_eq!(leaving.shown.get(), shown, "{height}: {frame}");
    }
}

/// A command or a switch behind an idle session still says something is
/// happening, and stops saying it while a list waits on the person.
#[test]
fn a_wait_of_the_surfaces_own_is_shown_until_a_list_is_up() {
    let blocks = vec![turn("/worktree new")];
    let status = Status::Idle;
    let waiting = View {
        activity: Some("Running /worktree"),
        ..view(&blocks, &status)
    };
    assert!(drawn(&waiting, 12).contains("Running /worktree"));

    let open = Picker::new("Resume which session?", sessions(), 12);
    let picking = View {
        activity: Some("Running /resume"),
        ..picking(&blocks, &status, &open)
    };
    assert!(!drawn_at(&picking, 80, 24).contains("Running /resume"));
}

/// The plugin's own word for what it is doing says more than the command's name.
#[test]
fn a_plugin_status_is_said_over_the_surfaces_own_wait() {
    let blocks = vec![turn("/worktree new")];
    let status = Status::Idle;
    let both = View {
        activity: Some("Running /worktree"),
        plugin_status: Some("Creating a worktree"),
        ..view(&blocks, &status)
    };
    let drawn = drawn(&both, 12);
    assert!(drawn.contains("Creating a worktree"), "{drawn}");
    assert!(!drawn.contains("Running /worktree"), "{drawn}");
}

/// A command the person ran is drawn as their turn is: a green `$` and the band
/// over its own line, green however it ended, with what it printed on the page.
#[test]
fn a_command_the_person_ran_sits_on_their_band_and_its_output_does_not() {
    let mut ran = finished("src");
    ran.description = "ls missing".to_owned();
    ran.command = "ls missing".to_owned();
    ran.person = true;
    ran.state = ToolState::Failed;
    ran.exit = Some(1);
    let blocks = vec![Block::Tool(ran)];
    let view = view(&blocks, &Status::Idle);
    let frame = probe_at(&view, 48, 14);
    let band = palette().style(Role::Band).bg.expect("a fill");

    let (dollar, row) = frame.find("$ ls missing");
    assert_eq!(frame.hue(dollar, row), hue(Role::User));
    for x in 0..48 {
        assert_eq!(frame.ground(x, row), band, "cell {x} of the command's row");
    }
    let (_, printed) = frame.find("src");
    assert_ne!(
        frame.ground(MARK, printed),
        band,
        "the output is off the band"
    );
}

/// The model's command keeps its accent `$` and no band.
#[test]
fn a_command_the_model_ran_takes_no_band() {
    let blocks = vec![Block::Tool(finished("ok"))];
    let view = view(&blocks, &Status::Idle);
    let frame = probe_at(&view, 48, 14);
    let (dollar, row) = frame.find("$ ");
    assert_eq!(frame.hue(dollar, row), hue(Role::Accent));
    assert_ne!(Some(frame.ground(0, row)), palette().style(Role::Band).bg);
}

/// At the level that sets the model's commands against each other, a person's
/// keeps the blank row every turn has, so two bands never run together.
#[test]
fn a_persons_command_keeps_its_row_of_air_at_the_description_level() {
    let person = |command: &str| {
        let mut ran = finished("");
        ran.description = command.to_owned();
        ran.command = command.to_owned();
        ran.person = true;
        Block::Tool(ran)
    };
    let blocks = vec![person("true"), person("false"), Block::Tool(finished(""))];
    let mut view = view(&blocks, &Status::Idle);
    view.commands = CommandLevel::Description;
    let frame = probe_at(&view, 48, 20);
    let (_, first) = frame.find("$ true");
    let (_, second) = frame.find("$ false");
    let (_, model) = frame.find("$ run the tests");
    assert_eq!(second - first, 2, "a blank row between two of the person's");
    assert_eq!(model - second, 2, "and before the model's");
}

/// A real command keeps the field's accent once its line is a turn, on whichever
/// row the wrap put it, and the words around it stay prose.
#[test]
fn a_marked_name_keeps_its_accent_in_the_transcript() {
    let blocks = vec![Block::User {
        text: "please look this over carefully with /okf now".to_owned(),
        ran: true,
        files: Vec::new(),
        attachments: Vec::new(),
        marks: vec![(37..41, Role::Accent)],
        agents: Vec::new(),
    }];
    let view = view(&blocks, &Status::Idle);
    let frame = probe_at(&view, 30, 14);
    let (name, row) = frame.find("/okf");
    assert_eq!(frame.hue(name, row), hue(Role::Accent));
    assert_eq!(frame.hue(name + 3, row), hue(Role::Accent));
    assert_ne!(
        frame.hue(name + 5, row),
        hue(Role::Accent),
        "`now` is prose"
    );
    let (first, top) = frame.find("please");
    assert_ne!(frame.hue(first, top), hue(Role::Accent));
    assert!(row > top, "the name wrapped to a later row");
}

#[test]
fn a_command_in_a_named_shell_shows_its_name() {
    let tool = |command: &str, expanded| Tool {
        shell: Some("py".to_owned()),
        command: command.to_owned(),
        expanded,
        ..finished("all good\n")
    };
    for (level, expanded) in [
        (CommandLevel::Command, false),
        (CommandLevel::Output, false),
        (CommandLevel::Command, true),
    ] {
        let rows = rendered_tool(tool("cd api\npytest", expanded), 60, level).join("\n");
        assert!(rows.contains("↳ [py] cd api"), "{rows}");
        assert_eq!(rows.matches("[py]").count(), 1, "{rows}");
    }
    let long = "x".repeat(200);
    for level in [CommandLevel::Command, CommandLevel::Output] {
        let widest = |tool| {
            let rows = rendered_tool(tool, 40, level);
            rows.iter().map(|row| cells(row)).max()
        };
        let clean = Tool {
            shell: None,
            ..tool(&long, false)
        };
        assert_eq!(widest(tool(&long, false)), widest(clean));
    }
}

#[test]
fn a_line_above_the_status_line_says_that_a_backup_answers() {
    let status = Status::Idle;
    let said = "Opus 5.6 is not answering, using GPT-5.2 as your backup for now";
    let mut shown = view(&[], &status);
    shown.on_backup = Some(said.to_owned());
    let drawn = drawn_at(&shown, 80, 10);
    let row = drawn.lines().rev().nth(1).unwrap_or_default();
    assert_eq!(row.trim(), said);
}

/// With room beside the conversation, the answer moves it over and covers none of it.
#[test]
fn from_130_columns_the_answer_stands_beside_the_conversation() {
    let blocks = conversation();
    let status = Status::Idle;
    let open = answered("why", &long_answer());
    let view = View {
        max_width: Some(120),
        ..floating(&blocks, &status, &open)
    };
    let edges = |width: u16| {
        let frame = probe_at(&view, width, 24);
        let corners = |row: String| {
            let corner = |glyph| row.chars().position(|c| c == glyph);
            (corner('╭'), row.chars().rev().position(|c| c == '╮'))
        };
        let title = frame.row(0);
        let field = (1..24).map(|y| frame.row(y)).find(|row| row.contains('╭'));
        let field = field
            .expect("the field")
            .chars()
            .take_while(|c| *c != '╮')
            .count();
        (corners(title.to_owned()), field)
    };
    // Below that it lies over the conversation, under the title line.
    assert_eq!(edges(129).0.0, None);
    assert_eq!(edges(130), ((Some(78), Some(1)), 76));
    assert_eq!(edges(160), ((Some(96), Some(1)), 94));
    // Both have their most, and are centered together.
    assert_eq!(edges(240), ((Some(140), Some(21)), 138));
}

#[test]
fn a_call_that_became_a_job_names_the_job_and_how_long_it_ran() {
    let mut tool = finished("so far\n");
    tool.state = ToolState::Job;
    tool.job = Some("3".to_owned());
    tool.exit = None;
    tool.duration_ms = Some(120_004);
    let blocks = vec![Block::Tool(tool)];
    let mut screen = view(&blocks, &Status::Idle);
    screen.transcript = TranscriptVerbosity::Full;
    let drawn = drawn_at(&screen, 60, 16);
    assert!(drawn.contains("→ Job 3 · 2m"), "{drawn}");
    assert!(!drawn.contains("so far"), "{drawn}");
    screen.hide_timers = true;
    let drawn = drawn_at(&screen, 60, 16);
    assert!(drawn.contains("→ Job 3"), "{drawn}");
    assert!(!drawn.contains("2m"), "{drawn}");
}

fn news_rows(news: WorkflowNews, width: usize) -> Vec<Line<'static>> {
    let palette = Palette::default();
    let mut lines = Vec::new();
    workflow_lines(&mut lines, &news, width, Ink::new(&palette));
    lines
}

fn plain_rows(lines: &[Line<'_>]) -> Vec<String> {
    lines.iter().map(|line| line.to_string()).collect()
}

/// The check before a start is said with what the person chose joined to it.
#[test]
fn a_checked_workflow_is_joined_to_the_answer() {
    let news = WorkflowNews::checked("fix-tests", "the sandbox is off", "Run anyway");
    let lines = news_rows(news, 120);
    let rows = plain_rows(&lines);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows[0].starts_with(" ❯  Fix Tests workflow, before the start: "),
        "{rows:?}"
    );
    assert_eq!(rows[1], " └→ Run anyway");
    let palette = Palette::default();
    let answer = lines[1].spans.last().expect("the answer");
    assert_eq!(answer.style, palette.style(Role::Prose));
}

#[test]
fn an_answer_is_joined_to_the_question_of_its_workflow() {
    let news = WorkflowNews::answered("fix-tests", 1, "Approve", "Merge them?", "yes", "squash");
    let lines = news_rows(news, 120);
    assert_eq!(
        plain_rows(&lines),
        [
            " ❯  Fix Tests workflow asks: Merge them?",
            " └→ yes: squash"
        ]
    );
    let answer = lines[1].spans.last().expect("the answer");
    assert_eq!(answer.style, Palette::default().style(Role::Prose));
}

/// The line that starts a run and the two rows about it are one block: a line goes down the
/// gutter from the mark and ends in an arrow at the last remark.
#[test]
fn a_started_workflow_is_joined_to_what_is_said_of_it() {
    let steps = ["Find", "Convert", "Merge"].map(str::to_owned).to_vec();
    let started = WorkflowNews::started("convert-files", 1, steps);
    let lines = news_rows(started.clone(), 120);
    let rows = plain_rows(&lines);
    assert_eq!(
        rows[0],
        " ❯  Started Convert Files workflow: Find, Convert, Merge"
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[1],
        format!(
            " │  {}",
            servo_agent_plugin_sdk::protocol::WORKFLOW_STARTED[0]
        )
    );
    assert_eq!(
        rows[2],
        format!(
            " └→ {}",
            servo_agent_plugin_sdk::protocol::WORKFLOW_STARTED[1]
        )
    );
    let palette = Palette::default();
    let style = |row: usize, text: &str| {
        let span = lines[row]
            .spans
            .iter()
            .find(|span| span.content.trim() == text);
        span.expect("it is a span of its own").style
    };
    assert_eq!(style(0, "❯"), palette.style(Role::Workflow));
    assert_eq!(style(0, "Convert Files"), palette.style(Role::Workflow));
    assert_eq!(style(2, "└→"), palette.style(Role::Dim));

    // The line goes on beside each row a narrower terminal needs.
    let rows = plain_rows(&news_rows(started, 40));
    let arrow = rows
        .iter()
        .position(|row| row.contains("└→"))
        .expect("one arrow");
    assert!(
        rows[1..arrow].iter().all(|row| row.starts_with(" │  ")),
        "{rows:?}"
    );
    assert!(
        rows[arrow + 1..].iter().all(|row| row.starts_with("    ")),
        "{rows:?}"
    );
}

#[test]
fn other_news_of_a_workflow_is_one_line_with_the_reason_in_its_own_color() {
    let failed = WorkflowNews::step_failed(
        "convert",
        1,
        "Test",
        Some("src/x.js".to_owned()),
        "It exited with 1",
    );
    let lines = news_rows(failed, 90);
    assert_eq!(
        plain_rows(&lines),
        [" ❯  Convert workflow: Test failed for src/x.js. It exited with 1"]
    );
    let last = lines[0].spans.last().expect("words");
    assert_eq!(last.style, Palette::default().style(Role::Warn));

    // The number stands apart, and the name of a setting stays as it is typed.
    let failed = WorkflowNews::step_failed("improve", 1, "Judge#2", None, "sandbox.mode is none");
    let lines = news_rows(failed, 90);
    assert_eq!(
        plain_rows(&lines),
        [" ❯  Improve workflow: Judge #2 failed. sandbox.mode is none"]
    );
    let sign = lines[0].spans.iter().find(|span| span.content == "#");
    let sign = sign.expect("it is a span of its own");
    assert_eq!(sign.style, Palette::default().style(Role::Dim));
}

/// The diagram of a workflow stands over its start, from top to bottom where it is too wide.
/// One that has no room at all is left out.
#[test]
fn the_diagram_of_a_workflow_stands_over_its_start() {
    let source = "flowchart LR\n  b0[\"Find<br/>agent\"]\n  subgraph g0[\"Convert: each file\"]\n    \
                  b1[\"Rewrite<br/>agent\"]\n    b2[\"Test<br/>npm test\"]\n  end\n  \
                  b1 --> b2\n  b0 --> g0";
    let started = WorkflowNews::started("convert", 1, vec!["Find".to_owned()]);
    let started = started.with_diagram(source);
    let rows = |width| plain_rows(&news_rows(started.clone(), width));
    let at = |rows: &[String], text: &str| {
        let row = rows.iter().position(|row| row.contains(text));
        row.unwrap_or_else(|| panic!("no {text} in {rows:#?}"))
    };
    let wide = rows(100);
    assert_eq!(at(&wide, "Find"), at(&wide, "Rewrite"), "{wide:#?}");
    let line = at(&wide, "❯  Started Convert workflow");
    assert_eq!(wide[line - 1], "");
    assert!(line > at(&wide, "Rewrite"));
    let narrow = rows(34);
    assert!(at(&narrow, "Find") < at(&narrow, "Rewrite"), "{narrow:#?}");
    assert!(narrow.iter().any(|row| row.contains('▼')), "{narrow:#?}");
    assert!(rows(12)[0].starts_with(" ❯  "));
}

#[test]
fn the_inputs_of_a_typed_workflow_are_marked_up_to_its_text() {
    let candidates = [Candidate {
        name: "improve".to_owned(),
        kind: crate::menu::Kind::Workflow,
        inputs: vec!["file".to_owned(), "focus".to_owned()],
        ..Candidate::default()
    }];
    let marks = |text: &str| -> Vec<(String, Role)> {
        let draft = crate::input::Draft {
            text: text.to_owned(),
            ..crate::input::Draft::default()
        };
        let numbers = crate::numbers::Numbers::default();
        let marks = prompt_marks(&draft, &candidates, &[], &numbers).into_iter();
        marks
            .map(|(at, role)| (text[at].to_owned(), role))
            .collect()
    };
    let said = |text: &str, role| (text.to_owned(), role);
    assert_eq!(
        marks("/improve file=@src/a.rs focus=\"a b\" and file=b"),
        [
            said("/improve", Role::Workflow),
            said("file", Role::Workflow),
            said("=", Role::Dim),
            said("@src/a.rs", Role::Steer),
            said("focus", Role::Workflow),
            said("=", Role::Dim),
        ]
    );
    assert_eq!(
        marks("/improve a=b file=c"),
        [said("/improve", Role::Workflow)]
    );
    assert_eq!(marks("/workflows"), [said("/workflows", Role::Accent)]);
}

/// What leads somewhere in a note is a link, and the rest of it is as dim as before.
#[test]
fn a_note_links_addresses_accounts_and_numbers() {
    let text = "Signed in to GitHub as @octo-cat for #312, not a#1 or #2x: https://a.dev/b.";
    let palette = Palette::new(servo_agent_plugin_sdk::Theme::dark(), true, false);
    let ink = Ink::new(&palette);
    let marks = web_marks(text, ink);
    let said: Vec<&str> = marks.iter().map(|(at, _)| &text[at.clone()]).collect();
    assert_eq!(said, ["@octo-cat", "#312", "https://a.dev/b"]);

    let mut lines = Vec::new();
    note_lines(&mut lines, NoteKind::Feedback, text, 30, ink);
    let whole: String = lines
        .iter()
        .flat_map(|line| line.spans[1..].iter().map(|span| span.content.as_ref()))
        .collect();
    assert!(
        whole.contains("@octo-cat") && whole.contains("#312"),
        "{whole}"
    );
    let linked: Vec<&str> = lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style.underline_color.is_some())
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(linked, ["@octo-cat", "#312", "https://a.dev/b"]);
}

/// The mark is the only color on the row, and how it went stands where a command has that.
#[test]
fn what_another_session_asked_is_a_quiet_row_with_its_time_at_the_edge() {
    let asked = |answered| {
        vec![Block::Note {
            kind: NoteKind::Asked {
                answered,
                duration_ms: 6_200,
            },
            text: "Billing export asked: Which retry rules did you settle on, and where are they?"
                .to_owned(),
        }]
    };
    let blocks = asked(true);
    let frame = probe_at(&view(&blocks, &Status::Idle), 60, 12);
    let y = (0..12)
        .find(|y| frame.row(*y).contains("Billing export asked:"))
        .expect("it is drawn");
    let row = frame.row(y);
    assert_eq!(row.chars().nth(MARK - 2), Some('&'), "{row}");
    assert!(row.trim_end().ends_with("✓ 6.2s"), "{row}");
    assert_eq!(frame.hue(MARK - 2, y), hue(Role::Session));
    assert_eq!(frame.hue(MARK, y), hue(Role::Dim));
    assert!(frame.row(y + 1).contains("they?"), "{}", frame.row(y + 1));
    let failed = drawn_at(&view(&asked(false), &Status::Idle), 60, 12);
    assert!(failed.contains("✗ 6.2s"), "{failed}");
}

fn shown_picture(
    name: &str,
    caption: Option<&str>,
    kept: Option<std::path::PathBuf>,
) -> ShownPicture {
    ShownPicture {
        name: name.to_owned(),
        caption: caption.map(str::to_owned),
        kept,
    }
}

/// A terminal that draws no pictures names each on a row, with what it shows beside it, or
/// under it where there is little room.
#[test]
fn pictures_that_are_shown_are_named_with_what_they_show() {
    let block = Block::Pictures(vec![
        shown_picture("before.png", Some("The third plan is cut off"), None),
        shown_picture("phone.png", None, None),
        shown_picture("after-the-fix.png", Some("All three share the width"), None),
    ]);
    assert_eq!(
        rows_of(&block, 70),
        [
            "   Image · before.png         The third plan is cut off",
            "   Image · phone.png",
            "   Image · after-the-fix.png  All three share the width",
        ]
    );
    assert_eq!(
        rows_of(&block, 34),
        [
            "   Image · before.png",
            "   The third plan is cut off",
            "   Image · phone.png",
            "   Image · after-the-fix.png",
            "   All three share the width",
        ]
    );
}

/// Two pictures stand side by side where there is room for both, and one under the other
/// where there is not.
#[test]
fn pictures_that_are_shown_stand_side_by_side_where_the_terminal_draws_them() {
    let folder = tempfile::tempdir().expect("a folder");
    let kept = |name: &str| {
        let path = folder.path().join(name);
        image::RgbImage::new(200, 40).save(&path).expect("an image");
        Some(path)
    };
    let blocks = [Block::Pictures(vec![
        shown_picture("before.png", Some("Cut off"), kept("before.png")),
        shown_picture("after.png", None, kept("after.png")),
    ])];
    let mut view = view(&blocks, &Status::Idle);
    view.pictures = Some(crate::pictures::Cell {
        width: 10,
        height: 20,
    });
    let on_one_row = |screen: &str| {
        let named = |line: &str| line.contains("before.png") && line.contains("after.png");
        screen.lines().any(named)
    };
    let wide = drawn(&view, 24);
    assert!(on_one_row(&wide), "{wide}");
    assert!(wide.contains('\u{10eeee}'), "{wide}");
    let narrow = drawn_at(&view, 50, 24);
    assert!(!on_one_row(&narrow), "{narrow}");
    assert!(narrow.contains('\u{10eeee}'), "{narrow}");
}
