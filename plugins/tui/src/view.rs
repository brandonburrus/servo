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
    App, Attachment, AttachmentKind, Block, NoteKind, Question, Status, Summary, Tool, ToolState,
    Unit, carried_thought, group_normal_start, group_summary_stats, plain, unit_expandable, units,
};
use crate::aside::Aside;
use crate::keymap::{KeyAction, Keymap};
use crate::list;
use crate::menu::{Candidate, Kind, Menu};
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

use crate::markdown;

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
    let skills: Vec<&str> = candidates
        .iter()
        .filter(|candidate| candidate.kind == Kind::Skill)
        .flat_map(|candidate| {
            std::iter::once(candidate.name.as_str())
                .chain(candidate.aliases.iter().map(String::as_str))
        })
        .collect();
    if skills.is_empty() {
        return Vec::new();
    }
    let text = draft.text.as_str();
    let mut marks = Vec::new();
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let begins = at == 0
            || text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if ch != '/' || !begins {
            at += ch.len_utf8();
            continue;
        }
        let word = text[at + 1..]
            .split(char::is_whitespace)
            .next()
            .unwrap_or_default();
        let end = at + 1 + word.len();
        let typed = draft.typed_at(at)
            && !draft
                .pasted
                .iter()
                .any(|range| range.start < end && at < range.end);
        if typed && !word.is_empty() && skills.iter().any(|name| name.eq_ignore_ascii_case(word)) {
            marks.push((at..end, Role::Accent));
        }
        at = end.max(at + 1);
    }
    marks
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
    blocks: Vec<Vec<Line<'static>>>,
    expandable: Vec<bool>,
    /// The block index each drawn unit starts at, so `Ctrl+O` opens the unit the
    /// reader is looking at even after the live transcript has moved on.
    starts: Vec<usize>,
    /// The rows the transcript had arrived in when it was frozen.
    arrived: usize,
}

