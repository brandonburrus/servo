//! The words of the reply that is being written, which come in evenly and fade in.
//!
//! A model sends a reply in pieces of any size at any time. What a piece adds is laid out at
//! once, so nothing moves later, and shown over the next frames: a fifth of what is left in
//! each, and all of it [`LATEST`] after it came. Each letter then goes from the page's color to
//! its own. This only paints cells that a frame has already drawn, so the rows of the reply are
//! never built again for it.
//!
//! Letters are counted from the end of the reply as it is drawn, not in what the model wrote,
//! because marks such as `**` go away once they are closed.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use servo_agent_plugin_sdk::Rgb;

/// How long after it came a letter is shown at the latest.
const LATEST: Duration = Duration::from_millis(132);

/// How long a letter takes to get its color.
const FADE: Duration = Duration::from_millis(250);

/// The least time between two steps, a little under a frame of the clock. What is drawn for a
/// key in between takes none.
const STEP: Duration = Duration::from_millis(30);

/// How much of its color a letter has as it is first shown.
const FIRST: f32 = 0.12;

/// The reply that is being written, as it was last drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Written {
    /// The number of its block.
    pub(super) block: usize,
    /// How many letters of it are laid out.
    pub(super) letters: usize,
}

#[derive(Default)]
pub(super) struct Fade {
    of: Option<Written>,
    /// Where the transcript ended on the last draw. A reply after it is a new one.
    end: Option<usize>,
    /// The letters that have come and may not be shown yet, with when they came.
    came: VecDeque<(Instant, usize)>,
    shown: usize,
    /// The letters that are fading in, with when they were first shown.
    fading: VecDeque<(Instant, usize)>,
    stepped: Option<Instant>,
}

impl Fade {
    /// Take in the reply as it is laid out `now`, in a transcript of `end` blocks.
    pub(super) fn follow(&mut self, written: Option<Written>, end: usize, now: Instant) {
        let before = self.end.replace(end);
        let Some(written) = written else {
            self.rests();
            return;
        };
        let known = self.of.filter(|of| of.block == written.block);
        let had = match known {
            Some(of) => of.letters,
            None => {
                self.rests();
                // One that was there before this looked is read already.
                self.shown = match before.is_some_and(|before| written.block >= before) {
                    true => 0,
                    false => written.letters,
                };
                self.shown
            }
        };
        self.of = Some(written);
        self.shown = self.shown.min(written.letters);
        if written.letters > had {
            self.came.push_back((now, written.letters - had));
        }
        self.step(now);
    }

    fn rests(&mut self) {
        *self = Self {
            end: self.end,
            ..Self::default()
        };
    }

    fn step(&mut self, now: Instant) {
        while (self.fading.front()).is_some_and(|(since, _)| now.duration_since(*since) >= FADE) {
            self.fading.pop_front();
        }
        while (self.came.front()).is_some_and(|(since, _)| now.duration_since(*since) >= LATEST) {
            self.came.pop_front();
        }
        let early = |last| now.duration_since(last) < STEP;
        if self.stepped.is_some_and(early) {
            return;
        }
        let left = self.letters() - self.shown;
        if left == 0 {
            return;
        }
        self.stepped = Some(now);
        let may_wait: usize = self.came.iter().map(|(_, letters)| letters).sum();
        let shows = left.div_ceil(5).max(left.saturating_sub(may_wait));
        self.shown += shows;
        self.fading.push_back((now, shows));
    }

    fn letters(&self) -> usize {
        self.of.map_or(0, |of| of.letters)
    }

    /// Whether the next frame shows more than this one, though nothing came.
    pub(super) fn goes_on(&self) -> bool {
        self.shown < self.letters() || !self.fading.is_empty()
    }

    /// How much of its color the letter has that is the `nth` from the end, and `None` for one
    /// that is not shown yet.
    fn strength(&self, nth: usize, now: Instant) -> Option<f32> {
        let mut before = self.letters() - self.shown;
        if nth < before {
            return None;
        }
        for (since, letters) in self.fading.iter().rev() {
            before += letters;
            if nth < before {
                let age = now.duration_since(*since).as_secs_f32() / FADE.as_secs_f32();
                return Some((FIRST + (1.0 - FIRST) * age).min(1.0));
            }
        }
        Some(1.0)
    }

    /// Paint the end of the reply, whose rows are `area` of `buffer`, over a page of `page`.
    pub(super) fn paint(&self, buffer: &mut Buffer, area: Rect, page: Rgb, now: Instant) {
        if !self.goes_on() {
            return;
        }
        let changing: usize = self.fading.iter().map(|(_, letters)| letters).sum();
        let changing = self.letters() - self.shown + changing;
        let mut letters = 0;
        for y in area.rows().rev().map(|row| row.y) {
            for x in (area.left()..area.right()).rev() {
                let Some(cell) = buffer.cell_mut((x, y)) else {
                    continue;
                };
                if is_letter(cell) {
                    letters += 1;
                } else if is_frame(cell) {
                    continue;
                }
                if letters > changing {
                    return;
                }
                match self.strength(letters.saturating_sub(1), now) {
                    None => {
                        cell.set_symbol(" ");
                        cell.underline_color = Color::Reset;
                        cell.modifier.remove(Modifier::UNDERLINED);
                    }
                    Some(strength) => fade(cell, strength, page),
                }
            }
        }
    }
}

