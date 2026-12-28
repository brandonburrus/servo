//! What the owner reads before they answer a question: a page over the conversation, with
//! the choices under it.
//!
//! What is asked for is on the page, so only the last choice, which changes nothing, can be
//! taken before the end of it was on screen.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::Span;
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::PagePart;
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::protocol::{QuestionLine, QuestionPage};

use super::lay::{Layout, Read, Strip, Way, ink};
use super::question::way;
use crate::app::permission::spell::spell_lines;
use crate::keymap::{By, Context, Keymap, Scroll};
use crate::list::{self, cells, fit};
use crate::markdown::Chrome;
use crate::pager::{one_line, wrap};
use crate::palette_style::PaletteStyle;

/// What is said beside the choices that are held back.
const FIRST: &str = "↓ Read to the end first";

/// The text of a page, and how far it was read.
pub(crate) struct ReadFirst {
    path: Vec<String>,
    /// What to draw, in order: parts for the page's own layout, or lines of a change.
    pieces: Vec<Piece>,
    choices: Vec<String>,
    pick: Cell<usize>,
    scroll: Cell<usize>,
    furthest: Cell<usize>,
    room: Cell<usize>,
    read: Cell<bool>,
    /// The cells of the screen that hold a choice.
    spots: RefCell<Vec<(Rect, usize)>>,
}

enum Piece {
    Parts(Read),
    Change(Vec<(Role, String)>),
}

impl ReadFirst {
    /// `page`, with `choices` under it. The last one changes nothing, and is selected.
    pub(crate) fn of(mut page: QuestionPage, choices: Vec<String>) -> Self {
        page.texts_mut().for_each(spell_lines);
        let mut pieces = Vec::new();
        let mut parts = Vec::new();
        if !page.about.is_empty() {
            parts.push(PagePart::note(page.about));
        }
        for section in page.sections {
            if !section.title.is_empty() {
                parts.push(PagePart::heading(section.title));
            }
            for line in section.lines {
                let (role, sign, text) = match line {
                    QuestionLine::Added { text } => (Role::User, '+', text),
                    QuestionLine::Removed { text } => (Role::Alert, '-', text),
                    other => {
                        parts.push(part(other));
                        continue;
                    }
                };
                if !parts.is_empty() {
                    pieces.push(Piece::Parts(Read::of(std::mem::take(&mut parts))));
                }
                let line = (role, format!("{sign} {text}"));
                match pieces.last_mut() {
                    Some(Piece::Change(lines)) => lines.push(line),
                    _ => pieces.push(Piece::Change(vec![line])),
                }
            }
        }
        if !parts.is_empty() {
            pieces.push(Piece::Parts(Read::of(parts)));
        }
        Self {
            path: page.path.iter().map(|step| one_line(step)).collect(),
            pieces,
            pick: Cell::new(choices.len().saturating_sub(1)),
            choices,
            scroll: Cell::new(0),
            furthest: Cell::new(0),
            room: Cell::new(1),
            read: Cell::new(false),
            spots: RefCell::default(),
        }
    }

    /// Whether the end of it was on screen.
    pub(crate) fn is_read(&self) -> bool {
        self.read.get()
    }

    /// The choice that is selected.
    pub(crate) fn pick(&self) -> usize {
        self.pick.get()
    }

    /// Whether the choice at `pick` can be taken by now.
    fn takes(&self, pick: usize) -> bool {
        pick + 1 == self.choices.len() || self.is_read()
    }

    /// Select the choice after or before that can be taken, stopping at the ends.
    fn step(&self, on: bool) {
        let pick = self.pick.get();
        let mut others = 0..self.choices.len();
        let next = match on {
            true => others.find(|at| *at > pick && self.takes(*at)),
            false => others.rfind(|at| *at < pick && self.takes(*at)),
        };
        self.pick.set(next.unwrap_or(pick));
    }