impl Snapshot {
    fn new(
        blocks: &[Vec<Line<'static>>],
        layout: &[Unit],
        opens: &[bool],
        width: usize,
        arrived: usize,
    ) -> Self {
        Self {
            width,
            blocks: blocks.to_vec(),
            expandable: opens.to_vec(),
            starts: layout.iter().map(|unit| unit.start()).collect(),
            arrived,
        }
    }

    fn total(&self) -> usize {
        self.blocks.iter().map(Vec::len).sum::<usize>() + 1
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
    let (live_blocks, live_arrived) = rendered.frame(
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
    let live_total: usize = live_blocks.iter().map(Vec::len).sum::<usize>() + 1;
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
            let top = view.scroll.min(bottom);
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
            let top = view.scroll.min(live_bottom);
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
    let mut at = 0;
    let mut running = None;
    let mut command = None;
    // A frozen snapshot is the transcript as the reader left it: the live turn's
    // mark turning inside those old rows would be the one thing moving while the
    // rest of the view holds still.
    let animates = kept.is_none();
    for (index, block) in blocks.iter().enumerate() {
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
    blocks: Vec<Vec<Line<'static>>>,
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
    /// How many rows each folded group member has arrived in, parallel to the
    /// transcript's blocks.
    ///
    /// Folded members draw no rows, but their arrival count still keeps the
    /// unseen marker honest. Caching it keeps a live update in the trailing group
    /// from re-rendering the settled history hidden above it.
    folded: Vec<Option<usize>>,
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
    ) -> &[Vec<Line<'static>>] {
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
    ) -> (&[Vec<Line<'static>>], usize) {
        let reset = self.width != width
            || self.ink != Some(ink)
            || self.commands != commands
            || self.live != live
            || self.expanded != expanded
            || self.transcript != transcript
            || self.hide_timers != hide_timers;
        let mut from = 0;
        if reset {
            self.blocks.clear();
            self.arrived.clear();
            self.summaries.clear();
            self.streams.clear();
            self.folded.clear();
            self.layout.clear();
            self.width = width;
            self.ink = Some(ink);
            self.commands = commands;
            self.live = live;
            self.expanded = expanded;
            self.transcript = transcript;
            self.hide_timers = hide_timers;
        } else {
            // A grouped layout that gained, lost, or moved a member invalidates
            // from the first unit that differs. A layout whose units are all in
            // place still changes the tail when the turn starts or stops, and the
            // opened group when `Ctrl+O` opens or closes it.
            from = first_layout_diff(&self.layout, layout);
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
        self.expanded_group = expanded_group;
        self.busy = busy;
        self.turn_start = turn_start;
        from = from.min(self.blocks.len()).min(layout.len());
        // A transcript that lost a unit cannot be kept: every row after the one
        // that went moved.
        self.blocks.truncate(from);
        self.arrived.truncate(from);
        self.summaries.truncate(from);
        if self.streams.len() < blocks.len() {
            self.streams
                .resize_with(blocks.len(), ThoughtStream::default);
        } else {
            self.streams.truncate(blocks.len());
        }
        if self.folded.len() < blocks.len() {
            self.folded.resize(blocks.len(), None);
        } else {
            self.folded.truncate(blocks.len());
        }
        self.layout = layout.to_vec();
        let last_shown =
            |unit: Unit, cache: &[Vec<Line<'static>>], index: usize| -> Option<&Block> {
                match unit {
                    Unit::Block(at) => {
                        (!cache.get(index).is_some_and(Vec::is_empty)).then(|| &blocks[at])
                    }
                    Unit::Group { start, end } => {
                        let normal = group_normal_start(blocks, busy, turn_start, unit);
                        let expanded = expanded_group == Some(start);
                        let shows_member = expanded || normal < end;
                        (shows_member && !cache.get(index).is_some_and(Vec::is_empty))
                            .then(|| &blocks[end - 1])
                    }
                }
            };
        let mut previous = (0..from)
            .rev()
            .find(|&index| !self.blocks[index].is_empty())
            .and_then(|index| last_shown(layout[index], &self.blocks, index));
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
                previous = last_shown(unit, std::slice::from_ref(&lines), 0);
            }
            self.blocks.push(lines);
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
            let mut headings = rows.iter_mut().filter(|row| {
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
        let total = self.arrived.iter().sum::<usize>() + 1;
        (&self.blocks, total)
    }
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
    let count = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {many}")),
    };
    let mut parts: Vec<String> = Vec::new();
    let thought = summary.thought.map(|wait| match hide_timers {
        true => "Thought".to_owned(),
        false => format!("Thought for {}", elapsed(wait.as_millis() as u64)),
    });
    let has_thought = thought.is_some();
    parts.extend(thought);
    parts.extend(count(summary.commands, "command", "commands").map(|said| format!("ran {said}")));
    parts.extend(
        count(summary.background_jobs, "background job", "background jobs")
            .map(|said| format!("started {said}")),
    );
    parts.extend(
        count(summary.questions, "question", "questions").map(|said| format!("asked {said}")),
    );
    parts.extend(count(summary.skills, "skill", "skills").map(|said| format!("loaded {said}")));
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

/// How long a wedge holds before it turns. Two ticks is long enough that the eye
/// reads the turn as motion and short enough that a paused surface still looks
/// awake.
pub(crate) const WEDGE: u64 = 2;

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

/// The lines of the startup question, wrapped to the box's inside width.
fn startup_content(view: &View<'_>, width: usize, rows: usize) -> (Vec<(String, Role)>, usize) {
    let Some(question) = view.startup else {
        return (Vec::new(), 0);
    };
    let inner = width.saturating_sub(FIELD_INSET + 1).max(1);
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
    (lines, visible)
}

/// How many rows the startup box needs, within what the layout lends it.
fn startup_rows(view: &View<'_>, width: usize, most: usize) -> usize {
    startup_content(view, width, most.max(1))
        .0
        .len()
        .min(most.max(1))
        .max(1)
}

/// Draw the startup question in the prompt slot, with no prompt or send arrow:
/// the question replaces the field until it is answered.
fn draw_startup(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize) {
    let width = area.width as usize;
    let border = view.palette.style(Role::Dim);
    let (content, visible) = startup_content(view, width, rows);
    // Said back to the box, which takes only the choices that can be read.
    if let Some(shown) = view.shown {
        shown.set(visible);
    }
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(rows + 2);
    drawn.push(field_edge('╭', '╮', width, border));
    for index in 0..rows {
        let (text, role) = content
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
            thinking: active,
            reasoning_tokens,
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
            let mut body = markdown::render_with_margin(
                text,
                width.saturating_sub(MARK).max(1),
                ink.chrome,
                MARK,
            )
            .into_iter();
            match body.next() {
                Some(line) => out.push(marked_row(mark, style, line)),
                // Words that rendered to nothing still came from the model, so the
                // mark is on the row they landed on.
                None => out.push(marked_row(mark, style, Line::default())),
            }
            for line in body {
                let mut spans = vec![Span::raw(" ".repeat(MARK))];
                spans.extend(line.spans);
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
            for line in markdown::render_with_margin(
                text,
                width.saturating_sub(MARK).max(1),
                ink.chrome,
                MARK,
            ) {
                let mut spans = vec![Span::raw(" ".repeat(MARK))];
                spans.extend(line.spans);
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
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use servo_agent_sdk::{CallId, Usage};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::style::Color;
    use servo_agent_sdk::PromptAdornmentSpan;
    use servo_agent_sdk::{Page, PageRow, PickItem};

    use super::*;
    use crate::keymap::ALT;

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
        }
    }

    /// The foreground a role is drawn in.
    fn hue(role: Role) -> Color {
        palette().style(role).fg.unwrap_or(Color::Reset)
    }

    fn palette() -> &'static Palette {
        static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false))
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

    fn view<'a>(blocks: &'a [Block], status: &'a Status) -> View<'a> {
        queued_view(blocks, status, &[])
    }

    fn queued_view<'a>(blocks: &'a [Block], status: &'a Status, queued: &'a [String]) -> View<'a> {
        View {
            blocks,
            prompt: "run the tests",
            cursor: "run the tests".len(),
            marks: Vec::new(),
            shell: false,
            model: "claude-sonnet-5",
            effort: None,
            cwd: "~/src/servo",
            branch: Some("agents/tui-visual-design"),
            usage: Some(Usage {
                input_tokens: 1_240,
                output_tokens: 340,
                cached_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
            }),
            status,
            plugin_status: None,
            scroll: 0,
            window: 0,
            follow: true,
            frozen: None,
            frozen_high: 0,
            unseen: 0,
            expanded_reply: None,
            expanded_group: None,
            transcript: TranscriptVerbosity::Full,
            turn_start: 0,
            preview: None,
            queued,
            steering: Vec::new(),
            submit_while_running: SubmitWhileRunning::default(),
            enhanced_keys: true,
            alternate_held: false,
            keys: Keymap::standard(),
            keybinds: None,
            turn_ms: None,
            adornments: crate::adornments::builtin_slice(),
            background_jobs: 0,
            force_stop: false,
            commands: CommandLevel::Command,
            menu: None,
            picker: None,
            aside: None,
            page: None,
            startup: None,
            question: None,
            hide_timers: false,
            approving: false,
            shown: None,
            startup_pick: 0,
            ticks: 0,
            adornment_ticks: 0,
            palette: palette(),
            cache: None,
            dirty: 0,
        }
    }

    /// The level the transcript is drawn at unless a test says otherwise.
    fn level() -> CommandLevel {
        CommandLevel::Command
    }

    fn finished(output: &str) -> Tool {
        Tool {
            call_id: CallId::new("call_1"),
            description: "run the tests".to_owned(),
            description_placeholder: false,
            command: "cargo test".to_owned(),
            output: output.to_owned(),
            state: ToolState::Ok,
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
        let blocks = vec![Block::Note {
            kind: NoteKind::Warning,
            text: note.clone(),
        }];
        let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 16);
        let shown: String = drawn.chars().filter(|c| c.is_alphanumeric()).collect();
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
            reasoning_tokens: None,
        };
        let mut rendered = Rendered::default();
        let first: Vec<String> = rendered
            .lines(&[thinking(1_000)], 60, 0, ink(), level(), 20, None)
            .iter()
            .flatten()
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
            .flatten()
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
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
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
            kind: NoteKind::Remark,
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
            reasoning_tokens: None,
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
            kind: NoteKind::Remark,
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
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        };
        let mut chosen = 0;
        for scroll in 0..40 {
            let mut view = view(&blocks, &Status::Idle);
            view.scroll = scroll;
            view.follow = false;
            terminal
                .draw(|frame| settled = draw(frame, &view))
                .expect("the frame renders");
            let Some(index) = settled.command else {
                continue;
            };
            chosen += 1;
            let seen = drawn_at(&view, 40, 12);
            assert!(
                seen.contains(&format!("command {index}"))
                    || seen.contains(&format!("output {index}")),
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
                reasoning_tokens: None,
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
                reasoning_tokens: None,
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
            dock_rows::<String>(&[], &queued),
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
            steering: steering.iter().map(String::as_str).collect(),
            ..queued_view(&blocks, &status, &queued)
        };
        insta::assert_snapshot!(drawn_at(&view, 80, 24));
        assert_eq!(
            dock_rows(&steering, &queued),
            4,
            "two headings and a line under each"
        );
    }

    /// Each section is the dock's own: it shows two lines and counts the rest, so a
    /// long queue does not push the lines about to be read out of sight.
    #[test]
    fn each_section_of_the_dock_counts_its_own_overflow() {
        let lines = |count: usize| -> Vec<String> { (0..count).map(|n| n.to_string()).collect() };
        assert_eq!(dock_rows::<String>(&[], &[]), 0, "nothing waiting, no rows");
        assert_eq!(dock_rows(&lines(1), &[]), 2, "a heading and one line");
        assert_eq!(
            dock_rows::<String>(&[], &lines(1)),
            2,
            "the queue alone is as it was"
        );
        assert_eq!(
            dock_rows(&lines(3), &[]),
            4,
            "a heading, two lines and the count"
        );
        assert_eq!(dock_rows(&lines(3), &lines(5)), 8);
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
            steering: steering.iter().map(String::as_str).collect(),
            ..queued_view(&blocks, &status, &queued)
        };
        let frame = probe_at(&view, 64, 16);
        let heading = |text: &str| {
            (0..16)
                .find(|&y| frame.row(y).starts_with(text))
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
        let files = crate::files::Index::new(
            [
                ("README.md", false),
                ("src", true),
                ("src/main.rs", false),
                ("src/menu.rs", false),
            ]
            .map(|(path, dir)| (path.to_owned(), dir)),
        );
        let mut open = view(&[], &Status::Idle);
        open.prompt = "look at @src/m";
        open.cursor = open.prompt.len();
        let menu = Menu::of(&[], &files, open.prompt, open.cursor).expect("a mention is open");
        open.menu = Some(menu);
        let drawn = drawn_at(&open, 80, 16);
        assert!(drawn.contains("╭─ Files ─"), "{drawn}");
        assert!(drawn.contains("@src/main.rs"), "{drawn}");
        insta::assert_snapshot!(drawn);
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
        let menu = Menu::of(&candidates, &crate::files::Index::default(), open.prompt, 1)
            .expect("a command is being named");
        let height = menu.height();
        open.menu = Some(menu);
        let drawn = drawn_at(&open, 80, 16);
        insta::assert_snapshot!(drawn);
        let lines: Vec<&str> = drawn.lines().collect();
        let top = lines
            .iter()
            .position(|line| line.starts_with("╭"))
            .expect("the list's top edge");
        assert!(lines[top + 1].starts_with('│'), "the first row");
        assert!(
            lines[top + 1 + height].starts_with("├"),
            "the field's top edge is the seam, not a second rounded corner"
        );
        assert!(
            lines[top + 1 + height] == format!("├{}┤", "─".repeat(78)),
            "the seam is the box's edge, drawn as the boundary it became and without the \
             name the list's own top edge carries"
        );
        assert!(
            lines[top].starts_with("╭─ Commands and skills ─"),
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
        assert!(
            row.contains("claude-sonnet-5"),
            "the model survives: {row:?}"
        );
        assert!(
            row.contains("Ctrl+O Expand"),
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
        shown.effort = Some("high");
        let drawn = drawn_at(&shown, 80, 10);
        let row = drawn.lines().last().unwrap_or_default();
        assert!(row.contains("claude-sonnet-5"), "{row:?}");
        let after_model = row
            .split_once("claude-sonnet-5")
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
        shown.effort = Some("high");
        let drawn = drawn_at(&shown, 20, 10);
        let row = drawn.lines().last().unwrap_or_default();
        assert!(row.chars().count() <= 20, "{row:?} is past the row");
        assert!(
            row.contains("claude-sonnet-5"),
            "the model survives: {row:?}"
        );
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
        assert!(row.starts_with("~/src/servo"), "{row:?}");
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
        tool.output_path =
            Some("/tmp/servo-calls/01M9R629G4SAM434V6H5BPR7PB/output.log".to_owned());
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
            state: ToolState::Running,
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
                .map(|y| probe.row(y))
                .filter(|row| "╭│╰".contains(row.chars().next().unwrap_or(' ')))
                .collect();
            assert!(field.len() > 3, "the draft did not wrap: {field:?}");
            for row in field {
                let right = row.chars().last().unwrap_or(' ');
                assert!(
                    "╮│╯".contains(right),
                    "a row of a {width}-column field stops short: {row:?}"
                );
                assert_eq!(cells(row), width as usize, "{row:?}");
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
                kind: NoteKind::Remark,
                text: format!("row {index}"),
            })
            .collect();
        blocks.push(Block::Reply {
            reasoning: String::new(),
            text: "the last word".to_owned(),
            running: true,
            thought: None,
            thinking: false,
            reasoning_tokens: None,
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
            cells(&row[..clock]) + 4,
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
                reasoning_tokens: None,
            },
            turn("and check the retry budget"),
        ];
        let band = palette().style(Role::Band);
        let mut rendered = Rendered::default();
        let rows = rendered.lines(&blocks, 40, 0, ink(), level(), 8, None);
        let all: Vec<&Line<'_>> = rows.iter().flatten().collect();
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
            reasoning_tokens: None,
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
            let drawn: Vec<&Line<'_>> = rows.iter().flatten().collect();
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
            reasoning_tokens: None,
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
                .flatten()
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
        // The wrap breaks where the cells run out rather than at a word, so what
        // reads back is the text in order without its spaces, and every row fits.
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
        }
    }

    fn file(kind: AttachmentKind, name: Option<&str>) -> Attachment {
        Attachment {
            kind,
            name: name.map(str::to_owned),
        }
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
        // A note's three marks: ASCII, so one cell each in every character-width
        // mode, which the `·` they replaced (U+00B7, Ambiguous) was not.
        for mark in [REMARK, ASKED, FAULT] {
            assert!(mark.is_ascii(), "{mark:?} is ASCII");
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
                reasoning_tokens: None,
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
            ("dark", Color::Rgb(0x20, 0x1d, 0x26)),
            ("light", Color::Rgb(0xfd, 0xf6, 0xe3)),
            ("dark-high-contrast", Color::Rgb(0, 0, 0)),
            ("light-high-contrast", Color::Rgb(0xff, 0xff, 0xff)),
        ] {
            let palette = Palette::new(
                servo_agent_sdk::palette::Theme::builtin(name).expect("a built-in"),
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
                reasoning_tokens: None,
            },
        ];
        let status = Status::Idle;
        let theme =
            servo_agent_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in");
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
            |name: &str| servo_agent_sdk::palette::Theme::builtin(name).expect("a built-in");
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
                        ground == Color::Reset || ground == Color::Rgb(0x26, 0x22, 0x2d),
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
                reasoning_tokens: None,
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

    /// A box whose reply has landed.
    fn answered(title: &str, text: &str) -> Aside {
        let mut open = Aside::pending(title);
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
        let open = answered("btw", "Because blue light scatters the most.");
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
        let open = Aside::pending("btw: why is the sky blue?");
        let view = floating(&blocks, &status, &open);
        insta::assert_snapshot!(drawn_at(&view, 80, 24));
    }

    /// A short answer is a small box: as wide as the line it holds and the keys
    /// that close it, centred in the band rather than hung from its top.
    #[test]
    fn a_short_answer_floats_in_a_box_no_wider_than_it_needs() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw", "Because blue light scatters the most.");
        let view = floating(&blocks, &status, &open);
        insta::assert_snapshot!(drawn_at(&view, 80, 24));
    }

    /// An answer longer than the band is scrolled through, and the window it is on
    /// sits on the bottom edge. The top edge teaches the scroll keys once there is
    /// something to scroll.
    #[test]
    fn a_long_answer_shows_its_first_rows_and_where_it_is() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw: why is the sky blue?", &long_answer());
        let view = floating(&blocks, &status, &open);
        insta::assert_snapshot!(drawn_at(&view, 80, 24));
    }

    /// Scrolled to the end, the box shows the last rows of the answer and the
    /// window says so: the keys move through the rows the frame really drew.
    #[test]
    fn a_long_answer_scrolled_to_the_end_shows_its_last_rows() {
        let blocks = conversation();
        let status = Status::Idle;
        let mut open = answered("btw: why is the sky blue?", &long_answer());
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
        let mut open = Aside::pending("btw: why is the sky blue?");
        open.answer(Err(servo_agent_sdk::Error::Secret {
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
        let (x, y) = at("error:");
        assert_eq!(frame.hue(x, y), hue(Role::Alert), "the problem is ALERT");
        let (mark, _) = at("! ");
        assert_eq!(frame.hue(mark, y), hue(Role::Alert), "so is its mark");
        let (x, y) = at("hint:");
        assert_eq!(frame.hue(x, y), hue(Role::Dim), "the step is DIM");
    }

    /// At forty columns the question is what gives way, before the keys do, and the
    /// answer wraps inside the box.
    #[test]
    fn the_aside_reads_at_forty_columns() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered(
            "btw: what is the difference between a mutex and a semaphore?",
            "A mutex is held by one thread at a time; a semaphore counts how many may hold it.",
        );
        let view = floating(&blocks, &status, &open);
        insta::assert_snapshot!(drawn_at(&view, 40, 24));
    }

    /// The box is the band's, and only the band's: it is never over the status row,
    /// the field, or the title, and when the answer is taller than the band the box
    /// is the band.
    #[test]
    fn the_box_keeps_to_the_transcripts_band() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw", &long_answer());
        let view = floating(&blocks, &status, &open);
        let frame = probe_at(&view, 80, 14);
        // The title is row 0; the status row is the last; the field's three rows and
        // the blank under it and the readout above it are the surface's own.
        assert!(frame.row(0).contains("~/src/servo"), "{}", frame.row(0));
        assert!(
            frame.row(13).contains("claude-sonnet-5"),
            "{}",
            frame.row(13)
        );
        assert!(frame.row(9).starts_with('╭'), "{}", frame.row(9));
        // The box is a cell in from the edge on every side it has room to be.
        let edge = |y: usize, glyph: char| frame.row(y).trim_start().starts_with(glyph);
        let first = (0..14).find(|y| edge(*y, '╭')).expect("a box is drawn");
        assert_eq!(first, 1, "a box taller than the band fills it from its top");
        assert!(edge(7, '╰'), "and to its bottom: {}", frame.row(7));
    }

    /// The box is centred in the band: the same short answer in a tall band sits
    /// halfway down it, with the same number of rows of transcript either side.
    #[test]
    fn a_short_box_is_centred_in_the_band() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw", "Because it is lazy.");
        let view = floating(&blocks, &status, &open);
        let frame = probe_at(&view, 80, 30);
        let top = (0..30)
            .find(|y| frame.row(*y).trim_start().starts_with('╭') && frame.row(*y).contains("btw"))
            .expect("the box's top edge");
        let bottom = (top..30)
            .find(|y| frame.row(*y).trim_start().starts_with('╰'))
            .expect("the box's bottom edge");
        // The band is row 1 down to the last row above the readout, which is the
        // seventh from the bottom.
        let band = (1, 30 - 7);
        assert_eq!(
            top - band.0,
            band.1 - bottom,
            "as much band above the box as below it"
        );
    }

    /// The field's caret is not drawn while the box is up, because the keys are the
    /// box's and a caret in a field that is not taking them would say otherwise.
    #[test]
    fn the_field_shows_no_caret_while_the_box_is_up() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = Aside::pending("btw");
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
        let open = answered("btw", "Because it is lazy.");
        let during = drawn_at(&floating(&blocks, &status, &open), 80, 24);
        assert_ne!(before, during, "the box is drawn over it");
        let after = drawn_at(&queued_view(&blocks, &status, &[]), 80, 24);
        assert_eq!(before, after);
    }

