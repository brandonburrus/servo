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
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{Error, Result};

use crate::keymap::{KeyAction, Keymap};
use crate::list;
use crate::markdown::{self, Chrome};
use crate::palette_style::PaletteStyle;
use crate::picker;
use crate::view::{WEDGE, prompt_lines, spinner};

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

/// The cells a failure's mark and the gap after it take, which the rows under the
/// first hang in so the problem reads as one object.
const LEAD: usize = 2;

/// What the box is showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The reply has not landed.
    Pending,
    /// The reply, as markdown.
    Answered(String),
    /// The reply failed, and the step under the problem when the error has one.
    Failed {
        problem: String,
        hint: Option<String>,
    },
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
    /// turn, and an answer on screen has nothing moving.
    pub(crate) fn tick(&mut self) {
        if self.state == State::Pending {
            self.frames = self.frames.wrapping_add(1);
        }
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
            false => (top + rows).min(self.last_top()),
        };
    }

    /// What a key does to the box, and whether it closes it.
    ///
    /// The box is modal: a key it has no row for is dropped rather than passed to
    /// the field behind it. Ctrl+C is one of its rows, so a person who reaches for
    /// it to dismiss the box does not also stop the turn behind it.
    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> bool {
        let page = self.shown.get().page.max(1);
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
            Err(Error::Secret { problem, hint }) => State::Failed {
                problem,
                hint: Some(hint),
            },
            Err(error) => State::Failed {
                problem: error.to_string(),
                hint: None,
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
        State::Failed { problem, hint } => failure(problem, hint.as_deref(), inner, palette),
    };
    match rows.is_empty() {
        true => vec![Line::default()],
        false => rows,
    }
}

