//! Drawing the chrome, the transcript, and the prompt.
//!
//! The chrome is reserved whatever the terminal is doing: a title row naming where
//! the session runs, the turns waiting on a dock, the field the prompt is typed
//! into with a blank row on either side of it, and a status row carrying the model
//! and the keys. The transcript takes what is left, and is read from its newest
//! line upwards so a reply that outgrows the screen shows its end rather than its
//! start. What the session is doing sits in a sticky row directly above the field,
//! so it stays in view while the transcript is scrolled or frozen.
//!
//! Between the transcript and the gestures on it there is one rule worth naming
//! once: every block gets a blank row above and below it, and a turn gets two. A
//! person skimming a long session finds the next thing by the space before it, so
//! the space is enforced when the transcript is assembled rather than by whichever
//! block happened to be drawn last.

use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::ansi;
use crate::app::{
    App, Approval, Attachment, AttachmentKind, Block, NoteKind, Question, Status, Summary, Tool,
    ToolState, Unit, carried_thought, group_normal_start, group_summary_stats, plain,
    unit_expandable, units,
};
use crate::aside::Aside;
use crate::keymap::{KeyAction, Keymap};
use crate::list;
use crate::markdown::MarkdownCache;
use crate::menu::{Candidate, Menu};
use crate::pager::{Mode, Pager};
use crate::palette_style::PaletteStyle;
use crate::picker::{self, Picker};
use servo_agent_sdk::CommandLevel;
use servo_agent_sdk::StartupQuestion;
use servo_agent_sdk::SubmitWhileRunning;
use servo_agent_sdk::TranscriptVerbosity;
use servo_agent_sdk::Usage;
use servo_agent_sdk::palette::{Paint, Palette, Rgb, Role, Tone};
use servo_agent_sdk::{PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot};

/// How many rows of transcript the field may never take.
///
/// The rows below the title line that stay the transcript's however much is typed
/// into the field: a prompt that grew until it filled the screen would leave the
/// turn it was answering invisible.
const TRANSCRIPT_FLOOR: usize = 5;

/// The rows a screen spends on everything that is not the field, which is what the
/// field's own growth is measured against.
///
/// The title row, the rows the transcript keeps whatever else is going on, the
/// dock, the completion list, the sticky activity row directly above the field,
/// the two rows of the field's frame, the blank row under it, and the status row.
/// The activity row is reserved even when idle, so a turn starting or ending never
/// changes how many rows the transcript has.
fn chrome(menu: usize, dock: usize) -> usize {
    1 + TRANSCRIPT_FLOOR + dock + menu + 1 + 2 + 1 + 1
}

/// What the view draws, borrowed so a test can build one without a session.
pub(crate) struct View<'a> {
    pub(crate) blocks: &'a [Block],
    pub(crate) prompt: &'a str,
    /// Where the cursor sits in the prompt, in bytes.
    pub(crate) cursor: usize,
    /// Stretches of the prompt drawn in a role of their own: pasted text, typed
    /// mentions, and a typed slash command, in that order of precedence.
    pub(crate) marks: Vec<(Range<usize>, Role)>,
    /// Whether the line is one `Enter` runs as a command: it opens with a typed `!`.
    pub(crate) shell: bool,
    pub(crate) model: &'a str,
    /// The reasoning effort the next turn asks for, when one is in effect.
    pub(crate) effort: Option<&'a str>,
    /// Where the session runs, as the title row shows it.
    pub(crate) cwd: &'a str,
    /// The branch the working tree is on, when it is a checkout at all.
    pub(crate) branch: Option<&'a str>,
    /// The last reply's counts, until the title row can report context and cost.
    pub(crate) usage: Option<Usage>,
    pub(crate) status: &'a Status,
    /// The live status a plugin reports, shown above the prompt.
    pub(crate) plugin_status: Option<&'a str>,
    /// The first row of the transcript to show, once it is scrolled up.
    /// While following, it is also the highest row the view has reached, so a
    /// streaming block that grows and then folds does not move the rows above it
    /// back down.
    pub(crate) scroll: usize,
    /// The transcript area's height on the previous draw, used to rebase a follow
    /// anchor when the viewport geometry changes.
    pub(crate) window: usize,
    /// Whether the transcript follows its newest row.
    pub(crate) follow: bool,
    /// The last line the reply being written has streamed, for the status row.
    pub(crate) preview: Option<Cow<'a, str>>,
    /// The turns sent that have not started, oldest first.
    pub(crate) queued: &'a [String],
    /// The lines steered into the running turn that it has not committed yet,
    /// oldest first.
    pub(crate) steering: Vec<&'a str>,
    /// What `Enter` does with a line sent while a turn runs.
    pub(crate) submit_while_running: SubmitWhileRunning,
    /// Whether the terminal reports keys in full: it tells `Ctrl+Enter` from `Enter`
    /// and says when a modifier is held. Where it does not, the hint names `Alt+Enter`
    /// (`Option+Enter` on a Mac), which every terminal sends as its own key, and the
    /// send control draws no word, because it could not follow the key.
    pub(crate) enhanced_keys: bool,
    /// Whether Ctrl or Alt is held, which makes `Enter` the alternate submit.
    pub(crate) alternate_held: bool,
    /// The keys the status row and a picker's edge teach.
    pub(crate) keys: &'a Keymap,
    /// The `/keybinds` screen, when it is over the surface.
    pub(crate) keybinds: Option<&'a crate::keybinds::Editor>,
    /// How long the turn in flight has run, which is the time the model has been
    /// working on the line the reader is waiting on.
    ///
    /// Counted by the surface on the tick and handed here as a number, so a draw is
    /// a function of what the surface already has: a snapshot of the screen does not
    /// depend on when it was taken.
    pub(crate) turn_ms: Option<u64>,
    /// Prompt adornments contributed by the terminal and plugins.
    pub(crate) adornments: &'a [Arc<dyn PromptAdornment>],
    /// How many background jobs the session has running.
    pub(crate) background_jobs: usize,
    /// Whether the pop-up asking to force-stop them is open.
    pub(crate) force_stop: bool,
    /// How much of each command is drawn before it is expanded.
    pub(crate) commands: CommandLevel,
    /// The list the field has open, while it is naming a command.
    pub(crate) menu: Option<Menu>,
    /// The list a command is asking a person to choose from, while it waits.
    pub(crate) picker: Option<&'a Picker>,
    /// The answer floated over the transcript, while one is open.
    pub(crate) aside: Option<&'a Aside>,
    /// The page a command is showing over everything between the title and the
    /// status row, while it waits.
    pub(crate) page: Option<&'a Pager>,
    /// The question blocking the session from opening, while the surface waits.
    pub(crate) startup: Option<&'a StartupQuestion>,
    /// Whether that question is an approval request, where `Esc` denies.
    pub(crate) approving: bool,
    /// The owner question from the model, while one is waiting for an answer.
    /// Approval and startup take precedence and hide it without discarding its draft.
    pub(crate) question: Option<&'a Question>,
    /// Whether live turn and duration clocks are withheld for the visible question.
    pub(crate) hide_timers: bool,
    /// Where an approval request is told how many of its choices were drawn.
    pub(crate) shown: Option<&'a std::cell::Cell<usize>>,
    /// The approval request, when the startup question is one: its whole command
    /// is drawn and scrolls before every choice is offered.
    pub(crate) approval: Option<&'a Approval>,
    /// Which startup choice the reader is on.
    pub(crate) startup_pick: usize,
    /// How many ticks the surface has counted while busy, which is where the
    /// transcript's spinner positions come from.
    pub(crate) ticks: u64,
    /// How many ticks the surface has counted, including while idle, which is
    /// where prompt adornments' spinners come from.
    pub(crate) adornment_ticks: u64,
    /// The tones every mark on the surface is drawn from.
    pub(crate) palette: &'a Palette,
    /// What the transcript drew last, when the surface keeps one.
    pub(crate) cache: Option<&'a RefCell<Rendered>>,
    /// The first block whose lines are no longer the ones the cache holds.
    pub(crate) dirty: usize,
    /// The transcript as it was when the reader scrolled away from the newest row.
    pub(crate) frozen: Option<&'a Snapshot>,
    /// Rows that have arrived below the frozen view since it froze.
    pub(crate) unseen: usize,
    /// Highest live row count already counted in `unseen`.
    pub(crate) frozen_high: usize,
    /// The reply whose reasoning is expanded, when one is.
    pub(crate) expanded_reply: Option<usize>,
    /// How much of the transcript is folded into working groups.
    pub(crate) transcript: TranscriptVerbosity,
    /// The folded group `Ctrl+O` opened, when one is.
    pub(crate) expanded_group: Option<usize>,
    /// The first block belonging to the turn in flight.
    pub(crate) turn_start: usize,
}

/// What in the field is drawn apart from plain typed text: a paste, a typed
/// leading slash command, a mid-prompt skill or mention, and a typed shell `!`.
/// A paste takes precedence over the other marks.
fn prompt_marks(
    draft: &crate::input::Draft,
    candidates: &[Candidate],
) -> Vec<(Range<usize>, Role)> {
    let mut marks: Vec<(Range<usize>, Role)> = draft
        .pasted
        .iter()
        .cloned()
        .map(|range| (range, Role::Paste))
        .collect();
    if draft.typed_at(0) && draft.text.starts_with('/') {
        let end = draft
            .text
            .find(char::is_whitespace)
            .unwrap_or(draft.text.len());
        marks.push((0..end, Role::Accent));
    } else if draft.typed_at(0) && draft.text.starts_with('!') {
        marks.push((0..1, Role::Shell));
    } else if !draft.text.starts_with(['/', '!']) {
        marks.extend(
            crate::mention::ranges(draft)
                .into_iter()
                .map(|range| (range, Role::Steer)),
        );
        marks.extend(skill_marks(draft, candidates));
    }
    marks
}

/// The typed mid-prompt `/name` words that name a skill of `candidates`, exact
/// or by alias, for drawing in the accent role. A word only matches when the `/`
/// begins a word, as the completion list reads it.
fn skill_marks(draft: &crate::input::Draft, candidates: &[Candidate]) -> Vec<(Range<usize>, Role)> {
    crate::menu::inline_skills(draft, candidates)
        .into_iter()
        .map(|(range, _)| (range, Role::Accent))
        .collect()
}

impl<'a> From<&'a App> for View<'a> {
    fn from(app: &'a App) -> Self {
        let draft = app.input.as_draft();
        let prompt = app.input.text();
        Self {
            blocks: &app.blocks,
            prompt,
            cursor: app.input.cursor(),
            marks: prompt_marks(&draft, &app.candidates),
            shell: draft.typed_at(0) && draft.text.starts_with('!'),
            model: &app.model,
            effort: app.effort.as_deref(),
            cwd: &app.cwd,
            branch: app.branch.as_deref(),
            usage: app.usage,
            status: &app.status,
            plugin_status: app.plugin_status.as_deref(),
            scroll: app.scroll,
            window: app.window,
            follow: app.follow,
            preview: app.preview(),
            queued: &app.queued,
            steering: app.steering.iter().map(|line| line.text.as_str()).collect(),
            submit_while_running: app.submit_while_running,
            enhanced_keys: crate::terminal::enhanced_keys(),
            alternate_held: app.alternate_held(),
            keys: &app.keymap,
            keybinds: app.keybinds.as_ref(),
            turn_ms: app.turn_ms,
            adornments: crate::adornments::builtin_slice(),
            background_jobs: app.background_jobs,
            force_stop: app.force_stop,
            commands: app.commands,
            menu: app.list(),
            picker: app.picker.as_ref(),
            aside: app.aside.as_ref(),
            page: app.page.as_ref(),
            startup: app
                .startup
                .as_ref()
                .or_else(|| app.approval.as_ref().map(|approval| &approval.question)),
            startup_pick: app
                .approval
                .as_ref()
                .map_or(app.startup_pick, |approval| approval.pick),
            approving: app.approval.is_some(),
            question: app
                .question
                .as_ref()
                .filter(|_| app.approval.is_none() && app.startup.is_none()),
            hide_timers: app.plugin_status.is_some()
                || (app.question.is_some() && app.approval.is_none() && app.startup.is_none()),
            shown: app.approval.as_ref().map(|approval| &approval.shown),
            approval: app.approval.as_ref(),
            ticks: app.ticks,
            adornment_ticks: app.adornment_ticks,
            palette: &app.palette,
            cache: Some(&app.rendered),
            dirty: app.dirty,
            frozen: app.frozen.as_ref(),
            unseen: app.unseen,
            frozen_high: app.frozen_high,
            expanded_reply: app.expanded_reply,
            transcript: app.transcript,
            expanded_group: app.expanded_group,
            turn_start: app.turn_start,
        }
    }
}

/// Where a draw left the transcript.
///
/// The draw is the only place that knows how tall the transcript is, so the row
/// it settled on is handed back: without it a page key would count from a row
/// that is not on the screen, and a reader at the bottom would never start
/// following again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The first row the view showed.
    pub(crate) top: usize,
    /// The live bottom row this draw computed, before any follow anchor kept the
    /// view higher. Upward scrolling leaves follow from here so a stale anchor
    /// does not swallow the gesture.
    pub(crate) bottom: usize,
    /// The transcript area's height this draw used.
    pub(crate) window: usize,
    /// Whether the view was at the bottom, and so follows what arrives.
    pub(crate) follow: bool,
    /// How many rows of transcript the view showed, which is a page to the keys
    /// that move by one.
    pub(crate) height: usize,
    /// The newest expandable block the view showed, which is the one `Ctrl+O`
    /// toggles: a reader who scrolled back to an earlier block is looking at that
    /// one, and the block below it may be off the screen.
    pub(crate) command: Option<usize>,
    /// The transcript to keep frozen while the reader is scrolled away.
    pub(crate) frozen: Option<Snapshot>,
    /// Rows that have arrived below the frozen view since it froze.
    pub(crate) unseen: usize,
    /// Highest live row count already counted in `unseen`.
    pub(crate) high: usize,
    /// Whether this draw actually showed the force-stop question.
    pub(crate) force_stop_shown: bool,
}

impl Default for Settled {
    fn default() -> Self {
        Self {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        }
    }
}

/// The transcript's rendered rows, kept while the reader scrolls away from them.
///
/// Rebuilding from the live blocks would let a streaming turn reflow what the
/// reader is looking at, which is the one thing freezing the viewport is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    width: usize,
    blocks: Vec<Arc<[Line<'static>]>>,
    expandable: Vec<bool>,
    /// The block index each drawn unit starts at, so `Ctrl+O` opens the unit the
    /// reader is looking at even after the live transcript has moved on.
    starts: Vec<usize>,
    /// The first row of each unit in `blocks`, parallel to `blocks`.
    offsets: Vec<usize>,
    /// Total rows across every unit, without the trailing blank row.
    rows: usize,
    /// The rows the transcript had arrived in when it was frozen.
    arrived: usize,
}

impl Snapshot {
    fn new(
        blocks: &[Arc<[Line<'static>]>],
        layout: &[Unit],
        opens: &[bool],
        width: usize,
        arrived: usize,
    ) -> Self {
        let mut offsets = Vec::with_capacity(blocks.len());
        let mut rows = 0;
        for block in blocks {
            offsets.push(rows);
            rows += block.len();
        }
        Self {
            width,
            blocks: blocks.to_vec(),
            expandable: opens.to_vec(),
            starts: layout.iter().map(|unit| unit.start()).collect(),
            offsets,
            rows,
            arrived,
        }
    }

    fn total(&self) -> usize {
        self.rows + 1
    }

    fn opens(&self, at: usize) -> bool {
        self.expandable.get(at).copied().unwrap_or(false)
    }
}

pub(crate) fn draw(frame: &mut Frame<'_>, view: &View<'_>) -> Settled {
    let area = frame.area();
    // The page goes down first, so everything after it draws over the theme's
    // background instead of the terminal's. A theme with no page, a terminal
    // with 16 colours and `NO_COLOR` all style it as nothing.
    frame
        .buffer_mut()
        .set_style(area, view.palette.page_style());
    let worded = send(view).word.is_some();
    let asking = view.startup.is_some();
    let questioning = !asking && view.question.is_some();
    let modal = asking || questioning;
    // The completion list takes its rows before the field asks for any: it stands
    // over the transcript, never over the field the reader is typing into.
    let menu = if modal {
        0
    } else {
        view.menu.as_ref().map_or(0, |menu| menu.height() + 1)
    };
    let dock = dock_rows(&view.steering, view.queued) as usize;
    // A startup or owner question is the only thing to answer, so it may take the
    // room the transcript would keep: a short terminal still has to show the
    // question and its choices or the answer being typed.
    let most = match modal {
        true => (area.height as usize).saturating_sub(6 + dock),
        false => (area.height as usize).saturating_sub(chrome(menu, dock)),
    };
    // The field grows upward with what is typed into it and stops before the
    // transcript would be left with nothing to show but its last row. What the
    // field cannot take it scrolls, so the caret's row is always drawn.
    let rows = if asking {
        startup_rows(view, area.width as usize, most)
    } else if questioning {
        question_rows(view, area.width as usize, most)
    } else {
        prompt_rows(view.prompt, area.width as usize, worded, most)
    };
    // The title and status rows are always there, so the transcript gives way
    // first: a surface without its chrome would not say where it is or what the
    // keys do, and an idle screen has nothing to show but its own last rows.
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(if modal { 0 } else { TRANSCRIPT_FLOOR as u16 }),
        Constraint::Length(dock_rows(&view.steering, view.queued)),
        Constraint::Length(1),
        Constraint::Length(menu as u16),
        Constraint::Length((rows + 2) as u16),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    draw_title(frame, layout[0], view);
    let mut settled = draw_transcript(frame, layout[1], view);
    draw_dock(frame, layout[2], view);
    draw_activity(frame, layout[3], view);
    if let Some(open) = &view.menu {
        crate::menu::draw(frame, layout[4], open, view.palette);
    }
    if asking {
        draw_startup(frame, layout[5], view, rows);
    } else if questioning {
        draw_question(frame, layout[5], view, rows, view.keybinds.is_none());
    } else {
        draw_prompt(
            frame,
            layout[5],
            view,
            rows,
            view.picker.is_none()
                && view.keybinds.is_none()
                && view.aside.is_none()
                && view.page.is_none()
                && !view.force_stop,
        );
    }
    draw_prompt_adornments_below(frame, layout[6], view);
    draw_status(frame, layout[7], view);
    // Last, so a box can never be painted over: a command's box is over the
    // transcript's own band, and the rows below it belong to the field and the
    // status line whether or not a command is asking something.
    if let Some(open) = view.picker {
        crate::picker::draw(frame, layout[1], open, view.palette, view.keys);
    }
    // The `/keybinds` screen takes the whole band between the title and the status
    // row, field and all: it is a screen of its own and not a box on the transcript.
    if let Some(editor) = view.keybinds {
        let band = Rect {
            x: area.x,
            y: layout[1].y,
            width: area.width,
            height: layout[6].y.saturating_sub(layout[1].y),
        };
        if let Some(caret) = crate::keybinds::draw(frame, band, editor, view.palette) {
            frame.set_cursor_position(caret);
        }
    }
    if let Some(open) = view.aside {
        crate::aside::draw(frame, layout[1], open, view.palette, view.keys);
    }
    if view.force_stop {
        settled.force_stop_shown = draw_force_stop(frame, layout[1], view);
    }
    // A page is the whole band between the title and the status row: it is what is
    // being read, not a box over the conversation, so the field, the dock and the
    // activity row are underneath it and come back as they were.
    if let Some(open) = view.page {
        let band = Rect {
            x: area.x,
            y: layout[1].y,
            width: area.width,
            height: layout[7].y.saturating_sub(layout[1].y),
        };
        crate::pager::draw(frame, band, open, view.palette);
    }
    settled
}

/// One piece of a chrome row: the spans that are drawn or dropped together.
type Piece = Vec<Span<'static>>;

/// The cells `pieces` take side by side, separated as `draw_row` separates them.
fn pieces_width(pieces: &[Piece], gap: usize) -> usize {
    let cells: usize = pieces
        .iter()
        .map(|piece| piece.iter().map(Span::width).sum::<usize>())
        .sum();
    if pieces.len() > 1 {
        cells + gap * (pieces.len() - 1)
    } else {
        cells
    }
}

/// One piece on the right side of a chrome row, with whether it gives way before
/// other pieces when the row runs out of room.
struct RightPiece {
    spans: Piece,
    durable: bool,
}

impl RightPiece {
    fn durable(spans: Piece) -> Self {
        Self {
            spans,
            durable: true,
        }
    }

    fn sheds_first(spans: Piece) -> Self {
        Self {
            spans,
            durable: false,
        }
    }
}

fn right_pieces_width(pieces: &[RightPiece], gap: usize) -> usize {
    let cells: usize = pieces
        .iter()
        .map(|piece| piece.spans.iter().map(Span::width).sum::<usize>())
        .sum();
    if pieces.len() > 1 {
        cells + gap * (pieces.len() - 1)
    } else {
        cells
    }
}

/// A chrome row: `left` against the left edge, `right` against the right one.
///
/// The left side is the row: a title has to say where you are and a status row has
/// to say what answers, so both keep their left and shed their right from the
/// front, giving up the key that matters least before the one that stops a turn.
/// A right piece marked `durable: false` sheds before any other right piece. What
/// is left over is clipped rather than taken away whole: a row that named nothing
/// would read as a surface that knows nothing.
fn draw_row(frame: &mut Frame<'_>, area: Rect, gap: usize, left: Vec<Piece>, right: Vec<Piece>) {
    draw_row_inner(
        frame,
        area,
        gap,
        left,
        right.into_iter().map(RightPiece::durable).collect(),
    );
}

fn draw_row_inner(
    frame: &mut Frame<'_>,
    area: Rect,
    gap: usize,
    mut left: Vec<Piece>,
    mut right: Vec<RightPiece>,
) {
    let room = area.width as usize;
    // The gap between the two sides, which is the width of one separation while
    // both have something in them.
    let between = |left: &[Piece], right: &[RightPiece]| -> usize {
        if left.is_empty() || right.is_empty() {
            0
        } else {
            gap
        }
    };
    let fits = |left: &[Piece], right: &[RightPiece]| -> bool {
        pieces_width(left, gap) + between(left, right) + right_pieces_width(right, gap) <= room
    };
    loop {
        if fits(&left, &right) {
            break;
        }
        // Whole pieces at a time, and the widest-purpose piece last: the keys go
        // from their front, then the detail trailing the left side, and only then
        // is what the row exists to say cut short.
        if let Some(index) = right.iter().position(|piece| !piece.durable) {
            right.remove(index);
        } else if !right.is_empty() {
            right.remove(0);
        } else if left.len() > 1 {
            left.pop();
        } else {
            break;
        }
    }
    if !fits(&left, &right) {
        let room_left =
            room.saturating_sub(right_pieces_width(&right, gap) + between(&left, &right));
        if let Some(last) = left.last_mut().and_then(|piece| piece.last_mut()) {
            last.content = clip(last.content.as_ref(), room_left).into();
        }
    }

    let (l, r) = (pieces_width(&left, gap), right_pieces_width(&right, gap));
    let space = " ".repeat(gap);
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, piece) in left.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(space.clone()));
        }
        spans.extend(piece);
    }
    if r > 0 {
        // The gap the fit loop reserved, then the rest of the row. Padding to the
        // edge rather than to a minimum: a minimum that overflowed pushed the
        // right group's last cells off the row when it very nearly filled it.
        spans.push(Span::raw(" ".repeat(room.saturating_sub(l + r))));
        for (index, piece) in right.into_iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw(space.clone()));
            }
            spans.extend(piece.spans);
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The mark before the branch name on the title row.
///
/// `⤷` (ARROW DOWN THEN RIGHT) is a line that comes down and turns away, which is
/// the branch drawn rather than implied: the row's other arrow is the field's `→`,
/// and a branch that pointed at the text would read as the same gesture. It is a
/// Narrow character, like everything else the surface draws, so the title row
/// measures the same on a terminal that widens ambiguous characters and one that
/// does not.
const BRANCH: char = '⤷';