    /// The box is measured again on every frame, so a resize while it is open
    /// repaints at the new width, and every edge and row is the box's one width.
    #[test]
    fn every_row_of_the_box_is_one_width_at_every_terminal_width() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw: why is the sky blue?", &long_answer());
        // An empty field is one row at every width, so the band stays where it is.
        let view = View {
            prompt: "",
            cursor: 0,
            ..floating(&blocks, &status, &open)
        };
        for width in 12..=120u16 {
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

    /// The box is the picker's language: a dim border, the question in the prose
    /// tone, the keys dim beside it, the window faint on the bottom edge, and the
    /// spinner in the accent the readout's is drawn in.
    #[test]
    fn the_box_is_drawn_in_the_pickers_tones() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw", &long_answer());
        let frame = probe_at(&floating(&blocks, &status, &open), 80, 24);
        let find = |text: &str| {
            (0..24)
                .find_map(|y| column(frame.row(y), text).map(|x| (x, y)))
                .unwrap_or_else(|| panic!("{text:?} is drawn"))
        };
        let (corner, y) = find("╭ btw");
        assert_eq!(frame.hue(corner, y), hue(Role::Dim), "the border");
        let (question, y) = find("btw");
        assert_eq!(frame.hue(question, y), hue(Role::Prose), "the question");
        let (keys, y) = find("Esc close");
        assert_eq!(frame.hue(keys, y), hue(Role::Dim), "the keys");
        let (window, y) = find("1\u{2013}15 of 19");
        assert_eq!(frame.hue(window, y), hue(Role::Faint), "the window");

        let pending = Aside::pending("btw");
        let frame = probe_at(&floating(&blocks, &status, &pending), 80, 24);
        let (spinner, y) = (0..24)
            .find_map(|y| column(frame.row(y), "◜").map(|x| (x, y)))
            .expect("the spinner is drawn");
        assert_eq!(frame.hue(spinner, y), hue(Role::Accent), "the spinner");
    }