/// The run's failure shape: `!` and `error:` and the problem in the tone of a thing
/// that stopped what was asked, and the step under it dimmer, in the column the
/// problem's own words start in.
fn failure(
    problem: &str,
    hint: Option<&str>,
    inner: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let alert = palette.style(Role::Alert);
    let body = inner.saturating_sub(LEAD).max(1);
    let hang = || Span::raw(" ".repeat(LEAD));
    let mut out: Vec<Line<'static>> = Vec::new();
    for (at, row) in prompt_lines(&format!("error: {problem}"), body)
        .into_iter()
        .enumerate()
    {
        let lead = match at {
            0 => Span::styled("! ", alert),
            _ => hang(),
        };
        out.push(Line::from(vec![lead, Span::styled(row, alert)]));
    }
    if let Some(hint) = hint {
        let dim = palette.style(Role::Dim);
        for row in prompt_lines(&format!("hint: {hint}"), body) {
            out.push(Line::from(vec![hang(), Span::styled(row, dim)]));
        }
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
        .set_style(plan.area, palette.style(Role::Page));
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
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::keymap::Key;

    /// The reply that lands is what the box shows from then on.
    #[test]
    fn a_pending_box_shows_the_answer_that_lands() {
        let mut open = Aside::pending("btw");
        assert_eq!(open.state, State::Pending);
        open.answer(Ok("because it is lazy".to_owned()));
        assert_eq!(open.state, State::Answered("because it is lazy".to_owned()));
    }

    /// A reply that failed is shown as the problem it ended in, where the answer
    /// would have been.
    #[test]
    fn a_pending_box_shows_the_failure_that_lands() {
        let mut open = Aside::pending("btw");
        open.answer(Err(Error::Other("no route".to_owned())));
        assert_eq!(
            open.state,
            State::Failed {
                problem: "no route".to_owned(),
                hint: None,
            }
        );
    }

    /// An error that already carries the step under its problem keeps it, so the
    /// box says what to do and not only what went wrong.
    #[test]
    fn a_failure_that_names_its_next_step_keeps_it() {
        let mut open = Aside::pending("btw");
        open.answer(Err(Error::Secret {
            problem: "the keychain is locked".to_owned(),
            hint: "unlock it and ask again".to_owned(),
        }));
        assert_eq!(
            open.state,
            State::Failed {
                problem: "the keychain is locked".to_owned(),
                hint: Some("unlock it and ask again".to_owned()),
            }
        );
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// A box with an answer of `rows` rows that the last frame had room for
    /// `page` of.
    fn overflowing(rows: usize, page: usize) -> Aside {
        let mut open = Aside::pending("btw");
        open.answer(Ok("an answer".to_owned()));
        open.drew(Shown { rows, page });
        open
    }

    /// The keys that put the box away: the ones every box on the surface closes
    /// with, and Ctrl+C, which closes this one and does nothing more.
    #[test]
    fn escape_ctrl_c_enter_and_space_close_the_box() {
        for key in [
            press(KeyCode::Esc),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            press(KeyCode::Enter),
            press(KeyCode::Char(' ')),
        ] {
            let mut open = overflowing(30, 10);
            assert!(open.key(Keymap::standard(), &key), "{key:?} closes the box");
        }
    }

    /// The arrows and `j`/`k` move one row, a page key a page, and Home and End the
    /// ends: the picker's keys, over rows of an answer.
    #[test]
    fn the_scroll_keys_move_by_a_row_a_page_or_to_an_end() {
        let mut open = overflowing(30, 10);
        for (code, top) in [
            (KeyCode::Down, 1),
            (KeyCode::Char('j'), 2),
            (KeyCode::Up, 1),
            (KeyCode::Char('k'), 0),
            (KeyCode::PageDown, 10),
            (KeyCode::PageUp, 0),
            (KeyCode::End, 20),
            (KeyCode::Home, 0),
        ] {
            assert!(
                !open.key(Keymap::standard(), &press(code)),
                "{code:?} leaves the box up"
            );
            assert_eq!(open.top(), top, "{code:?}");
        }
    }

    /// Scrolling stops at both ends of the answer rather than wrapping or running
    /// past it, and the last page is the one whose last row is the answer's.
    #[test]
    fn scrolling_stops_at_both_ends_of_the_answer() {
        let mut open = overflowing(30, 10);
        open.key(Keymap::standard(), &press(KeyCode::Up));
        open.key(Keymap::standard(), &press(KeyCode::PageUp));
        assert_eq!(open.top(), 0, "nothing above the first row");
        open.key(Keymap::standard(), &press(KeyCode::End));
        open.key(Keymap::standard(), &press(KeyCode::Down));
        open.key(Keymap::standard(), &press(KeyCode::PageDown));
        assert_eq!(open.top(), 20, "the last page ends on the last row");
        open.key(Keymap::standard(), &press(KeyCode::Up));
        open.key(Keymap::standard(), &press(KeyCode::PageDown));
        assert_eq!(open.top(), 20, "a page past the end lands on it");
    }

    /// An answer that fits has nowhere to scroll to, whatever is pressed.
    #[test]
    fn an_answer_that_fits_does_not_scroll() {
        let mut open = overflowing(4, 10);
        for code in [
            KeyCode::Down,
            KeyCode::PageDown,
            KeyCode::End,
            KeyCode::Char('j'),
        ] {
            open.key(Keymap::standard(), &press(code));
        }
        assert_eq!(open.top(), 0);
    }

    /// Nothing else is the box's: a letter, a tab, an arrow sideways, a chord the
    /// field or the transcript has. None of them closes it or moves it, and none of
    /// them reaches the field behind it.
    #[test]
    fn every_other_key_is_ignored() {
        let mut open = overflowing(30, 10);
        open.key(Keymap::standard(), &press(KeyCode::Down));
        for key in [
            press(KeyCode::Char('x')),
            press(KeyCode::Tab),
            press(KeyCode::Left),
            press(KeyCode::Right),
            press(KeyCode::F(1)),
            press(KeyCode::Backspace),
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT),
        ] {
            assert!(
                !open.key(Keymap::standard(), &key),
                "{key:?} does not close the box"
            );
            assert_eq!(open.top(), 1, "{key:?} does not move it");
        }
    }

    /// A terminal that shrank leaves fewer rows to scroll through than the box was
    /// scrolled to, and the box is brought back inside them.
    #[test]
    fn a_frame_that_found_less_to_scroll_pulls_the_box_back() {
        let mut open = overflowing(30, 10);
        open.key(Keymap::standard(), &press(KeyCode::End));
        assert_eq!(open.top(), 20);
        open.drew(Shown { rows: 12, page: 10 });
        assert_eq!(open.top(), 2);
    }

    fn palette() -> &'static Palette {
        static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false))
    }

    /// A band with no room for a box has none drawn, and nothing fails for it: the
    /// keys still close what is not there to see.
    #[test]
    fn a_band_with_no_room_for_a_box_has_no_plan() {
        let open = answered("btw", "Because it is lazy.");
        assert!(
            plan(Rect::new(0, 1, 7, 10), &open, Keymap::standard(), palette()).is_none(),
            "too narrow"
        );
        assert!(
            plan(Rect::new(0, 1, 80, 2), &open, Keymap::standard(), palette()).is_none(),
            "too short"
        );
        assert!(
            plan(Rect::new(0, 1, 8, 3), &open, Keymap::standard(), palette()).is_some(),
            "the least that fits"
        );
    }

    fn answered(title: &str, text: &str) -> Aside {
        let mut open = Aside::pending(title);
        open.answer(Ok(text.to_owned()));
        open
    }

    /// The top edge is one width at every width, and a question too long for it is
    /// cut before the keys are.
    #[test]
    fn the_top_edge_is_the_boxs_width_and_cuts_the_question_before_the_keys() {
        let title = "btw: what is the difference between a mutex and a semaphore?";
        for width in 8..=120 {
            let edge = top(
                width,
                title,
                "Esc close \u{b7} \u{2191}\u{2193} scroll",
                palette(),
            );
            assert_eq!(edge.width(), width, "at {width}");
        }
        let text = |width| -> String {
            top(width, title, "Esc close", palette())
                .spans
                .iter()
                .map(|span| span.content.clone())
                .collect()
        };
        let narrow = text(40);
        assert!(narrow.contains('…'), "the question is cut: {narrow}");
        assert!(narrow.contains("Esc close"), "the keys are kept: {narrow}");
        let tiny = text(12);
        assert!(
            !tiny.contains("Esc close"),
            "no room for both: the question stays: {tiny}"
        );
        let roomy = text(100);
        assert!(
            roomy.contains(title) && roomy.contains("Esc close"),
            "{roomy}"
        );
    }

    /// What is held with a key the box has does not take it away, as in a picker:
    /// `Ctrl+J` is still `j`, so a hand that stays on the home row scrolls.
    #[test]
    fn a_chord_on_a_key_of_the_box_is_that_key() {
        let mut open = overflowing(30, 10);
        assert!(!open.key(
            Keymap::standard(),
            &KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)
        ));
        assert_eq!(open.top(), 1);
        assert!(open.key(
            Keymap::standard(),
            &KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            )
        ));
    }

    /// The keys are the keymap's, not the box's own: a key a person moved is the one
    /// that closes it, and the one it replaced no longer does.
    #[test]
    fn a_moved_close_key_closes_the_box_and_the_old_one_does_not() {
        let q = Key::parse("q").unwrap();
        let mut keys = Keymap::default_keys();
        keys[KeyAction::AsideClose as usize] = vec![q];
        let keys = Keymap::from_keys(keys);
        let mut open = overflowing(30, 10);
        assert!(open.key(&keys, &press(KeyCode::Char('q'))), "q closes it");
        assert!(
            !open.key(&keys, &press(KeyCode::Enter)),
            "Enter no longer does"
        );
        assert!(open.key(&keys, &press(KeyCode::Esc)), "and Esc still does");
    }

    /// The same for the keys that scroll, and for the ones that page and jump.
    #[test]
    fn a_moved_scroll_key_scrolls_the_box_and_the_old_one_does_not() {
        let mut keys = Keymap::default_keys();
        keys[KeyAction::AsideScrollDown as usize] = vec![Key::parse("n").unwrap()];
        keys[KeyAction::AsideBottom as usize] = vec![Key::parse("ctrl+g").unwrap()];
        let keys = Keymap::from_keys(keys);
        let mut open = overflowing(30, 10);
        open.key(&keys, &press(KeyCode::Char('n')));
        assert_eq!(open.top(), 1, "n scrolls down");
        open.key(&keys, &press(KeyCode::Char('j')));
        open.key(&keys, &press(KeyCode::Down));
        assert_eq!(open.top(), 1, "j and Down no longer do");
        open.key(
            &keys,
            &KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
        );
        assert_eq!(open.top(), 20, "and the end is where it was moved to");
        open.key(&keys, &press(KeyCode::End));
        assert_eq!(open.top(), 20, "End jumps nowhere now");
    }

    /// A key given to another place is not the box's: the picker's letter and the
    /// transcript's chord do nothing in it, and a key the box was left with none
    /// for does nothing either.
    #[test]
    fn a_key_given_to_another_place_does_nothing_in_the_box() {
        let mut keys = Keymap::default_keys();
        keys[KeyAction::PickerNext as usize] = vec![Key::parse("n").unwrap()];
        keys[KeyAction::Top as usize] = vec![Key::parse("ctrl+t").unwrap()];
        keys[KeyAction::Submit as usize] = vec![Key::parse("ctrl+s").unwrap()];
        keys[KeyAction::AsideTop as usize].clear();
        let keys = Keymap::from_keys(keys);
        let mut open = overflowing(30, 10);
        open.key(&keys, &press(KeyCode::Down));
        for event in [
            press(KeyCode::Char('n')),
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            press(KeyCode::Home),
        ] {
            assert!(!open.key(&keys, &event), "{event:?} does not close it");
            assert_eq!(open.top(), 1, "{event:?} does not move it");
        }
    }

    /// The top edge teaches the keys the box answers to, in the words the picker
    /// uses: the same on the defaults as it has always read, a moved key named, and
    /// a part whose action has no key left out.
    #[test]
    fn the_edge_names_the_keys_the_box_answers_to() {
        let defaults = Keymap::default();
        assert_eq!(keys_line(&defaults, false), "Esc close");
        assert_eq!(
            keys_line(&defaults, true),
            "Esc close \u{b7} \u{2191}\u{2193} scroll"
        );

        let mut keys = Keymap::default_keys();
        keys[KeyAction::AsideScrollUp as usize] = vec![Key::parse("ctrl+p").unwrap()];
        keys[KeyAction::AsideScrollDown as usize] = vec![Key::parse("ctrl+n").unwrap()];
        let moved = Keymap::from_keys(keys.clone());
        assert_eq!(
            keys_line(&moved, true),
            "Esc close \u{b7} Ctrl+P/Ctrl+N scroll",
            "no arrow is bound, so the keys are named"
        );
        assert_eq!(
            keys_line(&moved, false),
            "Esc close",
            "nothing to scroll, nothing said about it"
        );

        keys[KeyAction::AsideScrollUp as usize].clear();
        keys[KeyAction::AsideScrollDown as usize].clear();
        assert_eq!(
            keys_line(&Keymap::from_keys(keys.clone()), true),
            "Esc close",
            "a box with no scroll key does not teach one"
        );

        keys[KeyAction::AsideCancel as usize].clear();
        keys[KeyAction::AsideClose as usize] = vec![Key::parse("q").unwrap()];
        assert_eq!(
            keys_line(&Keymap::from_keys(keys.clone()), true),
            "q close",
            "the other key that closes it is the one named when the usual ones are gone"
        );
        keys[KeyAction::AsideClose as usize].clear();
        assert_eq!(keys_line(&Keymap::from_keys(keys), true), "");
    }

    /// A top edge with no keys to say is the question and a rule, as wide as the
    /// box, and the box is no wider for keys it does not teach.
    #[test]
    fn an_edge_with_no_keys_is_the_question_alone() {
        for width in 8..=60 {
            assert_eq!(
                top(width, "btw", "", palette()).width(),
                width,
                "at {width}"
            );
        }
        let said: String = top(30, "btw", "", palette())
            .spans
            .iter()
            .map(|span| span.content.clone())
            .collect();
        assert!(
            said.starts_with("╭ btw ") && !said.contains("close"),
            "{said}"
        );
    }
}