/// The glyphs a command block is drawn with.
///
/// `$` starts the command's own row: what was asked for, in the surface's one
/// accent for chrome that is not prose. `↳` (DOWNWARDS ARROW WITH TIP RIGHTWARDS,
/// U+21B3) starts the second row, the command that was actually run — the branch
/// glyph's gesture one weight lighter, a line that came down and turned away, so a
/// command reads as a step below the turn that asked for it. Both are Narrow, so the
/// mark's cell measures one column whichever glyph is in it.
const CALL: char = '$';
const COMMAND: char = '↳';

/// The mark a thought takes: `◌` (DOTTED CIRCLE, U+25CC), drawn dimmed.
///
/// A thought is a block of its own the way a turn and a reply are, so it gets a mark
/// of its own rather than the column's empty cells: `◆` is the person and the wedge
/// or disc is the model's answer, and an outline is the model working towards one.
/// Dimmed, because it is the model's own aside and it sits over its own words.
const THOUGHT: char = '◌';

/// The mark a passing remark takes: `~` (TILDE, U+007E), the machine talking about
/// itself — a session started, a leftover command stopped.
///
/// ASCII, so it is one cell in every character-width mode. The `·` it replaced was
/// East Asian **Ambiguous**, and a mark that widens is a mark that moves the words
/// after it on the one terminal that does.
const REMARK: char = '~';

/// The mark a harness wake takes: `↵` (DOWNWARDS ARROW WITH CORNER LEFTWARDS,
/// U+21B5), the harness returning to the conversation after something it was
/// waiting on settled. Neutral width, so it stays one cell beside the other marks.
const ACTIVATED: char = '↵';

/// The mark the surface takes when it is waiting on the person: `?` (QUESTION
/// MARK, U+003F), ASCII and one cell.
const ASKED: char = '?';

/// The mark a problem takes: `!` (EXCLAMATION MARK, U+0021), the command line's
/// own glyph, in the same cell every other mark takes.
///
/// One glyph, two tones: amber when the surface carried on, red when what was
/// asked for did not run. A reader learns one shape and reads the colour as how
/// bad, and it is ASCII, so it is one cell everywhere, in every character-width
/// mode — a problem may not be the block that reflows on a terminal that widens
/// ambiguous characters.
const FAULT: char = '!';

/// The cell every mark on the surface sits in, and the cells a block's words start
/// after.
///
/// The turn's `◆`, the reply's wedge and disc, a command's `$` and `↳`, and a
/// note's `~`, `?` or `!` all take the same column, so the transcript has one ragged
/// edge instead of one per block type. A body starts in the cell after the mark,
/// which is what makes a wrapped row and its first row line up.
pub(crate) const MARK: usize = 3;

/// The title row: where the session runs, and what the session has cost.
///
/// The right half is where `context` and `cost` belong. Neither is available yet —
/// the protocol carries no context window and the config refuses to price tokens —
/// so it holds the last reply's counts until they are. The condition the session is
/// in is not here: it moves as the turn moves, and a row whose left half never
/// changes is a row the eye stops checking.
fn draw_title(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let palette = view.palette;
    // Where the session runs is the row's context, not its news: both halves are
    // metadata, and nothing in the row takes a tone but the glyph that names the
    // branch.
    let dim = palette.style(Role::Dim);
    let mut left = vec![vec![Span::styled(view.cwd.to_owned(), dim)]];
    if let Some(branch) = view.branch {
        // The glyph is the same chrome a command's `$` is: the accent, in the row
        // that is otherwise metadata, because the mark names the thing and the name
        // after it is the value. One cell separates it from the directory: a
        // second one only pushed the two apart on a row that has nothing to say.
        left.push(vec![
            Span::styled(format!("{BRANCH} "), palette.style(Role::Accent)),
            Span::styled(branch.to_owned(), dim),
        ]);
    }
    let mut right: Vec<Piece> = Vec::new();
    if let Some(usage) = view.usage {
        right.push(vec![Span::styled(tokens(usage), palette.style(Role::Dim))]);
    }
    draw_row(frame, area, GAP_TIGHT, left, right);
}

/// The status row: what answers, what it just said, and the keys that steer it.
///
/// The name of the model leads the row, because it is the one thing on the surface
/// that says whose words these are and it is the piece the reader is least able to
/// infer. What the session is *doing* is not here: that belongs over the transcript
/// beside the mark, where the eye already is and where it moves, and a row that
/// carried both would spend the model's cells saying `ready` at a session with
/// nothing in flight.
///
/// The left side is the row, so a narrow terminal keeps the name and sheds the keys
/// from their front: the last hint left is the one that gets a person out of
/// whatever has the keyboard, and the name is clipped only when the row cannot hold
/// it either.
fn draw_status(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let palette = view.palette;
    // The model, which is the one fact the row exists for. How long the turn has
    // run is not here: it belongs with the words that say the turn is running, over
    // the transcript, and a clock that sat here said how long the session had been
    // open as much as it said how long anything was taking.
    let mut left = vec![vec![Span::styled(
        view.model.to_owned(),
        palette.style(Role::Prose),
    )]];
    // The effort the next turn asks for, dimmed and right after the model,
    // capitalized like the other bare labels on the surface: it qualifies whose
    // words these are the way the model does, and is omitted when no level is in
    // effect so the row does not spend cells saying none.
    if let Some(effort) = view.effort {
        let mut chars = effort.chars();
        let label = chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().collect::<String>() + chars.as_str()
        });
        left.push(vec![Span::styled(label, palette.style(Role::Dim))]);
    }
    // The newest line the reply has streamed, dimmed to a preview: it is the
    // model's words, but the row is not where they are read, and one long line
    // stops the row saying everything else it has to say.
    if let Some(preview) = &view.preview {
        left.push(vec![Span::styled(
            format!("… {}", one_line(preview, PREVIEW)),
            palette.style(Role::Dim),
        )]);
    }
    let keys: Vec<Piece> = control_hints(view)
        .iter()
        .map(|hint| hint_piece(palette, hint))
        .collect();
    draw_row(frame, area, GAP, left, keys);
}

/// A hint as the row draws it: each cap bright, the chord joined with a dim `+`, and
/// the verb behind it dimmer still, so a row of keys reads as keys and not as words.
fn hint_piece(palette: &Palette, hint: &Hint) -> Piece {
    let mut piece: Piece = Vec::new();
    for (index, key) in hint.keys.iter().enumerate() {
        if index > 0 {
            piece.push(Span::styled("+", palette.style(Role::Dim)));
        }
        piece.push(Span::styled(key.clone(), palette.style(Role::Prose)));
    }
    piece.push(Span::raw(" "));
    piece.push(Span::styled(hint.verb.to_owned(), palette.style(Role::Dim)));
    piece
}

/// One control the status row teaches: the keys that do it, and what it does.
struct Hint {
    /// Each cap of the chord, joined with `+` when it is drawn.
    keys: Vec<String>,
    /// What it does, one word, in the dim tone behind the caps.
    verb: &'static str,
}

