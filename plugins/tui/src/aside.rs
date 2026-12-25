//! An answer shown apart from the conversation.
//!
//! A command that asks for one is handing over a reply that is not part of the
//! turn: nothing is added to the transcript or the log, and nothing is left behind
//! once the box closes. It is the picker's box holding text instead of rows, floated
//! over a transcript that keeps drawing, so a turn running behind it keeps
//! streaming while the answer is out.
//!
//! The box is held by the app and the reply it is waiting on by the loop: the app
//! says what is drawn, and whoever owns the future decides whether the work behind
//! it is still wanted.

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::Result;
use servo_agent_sdk::palette::{Palette, Role};

use crate::keymap::{Context, KeyAction, Keymap};
use crate::list;
use crate::markdown::{self, Chrome};
use crate::palette_style::PaletteStyle;
use crate::picker;
use crate::view::{FAULT, HINT, MARK, WEDGE, plain_feedback, spinner, wrap_guarded};

/// What the top edge spends on neither the question nor the keys: both corners, a
/// space either side of each, and the least rule that still reads as an edge.
const EDGE: usize = 7;

/// The same for an edge with no keys to teach: both corners, a space either side of
/// the question, and the least rule.
const QUESTION_EDGE: usize = 5;

/// The cells the question keeps before the keys give way to it. A question cut to
/// less than this is an ellipsis with keys beside it, which says less than the keys
/// do alone.
const QUESTION: usize = 4;

/// What the box is showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The reply has not landed.
    Pending,
    /// The reply, as markdown.
    Answered(String),
    /// The reply failed, and the specific next step under the problem.
    Failed { problem: String, hint: String },
}

/// What the last frame drew of the answer, which is what scrolling is measured in.
///
/// The frame is the only thing that knows how many rows the answer takes at the
/// width it was given and how many of them the box has room for, so the keys read
/// the numbers it left rather than guessing them from the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The rows the answer takes in all.
    pub(crate) rows: usize,
    /// The rows the box has room for at once.
    pub(crate) page: usize,
}

/// The box a reply is shown in.
#[derive(Debug)]
pub(crate) struct Aside {
    /// What was asked, drawn on the box's top edge.
    pub(crate) title: String,
    pub(crate) state: State,
    /// The first row of the answer the box draws.
    top: usize,
    /// Ticks counted while pending, which is where the spinner's position comes from.
    frames: u64,
    /// Written by the frame that draws the box, which is why it is a cell: the
    /// frame is given the box to read and is the only thing that knows these.
    shown: std::cell::Cell<Shown>,
}

impl Aside {
    /// A box waiting on its reply.
    pub(crate) fn pending(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            state: State::Pending,
            top: 0,
            frames: 0,
            shown: std::cell::Cell::new(Shown::default()),
        }
    }

    /// Which frame of the spinner the pending box is on.
    pub(crate) fn frame(&self) -> u64 {
        self.frames
    }

    /// One tick of the surface's clock: only a box still waiting has a spinner to
    /// turn, and an answer on screen has nothing moving. Says whether the box
    /// turned.
    pub(crate) fn tick(&mut self) -> bool {
        if self.state == State::Pending {
            self.frames = self.frames.wrapping_add(1);
            return true;
        }
        false
    }

    /// The first row of the answer the box draws: where the keys left it, kept
    /// inside the answer, because a terminal that shrank has fewer rows to scroll
    /// through than the keys left it on.
    pub(crate) fn top(&self) -> usize {
        self.top.min(self.last_top())
    }

    /// Take what the frame just drew, which the keys scroll through next.
    pub(crate) fn drew(&self, shown: Shown) {
        self.shown.set(shown);
    }

    /// The highest the box can be scrolled: the page that ends on the last row.
    fn last_top(&self) -> usize {
        let shown = self.shown.get();
        shown.rows.saturating_sub(shown.page)
    }

    /// Move the box `rows` down, or up when `up` is set, and no further than the
    /// ends of the answer.
    fn scroll(&mut self, up: bool, rows: usize) {
        let top = self.top();
        self.top = match up {
            true => top.saturating_sub(rows),
            false => top.saturating_add(rows).min(self.last_top()),
        };
    }

    /// Scroll `rows` for a notch of the wheel and say whether the box moved, or
    /// `None` when the whole answer is in view and the wheel is the transcript's.
    pub(crate) fn wheel(&mut self, down: bool, rows: usize) -> Option<bool> {
        if self.last_top() == 0 {
            return None;
        }
        let before = self.top();
        self.scroll(!down, rows);
        Some(self.top() != before)
    }

    /// What a key does to the box, and whether it closes it.
    ///
    /// The box is modal: a key it has no row for is dropped rather than passed to
    /// the field behind it. Ctrl+C is one of its rows, so a person who reaches for
    /// it to dismiss the box does not also stop the turn behind it.
    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> bool {
        let page = self.shown.get().page.max(1);
        if let Some(scroll) = keymap.scroll(key, Context::Aside) {
            self.scroll(scroll.up, scroll.rows(page));
            return false;
        }
        match keymap.aside(key) {
            Some(KeyAction::AsideCancel | KeyAction::AsideClose) => return true,
            Some(KeyAction::AsideScrollUp) => self.scroll(true, 1),
            Some(KeyAction::AsideScrollDown) => self.scroll(false, 1),
            Some(KeyAction::AsidePageUp) => self.scroll(true, page),
            Some(KeyAction::AsidePageDown) => self.scroll(false, page),
            Some(KeyAction::AsideTop) => self.top = 0,
            Some(KeyAction::AsideBottom) => self.top = self.last_top(),
            // `Keymap::aside` answers with the box's own actions only, and a key it
            // has none for is nothing.
            _ => {}
        }
        false
    }

    /// Show what the reply came to.
    pub(crate) fn answer(&mut self, reply: Result<String>) {
        self.state = match reply {
            Ok(text) => State::Answered(text),
            Err(error) => match servo_agent_sdk::SecretError::try_from(error) {
                Ok(secret) => State::Failed {
                    problem: secret.problem,
                    hint: secret.hint,
                },
                Err(error) => {
                    let hint = crate::error_hint::hint(
                        &error,
                        "ask again; if the failure repeats, check the session is still running",
                    );
                    State::Failed {
                        problem: error.to_string(),
                        hint,
                    }
                }
            },
        };
    }
}

