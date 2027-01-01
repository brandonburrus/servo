//! An answer shown apart from the conversation.
//!
//! A command that asks for one is handing over a reply that is not part of the
//! turn: nothing is added to the transcript or the log. It is a sidebar over the right of a
//! transcript that keeps drawing, so a turn running behind it keeps streaming while the
//! answer is out.
//!
//! The sidebar is held by the app and the reply it is waiting on by the loop: the app
//! says what is drawn, and whoever owns the future decides whether the work behind
//! it is still wanted.
//!
//! Closing it keeps the last `/btw` question in memory, and `/btw` with nothing after it
//! opens it again. Another command's answer goes when it is closed, since what that command
//! does with nothing after it is its own.

use std::time::Instant;

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::Result;
use servo_agent_plugin_sdk::palette::{Palette, Role};

use crate::commands::SIDE_QUESTION;
use crate::frontend::route;
use crate::keymap::{Context, KeyAction, Keymap};
use crate::list;
use crate::markdown::{self, Chrome};
use crate::palette_style::PaletteStyle;
use crate::picker;
use crate::view::{FAULT, HINT, MARK, WEDGE, plain_feedback, spinner, wrap_guarded};

/// What the first row calls a side question, and what it calls another command's answer.
const HEADINGS: (&str, &str) = ("Side question", "Answer");

/// The columns it has at least.
const LEAST: u16 = 50;

/// Below this many columns it takes them all: what it left would be too narrow to read.
const WHOLE: u16 = 60;

/// The rows it needs before it spends two on its heading.
const HEADED: usize = 7;