/// The keys worth teaching right now, at most four, chosen by what has the
/// keyboard.
///
/// The row teaches what the next keypress can do, so it answers to the focus: a
/// list standing open over the field is moved through with the arrows and taken
/// with `Tab` — or, when it has nothing to offer and the arrows walk history
/// instead, closed with `Esc` alone — a picker holds the whole surface and is
/// moved through with `j`/`k` and closed with `Esc`, a floated answer is closed with
/// `Esc` and has its scroll keys on its own top edge, a page does the same and says
/// whether `Esc` closes it or only leaves the row it opened, a startup question takes
/// `j`/`k` to move and `Enter`/`Esc` to choose or decline, and the field — the focus
/// nearly all of the time — takes `Shift+Enter` for a new line and `Ctrl+O` for a
/// command's output. `Ctrl+Enter` joins them only while a turn is running, because
/// that is the one time it changes what the next line does, and it names the one
/// thing `Enter` does not. A verb starts with a capital, like every other word the
/// surface writes about itself.
///
/// The keys are the ones the keymap holds, so a person who moved one is taught
/// where it went, and a hint whose action has no key is left out rather than
/// teaching a key that does nothing.
///
/// Order is read left to right and shed from the front, so each list ends on the
/// key that leaves: `Esc` out of a list, and the field's own last word.
fn control_hints(view: &View<'_>) -> Vec<Hint> {
    let keys = view.keys;
    // The screen that lists the keys has its own, which are not bindings.
    if let Some(editor) = view.keybinds {
        let piece = |keys: &[&str], verb: &'static str| Hint {
            keys: keys.iter().map(|cap| (*cap).to_owned()).collect(),
            verb,
        };
        return match editor.mode() {
            crate::keybinds::Mode::Browse => vec![
                piece(&["Enter"], "Rebind"),
                piece(&["Ctrl", "R"], "Reset"),
                piece(&["Esc"], "Close"),
            ],
            crate::keybinds::Mode::Capture(_) => vec![piece(&["Esc"], "Cancel")],
            crate::keybinds::Mode::Confirm { .. } => {
                vec![piece(&["Enter"], "Move"), piece(&["Esc"], "Keep")]
            }
        };
    }
    let hint = |action: KeyAction, verb: &'static str| {
        keys.first(action).map(|key| Hint {
            keys: key.caps(),
            verb,
        })
    };
    if view.startup.is_some() {
        let (previous, next, choose, leave, refuse) = if view.approving {
            (
                KeyAction::ApprovalPrevious,
                KeyAction::ApprovalNext,
                KeyAction::ApprovalChoose,
                KeyAction::ApprovalDeny,
                "Deny",
            )
        } else {
            (
                KeyAction::PickerPrevious,
                KeyAction::PickerNext,
                KeyAction::PickerChoose,
                KeyAction::PickerCancel,
                "Decline",
            )
        };
        // Only the question the surface asks of a person who might type a line is
        // answered by arrows alone: `j` and `k` are text in an approval request.
        return [
            moving(keys, previous, next, !view.approving),
            hint(choose, "Choose"),
            hint(leave, refuse),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(question) = view.question
        && view.startup.is_none()
    {
        if question.is_choice() {
            let decline = hint(KeyAction::QuestionDecline, "Decline");
            if question.context_focused {
                return [
                    hint(KeyAction::QuestionNewline, "Newline"),
                    Some(Hint {
                        keys: vec!["Tab".to_owned()],
                        verb: "Choices",
                    }),
                    hint(KeyAction::QuestionSubmit, "Submit"),
                    decline,
                ]
                .into_iter()
                .flatten()
                .collect();
            }
            let move_hint = Some(Hint {
                keys: vec!["j".to_owned(), "k".to_owned()],
                verb: "Move",
            });
            let context = Some(Hint {
                keys: vec!["Tab".to_owned()],
                verb: "Context",
            });
            if question.multiple {
                let toggle = Hint {
                    keys: vec!["Space".to_owned()],
                    verb: "Toggle",
                };
                return [
                    move_hint,
                    Some(toggle),
                    context,
                    hint(KeyAction::QuestionSubmit, "Submit"),
                    decline,
                ]
                .into_iter()
                .flatten()
                .collect();
            }
            return [
                move_hint,
                context,
                hint(KeyAction::QuestionSubmit, "Choose"),
                decline,
            ]
            .into_iter()
            .flatten()
            .collect();
        }
        return [
            hint(KeyAction::QuestionSubmit, "Submit"),
            hint(KeyAction::QuestionNewline, "Newline"),
            hint(KeyAction::QuestionDecline, "Decline"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if view.force_stop {
        return [
            hint(KeyAction::ForceStopConfirm, "Force-stop"),
            hint(KeyAction::ForceStopCancel, "Cancel"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(page) = view.page {
        let esc = Hint {
            keys: vec!["Esc".to_owned()],
            verb: if page.mode() == Mode::Detail {
                "Back"
            } else {
                "Close"
            },
        };
        return match page.mode() {
            Mode::List => vec![
                Hint {
                    keys: vec!["j".to_owned(), "k".to_owned()],
                    verb: "Move",
                },
                Hint {
                    keys: vec!["Enter".to_owned()],
                    verb: "Open",
                },
                esc,
            ],
            Mode::Read | Mode::Detail => vec![
                Hint {
                    keys: vec!["j".to_owned(), "k".to_owned()],
                    verb: "Scroll",
                },
                Hint {
                    keys: vec!["PgUp/PgDn".to_owned()],
                    verb: "Page",
                },
                esc,
            ],
        };
    }
    // The box's own top edge teaches the scroll keys once there is something to
    // scroll, so the row has only the one thing that is true of every box to say.
    // With no key that closes it the row teaches nothing: the field's keys are not
    // what the next press does while the box is up.
    if view.aside.is_some() {
        return keys
            .closing()
            .map(|key| Hint {
                keys: key.caps(),
                verb: "Close",
            })
            .into_iter()
            .collect();
    }
    if view.picker.is_some() {
        return [
            moving(keys, KeyAction::PickerPrevious, KeyAction::PickerNext, true),
            hint(KeyAction::PickerChoose, "Choose"),
            hint(KeyAction::PickerCancel, "Close"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    if let Some(menu) = &view.menu {
        // A list with nothing to offer draws the box that says so, and the arrows
        // walk the line's history rather than rows that are not there: the only
        // key it can teach is the one that closes it.
        if menu.rows.is_empty() {
            return hint(KeyAction::CompletionClose, "Close")
                .into_iter()
                .collect();
        }
        return [
            moving(
                keys,
                KeyAction::CompletionPrevious,
                KeyAction::CompletionNext,
                false,
            ),
            hint(KeyAction::Complete, "Complete"),
            hint(KeyAction::CompletionClose, "Close"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    // A line that opens with `!` is a command the next `Enter` runs rather than a
    // turn it sends, which is not what the key does anywhere else.
    if view.shell && !view.status.busy() {
        return [
            hint(KeyAction::Submit, "Run"),
            hint(KeyAction::Newline, "Newline"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    let mut hints: Vec<Hint> = [
        hint(KeyAction::Newline, "Newline"),
        hint(KeyAction::ToggleOutput, "Expand"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if view.status.busy()
        && let Some(key) = keys.teachable(KeyAction::SubmitAlternate, view.enhanced_keys)
    {
        // The alternate submit teaches what it does that `Enter` does not.
        hints.push(Hint {
            keys: key.caps(),
            verb: match view.submit_while_running.inverse() {
                SubmitWhileRunning::Steer => "Steer",
                SubmitWhileRunning::Queue => "Queue",
                _ => "Submit",
            },
        });
    }
    hints
}

/// The hint for moving a pick up and down, from the keys that do it.
///
/// Where the arrows are the keys it is the one cap `↑/↓`. Otherwise it names the
/// down key and then the up key, preferring `letters` — the keys a picker is read
/// with by a hand that stays on the home row, which is why its row has always read
/// `j+k` — and the other kind when the preferred one is not bound.
fn moving(keys: &Keymap, previous: KeyAction, next: KeyAction, letters: bool) -> Option<Hint> {
    // Both ends are named by the same kind of key, so a partly moved pair does not
    // draw as `Down+k`: the preferred kind when both have one, the other kind when
    // both have that, and the first key of each otherwise.
    let of_kind = |action: KeyAction, typing: bool| {
        keys.keys(action)
            .iter()
            .copied()
            .find(|key| key.is_typing() == typing)
    };
    let first = |action: KeyAction| keys.first(action);
    let pair = [letters, !letters]
        .into_iter()
        .find_map(|typing| Some((of_kind(previous, typing)?, of_kind(next, typing)?)))
        .or_else(|| Some((first(previous)?, first(next)?)));
    let caps = match pair {
        Some((previous, next))
            if previous.is_plain(KeyCode::Up) && next.is_plain(KeyCode::Down) =>
        {
            vec!["\u{2191}/\u{2193}".to_owned()]
        }
        Some((previous, next)) => {
            let (down, up) = (next.caps(), previous.caps());
            match (down.as_slice(), up.as_slice()) {
                ([down], [up]) => vec![down.clone(), up.clone()],
                _ => vec![format!("{}/{}", down.join("+"), up.join("+"))],
            }
        }
        // Only one end has a key: it is the one to teach.
        None => first(previous).or_else(|| first(next))?.caps(),
    };
    Some(Hint {
        keys: caps,
        verb: "Move",
    })
}

/// The live row an anchor resolves to, clamped to the unit's current rows.
fn resolve_live_anchor(
    layout: &[Unit],
    offsets: &[usize],
    blocks: &[Arc<[Line<'static>]>],
    anchor: Anchor,
) -> Option<usize> {
    let exact = layout.iter().position(|unit| unit.start() == anchor.block);
    let index = exact.or_else(|| {
        let before = layout.partition_point(|unit| unit.start() <= anchor.block);
        before.checked_sub(1)
    })?;
    let start = *offsets.get(index)?;
    let rows = blocks.get(index).map_or(0, |block| block.len());
    Some(start + anchor.row.min(rows.saturating_sub(1)))
}

/// The snapshot row an anchor resolves to, clamped to the unit's frozen rows.
fn resolve_snapshot_anchor(snapshot: &Snapshot, anchor: Anchor) -> Option<usize> {
    let exact = snapshot
        .starts
        .iter()
        .position(|&block| block == anchor.block);
    let index = exact.or_else(|| {
        let before = snapshot
            .starts
            .partition_point(|&block| block <= anchor.block);
        before.checked_sub(1)
    })?;
    let start = *snapshot.offsets.get(index)?;
    let rows = snapshot.blocks.get(index).map_or(0, |block| block.len());
    Some(start + anchor.row.min(rows.saturating_sub(1)))
}

/// The unit and row offset a first visible row falls in.
fn anchor_in_rows(
    top: usize,
    offsets: &[usize],
    blocks: &[Arc<[Line<'static>]>],
) -> Option<(usize, usize)> {
    let index = offsets
        .partition_point(|&start| start <= top)
        .checked_sub(1)?;
    let start = *offsets.get(index)?;
    let rows = blocks.get(index).map_or(0, |block| block.len());
    (top >= start && top < start + rows).then_some((index, top - start))
}

/// Keep the first visible row on its live unit across draws.
fn capture_live_anchor(
    top: usize,
    layout: &[Unit],
    offsets: &[usize],
    blocks: &[Arc<[Line<'static>]>],
) -> Option<Anchor> {
    let (index, row) = anchor_in_rows(top, offsets, blocks)?;
    Some(Anchor {
        block: layout.get(index)?.start(),
        row,
    })
}

/// Keep the first visible row on its frozen unit across draws.
fn capture_snapshot_anchor(top: usize, snapshot: &Snapshot) -> Option<Anchor> {
    let (index, row) = anchor_in_rows(top, &snapshot.offsets, &snapshot.blocks)?;
    Some(Anchor {
        block: *snapshot.starts.get(index)?,
        row,
    })
}

fn draw_transcript(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) -> Settled {
    // The full row, because a turn's band has to reach both edges to read as a
    // block; the two-cell hang a prompt is drawn under lives inside its own rows.
    let width = area.width.max(1) as usize;
    let height = area.height as usize;
    // Built again from the first unit that changed: an idle screen redraws on
    // every tick, and parsing and highlighting every reply in the log to show
    // rows that are already known is what a long session cannot afford.
    let scratch;
    let cache = match view.cache {
        Some(cache) => cache,
        None => {
            scratch = RefCell::new(Rendered::default());
            &scratch
        }
    };
    let mut rendered = cache.borrow_mut();
    let ink = Ink::new(view.palette);
    let live_limit = (frame.area().height as usize / 2).max(THOUGHT_ROWS);
    let layout = units(view.blocks, view.transcript);
    let busy = view.status.busy();
    let expandable: Vec<bool> = layout
        .iter()
        .map(|&unit| {
            unit_expandable(
                view.blocks,
                busy,
                view.turn_start,
                view.transcript,
                view.expanded_group,
                unit,
            )
        })
        .collect();
    let reset = rendered.width != width
        || rendered.ink != Some(ink)
        || rendered.transcript != view.transcript;
    let anchor = if reset {
        None
    } else {
        rendered.anchor.filter(|_| rendered.top == view.scroll)
    };
    let (live_blocks, live_arrived, live_total, live_starts) = rendered.frame(
        view.blocks,
        &layout,
        width,
        view.dirty,
        ink,
        view.commands,
        live_limit,
        view.expanded_reply,
        view.transcript,
        view.expanded_group,
        busy,
        view.turn_start,
        view.hide_timers,
    );
    let bottom_of = |total: usize| match (total > height, height > 1) {
        (true, true) => total - height + 1,
        (true, false) => total - height,
        (false, _) => 0,
    };
    let live_bottom = bottom_of(live_total);

    // Following keeps the highest row the transcript has reached, so a live
    // block that grows and then folds leaves the rows above it where they rose,
    // without letting the anchor land past the last real row. A viewport change
    // rebases it because the old height's row no longer sits at the bottom.
    let last_content = live_total.saturating_sub(2);
    let follow_top = if view.window != 0 && view.window != height {
        live_bottom
    } else {
        live_bottom.max(view.scroll.min(last_content))
    };

    let mut freeze = None;
    let mut unseen = 0usize;
    let mut high = 0usize;
    let (blocks, total, top, follow, kept) = match view.frozen {
        Some(snapshot) if !view.follow && snapshot.width == width => {
            let total = snapshot.total();
            let bottom = bottom_of(total);
            let top = anchor
                .and_then(|anchor| resolve_snapshot_anchor(snapshot, anchor))
                .unwrap_or(view.scroll)
                .min(bottom);
            if top < bottom {
                let seen = view.frozen_high.max(snapshot.arrived);
                high = seen.max(live_arrived);
                unseen = view
                    .unseen
                    .saturating_add(live_arrived.saturating_sub(seen));
                (
                    snapshot.blocks.as_slice(),
                    total,
                    top,
                    false,
                    Some(snapshot),
                )
            } else {
                // Reaching the end of the frozen transcript resumes following the
                // live one in the same frame rather than a frame later.
                (live_blocks, live_total, live_bottom, true, None)
            }
        }
        _ if view.follow => (live_blocks, live_total, follow_top, true, None),
        _ => {
            let top = anchor
                .and_then(|anchor| resolve_live_anchor(&layout, live_starts, live_blocks, anchor))
                .unwrap_or(view.scroll)
                .min(live_bottom);
            if top >= live_bottom {
                (live_blocks, live_total, live_bottom, true, None)
            } else {
                freeze = Some(Snapshot::new(
                    live_blocks,
                    &layout,
                    &expandable,
                    width,
                    live_arrived,
                ));
                high = live_arrived;
                unseen = view.unseen;
                (live_blocks, live_total, top, false, None)
            }
        }
    };
    // Rows above the one the view starts at are still there, and a transcript
    // that began mid-sentence would read as one that lost its beginning rather
    // than one scrolled away from it.
    let marker = top > 0;
    let content = if marker {
        height.saturating_sub(1)
    } else {
        height
    };
    let end = (top + content).min(total);
    let mut visible: Vec<Line<'static>> = Vec::with_capacity(end.saturating_sub(top) + 1);
    if marker {
        visible.push(Line::from(Span::styled(
            format!("  ⋯ {top} earlier row{}", if top == 1 { "" } else { "s" }),
            view.palette.style(Role::Dim),
        )));
    }
    let offsets: &[usize] = match kept {
        Some(snapshot) => snapshot.offsets.as_slice(),
        None => live_starts,
    };
    let first = offsets
        .partition_point(|&start| start <= top)
        .saturating_sub(1);
    let mut at = offsets.get(first).copied().unwrap_or(0);
    let mut running = None;
    let mut command = None;
    // A frozen snapshot is the transcript as the reader left it: the live turn's
    // mark turning inside those old rows would be the one thing moving while the
    // rest of the view holds still.
    let animates = kept.is_none();
    for (index, block) in blocks.iter().enumerate().skip(first) {
        if animates
            && layout.get(index).is_some_and(|unit| {
                view.blocks[unit.start()..unit.end()]
                    .iter()
                    .any(|block| matches!(block, Block::Reply { running: true, .. }))
            })
        {
            running = Some((at, block.len()));
        }
        let block_end = at + block.len();
        // The newest expandable unit the window holds, found while the rows are
        // counted: nothing else knows where a unit sits on the screen. A window
        // that ends inside the gap above a unit holds none of it, and the unit it
        // would toggle is off screen while an older one is not.
        let opens = at + gap(block) < end;
        let can_open = match kept {
            Some(snapshot) => snapshot.opens(index),
            None => expandable.get(index).copied().unwrap_or(false),
        };
        let target = match kept {
            Some(snapshot) => snapshot.starts.get(index).copied(),
            None => layout.get(index).map(|unit| unit.start()),
        };
        if can_open
            && block_end > top
            && opens
            && let Some(target) = target
        {
            command = Some(target);
        }
        if block_end <= top {
            at = block_end;
            continue;
        }
        if at >= end {
            break;
        }
        let from = top.saturating_sub(at);
        let to = block.len().min(end - at);
        visible.extend(block[from..to].iter().cloned());
        at = block_end;
    }
    if at < end && at >= top {
        visible.push(Line::default());
    }
    // The one mark on the transcript that moves is the running turn's, and it is
    // patched into the row it already has rather than re-rendered: a spinner is not
    // a reason to parse and highlight a reply the reader is already looking at.
    if let Some((start, len)) = running
        && start >= top
    {
        let lead = visible.len() - (end - top);
        let from = start - top + lead;
        let end = (start + len - top + lead).min(visible.len());
        // The mark is not always the block's first row — a thought row can sit above
        // it — so the row is found by the mark it already carries rather than by its
        // position in the block.
        if from <= end
            && let Some(row) = visible
                .get_mut(from..end)
                .and_then(|rows| rows.iter_mut().find(|row| turning(row)))
            && let Some(mark) = row.spans.get_mut(1)
        {
            mark.content = spinner((view.ticks / WEDGE) as u8).to_string().into();
        }
    }
    let captured = if follow {
        None
    } else {
        match kept {
            Some(snapshot) => capture_snapshot_anchor(top, snapshot),
            None => capture_live_anchor(top, &layout, live_starts, live_blocks),
        }
    };
    rendered.anchor = captured;
    rendered.top = top;
    drop(rendered);
    frame.render_widget(Paragraph::new(visible), area);
    if unseen > 0 && height > 0 {
        draw_unseen(frame, area, unseen, view.palette, view.keys);
    }
    Settled {
        top,
        bottom: live_bottom,
        window: height,
        follow,
        // The rows the transcript gave up to the marker are not a page: paging by
        // them would step past a row the reader never saw.
        height: content,
        command,
        frozen: freeze,
        unseen,
        high,
        force_stop_shown: false,
    }
}

/// A row that says how much has arrived below a frozen view, over the last row of
/// the transcript without moving any of its rows.
fn draw_unseen(frame: &mut Frame<'_>, area: Rect, unseen: usize, palette: &Palette, keys: &Keymap) {
    let width = area.width as usize;
    if width == 0 || area.height == 0 {
        return;
    }
    let rows = format!("{unseen} new row{}", if unseen == 1 { "" } else { "s" });
    // The key that follows is a person's to move, so the row names the one it has
    // and says nothing of following when it has none.
    let full = keys
        .first(KeyAction::Follow)
        .map(|key| format!("{rows} · {} to follow", key.caps().join("+")));
    let body = match full {
        Some(full) if 2 + cells(&full) <= width => full,
        _ => rows,
    };
    let room = width.saturating_sub(2);
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled("↓", palette.style(Role::Accent)),
        Span::raw(" "),
        Span::styled(clip(&body, room).to_owned(), palette.style(Role::Dim)),
    ]);
    let row = Rect {
        x: area.x,
        y: area.y + area.height - 1,
        width: area.width,
        height: 1,
    };
    frame.render_widget(Paragraph::new(line), row);
}

/// Prompt adornments for one slot, ordered by `order` with registration order
/// breaking ties, rendered with the semantic styles of the palette.
fn prompt_adornment_pieces(view: &View<'_>, slot: PromptAdornmentSlot) -> Vec<Piece> {
    let env = PromptAdornmentEnv {
        cwd: view.cwd,
        model: view.model,
        effort: view.effort,
        busy: view.status.busy(),
        turn_ms: view.turn_ms,
        background_jobs: view.background_jobs,
        tick: view.adornment_ticks,
    };
    let mut ordered: Vec<(usize, &Arc<dyn PromptAdornment>)> = view
        .adornments
        .iter()
        .enumerate()
        .filter(|(_, adornment)| adornment.slot() == slot)
        .collect();
    ordered.sort_by_key(|(index, adornment)| (adornment.order(), *index));
    ordered
        .into_iter()
        .filter_map(|(_, adornment)| adornment.render(&env))
        .filter(|spans| !spans.is_empty())
        .map(|spans| {
            spans
                .into_iter()
                .filter_map(|span| {
                    let text: String = span
                        .text
                        .chars()
                        .map(|ch| if ch.is_control() { ' ' } else { ch })
                        .collect();
                    (!text.is_empty()).then(|| Span::styled(text, view.palette.style(span.role)))
                })
                .collect::<Vec<_>>()
        })
        .filter(|spans| !spans.is_empty())
        .collect()
}

/// What the surface is doing, in the sticky row directly above the prompt.
///
/// A mark that only turned on a running command left a model that was thinking, or
/// streaming an answer the reader had scrolled away from, doing it invisibly. This
/// is that work said out loud, and it wears the mark a running command wears so the
/// whole surface turns one object rather than two. `Retrying` is the one word that
/// changes tone: an attempt that failed is a warning, not a status.
///
/// The clock on the right end is the turn's own: it counts from the request, not
/// from the word beside it, so it does not restart every time the model stops
/// thinking and starts running something. That is the number a person is waiting
/// on — how long this has been going on — and the per-command and per-thought
/// clocks over the transcript are the ones that say what the time went to. Prompt
/// adornments sit before it, and the clock gives way first when the row runs out
/// of room.
fn draw_activity(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let plugin = view.plugin_status;
    let waiting = plugin.is_none() && view.question.is_some();
    let activity = view.status.activity();
    let above_left = prompt_adornment_pieces(view, PromptAdornmentSlot::AboveLeft);
    let above_right = prompt_adornment_pieces(view, PromptAdornmentSlot::AboveRight);
    if plugin.is_none()
        && !waiting
        && activity.is_none()
        && above_left.is_empty()
        && above_right.is_empty()
        && (view.turn_ms.is_none() || view.hide_timers)
    {
        return;
    }
    let palette = view.palette;
    let mut left = Vec::new();
    if plugin.is_some() || waiting || activity.is_some() {
        let word = if let Some(label) = plugin {
            label.to_owned()
        } else if waiting {
            "Waiting for user input...".to_owned()
        } else {
            activity.unwrap_or_default()
        };
        let tone = if plugin.is_some() || waiting {
            Role::Dim
        } else {
            match view.status {
                Status::Retrying(_) => Role::Warn,
                Status::Stopping => Role::Dim,
                _ => Role::Dim,
            }
        };
        // One cell in, the column the block marks hang in, so the row reads as part of
        // the transcript rather than as a second status line under it.
        left.push(vec![
            Span::raw(" "),
            Span::styled(
                spinner((view.ticks / WEDGE) as u8).to_string(),
                palette.style(Role::Accent),
            ),
            Span::raw(" "),
            Span::styled(word, palette.style(tone)),
        ]);
    }
    left.extend(above_left);
    let mut right: Vec<RightPiece> = above_right.into_iter().map(RightPiece::durable).collect();
    if let Some(turn) = view.turn_ms
        && !view.hide_timers
    {
        right.push(RightPiece::sheds_first(vec![Span::styled(
            elapsed(turn),
            palette.style(Role::Dim),
        )]));
    }
    draw_row_inner(frame, area, GAP, left, right);
}

/// Prompt adornments in the row under the field, hidden while `/keybinds` owns
/// the band above the status row.
fn draw_prompt_adornments_below(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    if view.keybinds.is_some() {
        return;
    }
    let left = prompt_adornment_pieces(view, PromptAdornmentSlot::BelowLeft);
    let right = prompt_adornment_pieces(view, PromptAdornmentSlot::BelowRight);
    if left.is_empty() && right.is_empty() {
        return;
    }
    draw_row(frame, area, GAP, left, right);
}

/// Draw the pop-up asking whether to force-stop the background jobs still running
/// an idle session, over the transcript band. Returns whether the question and
/// its confirm key were actually shown.
fn draw_force_stop(frame: &mut Frame<'_>, band: Rect, view: &View<'_>) -> bool {
    let palette = view.palette;
    let label = |action: KeyAction, verb: &str| {
        view.keys
            .first(action)
            .map(|key| format!("{} {verb}", key.caps().join("+")))
    };
    let confirm = label(KeyAction::ForceStopConfirm, "force-stop")
        .unwrap_or_else(|| "Enter force-stop".to_owned());
    let cancel =
        label(KeyAction::ForceStopCancel, "cancel").unwrap_or_else(|| "Esc cancel".to_owned());
    let keys = format!("{confirm} \u{b7} {cancel}");
    let title = "Stop background jobs?";
    if band.height >= 3 && band.width >= 12 {
        let count = view.background_jobs;
        let body = format!(
            "{count} background job{} still running",
            if count == 1 { "" } else { "s" }
        );
        let width = (list::cells(title) + list::cells(&keys) + 10)
            .max(list::cells(&body) + 6)
            .max(22)
            .min(band.width as usize);
        let area = Rect {
            x: band.x + band.width.saturating_sub(width as u16) / 2,
            y: band.y + band.height.saturating_sub(3) / 2,
            width: width as u16,
            height: 3,
        };
        frame.render_widget(Clear, area);
        frame.buffer_mut().set_style(area, palette.page_style());
        let top = picker::seam(
            '╭',
            '╮',
            vec![
                Span::raw(" "),
                Span::styled(title.to_owned(), palette.style(Role::Prose)),
            ],
            vec![Span::raw(" "), Span::styled(keys, palette.style(Role::Dim))],
            width,
            palette,
        );
        let text = list::fit(&body, width.saturating_sub(3));
        let pad = width.saturating_sub(3 + list::cells(&text));
        let line = Line::from(vec![
            Span::styled("│", palette.style(Role::Dim)),
            Span::raw(" "),
            Span::styled(text, palette.style(Role::Prose)),
            Span::raw(" ".repeat(pad)),
            Span::styled("│", palette.style(Role::Dim)),
        ]);
        let bottom = picker::bottom(width, None, palette);
        frame.render_widget(Paragraph::new(vec![top, line, bottom]), area);
        return true;
    }

    if band.width == 0 || band.height == 0 {
        return false;
    }
    let width = band.width as usize;
    let lines = if band.height == 1 {
        if list::cells(&keys) <= width {
            vec![keys]
        } else {
            return false;
        }
    } else if list::cells(title) <= width && list::cells(&keys) <= width {
        vec![title.to_owned(), keys]
    } else if list::cells(&confirm) <= width && list::cells(&cancel) <= width {
        vec![confirm, cancel]
    } else {
        return false;
    };
    let height = lines.len() as u16;
    let area = Rect {
        x: band.x,
        y: band.y + band.height.saturating_sub(height) / 2,
        width: band.width,
        height,
    };
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let lines = lines
        .into_iter()
        .map(|line| {
            let cells = list::cells(&line);
            let pad = width.saturating_sub(cells) / 2;
            let trail = width.saturating_sub(pad + cells);
            Line::from(vec![
                Span::raw(" ".repeat(pad)),
                Span::styled(line, palette.style(Role::Prose)),
                Span::raw(" ".repeat(trail)),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), area);
    true
}

/// The transcript as it was last drawn, block by block.
///
/// Kept by the surface rather than by the view, so a frame that changes nothing
/// reuses every line of it, and a frame that changes one block — the reply being
/// streamed, which is the only block that changes while a turn runs — builds that
/// block again and keeps the rest.
/// A row on the transcript kept by the unit it belongs to, so rows that move
/// above it do not change what the reader is looking at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    /// The transcript block the unit starts at.
    block: usize,
    /// The row within that unit.
    row: usize,
}

#[derive(Default)]
pub(crate) struct Rendered {
    width: usize,
    ink: Option<Ink>,
    commands: CommandLevel,
    live: usize,
    expanded: Option<usize>,
    transcript: TranscriptVerbosity,
    expanded_group: Option<usize>,
    busy: bool,
    turn_start: usize,
    /// Whether turn and duration clocks were withheld for the visible question.
    hide_timers: bool,
    /// The units the cached rows were built for, in order.
    layout: Vec<Unit>,
    /// The rows of each unit, shared with any frozen snapshot rather than cloned.
    blocks: Vec<Arc<[Line<'static>]>>,
    /// The summary row each unit draws, parallel to `blocks`.
    ///
    /// A trailing prose reply's closed thought folds into the group before it
    /// without changing the layout, so the cached summary is compared when that
    /// reply is marked dirty.
    summaries: Vec<Option<String>>,
    /// The rows each unit has arrived in, parallel to `blocks`.
    ///
    /// A block can keep arriving after its drawn rows stop growing: a thought
    /// folds when the answer starts, and a capped command or output replaces its
    /// oldest row with the newest one. Counting these rather than the rows on
    /// screen is what keeps the unseen count moving in both cases.
    arrived: Vec<usize>,
    /// The bounded tail of each streaming thought, parallel to the transcript's
    /// blocks rather than to the units that draw them.
    ///
    /// A live thought grows append-only until it stops, so its body layout can
    /// keep the source window it last laid out instead of re-reading and
    /// re-parsing everything the model has thought since the turn began.
    streams: Vec<ThoughtStream>,
    /// The stable-prefix markdown cache for each block's prose, parallel to the
    /// transcript's blocks.
    ///
    /// A streaming reply appends to the same source, so only the growing tail is
    /// parsed again; a block whose text is replaced starts over.
    caches: Vec<MarkdownCache>,
    /// How many rows each folded group member has arrived in, parallel to the
    /// transcript's blocks.
    ///
    /// Folded members draw no rows, but their arrival count still keeps the
    /// unseen marker honest. Caching it keeps a live update in the trailing group
    /// from re-rendering the settled history hidden above it.
    folded: Vec<Option<usize>>,
    /// The first row of each unit in `blocks`, parallel to `blocks`.
    ///
    /// Keeping the row offsets turns a draw into a lookup of the window instead
    /// of a walk over every unit in the transcript.
    starts: Vec<usize>,
    /// Total rows across every unit, without the trailing blank row.
    rows: usize,
    /// The anchored row of the last draw, when the reader had scrolled away.
    anchor: Option<Anchor>,
    /// The first row the last draw settled on, to tell an explicit scroll from
    /// rows moving under the reader.
    top: usize,
}

/// The tones a transcript block is drawn in.
///
/// A block is cheap to build but not free — a reply is parsed and highlighted —
/// so the cache is keyed on what would change every line of one, and the tones
/// are set once when the surface opens.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Ink {
    /// The roles a reply's own chrome is drawn in.
    chrome: crate::markdown::Chrome,
    band: Style,
    mark: Style,
    prose: Style,
    dim: Style,
    steer: Style,
    accent: Style,
    alert: Style,
    warn: Style,
    /// Whether the frame has no colour, which a command's own colours answer to.
    plain: bool,
    /// The page painted under the frame, which a command's own colours also
    /// answer to.
    page: Option<Rgb>,
}

impl Ink {
    /// Every role a transcript block draws with, resolved once for the frame.
    fn new(palette: &Palette) -> Self {
        Self {
            chrome: crate::markdown::Chrome::new(palette),
            band: palette.style(Role::Band),
            mark: palette.style(Role::User),
            prose: palette.style(Role::Prose),
            dim: palette.style(Role::Dim),
            steer: palette.style(Role::Steer),
            accent: palette.style(Role::Accent),
            alert: palette.style(Role::Alert),
            warn: palette.style(Role::Warn),
            plain: palette.plain(),
            page: match palette.paint(Role::Page) {
                Paint::Background(Tone::Rgb(r, g, b)) => Some((r, g, b)),
                _ => None,
            },
        }
    }
}

impl Rendered {
    /// The lines for `blocks` at `width`, with everything from `dirty` on built.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn lines(
        &mut self,
        blocks: &[Block],
        width: usize,
        dirty: usize,
        ink: Ink,
        commands: CommandLevel,
        live: usize,
        expanded: Option<usize>,
    ) -> &[Arc<[Line<'static>]>] {
        let layout = units(blocks, TranscriptVerbosity::Full);
        self.frame(
            blocks,
            &layout,
            width,
            dirty,
            ink,
            commands,
            live,
            expanded,
            TranscriptVerbosity::Full,
            None,
            false,
            0,
            false,
        )
        .0
    }

    /// The lines for `blocks` and the rows they have arrived in.
    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        blocks: &[Block],
        layout: &[Unit],
        width: usize,
        dirty: usize,
        ink: Ink,
        commands: CommandLevel,
        live: usize,
        expanded: Option<usize>,
        transcript: TranscriptVerbosity,
        expanded_group: Option<usize>,
        busy: bool,
        turn_start: usize,
        hide_timers: bool,
    ) -> (&[Arc<[Line<'static>]>], usize, usize, &[usize]) {
        // A new width, palette, or verbosity changes every row. The other flags
        // decide individually which units their change reaches, so a reply opened
        // or a terminal resized keeps the history above it rather than throwing
        // every parsed block away.
        let reset = self.width != width || self.ink != Some(ink) || self.transcript != transcript;
        let mut from = 0;
        if reset {
            self.blocks.clear();
            self.arrived.clear();
            self.summaries.clear();
            self.streams.clear();
            self.caches.clear();
            self.folded.clear();
            self.layout.clear();
            self.starts.clear();
            self.rows = 0;
            self.anchor = None;
            self.top = 0;
        } else {
            // A grouped layout that gained, lost, or moved a member invalidates
            // from the first unit that differs. A layout whose units are all in
            // place still changes the tail when the turn starts or stops, and the
            // opened group when `Ctrl+O` opens or closes it.
            from = first_layout_diff(&self.layout, layout);
            if self.commands != commands {
                from = from.min(first_unit(layout, |unit| {
                    range(unit, blocks).any(|block| matches!(block, Block::Tool(_)))
                }));
            }
            if self.live != live {
                from = from.min(first_unit(layout, |unit| {
                    range(unit, blocks).any(|block| {
                        matches!(
                            block,
                            Block::Tool(_)
                                | Block::Reply {
                                    running: true,
                                    thinking: true,
                                    ..
                                }
                        )
                    })
                }));
            }
            if self.expanded != expanded {
                for at in [self.expanded, expanded].into_iter().flatten() {
                    if let Some(unit) = layout
                        .iter()
                        .position(|unit| unit.start() <= at && at < unit.end())
                    {
                        from = from.min(unit);
                    }
                }
            }
            if self.hide_timers != hide_timers {
                from = from.min(first_unit(layout, |unit| {
                    range(unit, blocks).any(|block| {
                        matches!(
                            block,
                            Block::Tool(_)
                                | Block::Reply {
                                    thought: Some(_),
                                    ..
                                }
                                | Block::Reply {
                                    running: true,
                                    thinking: true,
                                    ..
                                }
                        )
                    }) || (matches!(unit, Unit::Group { .. })
                        && group_summary_text(blocks, busy, turn_start, unit, hide_timers)
                            .is_some())
                }));
            }
            if self.expanded_group != expanded_group {
                from = from.min(
                    [self.expanded_group, expanded_group]
                        .into_iter()
                        .flatten()
                        .filter_map(|start| {
                            self.layout.iter().position(|unit| unit.start() == start)
                        })
                        .min()
                        .unwrap_or(from),
                );
            } else if (self.busy != busy || self.turn_start != turn_start)
                && matches!(self.layout.last(), Some(Unit::Group { .. }))
            {
                from = from.min(self.layout.len().saturating_sub(1));
            }
            if dirty <= blocks.len() {
                let dirty_unit = layout
                    .iter()
                    .position(|unit| unit.end() > dirty)
                    .unwrap_or(layout.len());
                from = from.min(dirty_unit);
                if let Some(previous) = dirty_unit.checked_sub(1)
                    && let Some(&unit @ Unit::Group { .. }) = layout.get(previous)
                {
                    let next = group_summary_text(blocks, busy, turn_start, unit, hide_timers);
                    if self.summaries.get(previous) != Some(&next) {
                        from = from.min(previous);
                    }
                }
            }
        }
        self.width = width;
        self.ink = Some(ink);
        self.commands = commands;
        self.live = live;
        self.expanded = expanded;
        self.transcript = transcript;
        self.hide_timers = hide_timers;
        self.expanded_group = expanded_group;
        self.busy = busy;
        self.turn_start = turn_start;
        from = from.min(self.blocks.len()).min(layout.len());
        // A transcript that lost a unit cannot be kept: every row after the one
        // that went moved.
        self.blocks.truncate(from);
        self.arrived.truncate(from);
        self.summaries.truncate(from);
        self.starts.truncate(from);
        self.rows = match (self.starts.last(), self.blocks.last()) {
            (Some(start), Some(block)) => start + block.len(),
            _ => 0,
        };
        if self.streams.len() < blocks.len() {
            self.streams
                .resize_with(blocks.len(), ThoughtStream::default);
        } else {
            self.streams.truncate(blocks.len());
        }
        if self.caches.len() < blocks.len() {
            self.caches
                .resize_with(blocks.len(), MarkdownCache::default);
        } else {
            self.caches.truncate(blocks.len());
        }
        if self.folded.len() < blocks.len() {
            self.folded.resize(blocks.len(), None);
        } else {
            self.folded.truncate(blocks.len());
        }
        self.layout = layout.to_vec();
        let last_shown = |unit: Unit, nonempty: bool| -> Option<&Block> {
            match unit {
                Unit::Block(at) => nonempty.then(|| &blocks[at]),
                Unit::Group { start, end } => {
                    let normal = group_normal_start(blocks, busy, turn_start, unit);
                    let expanded = expanded_group == Some(start);
                    let shows_member = expanded || normal < end;
                    (shows_member && nonempty).then(|| &blocks[end - 1])
                }
            }
        };
        let mut previous = (0..from)
            .rev()
            .find(|&index| !self.blocks[index].is_empty())
            .and_then(|index| last_shown(layout[index], true));
        for (unit_index, &unit) in layout.iter().enumerate().skip(from) {
            let mut lines = Vec::new();
            let summary = match unit {
                Unit::Group { start, .. } => {
                    let normal = group_normal_start(blocks, busy, turn_start, unit);
                    (normal > start)
                        .then(|| group_summary_text(blocks, busy, turn_start, unit, hide_timers))
                        .flatten()
                }
                Unit::Block(_) => None,
            };
            let arrived = match unit {
                Unit::Block(at) => {
                    // A closed thought on the prose that answers a work group
                    // folds into that group's summary, so the reply does not
                    // repeat the same `Thought for` line beneath it.
                    let suppress_thought = transcript == TranscriptVerbosity::Condensed
                        && matches!(
                            unit_index
                                .checked_sub(1)
                                .and_then(|previous| layout.get(previous)),
                            Some(Unit::Group { start, end })
                                if *end == at && expanded_group != Some(*start)
                        )
                        && carried_thought(&blocks[at]).is_some();
                    let arrived = spaced(
                        &mut lines,
                        &blocks[at],
                        previous,
                        width,
                        ink,
                        commands,
                        live,
                        expanded == Some(at),
                        suppress_thought,
                        hide_timers,
                        &mut self.streams[at],
                        &mut self.caches[at],
                    )
                    .0;
                    self.folded[at] = None;
                    arrived
                }
                Unit::Group { start, end } => {
                    let normal = group_normal_start(blocks, busy, turn_start, unit);
                    let expanded = expanded_group == Some(start);
                    let has_summary = summary.is_some();
                    if let Some(text) = &summary {
                        lines.push(Line::default());
                        lines.push(heading(text, None, width, ink));
                    }
                    let render_start = if expanded { start } else { normal };
                    let mut arrived = 0;
                    for at in start..end {
                        if at < render_start {
                            let cached = if at < dirty {
                                self.folded.get(at).copied().flatten()
                            } else {
                                None
                            };
                            arrived += match cached {
                                Some(rows) => rows,
                                None => {
                                    let mut hidden = Vec::new();
                                    let rows = block_lines_stream(
                                        &mut hidden,
                                        &blocks[at],
                                        width,
                                        ink,
                                        commands,
                                        live,
                                        false,
                                        false,
                                        hide_timers,
                                        &mut self.streams[at],
                                        &mut self.caches[at],
                                    );
                                    self.folded[at] = Some(rows);
                                    rows
                                }
                            };
                        } else {
                            let after_summary = has_summary && at == render_start;
                            let prev = if after_summary {
                                None
                            } else if at == start {
                                previous
                            } else {
                                Some(&blocks[at - 1])
                            };
                            let rows = spaced(
                                &mut lines,
                                &blocks[at],
                                prev,
                                width,
                                ink,
                                commands,
                                live,
                                false,
                                false,
                                hide_timers,
                                &mut self.streams[at],
                                &mut self.caches[at],
                            )
                            .0;
                            self.folded[at] = None;
                            arrived += rows;
                        }
                    }
                    arrived
                }
            };
            if arrived > 0 {
                previous = last_shown(unit, !lines.is_empty());
            }
            self.starts.push(self.rows);
            self.rows += lines.len();
            self.blocks.push(Arc::from(lines));
            self.arrived.push(arrived);
            self.summaries.push(summary);
        }
        // A clock moving is not a reason to rebuild its unit. The heading is one
        // row the view already has, so the number on it is patched in place.
        for (unit_index, &unit) in layout.iter().enumerate() {
            if hide_timers {
                continue;
            }
            let running: Vec<(usize, Duration)> = (unit.start()..unit.end())
                .filter_map(|at| match blocks.get(at) {
                    Some(Block::Reply {
                        running: true,
                        thinking: true,
                        thought,
                        ..
                    }) => Some((at, thought.unwrap_or_default())),
                    _ => None,
                })
                .collect();
            if running.is_empty() {
                continue;
            }
            let Some(rows) = self.blocks.get_mut(unit_index) else {
                continue;
            };
            let mut headings = Arc::make_mut(rows).iter_mut().filter(|row| {
                row.spans
                    .iter()
                    .any(|span| span.content.contains("Thinking…"))
            });
            for (_, thought) in running {
                if let Some(row) = headings.next() {
                    *row = heading(
                        "Thinking…",
                        Some(elapsed(thought.as_millis() as u64)),
                        width,
                        ink,
                    );
                }
            }
        }
        let arrived = self.arrived.iter().sum::<usize>() + 1;
        (&self.blocks, arrived, self.rows + 1, &self.starts)
    }
}

/// The blocks one unit draws, in order.
fn range(unit: Unit, blocks: &[Block]) -> impl Iterator<Item = &Block> {
    let (start, end) = (unit.start(), unit.end());
    blocks[..end.min(blocks.len())]
        .iter()
        .skip(start)
        .take(end.saturating_sub(start))
}

/// The first unit that matches, or the end of the layout when none does.
fn first_unit(layout: &[Unit], matches: impl Fn(Unit) -> bool) -> usize {
    layout
        .iter()
        .position(|&unit| matches(unit))
        .unwrap_or(layout.len())
}

/// The first unit index where two layouts disagree.
fn first_layout_diff(old: &[Unit], new: &[Unit]) -> usize {
    let common = old.len().min(new.len());
    old[..common]
        .iter()
        .zip(new)
        .position(|(left, right)| left != right)
        .unwrap_or(common)
}

/// The summary row a group draws, if it draws one.
fn group_summary_text(
    blocks: &[Block],
    busy: bool,
    turn_start: usize,
    unit: Unit,
    hide_timers: bool,
) -> Option<String> {
    group_summary_stats(blocks, busy, turn_start, unit)
        .map(|summary| summary_text(summary, hide_timers))
}

/// The one line a folded work group leaves behind: what was thought, what was run,
/// which background jobs were started, what was asked, and what was loaded,
/// naming only the parts there were.
///
/// Two parts are joined with `and` and three run on as a list, so a group that
/// thought, ran commands, and loaded skills reads `Thought for 10s, ran 4
/// commands, loaded 2 skills`.
fn summary_text(summary: Summary, hide_timers: bool) -> String {
    let how_many = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {many}")),
    };
    let mut parts: Vec<String> = Vec::new();
    let thought = summary
        .thought
        .map(|wait| thought_line(wait, None, hide_timers));
    let has_thought = thought.is_some();
    parts.extend(thought);
    parts.extend(
        how_many(summary.commands, "command", "commands").map(|said| format!("ran {said}")),
    );
    parts.extend(
        how_many(summary.background_jobs, "background job", "background jobs")
            .map(|said| format!("started {said}")),
    );
    parts.extend(
        how_many(summary.questions, "question", "questions").map(|said| format!("asked {said}")),
    );
    parts.extend(how_many(summary.skills, "skill", "skills").map(|said| format!("loaded {said}")));
    // A sentence starts with a capital, and the thought already has one.
    if !has_thought && let Some(first) = parts.first_mut() {
        first.get_mut(..1).map(str::make_ascii_uppercase);
    }
    match parts.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        _ => parts.join(", "),
    }
}

/// How many queued turns the dock shows before it counts the rest.
const DOCK_SHOWN: usize = 2;

/// The rows between a block and its neighbours.
///
/// One, everywhere except between successive command blocks at the `description`
/// level, and it is the whole of the separation. A block's own air lives
/// inside the block — a turn's band is its words and nothing else — so no two
/// neighbours can both add a row and leave two, and a turn is no looser a unit
/// than a reply or a command.
const BLOCK_GAP: usize = 1;

/// How long a wedge holds before it turns. Four ticks of the surface's 33ms
/// clock is about 130ms: long enough that the eye reads the turn as motion and
/// short enough that a paused surface still looks awake.
pub(crate) const WEDGE: u64 = 4;

/// The cells between two pieces of a chrome row.
const GAP: usize = 2;

/// The cells between a directory and the branch it is on: one, because the glyph
/// already separates them and a second cell pushed the two apart for nothing.
const GAP_TIGHT: usize = 1;

/// How many cells of the reply being written the status row previews.
///
/// One line, and a short one: the row is metadata, and a preview that took the
/// whole width would leave the keys that steer the surface off it.
const PREVIEW: usize = 40;

/// The mark a reply settles into when its turn ends.
///
/// A finished turn is the spinner's own resting state: the wedge is a quarter arc,
/// and the filled disc is that arc closed and filled, so the mark never becomes a
/// second symbol. `●` (BLACK CIRCLE, U+25CF) is drawn from the same geometric block
/// as the turn's `◆` and at the same size, so the two marks a transcript alternates
/// between weigh the same in the gutter and neither reads as a bullet that wandered
/// in from prose.
const FINISHED: char = '●';

/// The shortest thought worth a sentence. Below this the row is just the mark: a
/// `Thought for 0.0s` would take a line to say nothing happened.
pub(crate) const THOUGHT_FLOOR: Duration = Duration::from_millis(100);

/// How many rows of a thought the transcript shows while it arrives.
///
/// Reasoning runs long on a hard turn, and this block is built again on every frame
/// of it: the newest rows are the ones that say the model is still at work, and the
/// beginning of a thought the reader has already gone past is not worth the wrap.
const THOUGHT_ROWS: usize = 8;

/// The rows the dock takes: nothing when no line is waiting.
fn dock_rows<S: AsRef<str>>(steering: &[S], queued: &[String]) -> u16 {
    section_rows(steering) + section_rows(queued)
}

/// The rows one section of the dock takes: its heading, the lines it shows, and
/// the count of the rest.
fn section_rows<S>(lines: &[S]) -> u16 {
    if lines.is_empty() {
        return 0;
    }
    let shown = lines.len().min(DOCK_SHOWN);
    let more = usize::from(lines.len() > DOCK_SHOWN);
    (1 + shown + more) as u16
}

/// The lines that are waiting, pinned to the field they were typed into.
///
/// Two sections, in the order the session reads them: what was steered into the
/// running turn, which is read at its next boundary, and under it what is queued
/// for the turns after. A waiting line is the same object as a sent one — the
/// mark, the band, the words — moved to the other edge of the surface, because it
/// is waiting rather than answered. The heading is what says so in words, which
/// is why the mark takes the section's tone as well: a green turn docked here would
/// read as already sent.
fn draw_dock(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let mut drawn = Vec::with_capacity(dock_rows(&view.steering, view.queued) as usize);
    drawn.extend(dock_section(
        "Steering Messages",
        Role::Steer,
        &view.steering,
        area.width as usize,
        view.palette,
    ));
    drawn.extend(dock_section(
        "Queued Messages",
        Role::Queued,
        view.queued,
        area.width as usize,
        view.palette,
    ));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// One section of the dock, or nothing when it has no line to show.
fn dock_section<S: AsRef<str>>(
    heading: &str,
    role: Role,
    lines: &[S],
    width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut drawn = Vec::with_capacity(section_rows(lines) as usize);
    drawn.push(Line::from(Span::styled(
        heading.to_owned(),
        palette.style(role),
    )));
    // The two shown are the two that are read next, in the order they were sent,
    // so the dock reads top to bottom the way the transcript does; what the count
    // under them stands for is what is further away in time.
    let shown = lines.len().min(DOCK_SHOWN);
    for text in &lines[..shown] {
        drawn.push(turned(
            Some("◆"),
            &clip(text.as_ref(), width.saturating_sub(2)),
            width,
            Ink::new(palette),
            palette.style(role),
        ));
    }
    if let Some(more) = lines.len().checked_sub(DOCK_SHOWN)
        && more > 0
    {
        drawn.push(Line::from(Span::styled(
            format!("+ {more} more"),
            palette.style(Role::Dim),
        )));
    }
    drawn
}

/// How much the field's frame takes from each side: a border cell and a space.
const FIELD_INSET: usize = 2;

/// One startup box layout: the rows it draws and how many choices are visible.
struct StartupLayout {
    content: Vec<(String, Role)>,
    visible: usize,
    approval: Option<ApprovalGeometry>,
}

/// What drawing an approval box decided about its command and progress.
struct ApprovalGeometry {
    scroll: usize,
    viewport: usize,
    max_scroll: usize,
    viewed: bool,
}

/// The rows below the command in an approval box.
struct ApprovalFooter {
    lines: Vec<(String, Role)>,
    detail_start: usize,
    detail_len: usize,
    ends: Vec<usize>,
}

impl ApprovalFooter {
    /// Give up detail rows before anything else, as the plain startup box does.
    fn fit(mut self, rows: usize, reserve: usize) -> Self {
        let target = rows.saturating_sub(reserve);
        let over = self.lines.len().saturating_sub(target).min(self.detail_len);
        if over > 0 {
            self.lines
                .drain(self.detail_start..self.detail_start + over);
            for end in &mut self.ends {
                *end = end.saturating_sub(over);
            }
            self.detail_len -= over;
        }
        self
    }
}

/// The command as drawn rows: the whole thing, wrapped inside the box and
/// aligned under the first line. Nothing in it can reach the terminal.
fn command_rows(command: Option<&str>, inner: usize) -> Vec<String> {
    let Some(command) = command else {
        return Vec::new();
    };
    let label = "Command: ";
    let indent = " ".repeat(label.len());
    let parts: Vec<&str> = match command.is_empty() {
        true => vec![""],
        false => command.lines().collect(),
    };
    let mut rows = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        let prefix = match index {
            0 => label,
            _ => &indent,
        };
        let prefix_width = Span::raw(prefix).width();
        if prefix_width < inner {
            for row in wrap(part, inner - prefix_width) {
                rows.push(format!("{prefix}{row}"));
            }
        } else {
            for row in wrap(&format!("{prefix}{part}"), inner) {
                rows.push(row);
            }
        }
    }
    rows
}

/// The choices, detail and question below an approval's command.
///
/// The unsandboxed choice is held back until the whole command has been reached:
/// until then its rows are a hint that does not count as a choice.
fn approval_footer(
    view: &View<'_>,
    question: &StartupQuestion,
    inner: usize,
    show_unsandboxed: bool,
    status: Option<&str>,
) -> ApprovalFooter {
    let mut lines = Vec::new();
    if let Some(status) = status {
        lines.push((clip(status, inner), Role::Dim));
    }
    let detail_start = lines.len();
    for part in wrap(&question.detail, inner) {
        lines.push((part, Role::Dim));
    }
    let detail_len = lines.len() - detail_start;
    for part in wrap(&question.question, inner) {
        lines.push((part, Role::Prose));
    }
    lines.push((String::new(), Role::Dim));
    let mut ends = Vec::with_capacity(question.choices.len());
    let hidden = question.choices.len().saturating_sub(1);
    for (index, choice) in question.choices.iter().enumerate() {
        if !show_unsandboxed && index == hidden {
            let wrapped = wrap(&format!("  {choice}"), inner);
            let hint = clip(
                "Read the whole command to see every choice",
                inner.saturating_sub(2).max(1),
            );
            for row in 0..wrapped.len() {
                let line = match row {
                    0 => format!("  {hint}"),
                    _ => String::new(),
                };
                lines.push((line, Role::Dim));
            }
            continue;
        }
        let selected = index == view.startup_pick;
        let text = format!("{} {choice}", if selected { "›" } else { " " });
        for part in wrap(&text, inner) {
            lines.push((part, if selected { Role::Accent } else { Role::Prose }));
        }
        ends.push(lines.len());
    }
    ApprovalFooter {
        lines,
        detail_start,
        detail_len,
        ends,
    }
}

/// The lines of a plain startup question, wrapped to the box's inside width.
fn plain_startup(
    view: &View<'_>,
    question: &StartupQuestion,
    inner: usize,
    rows: usize,
) -> StartupLayout {
    let mut lines = Vec::new();
    for part in wrap(&question.detail, inner) {
        lines.push((part, Role::Dim));
    }
    let detail = lines.len();
    for part in wrap(&question.question, inner) {
        lines.push((part, Role::Prose));
    }
    lines.push((String::new(), Role::Dim));
    // Where each choice ends, to say afterwards how many are in view.
    let mut ends = Vec::with_capacity(question.choices.len());
    for (index, choice) in question.choices.iter().enumerate() {
        let selected = index == view.startup_pick;
        let text = format!("{} {choice}", if selected { "›" } else { " " });
        for part in wrap(&text, inner) {
            lines.push((part, if selected { Role::Accent } else { Role::Prose }));
        }
        ends.push(lines.len());
    }
    // The detail gives up its rows first: a reader who cannot see the choices
    // would be choosing blind.
    let over = lines.len().saturating_sub(rows).min(detail);
    lines.drain(detail - over..detail);
    // Choices whose rows are all in view, counted from the first.
    let visible = ends.iter().take_while(|end| **end - over <= rows).count();
    StartupLayout {
        content: lines,
        visible,
        approval: None,
    }
}

/// Lay out an approval box: the whole command scrolls in its own viewport above a
/// footer that keeps the refusal and choices readable.
fn approval_startup(
    view: &View<'_>,
    approval: &Approval,
    question: &StartupQuestion,
    inner: usize,
    rows: usize,
) -> StartupLayout {
    let command = command_rows(approval.command(), inner);
    let total = command.len();
    // Leave the command a useful share of the box even when the footer is long,
    // but never more than it has.
    let reserve = match total {
        0 => 0,
        _ => total.min((rows / 2).max(1)),
    };
    let base = approval_footer(view, question, inner, approval.viewed(), None).fit(rows, reserve);
    let overflow = total > rows.saturating_sub(base.lines.len());
    let mut footer = match overflow {
        true => {
            approval_footer(view, question, inner, approval.viewed(), Some("")).fit(rows, reserve)
        }
        false => base,
    };
    let viewport = match total {
        0 => 0,
        _ => rows.saturating_sub(footer.lines.len()),
    };
    let max_scroll = total.saturating_sub(viewport);
    let scroll = approval.scroll().min(max_scroll);
    let status = overflow.then(|| {
        let (first, last) = match viewport {
            0 => (0, 0),
            _ => (scroll + 1, scroll.saturating_add(viewport).min(total)),
        };
        let page = |action| view.keys.first(action).map(|key| key.caps().join("+"));
        let paging = match (
            page(KeyAction::ApprovalPageUp),
            page(KeyAction::ApprovalPageDown),
        ) {
            (Some(up), Some(down)) => format!(" · {up}/{down} scroll"),
            _ => String::new(),
        };
        format!("Lines {first}-{last} of {total}{paging}")
    });
    if let (true, Some(line)) = (overflow, status.as_deref())
        && let Some(first) = footer.lines.first_mut()
    {
        first.0 = clip(line, inner);
    }
    let at_end = total == 0 || (viewport > 0 && scroll.saturating_add(viewport) >= total);
    let viewed = approval.viewed() || at_end;
    if viewed && !approval.viewed() {
        footer = approval_footer(view, question, inner, true, status.as_deref()).fit(rows, reserve);
    }
    let shown = command.iter().skip(scroll).take(viewport);
    let mut content = Vec::with_capacity(shown.len() + footer.lines.len());
    for line in shown {
        content.push((line.clone(), Role::Prose));
    }
    let prefix = content.len();
    content.extend(footer.lines);
    let visible = footer
        .ends
        .iter()
        .take_while(|end| prefix + **end <= rows)
        .count();
    StartupLayout {
        content,
        visible,
        approval: Some(ApprovalGeometry {
            scroll,
            viewport,
            max_scroll,
            viewed,
        }),
    }
}

fn startup_layout(view: &View<'_>, width: usize, rows: usize) -> StartupLayout {
    let Some(question) = view.startup else {
        return StartupLayout {
            content: Vec::new(),
            visible: 0,
            approval: None,
        };
    };
    let inner = width.saturating_sub(FIELD_INSET + 1).max(1);
    match view.approval {
        Some(approval) => approval_startup(view, approval, question, inner, rows),
        None => plain_startup(view, question, inner, rows),
    }
}

/// How many rows the startup box needs, within what the layout lends it.
fn startup_rows(view: &View<'_>, width: usize, most: usize) -> usize {
    let most = most.max(1);
    startup_layout(view, width, most)
        .content
        .len()
        .min(most)
        .max(1)
}

/// Draw the startup question in the prompt slot, with no prompt or send arrow:
/// the question replaces the field until it is answered.
fn draw_startup(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize) {
    let width = area.width as usize;
    let border = view.palette.style(Role::Dim);
    let layout = startup_layout(view, width, rows);
    if let (Some(approval), Some(geometry)) = (view.approval, &layout.approval) {
        approval.record(
            geometry.scroll,
            geometry.viewport,
            geometry.max_scroll,
            geometry.viewed,
        );
    }
    // Said back to the box, which takes only the choices that can be read.
    if let Some(shown) = view.shown {
        shown.set(layout.visible);
    }
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    drawn.push(field_edge('╭', '╮', width, border));
    for index in 0..rows {
        let (text, role) = layout
            .content
            .get(index)
            .cloned()
            .unwrap_or_else(|| (String::new(), Role::Dim));
        let pad = width.saturating_sub(FIELD_INSET + cells(&text) + 1);
        let spans = vec![
            Span::styled("│", border),
            Span::raw(" "),
            Span::styled(text, view.palette.style(role)),
            Span::raw(" ".repeat(pad)),
            Span::styled("│", border),
        ];
        drawn.push(Line::from(spans));
    }
    drawn.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// The label on the owner-question box: `Question`, unless the model named it.
fn question_label(question: &Question) -> String {
    question
        .title
        .as_deref()
        .map(|title| one_line(&servo_agent_sdk::without_escapes(title), usize::MAX))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Question".to_owned())
}

/// The room inside the owner-question box for its text.
fn question_inner(width: usize) -> usize {
    width.saturating_sub(FIELD_INSET + 1).max(1)
}

/// The question's text, wrapped after stripping terminal instructions.
fn question_lines(view: &View<'_>, inner: usize) -> Vec<String> {
    let Some(question) = view.question else {
        return vec![String::new()];
    };
    let text = servo_agent_sdk::without_escapes(&question.text);
    prompt_lines(&text, inner)
}

/// One question input as it is drawn: terminal controls stripped, with the caret
/// mapped into the stripped text and the paste marks kept when the bytes did not
/// move.
struct QuestionInput {
    empty: bool,
    lines: Vec<String>,
    offsets: Vec<usize>,
    cursor_row: usize,
    cursor_col: usize,
    held: Vec<Range<usize>>,
}

fn question_input(input: &crate::input::Input, inner: usize) -> QuestionInput {
    let raw = input.text();
    let safe = servo_agent_sdk::without_escapes(raw);
    let stripped = matches!(&safe, Cow::Owned(_));
    let text = safe.into_owned();
    let cursor = if stripped {
        let at = input.cursor().min(raw.len());
        servo_agent_sdk::without_escapes(&raw[..at]).len()
    } else {
        input.cursor()
    };
    let held = if stripped { Vec::new() } else { input.held() };
    let lines = prompt_lines(&text, inner);
    let offsets = prompt_offsets(&text, inner);
    let (cursor_row, cursor_col) = prompt_cursor(&text, cursor, inner);
    QuestionInput {
        empty: raw.trim().is_empty(),
        lines,
        offsets,
        cursor_row,
        cursor_col,
        held,
    }
}

/// One choice as drawn, with the pointer on the row the arrows are on and, for a
/// multi-select question, a checkbox that says whether it is picked.
fn question_choice(view: &View<'_>, index: usize, inner: usize) -> (String, Role) {
    let Some(question) = view.question else {
        return (String::new(), Role::Prose);
    };
    let picked = index == question.pick;
    let choice = question
        .choices
        .get(index)
        .map(|choice| servo_agent_sdk::without_escapes(choice))
        .unwrap_or_default();
    let pointer = if picked { "\u{203a} " } else { "  " };
    if question.multiple {
        let checked = question.selected.get(index).copied().unwrap_or(false);
        let box_ = if checked { "[x] " } else { "[ ] " };
        let prefix = format!("{pointer}{box_}");
        let room = inner.saturating_sub(cells(&prefix)).max(1);
        let role = if picked || checked {
            Role::Accent
        } else {
            Role::Prose
        };
        (format!("{prefix}{}", clamp(&choice, room)), role)
    } else {
        let room = inner.saturating_sub(cells(pointer)).max(1);
        let role = if picked { Role::Accent } else { Role::Prose };
        (format!("{pointer}{}", clamp(&choice, room)), role)
    }
}

/// How many inner rows the owner-question box needs, within what the layout lends
/// it. The choices or draft keep at least one row so they are always visible.
fn question_rows(view: &View<'_>, width: usize, most: usize) -> usize {
    let Some(question) = view.question else {
        return 1;
    };
    let inner = question_inner(width);
    let q_rows = question_lines(view, inner).len();
    let body = if question.is_choice() {
        let context = question_input(&question.context, inner).lines.len().max(1);
        question.choices.len() + usize::from(question.blank) + 1 + context
    } else {
        question_input(&question.answer, inner).lines.len().max(1)
    };
    let desired = q_rows.max(1) + 1 + body;
    desired.min(most.max(1)).max(1)
}

/// A line of the question, marked with an ellipsis when later lines fell outside
/// the box's rows.
fn question_drawn_line(lines: &[String], index: usize, shown: usize, inner: usize) -> String {
    let line = lines.get(index).cloned().unwrap_or_default();
    if index + 1 == shown && shown < lines.len() {
        if inner > 1 {
            let mut cut = clamp(&line, inner - 1);
            cut.push('…');
            return cut;
        }
        return clamp(&line, inner);
    }
    line
}

/// The top edge of the owner-question box, carrying its title when there is room.
fn question_edge(width: usize, label: &str, border: Style, accent: Style) -> Line<'static> {
    let room = width.saturating_sub(5);
    let label = one_line(label, room);
    if !label.is_empty() && cells(&label) + 5 <= width {
        let fill = width - cells(&label) - 5;
        Line::from(vec![
            Span::styled("╭─ ", border),
            Span::styled(label, accent),
            Span::styled(format!(" {}{}", "─".repeat(fill), "╮"), border),
        ])
    } else {
        field_edge('╭', '╮', width, border)
    }
}

/// Draw the owner question in the field slot: a distinct box carrying the
/// sanitized question and either choice rows with an optional context field or the
/// free-form multiline editor. The box shows as many rows as fit and scrolls
/// choices, context, or the draft around the current position when the terminal
/// cannot hold all of it.
fn draw_question(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize, cursor: bool) {
    let Some(question) = view.question else {
        return;
    };
    let width = area.width as usize;
    let inner = question_inner(width);
    let palette = view.palette;
    let border = palette.style(Role::Dim);
    let label = question_label(question);
    let q_lines = question_lines(view, inner);
    let choice = question.is_choice();
    let choice_lines: Vec<(String, Role)> = (0..question.choices.len())
        .map(|index| question_choice(view, index, inner))
        .collect();
    let answer = question_input(&question.answer, inner);
    let context_input = choice.then(|| question_input(&question.context, inner));
    let mut cursor_col = answer.cursor_col;
    let placeholder = (!choice && answer.empty).then_some(match question.blank {
        true => ("Type a non-blank answer.", Role::Alert),
        false => ("Type an answer.", Role::Dim),
    });
    if placeholder.is_some() {
        cursor_col = 0;
    }
    let choice_alert = choice && question.blank;
    let context_focus = choice && question.context_focused;

    let rows = rows.max(1);
    let context_gap = usize::from(choice);
    let context_total = context_input
        .as_ref()
        .map_or(0, |input| input.lines.len().max(1));
    let body_total = if choice {
        choice_lines.len() + usize::from(choice_alert) + context_gap + context_total
    } else {
        answer.lines.len().max(1)
    };
    let gap = usize::from(rows >= 3 && !q_lines.is_empty() && body_total > 0);
    let available = rows.saturating_sub(gap);
    let mut body_rows = body_total.min((available / 2).max(1)).min(available);
    let mut q_rows = q_lines.len().min(available.saturating_sub(body_rows));
    let mut left = available.saturating_sub(q_rows + body_rows);
    let add = left.min(body_total.saturating_sub(body_rows));
    body_rows += add;
    left -= add;
    let add = left.min(q_lines.len().saturating_sub(q_rows));
    q_rows += add;
    let gap = if gap == 1 && q_rows > 0 && body_rows > 0 {
        1
    } else {
        0
    };

    let alert_rows = usize::from(choice_alert && body_rows >= 2);
    let show_context = choice
        && context_input.is_some()
        && body_rows > choice_lines.len() + alert_rows + context_gap;
    let context_gap_rows = if show_context { context_gap } else { 0 };
    let context_rows = if show_context {
        body_rows
            .saturating_sub(choice_lines.len() + alert_rows + context_gap_rows)
            .min(context_total)
    } else {
        0
    };
    let choice_rows = body_rows
        .saturating_sub(alert_rows + context_gap_rows + context_rows)
        .min(choice_lines.len());
    let first_choice = if choice_rows == 0 {
        0
    } else {
        question
            .pick
            .saturating_sub(choice_rows.saturating_sub(1))
            .min(question.choices.len().saturating_sub(choice_rows))
    };
    let first_answer = if body_rows == 0 {
        0
    } else {
        answer
            .cursor_row
            .saturating_sub(body_rows.saturating_sub(1))
            .min(answer.lines.len().saturating_sub(body_rows))
    };
    let first_context = if context_rows == 0 {
        0
    } else {
        context_input
            .as_ref()
            .map(|input| {
                input
                    .cursor_row
                    .saturating_sub(context_rows.saturating_sub(1))
                    .min(input.lines.len().saturating_sub(context_rows))
            })
            .unwrap_or(0)
    };
    let body_start = q_rows + gap;

    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    drawn.push(question_edge(
        width,
        &label,
        border,
        palette.style(Role::Accent),
    ));
    for y in 0..rows {
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        let mut text_width = 0usize;
        if y < q_rows {
            let line = question_drawn_line(&q_lines, y, q_rows, inner);
            text_width = cells(&line);
            spans.push(Span::styled(line, palette.style(Role::Prose)));
        } else if y >= body_start && y < body_start + body_rows {
            let at = y - body_start;
            if choice {
                if at < choice_rows {
                    let index = first_choice + at;
                    if index < choice_lines.len() {
                        let (line, role) = &choice_lines[index];
                        let text = clamp(line, inner);
                        text_width = cells(&text);
                        spans.push(Span::styled(text, palette.style(*role)));
                    }
                } else if alert_rows == 1 && at == choice_rows {
                    let line = clamp("Select at least one choice.", inner);
                    text_width = cells(&line);
                    spans.push(Span::styled(line, palette.style(Role::Alert)));
                } else if show_context && at >= choice_rows + alert_rows + context_gap_rows {
                    let context_at = at - choice_rows - alert_rows - context_gap_rows;
                    if let Some(context) = &context_input {
                        if context_at == 0 && context.empty {
                            let hint = if context_focus {
                                "Type additional context."
                            } else {
                                "Tab to add additional context."
                            };
                            let line = clamp(hint, inner);
                            text_width = cells(&line);
                            spans.push(Span::styled(line, palette.style(Role::Dim)));
                        } else {
                            let index = first_context + context_at;
                            let line = context.lines.get(index).cloned().unwrap_or_default();
                            let text = clamp(&line, inner);
                            text_width = cells(&text);
                            match context.offsets.get(index) {
                                Some(&offset) if text == line && !context.held.is_empty() => {
                                    spans.extend(marked(
                                        &text,
                                        offset,
                                        &context.held,
                                        palette.style(Role::Dim),
                                    ));
                                }
                                _ => spans.push(Span::raw(text)),
                            }
                        }
                    }
                }
            } else if let Some((hint, role)) = placeholder
                && at == 0
            {
                let line = clamp(hint, inner);
                text_width = cells(&line);
                spans.push(Span::styled(line, palette.style(role)));
            } else {
                let index = first_answer + at;
                let line = answer.lines.get(index).cloned().unwrap_or_default();
                let text = clamp(&line, inner);
                text_width = cells(&text);
                match answer.offsets.get(index) {
                    Some(&offset) if text == line && !answer.held.is_empty() => {
                        spans.extend(marked(
                            &text,
                            offset,
                            &answer.held,
                            palette.style(Role::Dim),
                        ));
                    }
                    _ => spans.push(Span::raw(text)),
                }
            }
        }
        let pad = width.saturating_sub(FIELD_INSET + text_width + 1);
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled("│", border));
        drawn.push(Line::from(spans));
    }
    drawn.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(drawn), area);

    if !cursor {
        return;
    }
    if !choice {
        let y = area.y + 1 + (body_start + answer.cursor_row.saturating_sub(first_answer)) as u16;
        let x = area.x + FIELD_INSET as u16 + cursor_col as u16;
        frame.set_cursor_position((
            x.min(area.right().saturating_sub(2)),
            y.min(area.bottom().saturating_sub(2)),
        ));
    } else if context_focus
        && show_context
        && let Some(context) = &context_input
    {
        let input_at = context.cursor_row.saturating_sub(first_context);
        let row = body_start + choice_rows + alert_rows + context_gap_rows + input_at;
        let y = area.y + 1 + row as u16;
        let x = area.x + FIELD_INSET as u16 + context.cursor_col as u16;
        frame.set_cursor_position((
            x.min(area.right().saturating_sub(2)),
            y.min(area.bottom().saturating_sub(2)),
        ));
    }
}

fn draw_prompt(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize, cursor: bool) {
    let width = area.width as usize;
    let arrow = send(view);
    let worded = arrow.word.is_some();
    // The control shares the field's last row, and its cells are not the line's
    // on any row: the text is wrapped at what the control leaves, sized by it,
    // and the caret is placed in the room that is left. Reserving it only where
    // the control is drawn clipped the end of a line that was still submitted,
    // and put the caret under the control.
    let tailed = field_tail(worded);
    let room = field_room(width, worded);
    let lines = prompt_lines(view.prompt, room);
    let offsets = prompt_offsets(view.prompt, room);
    let (row, column) = prompt_cursor(view.prompt, view.cursor, room);
    // The field scrolls rather than growing past what the layout lent it, so the
    // newest line stays the one the caret is on.
    let first = row.saturating_sub(rows.saturating_sub(1));
    let border = view
        .palette
        .style(if view.shell { Role::Shell } else { Role::Dim });

    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    // The open list sits on the field's top edge: the rounded corners become the
    // seam the two boxes meet on, so they read as one object rather than two.
    drawn.push(match view.menu.is_some() {
        true => crate::menu::seam(width, view.palette),
        false => field_edge('╭', '╮', width, border),
    });
    for index in 0..rows {
        let last = index + 1 == rows;
        let mut tail: Vec<Span<'static>> = Vec::with_capacity(3);
        if last {
            // The control keeps the end of the field's last row, so the way out
            // of the field is in the same place whatever the line says.
            if let Some(word) = arrow.word {
                tail.push(Span::styled(
                    format!("{word} "),
                    view.palette.style(Role::Dim),
                ));
            }
            tail.push(Span::styled("→", arrow.style));
            tail.push(Span::raw(" "));
        }
        let row_text = lines
            .get(first + index)
            .map(String::as_str)
            .unwrap_or_default();
        let (text, cut) = prompt_clamp(row_text, room);
        // Only the row the control is on gives up its cells to it: every other row
        // runs to the right edge, and a row that stopped short of it put the field's
        // border two cells inside itself.
        let taken = if last { tailed } else { 0 };
        let drawn_cells = cells(text) + usize::from(cut);
        let pad = width.saturating_sub(FIELD_INSET + drawn_cells + taken + 1);
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        match offsets.get(first + index) {
            Some(&at) => {
                spans.extend(marked_ranges(text, at, &view.marks, view.palette));
                if cut {
                    match mark_style(at + text.len(), &view.marks, view.palette) {
                        Some(style) => spans.push(Span::styled("…", style)),
                        None => spans.push(Span::raw("…")),
                    }
                }
            }
            None => spans.push(Span::raw(text.to_owned())),
        }
        spans.push(Span::raw(" ".repeat(pad)));
        if last {
            spans.extend(tail);
        }
        spans.push(Span::styled("│", border));
        drawn.push(Line::from(spans));
    }
    drawn.push(field_edge('╰', '╯', width, border));
    frame.render_widget(Paragraph::new(drawn), area);

    // The prompt takes keys whatever the session is doing — a line typed over a
    // running turn joins the queue — so the cursor sits in it the whole time,
    // inside the frame and clear of the control that shares its last row. While a
    // command's box is up the keys are the box's, and a caret in a field that is
    // not taking them would say otherwise.
    if !cursor {
        return;
    }
    let x = area.x + FIELD_INSET as u16 + column as u16;
    let y = area.y + 1 + (row.saturating_sub(first)) as u16;
    frame.set_cursor_position((
        x.min(area.right().saturating_sub(4)),
        y.min(area.bottom().saturating_sub(2)),
    ));
}

/// What the send control would do with the line as it stands.
struct Arrow {
    style: Style,
    /// The word before the arrow, six cells with its space, when a turn is
    /// running and there is a line to send.
    word: Option<&'static str>,
}

/// The control reports the future it is offering: dim on an empty field, blue
/// when `Enter` starts a turn, and while one is running what the line will do —
/// `Steer` in blue when it joins that turn, `Queue` in orange when it has to wait
/// behind it. A terminal that reports a held modifier gets the word, and it follows
/// the key: with Ctrl or Option down the line does the other thing. A terminal that
/// cannot gets the arrow in `Enter`'s tone and no word, because a word it could not
/// change when the alternate key is pressed would be a claim about only one of the
/// two keys.
fn send(view: &View<'_>) -> Arrow {
    if view.prompt.is_empty() {
        return Arrow {
            style: view.palette.style(Role::Dim),
            word: None,
        };
    }
    if view.shell {
        return Arrow {
            style: view.palette.style(Role::Shell),
            word: None,
        };
    }
    if !view.status.busy() {
        return Arrow {
            style: view.palette.style(Role::Steer),
            word: None,
        };
    }
    let mode = match view.alternate_held {
        true => view.submit_while_running.inverse(),
        false => view.submit_while_running,
    };
    let (style, word) = match mode {
        SubmitWhileRunning::Steer => (view.palette.style(Role::Steer), "Steer"),
        SubmitWhileRunning::Queue => (view.palette.style(Role::Queued), "Queue"),
        _ => (view.palette.style(Role::Steer), "Submit"),
    };
    Arrow {
        style,
        word: view.enhanced_keys.then_some(word),
    }
}

/// The top or bottom of the field: rounded corners and a rule between them.
fn field_edge(left: char, right: char, width: usize, style: Style) -> Line<'static> {
    let rule = width.saturating_sub(2);
    Line::from(Span::styled(
        format!("{left}{}{right}", "─".repeat(rule)),
        style,
    ))
}

/// What the last reply cost, in the two numbers that move, and how much of the
/// output went on thinking when the endpoint said.
fn tokens(usage: Usage) -> String {
    let spent = format!(
        "{} in · {} out",
        count(usage.input_tokens),
        count(usage.output_tokens)
    );
    match usage.reasoning_tokens {
        Some(reasoning) if reasoning > 0 => format!("{spent} · {} reasoning", count(reasoning)),
        _ => spent,
    }
}

/// The settled thought line: how long the model thought, and what that cost in
/// tokens when the endpoint reported it. A count of zero is no count, so the line
/// reads the same as one that was never reported. While the timers are hidden the
/// duration goes and the token count, which is not a clock, stays.
fn thought_line(wait: Duration, reasoning_tokens: Option<u64>, hide_timers: bool) -> String {
    let head = match hide_timers {
        true => "Thought".to_owned(),
        false => format!("Thought for {}", elapsed(wait.as_millis() as u64)),
    };
    match reasoning_tokens {
        Some(1) => format!("{head}, 1 token"),
        Some(tokens) if tokens > 1 => format!("{head}, {} tokens", count(tokens)),
        _ => head,
    }
}

/// A token count as it reads at a glance: `820`, `1.2k`, `34.5k`.
fn count(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let thousands = tokens as f64 / 1_000.0;
    if thousands < 100.0 {
        format!("{thousands:.1}k")
    } else {
        format!("{:.0}k", thousands)
    }
}

/// How long a command ran, in the unit a person would say it in.
fn elapsed(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        format!("{}m {:02}s", ms / 60_000, ms % 60_000 / 1_000)
    }
}

/// `text` in at most `room` cells, ended with an ellipsis when it does not fit.
///
/// Counted the way the terminal counts, one character at a time, so the result is
/// never wider than the room it was given and never splits a character in half.
fn clip(text: &str, room: usize) -> String {
    if Span::raw(text).width() <= room {
        return text.to_owned();
    }
    if room == 0 {
        return String::new();
    }
    // The ellipsis is a cell of its own, so the text keeps `room - 1`.
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let mut buffer = [0u8; 4];
        let width = Span::raw(character.encode_utf8(&mut buffer).to_owned()).width();
        if used + width > room - 1 {
            break;
        }
        used += width;
        out.push(character);
    }
    out.push('…');
    out
}

/// One row of a turn: the mark when `mark` carries one, then the text, filled to
/// the edge so the band is a block rather than a highlighted paragraph.
fn turned(
    mark: Option<&str>,
    text: &str,
    width: usize,
    ink: Ink,
    mark_style: Style,
) -> Line<'static> {
    // One cell before the mark, so a turn does not sit against the terminal's own
    // edge. Every row of a turn keeps that cell, whether or not it carries a mark,
    // so a wrapped line stays in the column its first row started in.
    let mut spans = Vec::with_capacity(5);
    spans.push(Span::raw(" ".repeat(MARK - 2)));
    match mark {
        Some(mark) => spans.push(Span::styled(mark.to_owned(), mark_style)),
        None => spans.push(Span::raw(" ")),
    }
    spans.push(Span::raw(" "));
    spans.push(Span::raw(text.to_owned()));
    spans.push(Span::raw(
        " ".repeat(width.saturating_sub(MARK + cells(text))),
    ));
    Line::from(spans).style(ink.band)
}

/// One file a turn carried: its kind, then its name, in the metadata tone and in
/// the body's column.
///
/// The row is clipped, never wrapped: a name is metadata, so a long one gives up
/// its end rather than taking a second row. Names come out of a log and can hold
/// anything, so the row is drawn from what [`plain`] leaves of them; a name with
/// nothing printable in it is as good as none.
fn attached(attachment: &Attachment, width: usize, ink: Ink) -> Line<'static> {
    let kind = match attachment.kind {
        AttachmentKind::Image => "Image",
        AttachmentKind::Pdf => "PDF",
        AttachmentKind::Audio => "Audio",
        AttachmentKind::Document => "Document",
    };
    let name = attachment.name.as_deref().map(plain).unwrap_or_default();
    let row = match name.is_empty() {
        true => kind.to_owned(),
        false => format!("{kind} · {name}"),
    };
    Line::from(vec![
        Span::raw(" ".repeat(MARK)),
        Span::styled(clip(&row, width.saturating_sub(MARK)), ink.dim),
    ])
}

/// The head of a thought: what the model is doing, and how long it has been doing
/// it.
///
/// The head takes the thought's own mark, so the block is a block the way a turn or
/// a reply is and the aside under it is read as one thing. The words start in the
/// body's column and the row is italic, so it reads as an aside about the reply
/// rather than as its first sentence.
///
/// A window too short for anyone to have noticed it draws no row at all: a
/// `Thought for 0.0s` is noise in the place where the reply belongs.
///
/// The clock, when there is one, is against the right edge rather than beside the
/// words: it is the column every other clock on the transcript ends in, so a
/// command's own cost and a thought line up, and a number that moves does not move
/// the sentence it belongs to.
fn heading(head: &str, clock: Option<String>, width: usize, ink: Ink) -> Line<'static> {
    let style = ink.dim.add_modifier(Modifier::ITALIC);
    let mut spans = lead(THOUGHT, ink.dim);
    spans.push(Span::styled(head.to_owned(), style));
    if let Some(clock) = clock {
        let room = width.saturating_sub(MARK + cells(head) + cells(&clock));
        if room >= 2 {
            spans.push(Span::raw(" ".repeat(room)));
            spans.push(Span::styled(clock, ink.dim));
        }
    }
    Line::from(spans)
}

/// The source a live thought lays out, kept small enough that a long thought
/// costs the same on every frame as a short one.
const THOUGHT_SOURCE: usize = 4 * 1024;

/// The tail of a streaming thought, and the markdown context it begins in.
///
/// A live thought only ever grows, so the stream remembers how much of the
/// reasoning it has already taken and appends just the new bytes. Once the source
/// window passes twice [`THOUGHT_SOURCE`] it drops a prefix back to the budget,
/// cutting at a line or block boundary where it can. Dropping a prefix can land
/// inside a fenced block, so the stream remembers the fence that was open and
/// puts its opener back in front of the window it lays out.
#[derive(Default)]
struct ThoughtStream {
    seen: usize,
    window: String,
    hidden: bool,
    /// Rendered rows dropped from the window, which the unseen count includes.
    dropped_rows: usize,
    /// The rows the bounded window last accounted for, reused while it is still.
    arrived: usize,
    /// The fence open where the window begins, when the cut landed inside one.
    opening: Option<Fence>,
}

#[derive(Clone)]
struct Fence {
    marker: char,
    len: usize,
    info: String,
}

impl ThoughtStream {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Follow `reasoning` into the window, reporting whether anything moved.
    fn update(&mut self, reasoning: &str, room: usize, ink: Ink) -> bool {
        let start = self.seen.saturating_sub(self.window.len());
        let aligned = reasoning.len() >= self.seen
            && reasoning.get(start..self.seen) == Some(self.window.as_str());
        let mut moved = !aligned;
        if !aligned {
            self.reset();
        }
        if reasoning.len() > self.seen {
            self.window.push_str(&reasoning[self.seen..]);
            self.seen = reasoning.len();
            moved = true;
        }
        if self.window.len() > THOUGHT_SOURCE * 2 && self.trim(room, ink) {
            moved = true;
        }
        moved
    }

    /// Drop a prefix back to the budget, keeping the context the tail needs.
    ///
    /// Returns whether the window was cut. Rows lost are measured, not counted
    /// as source lines, so a wrapped or partially folded tail still accounts
    /// for every row that arrived.
    fn trim(&mut self, room: usize, ink: Ink) -> bool {
        let cut = self.cut_at(self.window.len().saturating_sub(THOUGHT_SOURCE));
        if cut == 0 || cut >= self.window.len() {
            return false;
        }
        let style = ink.dim.add_modifier(Modifier::ITALIC);
        let before = {
            let source = self.source();
            thought_layout(&source, room, ink, style).len()
        };
        let mut opening = self.opening.clone();
        for line in self.window[..cut].split_inclusive('\n') {
            advance_fence(&mut opening, line);
        }
        self.opening = opening;
        self.window.drain(..cut);
        self.hidden = true;
        let after = {
            let source = self.source();
            thought_layout(&source, room, ink, style).len()
        };
        self.dropped_rows += before.saturating_sub(after);
        true
    }

    /// Where a cut near `target` can start, preferring a block a reader can read
    /// the tail as a continuation of.
    fn cut_at(&self, target: usize) -> usize {
        let len = self.window.len();
        let mut at = target.min(len);
        while at < len && !self.window.is_char_boundary(at) {
            at += 1;
        }
        let horizon = at.saturating_add(THOUGHT_SOURCE).min(len);
        let mut start = 0;
        let mut line = None;
        let mut context = None;
        for text in self.window.split_inclusive('\n') {
            if start >= at {
                if line.is_none() && text.ends_with('\n') {
                    line = Some(start);
                }
                if context.is_none() && start <= horizon && starts_a_block(text) {
                    context = Some(start);
                }
            }
            start += text.len();
            if start > horizon {
                break;
            }
        }
        context
            .or(line)
            .filter(|cut| *cut > 0 && *cut < len)
            .unwrap_or(at)
    }

    /// The window to lay out, with the opener of a fence it begins inside.
    fn source(&self) -> std::borrow::Cow<'_, str> {
        let Some(fence) = &self.opening else {
            return std::borrow::Cow::Borrowed(&self.window);
        };
        let mut out = String::new();
        for _ in 0..fence.len {
            out.push(fence.marker);
        }
        out.push_str(&fence.info);
        out.push('\n');
        out.push_str(&self.window);
        std::borrow::Cow::Owned(out)
    }
}

/// Whether a line begins a markdown block the tail can safely begin at.
fn starts_a_block(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let text = trimmed
        .trim_end_matches('\n')
        .trim_end_matches('\r')
        .trim_end();
    if text.is_empty()
        || text.starts_with("# ")
        || text.starts_with('>')
        || text.starts_with("- ")
        || text.starts_with("* ")
        || text.starts_with("+ ")
        || text.starts_with("```")
        || text.starts_with("~~~")
    {
        return true;
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && text[digits..].starts_with(". ")
}

/// Follow a fenced code block's state across one source line.
fn advance_fence(state: &mut Option<Fence>, line: &str) {
    let line = line.trim_end_matches('\n').trim_end_matches('\r');
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return;
    }
    let Some(marker @ ('`' | '~')) = trimmed.chars().next() else {
        return;
    };
    let run = trimmed.chars().take_while(|ch| *ch == marker).count();
    if let Some(fence) = state.as_ref() {
        if fence.marker == marker && run >= fence.len && trimmed[run..].trim().is_empty() {
            *state = None;
        }
        return;
    }
    if run < 3 {
        return;
    }
    let info = trimmed[run..].trim();
    if marker == '`' && info.contains('`') {
        return;
    }
    *state = Some(Fence {
        marker,
        len: run,
        info: info.to_owned(),
    });
}

/// The reasoning a running turn has streamed, as the rows it takes.
///
/// Dim and italic, in the column every block's words start in: a thought is the
/// model's own aside, and it is drawn as one rather than as the reply it is the
/// preamble to. The markdown is laid out with the same structure as a reply but
/// in the thought's own tone, without the reply's role colours or syntax
/// highlighting. The newest rows are kept, because that is the end that is moving.
fn thought_rows(
    reasoning: &str,
    width: usize,
    ink: Ink,
    limit: Option<usize>,
) -> (Vec<Line<'static>>, usize) {
    thought_rows_stream(reasoning, width, ink, limit, &mut ThoughtStream::default())
}

/// Lay out a thought source in its column, without trailing blank rows.
fn thought_layout(source: &str, room: usize, ink: Ink, style: Style) -> Vec<Line<'static>> {
    let mut rows =
        crate::markdown::render_styled(source, room, ink.chrome.monochrome(), style, MARK);
    while rows
        .last()
        .is_some_and(|row| row.spans.iter().all(|span| span.content.trim().is_empty()))
    {
        rows.pop();
    }
    rows
}

/// The same rows, keeping a live thought's bounded source in `stream`.
fn thought_rows_stream(
    reasoning: &str,
    width: usize,
    ink: Ink,
    limit: Option<usize>,
    stream: &mut ThoughtStream,
) -> (Vec<Line<'static>>, usize) {
    let room = width.saturating_sub(MARK).max(1);
    let style = ink.dim.add_modifier(Modifier::ITALIC);
    let bounded = limit.is_some();
    if bounded {
        stream.update(reasoning, room, ink);
    }
    let source = if bounded {
        stream.source()
    } else {
        std::borrow::Cow::Borrowed(reasoning)
    };
    let mut rows = thought_layout(&source, room, ink, style);
    let cap = limit.unwrap_or(rows.len());
    let hidden = rows.len() > cap || (bounded && stream.hidden);
    // The omission row is part of the live cap, so the block never takes more
    // than the cap's rows from the transcript.
    let keep = if hidden { cap.saturating_sub(1) } else { cap };
    let cut = rows.len().saturating_sub(keep);
    let mut out = Vec::with_capacity(rows.len() - cut + usize::from(hidden));
    if hidden {
        // The rows above are not on the screen, and a thought that starts mid
        // sentence without saying so reads as the model losing its place.
        out.push(Line::from(vec![
            Span::raw(" ".repeat(MARK)),
            Span::styled("…", style),
        ]));
    }
    let arrived = if bounded {
        stream.dropped_rows.saturating_add(rows.len())
    } else {
        rows.len()
    };
    if bounded {
        stream.arrived = arrived;
    }
    for row in rows.drain(cut..) {
        let mut spans = Vec::with_capacity(row.spans.len() + 1);
        spans.push(Span::raw(" ".repeat(MARK)));
        spans.extend(row.spans);
        out.push(Line::from(spans));
    }
    (out, arrived)
}

/// How many rows a folded thought accounts for, kept proportional to its
/// bounded window rather than its whole source.
fn thought_arrival_stream(
    reasoning: &str,
    width: usize,
    ink: Ink,
    stream: &mut ThoughtStream,
) -> usize {
    let room = width.saturating_sub(MARK).max(1);
    if !stream.update(reasoning, room, ink) {
        return stream.arrived;
    }
    let style = ink.dim.add_modifier(Modifier::ITALIC);
    let source = stream.source();
    let rows = thought_layout(&source, room, ink, style).len();
    stream.arrived = stream.dropped_rows.saturating_add(rows);
    stream.arrived
}

/// A reply's row with the turn's mark in front of it.
///
/// The mark sits in the column the user's `◆` sits in, on the reply's first row, so
/// a turn is one object down one column instead of a mark with a body somewhere
/// under it. While the turn runs the mark turns, and the motion is the only thing on
/// the surface that says it has not stopped; when it ends the mark settles into a
/// dot and stops asking to be looked at.
fn marked_row(mark: char, style: Style, line: Line<'static>) -> Line<'static> {
    let mut spans = lead(mark, style);
    spans.extend(line.spans);
    Line::from(spans).style(line.style)
}

/// The cells every block starts with: the mark's column, the mark, and the cell
/// between the mark and the block's words.
///
/// One helper so a block cannot land its mark in a column of its own: a turn, a
/// reply, a command and a note all begin here, and everything that draws a mark
/// derives its inset from `MARK` rather than from a literal.
fn lead(mark: char, style: Style) -> Vec<Span<'static>> {
    vec![
        Span::raw(" ".repeat(MARK - 2)),
        Span::styled(mark.to_string(), style),
        Span::raw(" "),
    ]
}

/// One block and the rows that separate it from the blocks around it.
///
/// This is the single place the transcript's vertical rhythm is decided: one blank
/// row between any two blocks, the same for a turn as for a reply or a command. A
/// block owns the rows above itself, so two neighbours cannot both add a gap and
/// leave two; and no block draws a gap of its own, so the rhythm cannot drift
/// block by block. A turn's band is its words, which is why a band is followed by
/// the same single row as anything else. Successive command blocks at the
/// `description` level are the one exception: with the command hidden, they are
/// a list of labels and sit against one another with no blank row between them.
///
/// Returns the block's arrival count — its own rows before any gap — or zero if
/// it drew nothing, so the caller can find the block before the next one
/// without an empty reply resetting the rhythm.
#[allow(clippy::too_many_arguments)]
fn spaced(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    previous: Option<&Block>,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
    expanded: bool,
    suppress_thought: bool,
    hide_timers: bool,
    stream: &mut ThoughtStream,
    cache: &mut MarkdownCache,
) -> (usize, usize) {
    // The block is drawn where it is going to be kept, so the gap can be decided
    // from what it actually drew. A block with no rows of its own is not a block:
    // a gap above nothing would be a second blank row where its neighbours only
    // asked for one.
    let mut lines = Vec::new();
    let content = block_lines_stream(
        &mut lines,
        block,
        width,
        ink,
        commands,
        live,
        expanded,
        suppress_thought,
        hide_timers,
        stream,
        cache,
    );
    if lines.is_empty() {
        return (0, 0);
    }
    let adjacent = commands == CommandLevel::Description
        && matches!(block, Block::Tool(_))
        && matches!(previous, Some(Block::Tool(_)));
    let gap = if adjacent { 0 } else { BLOCK_GAP };
    // The first block of a transcript draws its row too: the transcript is
    // bottom-anchored, so that row scrolls away rather than leaving the opening
    // block against the title row.
    let start = out.len();
    for _ in 0..gap {
        out.push(Line::default());
    }
    out.extend(lines);
    (content, start)
}

/// The rows a block starts with that say nothing: the gap `spaced` puts above it.
///
/// A block drawn into a transcript begins with [`BLOCK_GAP`] blank rows, so a
/// window can hold the gap and none of the block it was drawn for.
fn gap(block: &[Line<'static>]) -> usize {
    block
        .iter()
        .take(BLOCK_GAP)
        .take_while(|line| line.spans.is_empty())
        .count()
}

/// One block's lines, appended to `out`, and how many rows have arrived in it.
///
/// The count is not always the rows `out` gained: a folded thought, a clipped
/// command, and a capped output all stop growing on screen before they stop
/// arriving. It is the same measure for a given block and width, so a later
/// frame can tell that something arrived below a frozen view.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn block_lines(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
    expanded: bool,
) -> usize {
    block_lines_stream(
        out,
        block,
        width,
        ink,
        commands,
        live,
        expanded,
        false,
        false,
        &mut ThoughtStream::default(),
        &mut MarkdownCache::default(),
    )
}

/// One block's lines, keeping the streaming thought's bounded tail in `stream`.
#[allow(clippy::too_many_arguments)]
fn block_lines_stream(
    out: &mut Vec<Line<'static>>,
    block: &Block,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
    expanded: bool,
    suppress_thought: bool,
    hide_timers: bool,
    stream: &mut ThoughtStream,
    cache: &mut MarkdownCache,
) -> usize {
    let before = out.len();
    let mut thought_height = 0;
    let mut drawn_thought_height = 0;
    match block {
        Block::User {
            text,
            ran,
            files,
            attachments,
        } => {
            // The band is the line's own base style, so every span that does not
            // name a background — the text, the padding, the mark — sits on it.
            // Bold on top of the fill would be two signals for one thing.
            // The band is the turn's own words and nothing else: one row per line
            // they take. The single blank row `spaced` puts above and below it is the
            // whole of the air around a turn, the same row every other block gets, so
            // a band never claims rows it did not say anything in.
            // A line that did not run takes the alert tone rather than your own
            // green: the failure under it is the turn's, so the mark it sits under
            // must not read as a turn that went through.
            let mark = match ran {
                true => ink.mark,
                false => ink.alert,
            };
            let mut rows = prompt_lines(text, width.saturating_sub(MARK).max(1));
            let first = rows.remove(0);
            out.push(turned(Some("◆"), &first, width, ink, mark));
            for row in rows {
                out.push(turned(None, &row, width, ink, mark));
            }
            // The files sit under the words they were sent with, off the band: the
            // band is the turn's own words and nothing else, and a file is something
            // the line carried rather than something its author wrote.
            for attachment in attachments {
                out.push(attached(attachment, width, ink));
            }
            // The files the line named with `@` went to the model beside it as text,
            // and the reader gets a row each rather than their text, in the same
            // place and the same shape as a file the message carried.
            for file in files {
                out.push(mentioned(file, width, ink));
            }
        }
        Block::Reply {
            text,
            reasoning,
            running,
            thought,
            reasoning_tokens,
            thinking: active,
        } => {
            // The turn is one object down one column: the mark sits in the cell the
            // user's `◆` sits in, on the turn's first row, and the reply's body
            // hangs under it. While the turn runs the mark turns, and the motion is
            // the only thing on the surface that says it has not stopped; when it
            // ends the mark settles into a filled disc and the wait it spent is the
            // one thing the row has to report.
            //
            // A reply with no words draws no row at all. The mark exists to precede
            // something, and a lone ring on a blank row reads as a reply that failed
            // to draw rather than as a reply that has none. A turn that only ran
            // commands keeps its command blocks; its gutter stays empty until the
            // model says something there.
            let speaks = !text.trim().is_empty();
            // The thought the model is having, while it is having it. It lives for
            // the length of the turn and folds away when the turn ends: what the
            // turn did is the reply, and the reasoning behind it is the working
            // that a reader watching an apparently idle surface needs and a reader
            // of a finished turn does not. That is the slot the row above was
            // always shaped for, and it was empty because nothing filled it.
            //
            // It is what is happening only while the model is thinking: the moment
            // it answers, the window closes, and a live clock over a finished
            // thought says the model is still working on the thing it has already
            // moved past. It went the other way once too — a `Thought for` over a
            // thought still being written, in a turn that had already said something
            // and was thinking again — so the block carries the flag rather than the
            // draw reading it out of how much reasoning there is: the two states are
            // exclusive, live while the window is open, the measurement once closed.
            let thinking = *running && *active;
            // One aside for the turn's thinking, never two. While a thought streams
            // the row says what is happening and how long it has been happening
            // for; once it stops, the row reports how long it took.
            let aside = match thinking {
                true => Some(heading(
                    "Thinking…",
                    (!hide_timers).then(|| elapsed(thought.unwrap_or_default().as_millis() as u64)),
                    width,
                    ink,
                )),
                false if suppress_thought && !expanded => None,
                false => thought.filter(|wait| *wait >= THOUGHT_FLOOR).map(|wait| {
                    let label = thought_line(wait, *reasoning_tokens, hide_timers);
                    heading(&label, None, width, ink)
                }),
            };
            if let Some(row) = &aside {
                out.push(row.clone());
            }
            // The reasoning body is live only while the model is still thinking:
            // the moment the window closes it folds to the row above, so a finished
            // turn does not leave the working behind its answer on screen. An
            // expanded reply is the reader asking for it back, in full.
            let shows_thought = !reasoning.trim().is_empty() && (expanded || (*running && *active));
            if reasoning.trim().is_empty() {
                // A reply can keep its block and lose its reasoning on a retry.
                // The next thought starts over rather than appending to the window
                // the attempt before it left.
                stream.reset();
            } else {
                // The thought's full height is counted even when it is folded:
                // the rows were seen, and the answer that folded them is what
                // arrives next. Folding must not make the transcript look shorter
                // than what the reader has already seen.
                if shows_thought && expanded {
                    stream.reset();
                    let (rows, full) = thought_rows(reasoning, width, ink, None);
                    thought_height += full;
                    drawn_thought_height = rows.len();
                    out.extend(rows);
                } else if shows_thought {
                    let (rows, full) =
                        thought_rows_stream(reasoning, width, ink, Some(live), stream);
                    thought_height += full;
                    drawn_thought_height = rows.len();
                    out.extend(rows);
                } else {
                    thought_height += thought_arrival_stream(reasoning, width, ink, stream);
                }
            }
            if (aside.is_some() || shows_thought) && speaks {
                // One blank row, so the aside about the turn does not run into the
                // first thing the turn said. The aside and the reply under it are
                // one block, so there is nothing to separate it from when the reply
                // said nothing.
                out.push(Line::default());
            }
            if !speaks {
                let drawn = out.len() - before;
                return drawn + thought_height.saturating_sub(drawn_thought_height);
            }
            let mark = match running {
                // The placeholder the transcript patches as the turn turns.
                true => spinner(0),
                false => FINISHED,
            };
            // The wedge and the disc are one mark in two states, so they are one
            // colour: the arc the spinner turns through, then the disc it rests
            // as. It is the accent `$` and the branch glyph take, so the three are
            // the surface's own chrome and cannot drift apart.
            let style = ink.accent;
            let mut body = cache
                .render(
                    text,
                    width.saturating_sub(MARK).max(1),
                    ink.chrome,
                    Style::new(),
                    MARK,
                )
                .iter();
            match body.next() {
                Some(line) => out.push(marked_row(mark, style, line.clone())),
                // Words that rendered to nothing still came from the model, so the
                // mark is on the row they landed on.
                None => out.push(marked_row(mark, style, Line::default())),
            }
            for line in body {
                let mut spans = vec![Span::raw(" ".repeat(MARK))];
                spans.extend(line.spans.iter().cloned());
                out.push(Line::from(spans).style(line.style));
            }
            let drawn = out.len() - before;
            return drawn + thought_height.saturating_sub(drawn_thought_height);
        }
        Block::Output(text) => {
            // What a command said hangs off the same column every marked block's
            // words start in, so the output sits under the `↳` that asked for it
            // instead of running back to the edge and reading as a block of its own.
            // It carries no mark of its own: it is not a turn, and the one thing the
            // row would say is that nothing said it.
            for line in cache.render(
                text,
                width.saturating_sub(MARK).max(1),
                ink.chrome,
                Style::new(),
                MARK,
            ) {
                let mut spans = vec![Span::raw(" ".repeat(MARK))];
                spans.extend(line.spans.iter().cloned());
                out.push(Line::from(spans).style(line.style));
            }
        }
        Block::Note { kind, text } => {
            // The mark names the kind and the tone says how much it matters: `~`
            // for the machine's own working, `?` while the surface waits on an
            // answer, `!` amber for something to look twice at, and `↵` in the
            // primary cyan accent for the harness waking itself. Only a failure gets the
            // lighter shape, because only a failure stopped what was asked for.
            let (mark, mark_style, style) = match kind {
                NoteKind::Remark => (REMARK, ink.dim, ink.dim),
                NoteKind::Question => (ASKED, ink.accent, ink.accent),
                NoteKind::Warning => (FAULT, ink.warn, ink.warn),
                NoteKind::Wake => (
                    ACTIVATED,
                    ink.accent,
                    ink.dim.add_modifier(Modifier::ITALIC),
                ),
            };
            // A note cannot be expanded and the transcript does not scroll
            // sideways, so each of its lines is wrapped to what the row has left
            // after the marker. A provider's complaint is usually longer than the
            // terminal is wide, and its end is the part that says what to do.
            for line in prompt_lines(text, width.saturating_sub(MARK).max(1)) {
                let mut spans = lead(mark, mark_style);
                spans.push(Span::styled(line, style));
                out.push(Line::from(spans));
            }
        }
        Block::Failure { problem, hint } => {
            // The command line's failure shape, in the transcript: `Error:` and the
            // problem at the mark, then `Hint:` and the next step beneath it, dimmer
            // so the fix steps back behind what went wrong. Both lines start in the
            // body's column, because the block is one object hanging off one mark.
            let body = width.saturating_sub(MARK).max(1);
            let mut rows = prompt_lines(&format!("Error: {problem}"), body).into_iter();
            let first = rows.next().unwrap_or_default();
            let mut spans = lead(FAULT, ink.alert);
            spans.push(Span::styled(first, ink.alert));
            out.push(Line::from(spans));
            for row in rows {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(MARK)),
                    Span::styled(row, ink.alert),
                ]));
            }
            let Some(hint) = hint else {
                return out.len() - before;
            };
            for row in prompt_lines(&format!("Hint: {hint}"), body) {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(MARK)),
                    Span::styled(row, ink.dim),
                ]));
            }
        }
        Block::Tool(tool) => {
            // A command that loaded a skill is one line saying which, whatever the
            // command level: what it printed is the skill's text, which the model
            // needs and the reader does not. A failed one is drawn as the command
            // it is, and `Ctrl+O` opens any of them back into one.
            if !tool.expanded
                && let (Some(name), true) = (
                    tool.skill_load(),
                    matches!(tool.state, ToolState::Ok | ToolState::Running),
                )
            {
                let said = match tool.state {
                    ToolState::Running => "Loading",
                    _ => "Loaded",
                };
                out.push(skill_row(said, name, width, ink));
                return out.len() - before;
            }
            tool_lines(out, tool, width, ink, commands, live, hide_timers);
            let drawn = out.len() - before;
            return drawn.max(tool_arrived(tool, width, commands));
        }
        Block::Skill { name } => out.push(skill_row("Loaded", name, width, ink)),
    }
    out.len() - before
}

/// The one row a file a line named with `@` is drawn as: `File · src/main.rs, 120
/// lines`.
///
/// It is the row a file the message carried is, in the body's column and dim, so a
/// line that carries both reads as one list. The path is what the row is for, so it
/// is the part that gives way, cut from its middle; the size is short and says how
/// much the model was given.
fn mentioned(file: &crate::mention::Mentioned, width: usize, ink: Ink) -> Line<'static> {
    let size = match file.lines {
        1 => "1 line".to_owned(),
        lines => format!("{lines} lines"),
    };
    let room = width.saturating_sub(MARK);
    let path = crate::list::mid(
        &file.path,
        room.saturating_sub("File · , ".chars().count() + size.len()),
    );
    Line::from(vec![
        Span::raw(" ".repeat(MARK)),
        Span::styled(clip(&format!("File · {path}, {size}"), room), ink.dim),
    ])
}

/// The one row a skill leaves in the transcript: `Loaded 1 skill: fix`.
///
/// It is drawn the way a finished thought is, a dim row that says what happened and
/// not what it was made of, because a skill is working the reader asked for and the
/// model reads rather than something they have to.
fn skill_row(said: &str, name: &str, width: usize, ink: Ink) -> Line<'static> {
    let row = format!("{said} 1 skill: {name}");
    heading(
        &crate::list::fit(&row, width.saturating_sub(MARK).max(1)),
        None,
        width,
        ink,
    )
}

/// The frames the running mark steps through: a wedge turning a quarter at a
/// time, so what a running command shows is one object rotating rather than four
/// pictures. Beside `running` it says which state the block is in; the word says
/// what it is.
const SPINNER: [char; 4] = ['◜', '◝', '◞', '◟'];

/// Whether `row` is the row a turn's mark is on: the one whose second cell is a
/// wedge or the dot it settles into. The mark's cell is the same for every turn, so
/// finding it by what it holds is the same answer as finding it by where it is,
/// and it stays right when a row is added above it.
fn turning(row: &Line<'_>) -> bool {
    row.spans
        .get(1)
        .and_then(|span| {
            span.content
                .chars()
                .next()
                .filter(|_| span.content.chars().count() == 1)
        })
        .is_some_and(|mark| SPINNER.contains(&mark) || mark == FINISHED)
}

/// The spinner's frame for a phase counter.
///
/// The counter is the surface's, not the view's: a tick every other frame is
/// what makes one turn of the wedge take half a second.
pub(crate) fn spinner(phase: u8) -> char {
    SPINNER[usize::from(phase) % SPINNER.len()]
}

/// What a command shows: what the agent said it was doing, what it ran, and
/// whatever came back — the last two at the level the surface was asked for.
///
/// A command is drawn as three rows of evidence rather than one line of chrome.
/// The `$` row is the description at prose weight, because it is what a reader
/// scans; the `↳` row is the command at metadata weight, because it is what they
/// check when the description is not enough; the output sits under it, quieter
/// still. The outcome is on the description's row, against the right edge, so the
/// eye can run down one column of marks instead of reading every block.
///
/// The two marks sit in the transcript's mark column, and every row of the block
/// starts its words in the body's — the same insets the turn and the reply use, so
/// the block belongs to the turn above it rather than to the margin.
#[allow(clippy::too_many_arguments)]
fn tool_lines(
    out: &mut Vec<Line<'static>>,
    tool: &Tool,
    width: usize,
    ink: Ink,
    commands: CommandLevel,
    live: usize,
    hide_timers: bool,
) {
    let (mark, word) = outcome(tool, ink, hide_timers);
    let status_width = mark.width() + cells(&word);
    let description_style = if tool.description_placeholder {
        ink.dim.add_modifier(Modifier::ITALIC)
    } else {
        ink.prose
    };
    // The description wraps with the `$` on its first row only: the mark names
    // the block, and every row after it is the same sentence continuing.
    let mut rows = wrap(&tool.description, width.saturating_sub(MARK).max(1)).into_iter();
    let first = rows.next().unwrap_or_default();
    let rest: Vec<String> = rows.collect();
    // The status shares the row only when the description is one row and the two
    // fit side by side. A clipped exit code is a different fact than the whole
    // one, so it moves to a row of its own rather than losing its last digit.
    let beside = rest.is_empty() && MARK + cells(&first) + 2 + status_width <= width;
    let mut line = lead(CALL, ink.accent);
    line.push(Span::styled(first.clone(), description_style));
    if beside {
        line.push(Span::raw(
            " ".repeat(
                width
                    .saturating_sub(MARK + cells(&first) + status_width)
                    .max(2),
            ),
        ));
        line.push(mark.clone());
        if !word.is_empty() {
            line.push(Span::styled(word.clone(), ink.dim));
        }
    }
    out.push(Line::from(line));
    for row in rest {
        out.push(Line::from(vec![
            Span::raw(" ".repeat(MARK)),
            Span::styled(row, description_style),
        ]));
    }
    if !beside {
        // The outcome is against the right edge, one row of its own.
        if status_width <= width {
            let mut line = vec![Span::raw(" ".repeat(width - status_width))];
            line.push(mark);
            if !word.is_empty() {
                line.push(Span::styled(word, ink.dim));
            }
            out.push(Line::from(line));
        } else {
            // A summary wider than the row is not optional detail: its tail is the
            // exit code or the path where the rest of the output went, so it wraps
            // under the mark instead of the terminal cutting it off.
            let room = width.saturating_sub(MARK).max(1);
            let mut rows = wrap(word.trim_start(), room).into_iter();
            let mut first = vec![Span::raw(" ".repeat(MARK - 2)), mark, Span::raw(" ")];
            first.push(Span::styled(rows.next().unwrap_or_default(), ink.dim));
            out.push(Line::from(first));
            for row in rows {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(MARK)),
                    Span::styled(row, ink.dim),
                ]));
            }
        }
    }
    // A command is drawn as it ran. Wrapping it would move a flag onto a row of
    // its own and read as a different command, so it takes one row and the
    // terminal cuts the end off.
    let shows_command = tool.shows_command(commands);
    let finished = matches!(
        tool.state,
        ToolState::Ok | ToolState::Failed | ToolState::Stopped
    );
    if shows_command {
        let lines: Vec<&str> = tool.command.lines().collect();
        let room = width.saturating_sub(MARK);
        if tool.expanded {
            for (at, line) in lines.iter().enumerate() {
                let mut spans = if at == 0 {
                    lead(COMMAND, ink.dim)
                } else {
                    vec![Span::raw(" ".repeat(MARK))]
                };
                spans.push(Span::styled((*line).to_owned(), ink.dim));
                out.push(Line::from(spans));
            }
        } else if finished {
            // A finished command is one clipped row. The rest is one key away,
            // and a transcript made of every argument the model ever typed stops
            // being a transcript a person can read.
            if let Some(line) = lines.first() {
                let body: Vec<(char, Style)> = line.chars().map(|ch| (ch, ink.dim)).collect();
                let mut spans = lead(COMMAND, ink.dim);
                spans.extend(with_more(&body, room, lines.len().saturating_sub(1), ink));
                out.push(Line::from(spans));
            }
        } else {
            // A command still being written or run keeps its newest rows, with
            // the oldest ones folded into one omission row inside the live cap.
            let hidden = lines.len() > live;
            let keep = if hidden {
                live.saturating_sub(1)
            } else {
                lines.len()
            };
            let skip = lines.len().saturating_sub(keep);
            if hidden {
                out.push(Line::from(vec![
                    Span::raw(" ".repeat(MARK)),
                    Span::styled("…", ink.dim),
                ]));
            }
            for (at, line) in lines.iter().enumerate().skip(skip) {
                let mut spans = if skip == 0 && at == 0 {
                    lead(COMMAND, ink.dim)
                } else {
                    vec![Span::raw(" ".repeat(MARK))]
                };
                spans.push(Span::styled(clip(line, room).to_owned(), ink.dim));
                out.push(Line::from(spans));
            }
        }
    }
    // Output is what a reader opts into, except when there is something to
    // answer for: a failure's output is the failure.
    let shows_output = tool.shows_output(commands);
    if !shows_output {
        return;
    }
    // Two cells under the command's words rather than under its mark, because it
    // is the command's output rather than the command.
    let indent = if shows_command { MARK + 2 } else { MARK };
    let room = width.saturating_sub(indent);
    // A failed command's output takes the alert tone at dim weight, so the row
    // that says something went wrong is red even when the command said nothing.
    let output_ink = if tool.state == ToolState::Failed && !ink.plain {
        ink.alert.add_modifier(Modifier::DIM)
    } else {
        ink.dim
    };
    // An expanded command is meant to be read in full: the transcript's own
    // viewport is what keeps it on screen, so nothing is dropped here.
    let mut painter = ansi::Painter::new(output_ink, ink.plain).on_page(ink.page);
    if tool.expanded {
        let lines: Vec<&str> = tool.output.lines().collect();
        for line in lines {
            let cells = painter.paint(line);
            for row in wrap_styled(&cells, room) {
                let mut spans = vec![Span::raw(" ".repeat(indent))];
                spans.extend(runs(&row));
                out.push(Line::from(spans));
            }
        }
        return;
    }
    if finished {
        let lines: Vec<&str> = tool.output.lines().collect();
        let total = tool
            .output_lines
            .map(|n| n as usize)
            .unwrap_or_else(|| lines.len());
        if total == 0 && tool.output_head.is_empty() {
            return;
        }
        let head = if tool.output_lines.is_some() {
            tool.output_head.as_str()
        } else {
            lines.first().copied().unwrap_or("")
        };
        let painted = painter.paint(head);
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        spans.extend(with_more(&painted, room, total.saturating_sub(1), ink));
        out.push(Line::from(spans));
        return;
    }
    // While output streams, only its newest rows are shown; the rest is still in
    // the capture and comes back on `Ctrl+O`.
    let lines: Vec<&str> = tool.output.lines().collect();
    if lines.is_empty() {
        return;
    }
    let hidden = lines.len() > live || (!tool.output_whole && tool.output_bytes.is_some());
    let keep = if hidden {
        live.saturating_sub(1)
    } else {
        lines.len()
    };
    let skip = lines.len().saturating_sub(keep);
    if hidden {
        out.push(Line::from(Span::styled(
            format!("{}…", " ".repeat(indent)),
            ink.dim,
        )));
    }
    for (at, line) in lines.iter().enumerate() {
        let cells = painter.paint(line);
        if at < skip {
            continue;
        }
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        spans.extend(runs(&clamp_styled(&cells, room)));
        out.push(Line::from(spans));
    }
}

