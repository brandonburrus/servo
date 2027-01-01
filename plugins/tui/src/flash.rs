//! The short light on what the person just copied or jumped to.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use servo_agent_plugin_sdk::Rgb;

use crate::app::{App, Spot};
use crate::view::mixed;

/// How long the light takes to go.
const GOES: Duration = Duration::from_millis(450);

/// How much of its tone is in the first frame, over the page or the band under the cursor.
const FULL: f32 = 0.34;

/// What lights up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lit {
    /// All of an item, which was copied.
    Item(Spot),
    /// The words that were looked for, where the view went.
    Match,
    /// The code in a reply that was copied.
    Code { block: usize, tag: Rgb },
}

/// A light that is on, for a draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Flash {
    pub(crate) lit: Lit,
    /// How much of the tone there is.
    pub(crate) share: f32,
}

impl Flash {
    /// The fill over `behind`.
    pub(crate) fn over(self, behind: Color, page: Rgb, tone: Rgb) -> Color {
        let behind = match behind {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => page,
        };
        mixed(tone, behind, self.share)
    }

    /// Light the rows of `area` that `is_lit` says.
    pub(crate) fn paint(
        self,
        buffer: &mut Buffer,
        area: Rect,
        page: Rgb,
        tone: Rgb,
        is_lit: impl Fn(usize) -> bool,
    ) {
        for y in (area.y..area.bottom()).filter(|y| is_lit((y - area.y) as usize)) {
            for x in area.x..area.right() {
                let cell = &mut buffer[(x, y)];
                cell.bg = self.over(cell.bg, page, tone);
            }
        }
    }
}

impl App {
    /// Light `lit` up, where the terminal can and motion is wanted.
    pub(crate) fn flashes(&mut self, lit: Lit) {
        let fades = self.look.motion && self.palette.ground().is_some();
        self.flash = fades.then(|| (lit, Instant::now()));
    }

    /// The light as it is now.
    pub(crate) fn flash(&self) -> Option<Flash> {
        let (lit, since) = self.flash?;
        let left = 1.0 - since.elapsed().as_secs_f32() / GOES.as_secs_f32();
        (left > 0.0).then_some(Flash {
            lit,
            share: FULL * left,
        })
    }

    /// Let the light go on fading. Says whether that changes what is drawn.
    pub(crate) fn flash_goes(&mut self) -> bool {
        let on = self.flash.is_some();
        if self.flash().is_none() {
            self.flash = None;
        }
        // The frame after the last one is drawn too, without the light.
        on
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use servo_agent_plugin_sdk::{TranscriptVerbosity, TurnReason};

    use super::*;
    use crate::app::log::{Log, opened};

    fn drawn(app: &mut App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
        let mut settled = crate::view::Settled::default();
        terminal
            .draw(|frame| settled = crate::view::draw(frame, &crate::view::View::from(&*app)))
            .unwrap();
        app.settle(settled);
        terminal.backend().buffer().clone()
    }

    /// The fills under `words`, one for each cell of them.
    fn under(buffer: &Buffer, words: &str) -> Vec<Color> {
        for y in 0..buffer.area.height {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            if let Some(at) = row.find(words) {
                let from = row[..at].chars().count() as u16;
                let cells = from..from + words.chars().count() as u16;
                return cells.map(|x| buffer[(x, y)].bg).collect();
            }
        }
        panic!("{words} is not there");
    }

    fn reading() -> App {
        let mut log = Log::default();
        for words in ["one", "two", "three"] {
            log.turn(words)
                .reply(None, &format!("The answer to {words}."), &[])
                .turn_ends(words, TurnReason::Completed);
        }
        let mut app = opened(log.from(1), TranscriptVerbosity::Condensed);
        app.look.motion = true;
        drawn(&mut app);
        press(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
        app
    }

    fn press(app: &mut App, code: KeyCode, held: KeyModifiers) {
        app.key(KeyEvent::new(code, held));
        drawn(app);
    }

    fn goes_out(app: &mut App) {
        app.flash = app.flash.map(|(lit, since)| (lit, since - GOES));
        assert!(app.flash_goes(), "the frame without it is drawn");
        assert!(!app.flash_goes());
    }

    #[test]
    fn what_was_copied_lights_up_and_the_light_goes() {
        let mut app = reading();
        let before = under(&drawn(&mut app), "The answer to three.");
        press(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
        let lit = under(&drawn(&mut app), "The answer to three.");
        assert!(lit.iter().zip(&before).all(|(lit, before)| lit != before));
        let other = under(&drawn(&mut app), "The answer to two.");
        assert!(!other.contains(&lit[0]), "only what was copied");
        goes_out(&mut app);
        assert_eq!(under(&drawn(&mut app), "The answer to three."), before);
    }

    #[test]
    fn only_the_words_looked_for_light_up_where_the_view_goes() {
        let mut app = reading();
        for ch in "/answer".chars() {
            press(&mut app, KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert_eq!(app.flash, None, "not on every letter that is typed");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('N'), KeyModifiers::NONE);
        let buffer = drawn(&mut app);
        let row = under(&buffer, "The answer to two.");
        assert_ne!(row[4], row[0]);
        assert!(row[4..10].iter().all(|cell| *cell == row[4]), "{row:?}");
        assert_eq!(row[11], row[0]);
        let other = under(&buffer, "The answer to three.");
        assert_eq!(other[4], other[0], "the other matches stay as they are");
        goes_out(&mut app);
    }

    #[test]
    fn nothing_lights_up_without_motion_or_exact_tones() {
        let mut app = reading();
        app.look.motion = false;
        app.flashes(Lit::Match);
        assert_eq!(app.flash, None);
    }
}