    /// The pending box has a spinner of its own that the tick turns, so the
    /// answer is seen to be on its way whether or not a turn is running.
    #[test]
    fn the_pending_spinner_turns_with_the_boxes_own_ticks() {
        let blocks = conversation();
        let status = Status::Idle;
        let mut open = Aside::pending("btw");
        let first = drawn_at(&floating(&blocks, &status, &open), 80, 24);
        assert!(first.contains('◜'), "{first}");
        for _ in 0..WEDGE {
            open.tick();
        }
        let next = drawn_at(&floating(&blocks, &status, &open), 80, 24);
        assert!(next.contains('◝') && !next.contains('◜'), "{next}");
    }

    /// An answer with nothing in it is still a box, not a sliver: one blank row
    /// between its edges.
    #[test]
    fn an_empty_answer_is_still_a_box() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw", "");
        let frame = probe_at(&floating(&blocks, &status, &open), 80, 24);
        let top = (0..24)
            .find(|y| frame.row(*y).trim_start().starts_with('╭') && frame.row(*y).contains("btw"))
            .expect("the box's top edge");
        let below = |at: usize| frame.row(top + at).trim_start().chars().next();
        assert_eq!(below(1), Some('│'), "one row between the edges");
        assert_eq!(below(2), Some('╰'));
    }

    /// The status row teaches what the next key does, so while the box is up it
    /// teaches the box's close key and not the field's.
    #[test]
    fn the_status_row_teaches_closing_the_box() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = Aside::pending("btw");
        let drawn = drawn_at(&floating(&blocks, &status, &open), 80, 24);
        let row = drawn.lines().last().unwrap_or_default();
        assert!(row.contains("Esc Close"), "{row}");
        assert!(
            !row.contains("Newline"),
            "the field's keys step back: {row}"
        );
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
        let open = Aside::pending("btw");
        let question = StartupQuestion::new(
            "refused",
            "Run the whole command again?",
            vec!["Deny".to_owned(), "Allow once".to_owned()],
        );
        let mut view = floating(&blocks, &status, &open);
        view.startup = Some(&question);
        view.approving = true;

        let drawn = drawn_at(&view, 80, 24);
        let row = drawn.lines().last().unwrap_or_default();

        assert!(row.contains("Choose"), "{row}");
        assert!(row.ends_with("Esc Deny"), "{row}");
        assert!(!row.contains("Close"), "{row}");
    }

    /// The row names the key that closes the box from the keymap, so a key a person
    /// moved is the one it teaches, and a box nothing can close teaches none.
    #[test]
    fn the_status_row_names_the_key_that_closes_the_box() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = Aside::pending("btw");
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

    /// The box's top edge carries the keys the keymap holds: the defaults read as the
    /// snapshots do, and a key that moved is the one named.
    #[test]
    fn the_top_edge_names_the_keys_the_keymap_holds() {
        let blocks = conversation();
        let status = Status::Idle;
        let open = answered("btw", &long_answer());
        let edge = |keys: &Keymap| {
            let view = View {
                keys,
                ..floating(&blocks, &status, &open)
            };
            drawn_at(&view, 80, 24)
                .lines()
                .find(|row| row.contains("╭ btw"))
                .expect("the box's top edge")
                .to_owned()
        };
        assert!(
            edge(Keymap::standard()).contains("btw  Esc close \u{b7} \u{2191}\u{2193} scroll "),
            "{}",
            edge(Keymap::standard())
        );
        let moved = keymap_with(&[
            (KeyAction::AsideScrollUp, &["ctrl+p"]),
            (KeyAction::AsideScrollDown, &["ctrl+n"]),
            (KeyAction::AsideCancel, &[]),
            (KeyAction::AsideClose, &["q"]),
        ]);
        let row = edge(&moved);
        assert!(
            row.contains("btw  q close \u{b7} Ctrl+P/Ctrl+N scroll "),
            "{row}"
        );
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
            View::from(&app).aside.map(|open| open.title.as_str()),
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
        open.key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ));
        open.key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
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
        let blocks = vec![turn("/system-prompt")];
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
        assert!(covered[1].starts_with('╭'), "{}", covered[1]);
        assert!(covered[22].starts_with('╰'), "{}", covered[22]);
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
        for key in ["j+k Move", "Enter Open", "Esc Close"] {
            assert!(row.contains(key), "{key:?} is off the row: {row}");
        }
        assert!(
            !row.contains("Newline"),
            "the field's keys step back: {row}"
        );

        open.key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        let row = status_row(&open);
        for key in ["j+k Scroll", "PgUp/PgDn Page", "Esc Back"] {
            assert!(row.contains(key), "{key:?} is off the row: {row}");
        }

        let text = Pager::new(Page::text("System prompt", "one"), 24);
        let row = status_row(&text);
        for key in ["j+k Scroll", "Esc Close"] {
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
        app.page = Some(inspected());
        assert!(View::from(&app).page.is_some());
        app.page = None;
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
                reasoning_tokens: None,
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
                reasoning_tokens: None,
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

    /// A failure is the command line's shape, not a second vocabulary: the `!`
    /// and `Error:` say what went wrong in the alert tone, and `Hint:` says what
    /// to do about it in the dim one, so the fix steps back behind the problem.
    #[test]
    fn a_failure_reads_as_an_error_and_a_hint() {
        // ASCII, so the mark column measures the same in any char-width mode.
        assert_eq!(Line::from("!").width(), 1);
        let blocks = vec![
            turn("/nonesuch"),
            Block::Failure {
                problem: "there is no `/nonesuch`".to_owned(),
                hint: Some("/help lists what this build has".to_owned()),
            },
        ];
        let frame = probe_at(&view(&blocks, &Status::Idle), 80, 16);
        let fault = (0..16)
            .find(|y| frame.row(*y).contains('!'))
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
            " ! Error: there is no `/nonesuch`",
            "the words are the command line's: {}",
            frame.row(error)
        );
        assert_eq!(
            frame.row(hint).trim_end(),
            "   Hint: /help lists what this build has",
            "the hint hangs under the problem, in the body's column: {}",
            frame.row(hint)
        );
        assert_eq!(frame.hue(MARK - 2, error), hue(Role::Alert), "the `!`");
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
                kind: NoteKind::Remark,
                text: "started session 01JQ".to_owned(),
            },
            Block::Note {
                kind: NoteKind::Question,
                text: "which model?".to_owned(),
            },
            Block::Note {
                kind: NoteKind::Warning,
                text: "the log has a gap".to_owned(),
            },
            Block::Note {
                kind: NoteKind::Wake,
                text: "Servo activated from 1 background job completing".to_owned(),
            },
        ];
        let frame = probe_at(&view(&blocks, &Status::Idle), 80, 16);
        let at = |words: &str| {
            let y = (0..16)
                .find(|y| frame.row(*y).contains(words))
                .unwrap_or_else(|| {
                    panic!(
                        "{words:?} is drawn: {}",
                        drawn_at(&view(&blocks, &Status::Idle), 80, 16)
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
        assert_eq!(mark, REMARK, "a remark's mark");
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
        assert_eq!(mark, FAULT, "a warning's mark is the problem's mark");
        assert_eq!(
            frame.hue(MARK - 2, y),
            hue(Role::Warn),
            "a warning is amber"
        );
        assert_eq!(frame.hue(body, y), hue(Role::Warn));

        let (mark, y, body) = at("Servo activated");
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
                reasoning_tokens: None,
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
                reasoning_tokens: None,
            },
            Block::Reply {
                reasoning: String::new(),
                text: "  \n".to_owned(),
                running: false,
                thought: None,
                thinking: false,
                reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
        }];
        let blocks = [blocks];
        let mut rendered = Rendered::default();
        let rows = rendered.lines(&blocks[0], 40, 0, ink(), level(), 8, None);
        let all: Vec<&Line<'_>> = rows.iter().flatten().collect();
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
        };
        let mut stream = ThoughtStream::default();
        let mut rows = Vec::new();
        block_lines_stream(
            &mut rows,
            &reply(&old),
            80,
            ink(),
            level(),
            20,
            false,
            false,
            false,
            &mut stream,
        );
        rows.clear();
        block_lines_stream(
            &mut rows,
            &reply(""),
            80,
            ink(),
            level(),
            20,
            false,
            false,
            false,
            &mut stream,
        );
        rows.clear();
        block_lines_stream(
            &mut rows,
            &reply(&new),
            80,
            ink(),
            level(),
            20,
            false,
            false,
            false,
            &mut stream,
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
            state: ToolState::Composing,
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
        assert_eq!(end, 80, "the clock ends the row: {readout}");
        // The row under the prompt names the model and teaches the keys. A clock
        // there said how long the session had been open as much as how long
        // anything was taking, so it is not there.
        let status = frame.row(23);
        assert!(status.contains("claude-sonnet-5"), "{status}");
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
            readout.contains("Background Job(s): 2"),
            "the count is on the readout: {readout}"
        );
        let clock = readout.find("1m 05s").expect("the clock is on the row");
        let jobs = readout
            .find("Background Job(s): 2")
            .expect("the count is on the row");
        assert!(jobs < clock, "the count sits before the clock: {readout}");
        assert_eq!(
            cells(readout),
            80,
            "the clock ends the row at the right edge: {readout}"
        );
        let mark = spinner(0);
        assert!(readout.contains(&format!("{mark} Background Job(s): 2")));

        running.adornment_ticks = WEDGE;
        let turned = probe_at(&running, 80, 24);
        let readout = (1..23)
            .map(|y| turned.row(y))
            .find(|row| row.contains("Thinking"))
            .expect("the readout is still drawn");
        let mark = spinner(1);
        assert!(readout.contains(&format!("{mark} Background Job(s): 2")));

        // The job count stays when the clock is shed to fit a narrow screen.
        let narrow = probe_at(&running, 36, 24);
        let readout = (1..23)
            .map(|y| narrow.row(y))
            .find(|row| row.contains("Background Job(s): 2"))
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
            .find(|row| row.contains("Background Job(s): 3"))
            .unwrap_or_else(|| panic!("the idle row shows the count"));
        assert!(!readout.contains("Thinking"), "{readout}");
        assert_eq!(cells(readout), 80, "{readout}");
        assert!(readout.contains(&format!("{} Background Job(s): 3", spinner(0))));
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
        let without_clock = row(33);
        assert!(
            without_clock.contains("JOB=2") && without_clock.contains("branch"),
            "{without_clock}"
        );
        assert!(!without_clock.contains("1m 05s"), "{without_clock}");
        let front_shed = row(25);
        assert!(front_shed.contains("branch"), "{front_shed}");
        assert!(!front_shed.contains("JOB=2"), "{front_shed}");
        let right_gone = row(18);
        assert!(right_gone.contains("Thinking"), "{right_gone}");
        assert!(!right_gone.contains("branch"), "{right_gone}");
        let clipped = row(10);
        assert!(clipped.contains("Thinkin"), "{clipped}");
        assert!(!clipped.contains("Thinking"), "{clipped}");
    }

    /// The force-stop pop-up is a box over the transcript that asks the question
    /// and teaches the answer keys; the status row carries those keys and the
    /// field shows no caret while the question is up.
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
        assert!(text.contains("Enter force-stop"), "{text}");
        assert!(text.contains("Esc cancel"), "{text}");
        assert!(text.contains("╭"), "the pop-up has a rounded top: {text}");
        assert!(
            text.contains("╰"),
            "the pop-up has a rounded bottom: {text}"
        );
        let status = frame.row(23);
        assert!(status.contains("Force-stop"), "{status}");
        assert!(status.contains("Cancel"), "{status}");
        let (_, settled) = drawn_settled(&view, 80, 24);
        assert!(
            settled.force_stop_shown,
            "the full pop-up reports that it was shown"
        );
    }

    /// Draw just the force-stop question over a band of `band`, returning what
    /// the buffer says and whether the question was reported as shown.
    fn force_stop_frame(band: ratatui::layout::Rect, view: &View<'_>) -> (String, bool) {
        let mut terminal = Terminal::new(TestBackend::new(band.width.max(1), band.height.max(1)))
            .expect("a buffer");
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

    /// A transcript band too short or narrow for the full force-stop box still
    /// shows the question or its confirm and cancel keys when they fit, and
    /// reports that it was not shown when nothing legible fits.
    #[test]
    fn a_small_band_shows_a_compact_force_stop_question_when_it_can() {
        let blocks = vec![turn("run the tests")];
        let mut view = view(&blocks, &Status::Idle);
        view.background_jobs = 2;
        view.force_stop = true;

        let band = |width, height| ratatui::layout::Rect::new(0, 0, width, height);

        let (text, shown) = force_stop_frame(band(80, 2), &view);
        assert!(
            shown,
            "a two-row band shows the title and both keys: {text}"
        );
        assert!(text.contains("Stop background jobs?"), "{text}");
        assert!(text.contains("Enter force-stop"), "{text}");
        assert!(text.contains("Esc cancel"), "{text}");

        let (text, shown) = force_stop_frame(band(16, 2), &view);
        assert!(shown, "a narrow two-row band still shows both keys: {text}");
        assert!(text.contains("Enter force-stop"), "{text}");
        assert!(text.contains("Esc cancel"), "{text}");

        let (text, shown) = force_stop_frame(band(80, 1), &view);
        assert!(shown, "a one-row band shows both keys together: {text}");
        assert!(text.contains("Enter force-stop"), "{text}");
        assert!(text.contains("Esc cancel"), "{text}");

        let (text, shown) = force_stop_frame(band(10, 2), &view);
        assert!(!shown, "too narrow for the confirm key: {text:?}");
        assert!(text.trim().is_empty(), "{text:?}");

        let (text, shown) = force_stop_frame(band(20, 1), &view);
        assert!(!shown, "one row too narrow for both keys: {text:?}");
        assert!(text.trim().is_empty(), "{text:?}");

        let (text, shown) = force_stop_frame(band(0, 0), &view);
        assert!(!shown, "an empty band draws nothing: {text:?}");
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
                reasoning_tokens: None,
            },
            Block::Tool(finished("ok\n")),
            Block::Note {
                kind: NoteKind::Warning,
                text: "the provider said no".to_owned(),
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
        assert_eq!(column(FAULT, "provider said no"), turn, "the warning's `!`");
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
            reasoning_tokens: None,
        }];
        let none = vec![Block::Reply {
            reasoning: String::new(),
            text: "the retry budget was never reset".to_owned(),
            running: false,
            thought: None,
            thinking: false,
            reasoning_tokens: None,
        }];
        let waited = vec![Block::Reply {
            reasoning: String::new(),
            text: "the retry budget was never reset".to_owned(),
            running: false,
            thought: Some(Duration::from_millis(1_500)),
            thinking: false,
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            vec!["Trust".to_owned(), "Decline".to_owned()],
        );
        let mut view = view(&blocks, &status);
        view.startup = Some(&question);
        view.startup_pick = 1;
        let drawn = drawn_at(&view, 80, 24);
        assert!(
            drawn.contains("Project `/tmp/x` is not trusted."),
            "{drawn}"
        );
        assert!(drawn.contains("Trust this project?"), "{drawn}");
        assert!(drawn.contains("› Decline"), "{drawn}");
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
        let drawn = drawn_at(&view, 80, 24);
        assert!(drawn.contains("Run the whole command again?"), "{drawn}");
        for choice in ["› Deny", "Allow once", "Unsandboxed"] {
            assert!(drawn.contains(choice), "{choice}: {drawn}");
        }
        assert!(drawn.contains("↑/↓ Move"), "{drawn}");
        assert!(drawn.contains("Esc Deny"), "{drawn}");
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
        for (rows, wanted) in [(24, 3), (6, 0)] {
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
            vec!["Trust".to_owned(), "Decline".to_owned()],
        );
        let mut view = view(&blocks, &status);
        view.startup = Some(&question);
        let drawn = drawn_at(&view, 64, 12);
        assert!(drawn.contains("Trust this project?"), "{drawn}");
        assert!(drawn.contains("› Trust"), "{drawn}");
        assert!(drawn.contains("Decline"), "{drawn}");
    }

    #[test]
    fn the_startup_question_marks_the_first_choice_when_not_moved() {
        let blocks = Vec::new();
        let status = Status::Idle;
        let question = StartupQuestion::new(
            "Project `/tmp/x` is not trusted.",
            "Trust this project?",
            vec!["Trust".to_owned(), "Decline".to_owned()],
        );
        let mut view = view(&blocks, &status);
        view.startup = Some(&question);
        let drawn = drawn_at(&view, 80, 24);
        assert!(drawn.contains("› Trust"), "{drawn}");
        assert!(drawn.contains("  Decline"), "{drawn}");
    }

    #[test]
    fn the_composer_draws_a_dim_rounded_field_with_a_steer_arrow() {
        let blocks = vec![turn("run the tests")];
        let status = Status::Idle;
        let view = view(&blocks, &status);
        let frame = probe_at(&view, 64, 12);
        // The frame recedes: its corners and edges are the same dim ink.
        let dim = hue(Role::Dim);
        assert_eq!(frame.hue(0, 7), dim);
        assert_eq!(frame.hue(0, 8), dim);
        assert_eq!(frame.hue(63, 8), dim);
        // The action speaks: the control is the field's only colour.
        let arrow = frame.row(8).chars().position(|cell| cell == '→');
        assert_eq!(arrow.map(|x| frame.hue(x, 8)), Some(hue(Role::Steer)));
        assert_ne!(hue(Role::Steer), dim);
        // The corners are rounded and the edges straight.
        assert!(frame.row(7).starts_with('╭') && frame.row(7).ends_with('╮'));
        assert!(frame.row(9).starts_with('╰') && frame.row(9).ends_with('╯'));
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
                crate::mention::Mentioned {
                    path: "src/main.rs".to_owned(),
                    lines: 120,
                },
                crate::mention::Mentioned {
                    path: "notes.txt".to_owned(),
                    lines: 1,
                },
                crate::mention::Mentioned {
                    path: "a/very/deep/directory/tree/that/goes/on/and/on/file.rs".to_owned(),
                    lines: 7,
                },
            ],
            attachments: Vec::new(),
        }];
        let drawn = drawn_at(&view(&blocks, &Status::Idle), 48, 14);
        assert!(drawn.contains("◆ explain the entrypoint"), "{drawn}");
        assert!(drawn.contains("File · src/main.rs, 120 lines"), "{drawn}");
        assert!(drawn.contains("File · notes.txt, 1 line\n"), "{drawn}");
        assert!(
            drawn.contains("File · a/very/deep/di…and/on/file.rs, 7 lines"),
            "{drawn}"
        );
        insta::assert_snapshot!(drawn);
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
        };
        assert_eq!(
            prompt_marks(&draft("/help jobs", Vec::new()), &[]),
            vec![(within(0, 5), Role::Accent)]
        );
        assert_eq!(
            prompt_marks(&draft("read @src/main.rs now", Vec::new()), &[]),
            vec![(within(5, 17), Role::Steer)]
        );
        assert_eq!(
            prompt_marks(&draft("!rg @src", Vec::new()), &[]),
            vec![(within(0, 1), Role::Shell)],
            "only the typed `!` is syntax; the `@` after it is a shell argument"
        );
        assert_eq!(
            prompt_marks(&draft("@src /help", vec![within(0, 4), within(5, 10)]), &[]),
            vec![(within(0, 4), Role::Paste), (within(5, 10), Role::Paste),]
        );
        assert_eq!(
            prompt_marks(&draft("hi @src/x", vec![within(3, 9)]), &[]),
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
            prompt_marks(&draft("Load the /okf asd", Vec::new()), &candidates),
            vec![(within(9, 13), Role::Accent)]
        );
        assert_eq!(
            prompt_marks(&draft("use /rev and /okf now", Vec::new()), &candidates),
            vec![(within(4, 8), Role::Accent), (within(13, 17), Role::Accent)],
            "a skill answers by alias too"
        );
        assert_eq!(
            prompt_marks(&draft("open /tmp/okf or /ok", Vec::new()), &candidates),
            Vec::new(),
            "a path and an unfinished skill are plain text"
        );
        assert_eq!(
            prompt_marks(&draft("Load /okf", vec![within(5, 10)]), &candidates),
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
        let marks = vec![(within(0, 18), Role::Paste)];
        let palette = palette();
        assert_eq!(
            mark_style(14, &marks, palette),
            Some(palette.style(Role::Paste)),
            "the ellipsis takes the ink of the character it stands in for"
        );
        assert_eq!(
            mark_style(18, &marks, palette),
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
        assert_eq!(frame.hue(0, 7), orange, "the top corner");
        assert_eq!(frame.hue(0, 8), orange, "the left edge");
        assert_eq!(frame.hue(63, 8), orange, "the right edge");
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
        assert!(row.contains("claude-sonnet-5"), "the model leads: {row}");
        for key in ["Ctrl+O Expand", "Ctrl+Enter Queue"] {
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
        let open =
            crate::picker::Picker::new("Resume which session?", vec![PickItem::new("one")], 3);
        view.picker = Some(&open);
        let drawn = drawn_at(&view, 80, 10);
        let row = drawn.lines().last().unwrap_or_default();
        for key in ["j+k Move", "Enter Choose", "Esc Close"] {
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
        assert!(row.contains("Ctrl+O Expand"), "{row}");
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
        app.plugin_status = Some("Waiting for OS Keychain...".to_owned());
        let view = View::from(&app);
        assert_eq!(view.plugin_status, Some("Waiting for OS Keychain..."));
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
        assert_eq!(view.branch, app.branch.as_deref());
        assert_eq!(view.usage, None, "nothing has been spent yet");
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

    /// A retry and a stop are states of the turn, and the transcript is where the
    /// surface says which one it is in: it says them under the newest block, in the
    /// column the marks hang in, and the status row goes on naming the model and
    /// the keys that act on the turn.
    #[test]
    fn a_retry_and_a_stop_say_themselves_above_the_field() {
        for (status, said) in [
            (Status::Retrying(2), "Retrying, attempt 2"),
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
            hint: Some("try the same turn again".to_owned()),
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
            !rows[first + 1].contains('!'),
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
            reasoning_tokens: None,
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
            drawn.contains("Thought for 1.2s and ran 1 command"),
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
            closed.contains("Thought for 1.2s and ran 1 command"),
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
            drawn.contains("Thought for 1.2s and ran 1 command"),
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
            drawn.contains("Thought for 1.2s and ran 1 command"),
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
        screen.expanded_group = Some(0);
        let drawn = drawn_at(&screen, 80, 16);
        assert!(
            drawn.contains("Thought for 1.2s and ran 1 command"),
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
                    thought: thought.map(Duration::from_millis),
                    commands,
                    questions,
                    skills,
                    background_jobs: 0,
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
                    thought: thought.map(Duration::from_millis),
                    commands,
                    questions,
                    background_jobs,
                    skills,
                },
                false,
            )
        };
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
            done.command = "skill load fix".to_owned();
            let rows = rendered_tool(done, 60, level);
            assert_eq!(rows.len(), 1, "{level:?}: {rows:?}");
            assert!(rows[0].contains("Loaded 1 skill: fix"), "{rows:?}");
        }
        let mut loading = running(0);
        loading.command = "skill load fix".to_owned();
        let rows = rendered_tool(loading, 60, CommandLevel::Output);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("Loading 1 skill: fix"), "{rows:?}");
    }

    /// A skill load that failed is the command it is, with what it said, and `Ctrl+O`
    /// opens one that worked back into the command and its output.
    #[test]
    fn a_skill_load_that_failed_or_was_opened_is_drawn_as_a_command() {
        let mut failed = finished("error: no skill named `fix`\n");
        failed.command = "skill load fix".to_owned();
        failed.state = ToolState::Failed;
        failed.exit = Some(1);
        let rows = rendered_tool(failed, 60, CommandLevel::Output).join("\n");
        assert!(rows.contains("error: no skill named `fix`"), "{rows}");
        assert!(!rows.contains("Loaded 1 skill"), "{rows}");

        let mut opened = finished("the skill's whole text\n");
        opened.command = "skill load fix".to_owned();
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
            reasoning_tokens: None,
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
            reasoning_tokens: None,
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
            tool.command = format!("skill load {name}");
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
        assert!(!drawn.contains("skill load review"), "{drawn}");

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
                reasoning_tokens: None,
            },
        ];
        let working = Status::Working;
        let mut screen = view(&blocks, &working);
        screen.transcript = TranscriptVerbosity::Condensed;
        let drawn = drawn_at(&screen, 80, 16);
        assert!(
            drawn.contains("Thought for 1.8s and ran 1 command"),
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
                reasoning_tokens: None,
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
            first.contains("Thought for 1.2s and ran 1 command"),
            "{first}"
        );

        if let Block::Reply { thought, .. } = &mut blocks[2] {
            *thought = Some(Duration::from_millis(576));
        }
        let second = draw(&blocks, 2, &cache);
        assert!(
            second.contains("Thought for 1.8s and ran 1 command"),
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
                reasoning_tokens: None,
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
        assert!(live.contains("Ran 1 command"), "{live}");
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
                reasoning_tokens: None,
            },
        ];
        let working = Status::Working;
        let folded = draw(&settled, &working, settled.len(), &cache);
        assert!(
            folded.contains("Thought for 576ms and ran 1 command"),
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
        screen.expanded_group = Some(0);
        let (_, expanded) = drawn_settled(&screen, 60, 10);
        assert!(
            expanded.top > 0,
            "the expanded group is taller than the view"
        );

        screen.scroll = expanded.top;
        screen.window = expanded.window;
        screen.follow = expanded.follow;
        screen.expanded_group = None;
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
                reasoning_tokens: None,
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

        screen.expanded_group = Some(0);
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
            r#"{ "prompt": { "newline": "alt+j" }, "transcript": { "toggle_output": [] } }"#,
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
        assert!(!row.contains("Expand"), "{row}");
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
        let open =
            crate::picker::Picker::new("Resume which session?", vec![PickItem::new("one")], 3);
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
        let editor = screen("", 24);
        let view = View {
            keybinds: Some(&editor),
            ..view(&blocks, &status)
        };
        let drawn = drawn_at(&view, 80, 24);
        let rows: Vec<&str> = drawn.lines().collect();
        assert!(
            rows[1].starts_with('╭') && rows[1].contains("Keybinds"),
            "{drawn}"
        );
        assert!(
            drawn.contains("Search by key, action, or context"),
            "{drawn}"
        );
        assert!(
            drawn.contains("Shift+Enter") && drawn.contains("prompt"),
            "{drawn}"
        );
        assert!(drawn.contains("Fixed"), "the fixed rows say so: {drawn}");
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
            rows[rows.len() - 3].starts_with('╰'),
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
        assert!(drawn.contains("Search scroll"), "{drawn}");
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
        assert!(drawn_at(&view, 80, 24).contains("No binding matches that"));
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
            drawn.contains(&format!("8 of {}", crate::keymap::DEFS.len())),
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
            drawn.contains("Esc, Ctrl+C"),
            "the keys that close it: {drawn}"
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
            drawn.contains(&format!("1–7 of {}", crate::keymap::DEFS.len())),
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
                assert!(rows[1].starts_with('╭'), "{height}: {drawn}");
                assert!(
                    rows[height as usize - 3].starts_with('╰'),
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
    /// name, and the context and the mark of a fixed row are what a narrow box
    /// goes without.
    #[test]
    fn a_narrow_screen_keeps_the_name_of_each_action_and_the_edges_of_its_rows() {
        let blocks = Vec::new();
        let status = Status::Idle;
        let editor = screen("", 40);
        let view = View {
            keybinds: Some(&editor),
            ..view(&blocks, &status)
        };
        for width in 12..=80u16 {
            let drawn = drawn_at(&view, width, 40);
            let boxed: Vec<&str> = drawn.lines().filter(|row| row.starts_with('│')).collect();
            assert!(boxed.len() > 10, "{width}: {drawn}");
            for row in boxed {
                assert_eq!(
                    crate::list::cells(row),
                    width as usize,
                    "{width}: a row is the width of the box: {row:?}"
                );
                assert!(
                    row.ends_with('│'),
                    "{width}: a row keeps its right edge: {row:?}"
                );
            }
        }
        let narrow = drawn_at(&view, 26, 40);
        assert!(
            narrow.contains("New line") && narrow.contains("Shift+Ent"),
            "the name and the keys stay: {narrow}"
        );
        assert!(
            !narrow.contains("transcript"),
            "the context is what a narrow box goes without: {narrow}"
        );
        let wide = drawn_at(&view, 80, 40);
        assert!(
            wide.contains("transcript") && wide.contains("Fixed"),
            "{wide}"
        );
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
            .find(|row| row.contains("Search"))
            .expect("the search line");
        assert!(row.starts_with('│') && row.ends_with('│'), "{row}");
        assert!(row.contains('…') && row.contains("long"), "{row}");
        assert_eq!(crate::list::cells(row), 40, "{row}");
    }
    fn owner_question(
        text: &str,
        title: Option<&str>,
        choices: &[&str],
        multiple: bool,
    ) -> Question {
        Question::new(
            servo_agent_sdk::QuestionId::from("q1".to_owned()),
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
                readout.contains("Waiting for user input...") && readout.contains('◜'),
                "the waiting message sits above the field: {readout:?}"
            );
            assert!(!readout.contains("Executing"), "{readout:?}");
            assert!(
                !(0..24)
                    .any(|y| frame.row(y).contains("Waiting for user input...") && y != prompt - 1),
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
        screen.plugin_status = Some("Waiting for OS Keychain...");
        screen.hide_timers = true;
        let frame = probe_at(&screen, 80, 24);
        let prompt = (0..24)
            .find(|&y| frame.row(y).contains('╭'))
            .expect("the field has a top border");
        let readout = frame.row(prompt - 1);
        assert!(
            readout.contains("Waiting for OS Keychain...") && readout.contains('◜'),
            "the keychain wait sits above the field: {readout:?}"
        );
        let (x, y) = frame.find("Waiting for OS Keychain...");
        assert_eq!(
            frame.hue(x - 2, y),
            hue(Role::Accent),
            "the mark has its hue"
        );

        screen.question = Some(&q);
        let frame = probe_at(&screen, 80, 24);
        assert!(
            (0..24).any(|y| frame.row(y).contains("Waiting for OS Keychain...")),
            "the keychain wait keeps its row while the question is up"
        );
        assert!(
            !(0..24).any(|y| frame.row(y).contains("Waiting for user input...")),
            "the owner question does not replace the keychain wait"
        );

        screen.plugin_status = None;
        let frame = probe_at(&screen, 80, 24);
        assert!(
            (0..24).any(|y| frame.row(y).contains("Waiting for user input...")),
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
        screen.plugin_status = Some("Waiting for OS Keychain...");
        screen.hide_timers = true;
        let hidden = drawn_at(&screen, 100, 30);
        assert!(hidden.contains("Waiting for OS Keychain..."), "{hidden}");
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

    /// A single-choice question highlights only the picked row, has no checkbox,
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
        assert!(drawn.contains("› Production"), "{drawn}");
        assert!(drawn.contains("Staging"), "{drawn}");
        assert!(
            !drawn.contains('['),
            "a single choice has no checkbox: {drawn}"
        );
        let (x, y) = frame.find("› Production");
        assert_eq!(frame.hue(x, y), hue(Role::Accent));
        let (x, y) = frame.find("Staging");
        assert_eq!(frame.hue(x, y), hue(Role::Prose));
        let hints = frame.row(23);
        assert!(hints.contains("j+k Move"), "{hints}");
        assert!(hints.contains("Tab Context"), "{hints}");
        assert!(hints.contains("Enter Choose"), "{hints}");
        assert!(hints.contains("Esc Decline"), "{hints}");
        assert!(!hints.contains("Newline"), "{hints}");
        assert!(!hints.contains("Toggle"), "{hints}");
    }

    /// A multi-select question numbers its checkboxes, marks the pointer apart
    /// from a check, requires a selection, and teaches Space and Submit.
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
        assert!(drawn.contains("› [x] Lint"), "{drawn}");
        assert!(drawn.contains("  [ ] Docs"), "{drawn}");
        assert!(drawn.contains("  [x] Format"), "{drawn}");
        assert!(drawn.contains("Select at least one choice."), "{drawn}");
        let (x, y) = frame.find("[x] Lint");
        assert_eq!(frame.hue(x, y), hue(Role::Accent));
        let (x, y) = frame.find("[ ] Docs");
        assert_eq!(frame.hue(x, y), hue(Role::Prose));
        let (x, y) = frame.find("[x] Format");
        assert_eq!(frame.hue(x, y), hue(Role::Accent));
        let alert_row = (0..24)
            .find(|y| frame.row(*y).contains("Select at least one choice."))
            .expect("the empty alert is drawn");
        let alert_x = frame.row(alert_row).find("Select").unwrap_or_default();
        assert_eq!(frame.hue(alert_x, alert_row), hue(Role::Alert));
        let hints = frame.row(23);
        assert!(hints.contains("j+k Move"), "{hints}");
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
        let (_, last_choice) = frame.find("› Production");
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
        assert!(hints.contains("j+k Move"), "{hints}");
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
        assert!(drawn.contains("› Production"), "{drawn}");
        assert!(drawn.contains("before release"), "{drawn}");
        assert!(drawn.contains("needs sign-off"), "{drawn}");
        assert!(!drawn.contains("Tab to add additional context."), "{drawn}");
        assert!(!drawn.contains("Additional context"), "{drawn}");
        let hints = frame.row(23);
        assert!(hints.contains("Shift+Enter Newline"), "{hints}");
        assert!(hints.contains("Tab Choices"), "{hints}");
        assert!(hints.contains("Enter Submit"), "{hints}");
        assert!(hints.contains("Esc Decline"), "{hints}");
        assert!(!hints.contains("j+k Move"), "{hints}");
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
            Block::Reply {
                reasoning: "more working".to_owned(),
                text: "working on it".to_owned(),
                running: true,
                thought: Some(Duration::from_millis(1_200)),
                thinking: false,
                reasoning_tokens: None,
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

        let q = owner_question("Which target", None, &["Staging"], false);
        screen.question = Some(&q);
        screen.hide_timers = true;
        let hidden = drawn_at(&screen, 100, 30);
        assert!(hidden.contains("Question"), "{hidden}");
        assert!(!hidden.contains("1m 05s"), "{hidden}");
        assert!(!hidden.contains("1.2s"), "{hidden}");
        assert!(!hidden.contains("1.4s"), "{hidden}");
        assert!(!hidden.contains("2.0s"), "{hidden}");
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
}