/// How many rows a command block has arrived in, including the ones a clipped
/// row or capped output is not showing.
///
/// The description is always drawn. The command and output are counted at their
/// full logical height when they are shown at all: a finished command's tail, a
/// run still writing its command, and output that replaced its oldest row with a
/// new one all arrive without making the block taller on screen.
fn tool_arrived(tool: &Tool, width: usize, commands: CommandLevel) -> usize {
    let room = width.saturating_sub(MARK).max(1);
    let mut rows = wrap(&tool.description, room).len();
    // The outcome is beside the description when it fits and on a row of its own
    // when it does not; one row either way is enough to keep the count moving.
    rows += 1;
    if tool.shows_command(commands) && !tool.command.is_empty() {
        rows += tool.command.lines().count().max(1);
    }
    if tool.shows_output(commands) {
        let lines = tool.output.lines().count();
        let logical = tool
            .output_lines
            .map(|lines| lines as usize)
            .unwrap_or_else(|| (tool.output_newlines as usize).max(lines));
        rows += logical;
    }
    rows
}

/// A clipped first row with a dim trailing count of the logical lines below it,
/// against the row's right edge.
///
/// The count is reserved before clipping the text, so the one thing the row has
/// to say about output it does not show is never the thing the terminal cuts off.
fn with_more(input: &[(char, Style)], room: usize, more: usize, ink: Ink) -> Vec<Span<'static>> {
    if more == 0 {
        return runs(&clamp_styled(input, room));
    }
    let suffix = format!("(+ {more} lines)");
    let width = cells(&suffix);
    if room >= width {
        let content = room.saturating_sub(width + 1);
        let mut spans = Vec::new();
        let mut used = 0;
        if content > 0 && !input.is_empty() {
            let clipped = runs(&clamp_styled(input, content));
            used = clipped.iter().map(|span| cells(&span.content)).sum();
            spans.extend(clipped);
        }
        let padding = if used > 0 {
            room.saturating_sub(used + width)
        } else {
            room.saturating_sub(width)
        };
        if padding > 0 {
            spans.push(Span::raw(" ".repeat(padding)));
        }
        spans.push(Span::styled(suffix, ink.dim));
        spans
    } else {
        vec![Span::styled(clip(&suffix, room).to_owned(), ink.dim)]
    }
}

