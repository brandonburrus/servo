//! The box over a full page that lists its keys, which `?` shows, and the letter that leaves
//! a page.
//!
//! Both are what readers and pagers in a terminal have taught for decades, so they are fixed.
//! A letter is a key only where none is typed: in a search or a note it is text.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::PageKey;
use servo_agent_plugin_sdk::palette::{Palette, Role};

use crate::app::{App, Front};
use crate::keymap::{Context, DEFS, KeyAction, Keymap};
use crate::list::{fit, seam};
use crate::palette_style::PaletteStyle;

/// The widest that what a key does is drawn.
const WORDS: usize = 44;

/// Keys as they are drawn, and what they do.
pub(crate) type Listed = (String, String);

impl App {
    /// Whether a full page is in front and a letter typed now is a key of it.
    pub(crate) fn on_a_page(&self) -> bool {
        use crate::app::modal::Shown;
        match self.front() {
            Front::Diff => self.diff.as_ref().is_some_and(|screen| {
                use crate::diff::Mode;
                !matches!(screen.mode(), Mode::Finding | Mode::Writing)
            }),
            Front::Cost | Front::Usage => true,
            Front::Agents => {
                let list = self.agents.as_ref().and_then(|screen| screen.list());
                list.is_some_and(crate::pager::Pager::takes_letters)
            }
            Front::Sessions => self.sessions.as_ref().is_some_and(|screen| {
                use crate::sessions::Mode;
                matches!(screen.mode(), Mode::List { .. } | Mode::Reading)
            }),
            Front::Modal if self.modal_seen() == Some(true) => match self.shown() {
                Some(Shown::Page { pager, .. }) => pager.takes_letters(),
                Some(Shown::Keybinds { editor, .. }) => {
                    editor.mode() == crate::keybinds::Mode::Browse && !editor.searching()
                }
                Some(Shown::Help { screen, .. }) => {
                    !matches!(screen.mode(), crate::help::Mode::Search { .. })
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The set of keys that the page in front has in the keymap, when it has one.
    fn page_context(&self) -> Option<Context> {
        match self.front() {
            Front::Diff => Some(Context::Diff),
            Front::Cost => Some(Context::Cost),
            Front::Usage => Some(Context::Usage),
            Front::Sessions => Some(Context::Sessions),
            Front::Agents => Some(Context::Agents),
            _ => None,
        }
    }

    /// Whether the page in front has a use of its own for the letter.
    fn page_has(&self, letter: char) -> bool {
        use crate::app::modal::Shown;
        let key = KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE);
        let bound = self
            .page_context()
            .into_iter()
            .chain([Context::Transcript])
            .any(|context| self.keymap.runs(context, &key));
        let pager = match self.shown() {
            Some(Shown::Page { pager, .. }) => Some(&**pager),
            _ => self.agents.as_ref().and_then(|screen| screen.list()),
        };
        bound || pager.is_some_and(|pager| pager.has(PageKey::Letter(letter)))
    }

    /// Whether what is in front has a use of its own for `key`, which may be any while the
    /// person chooses one.
    pub(crate) fn has_its_own(&self, key: &KeyEvent) -> bool {
        use crate::app::modal::Shown;
        let chooses = match self.shown() {
            Some(Shown::Keybinds { editor, .. }) => editor.mode() != crate::keybinds::Mode::Browse,
            _ => false,
        };
        let context = self.page_context();
        chooses || context.is_some_and(|context| self.keymap.runs(context, key))
    }

    /// Take a key for the box that lists the keys. `None` when it was one, and otherwise the
    /// key that the page is to hear.
    pub(crate) fn page_key(&mut self, key: KeyEvent) -> Option<KeyEvent> {
        // It goes with the first key, whichever that is, and with the page.
        if std::mem::take(&mut self.keys_shown) && self.on_a_page() {
            return None;
        }
        let held = key.modifiers.difference(KeyModifiers::SHIFT);
        let KeyCode::Char(letter @ ('q' | '?')) = key.code else {
            return Some(key);
        };
        if !held.is_empty() || !self.on_a_page() || self.page_has(letter) {
            return Some(key);
        }
        if letter == '?' {
            self.keys_shown = key.kind != KeyEventKind::Repeat;
            return None;
        }
        Some(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
    }

    /// The keys of the page in front, while the person asked for them.
    pub(crate) fn listed_keys(&self, taught: impl FnOnce() -> Vec<Listed>) -> Option<Vec<Listed>> {
        if !self.keys_shown || !self.on_a_page() {
            return None;
        }
        let keymap = &self.keymap;
        let close = |action| {
            use KeyAction::{CostClose, DiffClose, SessionsClose, UsageClose};
            matches!(action, CostClose | DiffClose | SessionsClose | UsageClose)
        };
        let mut rows = match self.page_context() {
            // The list of agents is a page like those of commands.
            Some(Context::Agents) | None => taught(),
            Some(context) => DEFS
                .iter()
                .filter(|def| def.context == context && !close(def.action))
                .filter_map(|def| Some((drawn(keymap, def.action)?, def.label.to_owned())))
                .collect(),
        };
        // What goes back is told once, at the end.
        rows.retain(|(keys, _)| keys != "Esc");
        for (up, down, what) in [
            (KeyAction::PageUp, KeyAction::PageDown, "Scroll a page"),
            (
                KeyAction::ScrollHalfPageUp,
                KeyAction::ScrollHalfPageDown,
                "Scroll half a page",
            ),
        ] {
            let keys = [up, down].into_iter().filter_map(|it| keymap.first(it));
            let keys: Vec<String> = keys.map(|key| key.caps().join("+")).collect();
            if !keys.is_empty() {
                rows.push((keys.join(" "), what.to_owned()));
            }
        }
        rows.push(("Esc q".to_owned(), "Go back".to_owned()));
        Some(rows)
    }
}

fn drawn(keymap: &Keymap, action: KeyAction) -> Option<String> {
    let keys = keymap.keys(action).iter().map(|key| key.caps().join("+"));
    let keys: Vec<String> = keys.collect();
    (!keys.is_empty()).then(|| keys.join(" "))
}

/// Draw the box in the middle of `area`.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, rows: &[Listed], palette: &Palette) {
    let cells = |text: &str| Span::raw(text).width();
    let longest = |of: fn(&Listed) -> &str| rows.iter().map(|row| cells(of(row))).max();
    let keys = longest(|row| &row.0).unwrap_or_default();
    let words = longest(|row| &row.1).unwrap_or_default().min(WORDS);
    // An edge and a cell of air at each side, and two between the columns.
    let width = (keys + words + 6).min(usize::from(area.width));
    let height = (rows.len() + 2).min(usize::from(area.height));
    if width < keys + 10 || height < 3 {
        return;
    }
    let words = width - keys - 6;
    let at = Rect {
        x: area.x + (area.width - width as u16) / 2,
        y: area.y + (area.height - height as u16) / 2,
        width: width as u16,
        height: height as u16,
    };
    let edge = palette.style(Role::Dim);
    let title = vec![Span::styled(" Keys ", palette.style(Role::Prose))];
    let mut lines = vec![seam('╭', '╮', title, Vec::new(), width, palette)];
    // The way back stays when there is no room for all of them.
    let fits = height - 2;
    let (last, rest) = rows.split_last().expect("there is always a way back");
    for (named, what) in rest.iter().take(fits - 1).chain([last]) {
        let what = fit(what, words);
        let pad = words - cells(&what);
        lines.push(Line::from(vec![
            Span::styled("│ ", edge),
            Span::styled(format!("{named:<keys$}  "), palette.style(Role::Accent)),
            Span::styled(what, palette.style(Role::Prose)),
            Span::styled(format!("{} │", " ".repeat(pad)), edge),
        ]));
    }
    lines.push(seam('╰', '╯', Vec::new(), Vec::new(), width, palette));
    frame.render_widget(Clear, at);
    // Clearing puts back the terminal's own background, which would leave a hole in a page
    // the theme paints.
    frame.buffer_mut().set_style(at, palette.page_style());
    frame.render_widget(Paragraph::new(lines), at);
}

#[cfg(test)]
mod tests;