/// One frame of the box: where it sits, every row of what it holds, and the keys
/// its top edge teaches.
struct Plan {
    area: Rect,
    rows: Vec<Line<'static>>,
    keys: String,
}

/// Where the box sits in `band`, which is the transcript's own: what the box may
/// cover, and all it may cover.
///
/// Worked from the band every frame rather than kept, so a resize repaints the box
/// at its new width: the answer is wrapped to the band, the box shrinks to the
/// widest row it holds (or to what its top edge needs, whichever is more), and it is
/// centred in the room it was given. It is never taller than the band; an answer
/// that is takes the band and scrolls.
///
/// The answer is laid out again on every frame rather than cached: it is one reply's
/// worth of markdown, and a resize has to rewrap it anyway. If a very long answer
/// ever shows in the frame timings, cache the rows by text and width.
fn plan(band: Rect, open: &Aside, keymap: &Keymap, palette: &Palette) -> Option<Plan> {
    if band.width < 8 || band.height < 3 {
        return None;
    }
    let rows = rows(open, usize::from(band.width) - 4, palette);
    let capacity = usize::from(band.height) - 2;
    // Whether there is anything to scroll decides which keys the edge teaches, and
    // the edge is part of what the box needs to be wide enough for.
    let keys = keys_line(keymap, rows.len() > capacity);
    let held = rows.iter().map(Line::width).max().unwrap_or(0) + 4;
    let needed = match keys.is_empty() {
        true => QUESTION_EDGE + list::cells(&open.title),
        false => EDGE + list::cells(&open.title) + list::cells(&keys),
    };
    let width = held.max(needed).min(usize::from(band.width)) as u16;
    let height = (rows.len().min(capacity) + 2) as u16;
    let area = Rect {
        x: band.x + (band.width - width) / 2,
        y: band.y + (band.height - height) / 2,
        width,
        height,
    };
    Some(Plan { area, rows, keys })
}

/// Every row the box holds in its current state, at `inner` cells wide.
///
/// Never none: a box with nothing to say is one blank row between its edges, not a
/// sliver with no room for its own two.
fn rows(open: &Aside, inner: usize, palette: &Palette) -> Vec<Line<'static>> {
    let rows = match &open.state {
        State::Pending => vec![Line::from(Span::styled(
            spinner((open.frame() / WEDGE) as u8).to_string(),
            palette.style(Role::Accent),
        ))],
        State::Answered(text) => markdown::render(text, inner, Chrome::new(palette)),
        State::Failed { problem, hint } => failure(problem, hint, inner, palette),
    };
    match rows.is_empty() {
        true => vec![Line::default()],
        false => rows,
    }
}