/// What the right edge of a command's row says about it.
///
/// A settled command is a mark and what it cost; a failure is a red mark and the
/// code it failed with; a running one is the spinner and the word for it. The
/// word is metadata and stays dim — the mark is the signal, and it is the only
/// thing on the row that is coloured.
fn outcome(tool: &Tool, ink: Ink, hide_timers: bool) -> (Span<'static>, String) {
    let (mark, style) = match tool.state {
        // A call being written and a call that is out are both the model at work,
        // and the row is the reader's answer to a silence either way. It turns: a
        // mark that stood still through the longest silence in a turn said nothing
        // was happening in it. It is one call reporting on itself rather than the
        // turn's mark, so it is a wedge of its own.
        ToolState::Composing | ToolState::Running => (spinner(tool.phase).to_string(), ink.accent),
        // The same green the turn's `◆` takes, because a call that worked and the
        // turn that asked for it are the same kind of news. The two marks stay
        // different shapes so the green is never asked to say which is which.
        ToolState::Ok => ("✓".to_owned(), ink.mark),
        ToolState::Failed => ("✗".to_owned(), ink.alert),
        ToolState::Stopped => ("■".to_owned(), ink.warn),
    };
    let word = match tool.state {
        // How long it has been running, against the right edge: the number moves
        // while the call does, and settles into what the call cost when it stops.
        // It is the same clock a settled call shows, so a command's row reads one
        // number before and after it ends.
        ToolState::Running if hide_timers => String::new(),
        ToolState::Running => tool
            .duration_ms
            .map(|run| format!(" {}", elapsed(run)))
            .unwrap_or_default(),
        // The row is the call as the model is writing it, and the model is not
        // running it yet. A word for that would be the readout's `Executing` said
        // twice in the same frame.
        ToolState::Composing => String::new(),
        _ => {
            let summary = if hide_timers {
                tool.summary_without_duration()
            } else {
                tool.summary()
            };
            if summary.is_empty() {
                String::new()
            } else {
                format!(" {summary}")
            }
        }
    };
    (Span::styled(mark, style), word)
}