    /// Take a key that neither answers nor refuses. The page takes what moves up and down, so
    /// the choices, which are beside each other, are gone through sideways.
    pub(crate) fn key(&self, keymap: &Keymap, key: &KeyEvent) {
        if let Some(scroll) = keymap.scroll(key, Context::Question) {
            return self.scroll(scroll);
        }
        let held = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if key.modifiers.intersects(held) {
            return;
        }
        let to = |up, by| self.scroll(Scroll { up, by });
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => to(true, By::Line),
            KeyCode::Down | KeyCode::Char('j') => to(false, By::Line),
            KeyCode::Char(' ') => to(false, By::Page),
            KeyCode::Home => to(true, By::End),
            KeyCode::End => to(false, By::End),
            KeyCode::Left | KeyCode::BackTab => self.step(false),
            KeyCode::Right | KeyCode::Tab => self.step(true),
            _ => {}
        }
    }

    /// Take a click. It selects the choice under it, or answers with the one that is selected
    /// already, which is `true`.
    pub(crate) fn click(&self, x: u16, y: u16) -> bool {
        match self.choice_at(x, y).filter(|at| self.takes(*at)) {
            Some(at) => self.pick.replace(at) == at,
            None => false,
        }
    }

    /// The keys worth teaching while it is up, but for those that answer.
    pub(crate) const KEYS: [(&str, &str); 2] = [("↑↓", "Scroll"), ("←→", "Choose")];

    fn scroll(&self, scroll: Scroll) {
        let lines = match scroll.by {
            By::Line => 1,
            By::HalfPage => (self.room.get() / 2).max(1),
            By::Page => self.room.get().saturating_sub(1).max(1),
            By::End => usize::MAX,
        };
        self.scroll_by(!scroll.up, lines);
    }

    /// Whether there was somewhere to go.
    pub(crate) fn scroll_by(&self, down: bool, lines: usize) -> bool {
        let at = self.scroll.get().min(self.furthest.get());
        let to = match down {
            true => at.saturating_add(lines).min(self.furthest.get()),
            false => at.saturating_sub(lines),
        };
        self.scroll.set(to);
        to != at
    }

    /// The choice under a cell of the screen.
    fn choice_at(&self, x: u16, y: u16) -> Option<usize> {
        let spots = self.spots.borrow();
        let mut spots = spots.iter();
        let under = spots.find(|(spot, _)| spot.contains((x, y).into()));
        under.map(|(_, choice)| *choice)
    }

    fn lines(&self, width: usize, palette: &Palette) -> Vec<Vec<Span<'static>>> {
        let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
        for piece in &self.pieces {
            match piece {
                Piece::Parts(read) => {
                    // The heading that begins it stands off from what is before it.
                    let headed = matches!(read.parts.first(), Some(PagePart::Heading { .. }));
                    if headed && lines.last().is_some_and(|line| !line.is_empty()) {
                        lines.push(Vec::new());
                    }
                    let laid = Layout::of(&Way {
                        width,
                        all: false,
                        turned: &HashSet::new(),
                        lines: false,
                        chrome: Chrome::new(palette),
                        read,
                    });
                    lines.extend(laid.lines.into_iter().map(|strip| drawn(strip, palette)));
                }
                Piece::Change(changed) => {
                    for (role, text) in changed {
                        let wrapped = wrap(text, width).into_iter();
                        lines.extend(
                            wrapped.map(|line| vec![Span::styled(line, palette.style(*role))]),
                        );
                    }
                }
            }
        }
        while lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
    }
}

fn part(line: QuestionLine) -> PagePart {
    match line {
        QuestionLine::Field { name, value, warns } => PagePart::Field {
            name,
            value,
            tone: if warns { Role::Warn } else { Role::Prose },
        },
        QuestionLine::Text { text, language } => PagePart::Text {
            text,
            marker: None,
            language,
        },
        QuestionLine::Note { text } => PagePart::note(text),
        // What this version does not know is said to be missing, and never left out.
        _ => PagePart::Field {
            name: "Not shown".to_owned(),
            value: "This terminal is older than the session, and cannot show this line".to_owned(),
            tone: Role::Warn,
        },
    }
}

