//! A line that is typed in on a page.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::{Palette, Role};

use crate::list::{cells, fit};
use crate::pager::one_line;
use crate::palette_style::PaletteStyle;

/// What is being typed, and where in it the next letter goes.
#[derive(Default)]
pub(super) struct Typing {
    pub(super) text: String,
    at: usize,
    hint: String,
    secret: bool,
}

impl Typing {
    /// A line that holds `text`, with the cursor at its end, and says `hint` while it is empty.
    pub(super) fn new(text: &str, hint: &str, secret: bool) -> Self {
        let text = one_line(text);
        Self {
            at: text.len(),
            text,
            hint: one_line(hint),
            secret,
        }
    }

    fn before(&self) -> usize {
        let last = self.text[..self.at].char_indices().next_back();
        last.map_or(0, |(at, _)| at)
    }

    fn after(&self) -> usize {
        let next = self.text[self.at..].chars().next();
        self.at + next.map_or(0, char::len_utf8)
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.at, text);
        self.at += text.len();
    }

    pub(super) fn paste(&mut self, text: &str) {
        self.insert(&one_line(text.trim_end_matches('\n')));
    }

    /// The word before the cursor and the spaces after it.
    fn word(&self) -> usize {
        let before = self.text[..self.at].trim_end();
        let space = before.char_indices().rfind(|(_, ch)| ch.is_whitespace());
        space.map_or(0, |(at, ch)| at + ch.len_utf8())
    }

    /// Change what is typed. `false` when the key does not.
    pub(super) fn key(&mut self, key: &KeyEvent, ctrl: bool, plain: bool) -> bool {
        match key.code {
            KeyCode::Char('u') if ctrl => {
                self.text.drain(..self.at);
                self.at = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let from = self.word();
                self.text.drain(from..self.at);
                self.at = from;
            }
            KeyCode::Char('a') if ctrl => self.at = 0,
            KeyCode::Char('e') if ctrl => self.at = self.text.len(),
            KeyCode::Char(ch) if plain => self.insert(ch.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace => {
                let from = self.before();
                self.text.drain(from..self.at);
                self.at = from;
            }
            KeyCode::Delete => {
                let to = self.after();
                self.text.drain(self.at..to);
            }
            KeyCode::Left => self.at = self.before(),
            KeyCode::Right => self.at = self.after(),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = self.text.len(),
            _ => return false,
        }
        true
    }

    /// The line, with its cursor in view while it is typed in.
    pub(super) fn line(&self, on: bool, width: usize, palette: &Palette) -> Vec<Span<'static>> {
        let mark = Span::styled("› ", palette.style(Role::Accent));
        let caret = match on {
            true => Span::styled("▏", palette.style(Role::Prose)),
            false => Span::raw(""),
        };
        let room = width.saturating_sub(4);
        if self.text.is_empty() {
            let hint = Span::styled(fit(&self.hint, room), palette.style(Role::Faint));
            return vec![mark, caret, hint];
        }
        let hidden = |text: &str| "•".repeat(text.chars().count());
        let (before, after) = self.text.split_at(self.at);
        let (before, after) = match self.secret {
            true => (hidden(before), hidden(after)),
            false => (one_line(before), one_line(after)),
        };
        // The end of what is before the cursor, and what is left of the room after it.
        let mut shown = String::new();
        for (at, _) in before.char_indices().chain([(before.len(), ' ')]) {
            shown = before[at..].to_owned();
            if cells(&shown) <= room {
                break;
            }
        }
        let after = fit(&after, room - cells(&shown).min(room));
        let prose = palette.style(Role::Prose);
        vec![
            mark,
            Span::styled(shown, prose),
            caret,
            Span::styled(after, prose),
        ]
    }
}