/// The prompt as it is drawn, one entry per screen row.
pub(crate) fn prompt_lines(prompt: &str, width: usize) -> Vec<String> {
    prompt
        .split('\n')
        .flat_map(|line| wrap(line, width))
        .collect()
}

/// The byte offset in `prompt` at which each row of [`prompt_lines`] starts.
fn prompt_offsets(prompt: &str, width: usize) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut line_at = 0usize;
    for line in prompt.split('\n') {
        let mut at = line_at;
        for row in wrap(line, width) {
            offsets.push(at);
            at += row.len();
        }
        line_at += line.len() + 1;
    }
    offsets
}

/// The style a mark gives the byte at `at`, if one covers it.
fn mark_style(at: usize, marks: &[(Range<usize>, Role)], palette: &Palette) -> Option<Style> {
    marks
        .iter()
        .find(|(range, _)| range.contains(&at))
        .map(|(_, role)| palette.style(*role))
}

/// `text`, a stretch of the prompt starting at byte `at`, as spans with each mark
/// drawn in the role it carries. Where marks overlap, the first one listed wins.
fn marked_ranges(
    text: &str,
    at: usize,
    marks: &[(Range<usize>, Role)],
    palette: &Palette,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_style: Option<Style> = None;
    for (index, ch) in text.char_indices() {
        let style = mark_style(at + index, marks, palette);
        if !run.is_empty() && style != run_style {
            spans.push(match run_style {
                Some(style) => Span::styled(std::mem::take(&mut run), style),
                None => Span::raw(std::mem::take(&mut run)),
            });
        }
        run_style = style;
        run.push(ch);
    }
    if !run.is_empty() {
        spans.push(match run_style {
            Some(style) => Span::styled(run, style),
            None => Span::raw(run),
        });
    }
    spans
}