/// Whether a cell holds what is counted. Spaces and punctuation go with the letter after them.
fn is_letter(cell: &Cell) -> bool {
    cell.symbol().starts_with(char::is_alphanumeric)
}

/// Whether a cell is of the frame of a table or of code, which stands at once.
fn is_frame(cell: &Cell) -> bool {
    cell.symbol()
        .starts_with(|c| ('\u{2500}'..='\u{257f}').contains(&c))
}

/// How many letters `line` has, as [`Fade`] counts them.
pub(super) fn letters(line: &ratatui::text::Line<'_>) -> usize {
    let spans = line.spans.iter();
    spans
        .flat_map(|span| span.content.chars())
        .filter(|letter| letter.is_alphanumeric())
        .count()
}

/// Leave `strength` of the cell's color over what is behind it.
pub(crate) fn fade(cell: &mut Cell, strength: f32, page: Rgb) {
    let behind = match cell.bg {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => page,
    };
    if let Color::Rgb(r, g, b) = cell.fg {
        cell.fg = mixed((r, g, b), behind, strength);
    }
}

/// `strength` of `tone`, and the rest of `page`.
pub(crate) fn mixed(tone: Rgb, page: Rgb, strength: f32) -> Color {
    let part = |tone: u8, page: u8| {
        (f32::from(page) + (f32::from(tone) - f32::from(page)) * strength).round() as u8
    };
    Color::Rgb(
        part(tone.0, page.0),
        part(tone.1, page.1),
        part(tone.2, page.2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Rgb = (0, 0, 0);
    const INK: Color = Color::Rgb(200, 200, 200);

    /// A reply whose letters come at `came`, by milliseconds, drawn on every frame.
    fn shown(came: &[(u64, usize)], until: u64) -> Vec<(u64, usize)> {
        let start = Instant::now();
        let mut fade = Fade::default();
        fade.follow(None, 1, start);
        let mut shown = Vec::new();
        for ms in (0..until).step_by(33) {
            let letters = came
                .iter()
                .filter(|(at, _)| *at <= ms)
                .map(|(_, n)| n)
                .sum();
            let now = start + Duration::from_millis(ms);
            fade.follow(Some(Written { block: 1, letters }), 2, now);
            shown.push((ms, fade.shown));
        }
        shown
    }

    #[test]
    fn a_piece_comes_in_over_several_frames_and_is_there_in_time() {
        let shown = shown(&[(0, 100)], 400);
        assert_eq!(shown[0], (0, 20));
        assert!(
            shown.windows(2).all(|pair| pair[0].1 <= pair[1].1),
            "{shown:?}"
        );
        let (last, _) = *shown
            .iter()
            .find(|(_, letters)| *letters == 100)
            .expect("all of it");
        assert!((99..=165).contains(&last), "{shown:?}");
    }

    #[test]
    fn a_reply_that_was_there_before_is_not_shown_again() {
        let mut fade = Fade::default();
        let now = Instant::now();
        fade.follow(
            Some(Written {
                block: 4,
                letters: 50,
            }),
            5,
            now,
        );
        assert!(!fade.goes_on());
        fade.follow(
            Some(Written {
                block: 4,
                letters: 60,
            }),
            5,
            now,
        );
        assert!(fade.goes_on(), "what comes from then on fades in");
        assert_eq!(fade.shown, 52);
    }

    #[test]
    fn marks_that_go_away_as_they_close_take_no_word_back() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut fade = Fade::default();
        fade.follow(None, 1, start);
        fade.follow(
            Some(Written {
                block: 1,
                letters: 30,
            }),
            2,
            start,
        );
        fade.follow(
            Some(Written {
                block: 1,
                letters: 30,
            }),
            2,
            at(150),
        );
        assert_eq!(fade.shown, 30);
        fade.follow(
            Some(Written {
                block: 1,
                letters: 8,
            }),
            2,
            at(180),
        );
        assert_eq!(fade.shown, 8);
    }

    #[test]
    fn letters_are_hidden_then_dim_then_in_their_own_color() {
        let start = Instant::now();
        let mut fade = Fade::default();
        fade.follow(None, 1, start);
        fade.follow(
            Some(Written {
                block: 1,
                letters: 10,
            }),
            2,
            start,
        );
        let area = Rect::new(0, 0, 13, 1);
        let drawn = |fade: &Fade, now| {
            let mut buffer = Buffer::empty(area);
            buffer.set_string(0, 0, "ab, cd efghij", INK);
            fade.paint(&mut buffer, area, PAGE, now);
            buffer
        };
        let first = drawn(&fade, start);
        let text: String = first.content.iter().map(Cell::symbol).collect();
        assert_eq!(text, "ab           ");
        assert_eq!(first[(0, 0)].fg, Color::Rgb(24, 24, 24));

        for ms in (33..500).step_by(33) {
            let now = start + Duration::from_millis(ms);
            fade.follow(
                Some(Written {
                    block: 1,
                    letters: 10,
                }),
                2,
                now,
            );
        }
        assert!(!fade.goes_on());
        let last = drawn(&fade, start + Duration::from_millis(500));
        assert!(last.content.iter().all(|cell| cell.fg == INK));
    }
}