/// What a key asks for that the sidebar cannot do itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nothing beyond a redraw.
    Stay,
    /// Close it. What it holds is kept when it can be opened again.
    Close,
    /// Give the question up while its answer is out, and otherwise close.
    Stop,
    /// Copy this answer.
    Copy(String),
    /// Add this answer to the line in the prompt.
    Insert(String),
    /// Run the line that asked once more.
    Retry(String),
}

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
    /// What was asked, in full.
    pub(crate) question: String,
    /// The line that asked it, which asks it again.
    line: Option<String>,
    /// Whether the lines sent after it wait for the answer, as they do until it is closed.
    pub(crate) holds: bool,
    since: Instant,
    /// The age the last frame showed, so that a tick can tell when it is another.
    aged: std::cell::RefCell<String>,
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
    /// A sidebar waiting on the reply to the command that `line` ran. A side question is
    /// shown as it was typed, and what any other command asked by its `title`.
    pub(crate) fn pending(title: &str, line: Option<String>) -> Self {
        let question = match line.as_deref().map(route) {
            Some((name, asked)) if name == SIDE_QUESTION && !asked.is_empty() => asked,
            _ => title,
        };
        Self {
            question: question.to_owned(),
            line,
            holds: true,
            since: Instant::now(),
            aged: std::cell::RefCell::default(),
            state: State::Pending,
            top: 0,
            frames: 0,
            shown: std::cell::Cell::new(Shown::default()),
        }
    }

    /// Whether it is a side question, which `/btw` opens again once it is closed.
    pub(crate) fn reopens(&self) -> bool {
        self.line
            .as_deref()
            .is_some_and(|line| route(line).0 == SIDE_QUESTION)
    }

    /// How long ago it was asked, as the largest whole unit.
    fn age(&self) -> String {
        let seconds = self.since.elapsed().as_secs();
        let said = match seconds {
            0..5 => "just now".to_owned(),
            5..60 => format!("{seconds}s ago"),
            60..3600 => format!("{}m ago", seconds / 60),
            _ => format!("{}h ago", seconds / 3600),
        };
        self.aged.replace(said.clone());
        said
    }

    /// Which frame of the spinner the pending box is on.
    pub(crate) fn frame(&self) -> u64 {
        self.frames
    }

    /// One tick of the surface's clock: one still waiting has a spinner to turn, and an
    /// answer on screen only its age. Says whether there is something new to draw.
    pub(crate) fn tick(&mut self) -> bool {
        if self.state == State::Pending {
            self.frames = self.frames.wrapping_add(1);
            return true;
        }
        let shown = self.aged.borrow().clone();
        !shown.is_empty() && shown != self.age()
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

    /// What a key does to the sidebar, or asks for.
    ///
    /// It is modal: a key it has no row for is dropped rather than passed to
    /// the field behind it. Ctrl+C is one of its rows, so a person who reaches for
    /// it to stop the question does not also stop the turn behind it.
    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        let page = self.shown.get().page.max(1);
        if let Some(scroll) = keymap.scroll(key, Context::Aside) {
            self.scroll(scroll.up, scroll.rows(page));
            return Outcome::Stay;
        }
        match keymap.aside(key) {
            Some(KeyAction::AsideCancel | KeyAction::AsideClose) => return Outcome::Close,
            Some(KeyAction::AsideStop) => return Outcome::Stop,
            Some(KeyAction::AsideCopy) => {
                if let State::Answered(text) = &self.state {
                    return Outcome::Copy(text.clone());
                }
            }
            Some(KeyAction::AsideInsert) => {
                if let State::Answered(text) = &self.state {
                    return Outcome::Insert(text.clone());
                }
            }
            Some(KeyAction::AsideRetry) => {
                if let Some(line) = self.retries() {
                    return Outcome::Retry(line.to_owned());
                }
            }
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
        Outcome::Stay
    }

    /// The line that asks the question again, when it failed.
    pub(crate) fn retries(&self) -> Option<&str> {
        match self.state {
            State::Failed { .. } => self.line.as_deref(),
            _ => None,
        }
    }

    /// Whether the last frame had more of the answer than room for it.
    pub(crate) fn overflows(&self) -> bool {
        self.last_top() > 0
    }

    /// Show what the reply came to.
    pub(crate) fn answer(&mut self, reply: Result<String>) {
        self.state = match reply {
            Ok(text) => State::Answered(text),
            Err(error) => match servo_agent_plugin_sdk::SecretError::try_from(error) {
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

/// Where it lies over `band`, the conversation: against its right edge and as tall as it is.
///
/// Its size comes from the band alone and never from what it holds, so it does not move
/// when the answer lands. A resize gives it a new width, and the answer is wrapped to that.
fn over(band: Rect) -> Rect {
    let width = match band.width < WHOLE {
        true => band.width,
        false => (band.width / 2).max(LEAST),
    };
    Rect {
        x: band.x + (band.width - width),
        width,
        ..band
    }
}

/// One frame of the sidebar: where it sits, what stays at its top, and every row of what
/// scrolls under that.
struct Plan {
    area: Rect,
    header: Vec<Line<'static>>,
    rows: Vec<Line<'static>>,
}

/// What it draws in `area`.
///
/// The answer is laid out again on every frame rather than cached: it is one reply's
/// worth of markdown, and a resize has to rewrap it anyway. If a very long answer
/// ever shows in the frame timings, cache the rows by text and width.
fn plan(area: Rect, open: &Aside, palette: &Palette) -> Option<Plan> {
    if area.width < 8 || area.height < 3 {
        return None;
    }
    let inner = usize::from(area.width) - 4;
    // A sidebar of a few rows keeps them for the answer.
    let header = match usize::from(area.height) >= HEADED {
        true => header(open, inner, palette),
        false => Vec::new(),
    };
    Some(Plan {
        area,
        header,
        rows: rows(open, inner, palette),
    })
}

/// What it is and how long ago it was asked, over a rule.
fn header(open: &Aside, inner: usize, palette: &Palette) -> Vec<Line<'static>> {
    let age = match open.state {
        State::Pending => String::new(),
        _ => open.age(),
    };
    let heading = list::fit(
        match open.reopens() {
            true => HEADINGS.0,
            false => HEADINGS.1,
        },
        inner,
    );
    let gap = inner.saturating_sub(list::cells(&heading) + list::cells(&age));
    let mut spans = vec![Span::styled(
        heading,
        palette
            .style(Role::Prose)
            .add_modifier(ratatui::style::Modifier::BOLD),
    )];
    if gap > 0 {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(age, palette.style(Role::Faint)));
    }
    vec![
        Line::from(spans),
        Line::from(Span::styled("─".repeat(inner), palette.style(Role::Faint))),
    ]
}

/// Every row that scrolls, at `inner` cells wide: the question in full, then what came of it.
fn rows(open: &Aside, inner: usize, palette: &Palette) -> Vec<Line<'static>> {
    let asked = plain_feedback(&open.question);
    let mut rows: Vec<Line<'static>> = asked
        .split('\n')
        .flat_map(|line| wrap_guarded(line, inner, 0))
        .map(|row| Line::from(Span::styled(row, palette.style(Role::Steer))))
        .collect();
    rows.push(Line::default());
    rows.extend(match &open.state {
        State::Pending => vec![Line::from(vec![
            Span::styled(
                spinner((open.frame() / WEDGE) as u8).to_string(),
                palette.style(Role::Accent),
            ),
            Span::styled(" Thinking", palette.style(Role::Dim)),
        ])],
        State::Answered(text) => markdown::render(text, inner, Chrome::new(palette)),
        State::Failed { problem, hint } => failure(problem, hint, inner, palette),
    });
    rows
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

/// Draw the sidebar over `band`, and tell it how much of its answer there was to draw.
pub(crate) fn draw(frame: &mut Frame<'_>, band: Rect, open: &Aside, palette: &Palette) {
    let area = over(band);
    let buffer = frame.buffer_mut();
    // A wide character that begins left of the edge would take the edge's cell with it.
    if let Some(beside) = area.x.checked_sub(1).filter(|x| *x >= band.x) {
        for y in area.top()..area.bottom() {
            if let Some(cell) = buffer.cell_mut((beside, y))
                && list::cells(cell.symbol()) > 1
            {
                cell.set_symbol(" ");
            }
        }
    }
    draw_in(frame, area, open, palette);
}

/// Draw it in `area`, where nothing else is.
pub(crate) fn draw_in(frame: &mut Frame<'_>, area: Rect, open: &Aside, palette: &Palette) {
    let Some(plan) = plan(area, open, palette) else {
        return;
    };
    let width = usize::from(plan.area.width);
    let page = usize::from(plan.area.height) - 2 - plan.header.len();
    // Told before the window is read, so an answer that was scrolled further than a
    // smaller terminal has rows for is drawn where it can be rather than past its end.
    open.drew(Shown {
        rows: plan.rows.len(),
        page,
    });
    let first = open.top();
    let end = (first + page).min(plan.rows.len());
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(usize::from(plan.area.height));
    drawn.push(picker::seam(
        '╭',
        '╮',
        Vec::new(),
        Vec::new(),
        width,
        palette,
    ));
    let window = plan.rows[first..end].iter().cloned();
    let blank = std::iter::repeat_n(Line::default(), page - (end - first));
    for row in plan.header.into_iter().chain(window).chain(blank) {
        drawn.push(list::row(width, row.spans, Vec::new(), false, palette));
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

#[cfg(test)]
mod tests;