/// `text`, a stretch of the prompt starting at byte `at`, as spans with the
/// placeholders in `held` drawn in `held_style`.
fn marked(text: &str, at: usize, held: &[Range<usize>], held_style: Style) -> Vec<Span<'static>> {
    let end = at + text.len();
    let mut spans = Vec::new();
    let mut done = 0usize;
    for range in held {
        let from = range.start.clamp(at, end) - at;
        let to = range.end.clamp(at, end) - at;
        if from >= to {
            continue;
        }
        if from > done {
            spans.push(Span::raw(text[done..from].to_owned()));
        }
        spans.push(Span::styled(text[from..to].to_owned(), held_style));
        done = to;
    }
    if done < text.len() || spans.is_empty() {
        spans.push(Span::raw(text[done..].to_owned()));
    }
    spans
}

/// `line` as the display rows it takes at `width`, cut only where a character
/// would not fit.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for ch in line.chars() {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width && used > 0 {
            rows.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(ch);
        used += wide;
    }
    rows.push(current);
    rows
}

/// `cells` as rows of at most `width` cells each, keeping what each character is
/// drawn in.
fn wrap_styled(cells: &[(char, Style)], width: usize) -> Vec<Vec<(char, Style)>> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut current: Vec<(char, Style)> = Vec::new();
    let mut used = 0usize;
    for &(ch, style) in cells {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width && used > 0 {
            rows.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push((ch, style));
        used += wide;
    }
    rows.push(current);
    rows
}