fn drawn(strip: Strip, palette: &Palette) -> Vec<Span<'static>> {
    let spans = strip.into_iter().map(|(text, how)| {
        let style = match (how.drawn, how.bold) {
            (Some(drawn), _) => drawn,
            (None, bold) => {
                let style = palette.style(ink(how.role).role);
                match bold {
                    true => style.add_modifier(Modifier::BOLD),
                    false => style,
                }
            }
        };
        Span::styled(text, style)
    });
    spans.collect()
}

/// Draw `reading` in `area`, with the choices under it. They are dim while it is not `ready`
/// for an answer.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    reading: &ReadFirst,
    ready: bool,
    palette: &Palette,
) {
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let (width, height) = (area.width as usize, area.height as usize);
    let inner = width.saturating_sub(4);
    // The two edges, the path, the choices, and a line over and under the text.
    let room = height.saturating_sub(6);
    if inner < 8 || room == 0 {
        // Nothing of it is read here, so nothing but the last choice can be taken.
        let small = fit("Make the window larger to read this", width);
        frame.render_widget(Paragraph::new(small), area);
        return;
    }
    let text = reading.lines(inner, palette);
    let all = text.len();
    let furthest = all.saturating_sub(room);
    let first = reading.scroll.get().min(furthest);
    reading.scroll.set(first);
    reading.furthest.set(furthest);
    reading.room.set(room);
    if first == furthest {
        reading.read.set(true);
    }

    let faint = palette.style(Role::Faint);
    let rule = || vec![Span::styled("─".repeat(inner), faint)];
    let mut lines = vec![
        list::edge('╭', '╮', width, palette.style(Role::Dim)),
        list::row(
            width,
            way(&reading.path, inner, palette),
            Vec::new(),
            false,
            palette,
        ),
        list::row(width, rule(), Vec::new(), false, palette),
    ];
    for line in text.into_iter().skip(first).take(room) {
        lines.push(list::row(width, line, Vec::new(), false, palette));
    }
    while lines.len() < 3 + room {
        lines.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    lines.push(list::row(width, rule(), Vec::new(), false, palette));

    let y = area.y + lines.len() as u16;
    let choices = &reading.choices;
    let pick = reading.pick();
    let last = choices.len().saturating_sub(1);
    let mut spots = Vec::new();
    let mut asked = Vec::new();
    let mut used = 0;
    for (at, choice) in choices.iter().enumerate() {
        let label = fit(
            &format!(" {} ", one_line(choice)),
            inner.saturating_sub(used),
        );
        let taken = cells(&label);
        let held = at < last && !reading.is_read();
        let mut style = palette.style(if held || !ready {
            Role::Faint
        } else {
            Role::Prose
        });
        if at == pick {
            style = style.patch(palette.style(Role::Selected));
        }
        if !held {
            let x = area.x + 2 + used as u16;
            spots.push((Rect::new(x, y, taken as u16, 1), at));
        }
        asked.push(Span::styled(label, style));
        asked.push(Span::raw("  "));
        used += taken + 2;
    }
    if !reading.is_read() && used + cells(FIRST) <= inner {
        asked.push(Span::styled(FIRST, palette.style(Role::Dim)));
    }
    lines.push(list::row(width, asked, Vec::new(), false, palette));
    let range = (all > room).then(|| format!("{}–{} of {all}", first + 1, (first + room).min(all)));
    lines.push(list::bottom(width, range, palette));
    lines.truncate(height);
    frame.render_widget(Paragraph::new(lines), area);
    *reading.spots.borrow_mut() = spots;
}

#[cfg(test)]
mod tests;