/// The run's failure shape: one `▲` and `Error:` on the first row in the tone of
/// a thing that stopped what was asked, then `✦ Hint:` and the step under it
/// dimmer. Wrapped rows hang in the body's column and repeat neither mark nor
/// label.
fn failure(problem: &str, hint: &str, inner: usize, palette: &Palette) -> Vec<Line<'static>> {
    let problem = plain_feedback(problem);
    let hint = plain_feedback(hint);
    let alert = palette.style(Role::Alert);
    let dim = palette.style(Role::Dim);
    let body = inner.saturating_sub(MARK).max(1);
    let hang = || Span::raw(" ".repeat(MARK));
    let mut out: Vec<Line<'static>> = Vec::new();
    let problem = format!("Error: {problem}");
    let first_guard = "Error: ".chars().count();
    for (at, row) in problem
        .split('\n')
        .flat_map(|line| wrap_guarded(line, body, first_guard))
        .enumerate()
    {
        let lead = match at {
            0 => vec![
                Span::raw(" ".repeat(MARK - 2)),
                Span::styled(FAULT.to_string(), alert),
                Span::raw(" "),
            ],
            _ => vec![hang()],
        };
        out.push(Line::from([lead, vec![Span::styled(row, alert)]].concat()));
    }
    let hint = format!("Hint: {hint}");
    let first_guard = "Hint: ".chars().count();
    for (at, row) in hint
        .split('\n')
        .flat_map(|line| wrap_guarded(line, body, first_guard))
        .enumerate()
    {
        let lead = match at {
            0 => vec![
                Span::raw(" ".repeat(MARK - 2)),
                Span::styled(HINT.to_string(), dim),
                Span::raw(" "),
            ],
            _ => vec![hang()],
        };
        out.push(Line::from([lead, vec![Span::styled(row, dim)]].concat()));
    }
    out
}

/// Draw the box over `band`, and tell it how much of its answer there was to draw.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    band: Rect,
    open: &Aside,
    palette: &Palette,
    keymap: &Keymap,
) {
    let Some(plan) = plan(band, open, keymap, palette) else {
        return;
    };
    let page = usize::from(plan.area.height) - 2;
    // Told before the window is read, so a box that was scrolled further than a
    // smaller terminal has rows for is drawn where it can be rather than past its end.
    open.drew(Shown {
        rows: plan.rows.len(),
        page,
    });
    let first = open.top();
    let end = (first + page).min(plan.rows.len());
    let width = usize::from(plan.area.width);
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(page + 2);
    drawn.push(top(width, &open.title, &plan.keys, palette));
    for row in &plan.rows[first..end] {
        drawn.push(list::row(
            width,
            row.spans.clone(),
            Vec::new(),
            false,
            palette,
        ));
    }
    drawn.push(picker::bottom(
        width,
        picker::range(first, end.saturating_sub(1), plan.rows.len()),
        palette,
    ));
    frame.render_widget(Clear, plan.area);
    // Clearing puts back the terminal's own background, which would leave a hole
    // in a page the theme paints.
    frame
        .buffer_mut()
        .set_style(plan.area, palette.page_style());
    frame.render_widget(Paragraph::new(drawn), plan.area);
}

/// The keys the box answers to, on its top edge in the picker's words: `Esc close`,
/// and `\u{2191}\u{2193} scroll` after it once the answer is longer than the box.
///
/// Read from the keymap, so a key a person moved is the one named. A part whose
/// action has no key is left out rather than teaching a key that does nothing.
fn keys_line(keymap: &Keymap, overflowing: bool) -> String {
    let close = keymap
        .closing()
        .map(|key| format!("{} close", key.caps().join("+")));
    let scroll = match overflowing {
        true => picker::moving(keymap, KeyAction::AsideScrollUp, KeyAction::AsideScrollDown)
            .map(|keys| format!("{keys} scroll")),
        false => None,
    };
    [close, scroll]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// The box's top edge: what was asked, the keys that close it, and a rule filling
/// what is left.
///
/// The question gives way before the keys do, because the keys are what a person
/// needs to leave and the question is what they typed a moment ago. Only a box too
/// narrow to hold both with any of the question left loses its keys.
fn top(width: usize, title: &str, keys: &str, palette: &Palette) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    let room = width.saturating_sub(EDGE + list::cells(keys));
    let keyed = !keys.is_empty() && room >= QUESTION.min(list::cells(title));
    let question = match keyed {
        true => list::fit(title, room),
        false => list::fit(title, width.saturating_sub(5)),
    };
    let mut ahead = vec![
        Span::raw(" "),
        Span::styled(question, palette.style(Role::Prose)),
    ];
    match keyed {
        true => {
            ahead.push(Span::raw("  "));
            ahead.push(Span::styled(keys.to_owned(), dim));
            ahead.push(Span::raw(" "));
        }
        false => ahead.push(Span::raw(" ")),
    }
    picker::seam('╭', '╮', ahead, Vec::new(), width, palette)
}

#[cfg(test)]
mod tests;