/// `cells` as one row of at most `width` cells, cut with `…` in the style of the
/// text it stands in for.
fn clamp_styled(cells: &[(char, Style)], width: usize) -> Vec<(char, Style)> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for &(ch, style) in cells {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width {
            out.push(('…', style));
            break;
        }
        out.push((ch, style));
        used += wide;
    }
    out
}

/// One span per run of characters drawn alike, so a row's colour costs one span
/// rather than one per character.
fn runs(cells: &[(char, Style)]) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut style: Option<Style> = None;
    for &(ch, at) in cells {
        if let Some(style) = style
            && style != at
        {
            spans.push(Span::styled(std::mem::take(&mut text), style));
        }
        style = Some(at);
        text.push(ch);
    }
    if let Some(style) = style {
        spans.push(Span::styled(text, style));
    }
    spans
}

/// Which row and column the cursor is drawn at, in screen cells.
fn prompt_cursor(prompt: &str, cursor: usize, width: usize) -> (usize, usize) {
    let at = cursor.min(prompt.len());
    let before = &prompt[..at];
    let mut row = 0usize;
    let mut column = 0usize;
    for ch in before.chars() {
        if ch == '\n' {
            row += 1;
            column = 0;
            continue;
        }
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if column + wide > width && column > 0 {
            row += 1;
            column = 0;
        }
        column += wide;
    }
    // The caret sits where the next character is drawn, so a character that does
    // not fit on this row moves the caret to the row it starts. Leaving it at the
    // row's end would point at the character after it, and drawing it there would
    // put it past the row's last cell.
    if let Some(ch) = prompt[at..].chars().next()
        && ch != '\n'
    {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if column + wide > width && column > 0 {
            row += 1;
            column = 0;
        }
    }
    (row, column)
}

/// How many cells a line occupies, which is what the terminal measures: a
/// character wider than one cell takes more of the row than it is long.
fn cells(line: &str) -> usize {
    line.chars()
        .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum()
}

/// How many rows the prompt needs, capped at what the layout gives it.
fn prompt_rows(prompt: &str, width: usize, worded: bool, most: usize) -> usize {
    let room = field_room(width, worded);
    let lines = prompt_lines(prompt, room).len();
    lines.clamp(1, most.max(1))
}

/// The cells a line of the field has to itself: inside the edges, and short of the
/// control that shares the last row.
///
/// The layout asks this for the field's height and the field asks it for its
/// wrap, so a draft that wraps onto a second row is drawn on a second row: counting
/// the edges and not the control put the last word of a long line under the arrow,
/// or off the row it was laid out for.
fn field_room(width: usize, worded: bool) -> usize {
    let inner = width.saturating_sub(FIELD_INSET * 2).max(1);
    inner.saturating_sub(field_tail(worded)).max(1)
}

/// The cells the send control takes at the end of the field's last row: the arrow
/// and its space, and a six-cell word before them while one is shown.
fn field_tail(worded: bool) -> usize {
    match worded {
        true => 8,
        false => 2,
    }
}

/// `text` as one row of at most `width` cells.
///
/// Whitespace folds to a space, because a tab in a preview would move the row's
/// columns, and a reply's own line breaks have no meaning in the middle of a chrome
/// row.
fn one_line(text: &str, width: usize) -> String {
    let flat: String = text
        .chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .collect();
    clamp(flat.trim(), width)
}

/// The longest prefix of `line` that fits in `width` cells, and whether it had to
/// stop short of the whole line.
fn prompt_clamp(line: &str, width: usize) -> (&str, bool) {
    let mut used = 0usize;
    for (at, ch) in line.char_indices() {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width {
            return (&line[..at], true);
        }
        used += wide;
    }
    (line, false)
}

fn clamp(line: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in line.chars() {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width {
            out.push('…');
            break;
        }
        out.push(ch);
        used += wide;
    }
    out
}

/// The summary a block shows beside its mark.
impl Tool {
    /// What a command failed with, without the time it took: used while a
    /// question is up and the duration clocks are withheld.
    fn summary_without_duration(&self) -> String {
        match self.exit {
            Some(exit) if exit != 0 => format!("(exit {exit})"),
            _ => String::new(),
        }
    }

    pub(crate) fn summary(&self) -> String {
        let mut parts = Vec::new();
        // `✓` already says the command succeeded, so the only exit code worth a
        // cell is the one that failed. What came back is on the block itself when
        // the level or the outcome asks for it, so its length is not repeated.
        if let Some(exit) = self.exit
            && exit != 0
        {
            // Parenthesised so the summary reads as one aside rather than as a
            // second field: `✗ (exit 101) 1.2s`, not `✗ exit 101 1.2s`.
            parts.push(format!("(exit {exit})"));
        }
        if let Some(duration) = self.duration_ms {
            parts.push(elapsed(duration));
        }
        // Where the rest of the output went is the model's business, not the
        // reader's: the block says how long the command took and that some of its
        // output is not shown, and the path to the file is a session-shaped token
        // the transcript paid half a row for.
        parts.join(" ")
    }
}

#[cfg(test)]
mod journey;
#[cfg(test)]
mod tests;
