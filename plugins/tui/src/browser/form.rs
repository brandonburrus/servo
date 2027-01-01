//! Several things to set at once: what to pick, lines to type in, settings to turn on or off,
//! and one with several values.
//!
//! The settings stand beside what is picked. Where there is no room for both, they take the
//! place of the list, which then only names them.

use std::cell::RefCell;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{BrowserCell, PageFilled, PageForm};

use crate::list::{GAP, cells, fit};
use crate::pager::{one_line, wrap};
use crate::palette_style::PaletteStyle;

use super::typing::Typing;

/// The least width that shows the settings beside the list.
const BESIDE: usize = 96;

/// The widest the settings are. Lines longer than this are hard to read.
const WIDEST: usize = 76;

const ON: &str = "✓";
const OFF: &str = "○";

type Row = Vec<Span<'static>>;

/// Where in a form a person is, and what a click can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Item(usize),
    Field(usize),
    Switch(usize),
    /// The line with the values, and one of them where the click was on it.
    Levels(Option<usize>),
}

/// What a key came to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Pressed {
    Changed,
    /// It would have done something, and why it did not.
    Refused(String),
    Ignored,
}

pub(super) struct Form {
    form: PageForm,
    /// What is typed in each of its lines.
    typed: Vec<Typing>,
    at: Spot,
    /// Where the person was in the settings, which the way back to them goes to.
    setting: Spot,
    /// Each line's stretches that a click can be on: the line, the first cell, and how many.
    laid: RefCell<Vec<(usize, usize, usize, Spot)>>,
    /// The same on the screen.
    spots: RefCell<Vec<(Rect, Spot)>>,
}

impl Form {
    pub(super) fn new(mut form: PageForm) -> Self {
        for item in &mut form.items {
            item.name.text = one_line(&item.name.text);
            item.text = one_line(&item.text);
            item.note = one_line(&item.note);
        }
        for switch in &mut form.switches {
            switch.label = one_line(&switch.label);
        }
        form.level = form.level.min(form.levels.len().saturating_sub(1));
        for field in &mut form.fields {
            field.name = one_line(&field.name);
        }
        let setting = match (form.fields.len(), form.switches.is_empty()) {
            (0, true) => Spot::Levels(None),
            (0, false) => Spot::Switch(0),
            (count, _) => Spot::Field(form.field.min(count - 1)),
        };
        let fields = form.fields.iter();
        let typed = fields.map(|field| Typing::new(&field.text, &field.example, false));
        Self {
            at: match form.items.is_empty() {
                true => setting,
                false => Spot::Item(0),
            },
            setting,
            typed: typed.collect(),
            form,
            laid: RefCell::default(),
            spots: RefCell::default(),
        }
    }

    fn has_settings(&self) -> bool {
        !self.form.fields.is_empty()
            || !self.form.switches.is_empty()
            || !self.form.levels.is_empty()
    }

    /// Whether letters are for a line of it.
    pub(super) fn is_typed_in(&self) -> bool {
        matches!(self.at, Spot::Field(_))
    }

    /// Whether `Enter` leaves the form, and does not go to the next line.
    pub(super) fn is_last(&self) -> bool {
        !self.is_typed_in() || self.stops().last() == Some(&self.at)
    }

    /// Go from a line that is typed in to what is after it, if there is something.
    pub(super) fn goes_on(&mut self) -> bool {
        let goes = !self.is_last();
        if goes {
            self.step(true);
        }
        goes
    }

    /// Put `text` in the line that the person is on, if it is one to type in.
    pub(super) fn paste(&mut self, text: &str) -> bool {
        match self.at {
            Spot::Field(at) => {
                self.typed[at].paste(text);
                true
            }
            _ => false,
        }
    }

    /// Whether the person is in the settings of a form that also has a list.
    pub(super) fn is_in_settings(&self) -> bool {
        !self.form.items.is_empty() && !matches!(self.at, Spot::Item(_))
    }

    /// Whether the settings are drawn in place of the list at `width`.
    pub(super) fn covers_list(&self, width: usize) -> bool {
        self.is_in_settings() && width < BESIDE
    }

    /// Go back from the settings to the list, if there is one to go back to.
    pub(super) fn leaves_settings(&mut self) -> bool {
        let leaves = self.is_in_settings();
        if leaves {
            self.setting = self.at;
            self.at = Spot::Item(0);
        }
        leaves
    }

    /// How many are picked, in words.
    pub(super) fn count(&self) -> Option<String> {
        let picked = self.form.items.iter().filter(|item| item.picked).count();
        (!self.form.items.is_empty()).then(|| format!("{picked} picked"))
    }

    /// Whether the switch at `at` does something, which it does not while its own is off.
    fn is_live(&self, at: usize) -> bool {
        let under = self.form.switches[at].under;
        under
            .and_then(|under| self.form.switches.get(under))
            .is_none_or(|above| above.on)
    }

    fn is_on(&self, at: usize) -> bool {
        self.form.switches.get(at).is_some_and(|switch| switch.on) && self.is_live(at)
    }

    /// What it was left with, or why it cannot be left yet.
    pub(super) fn filled(&self) -> Result<PageFilled, String> {
        let items = self.form.items.iter().enumerate();
        let picked: Vec<usize> = items
            .filter(|(_, item)| item.picked)
            .map(|(at, _)| at)
            .collect();
        if picked.is_empty() && !self.form.items.is_empty() {
            return Err("Pick at least one".to_owned());
        }
        let on = (0..self.form.switches.len()).map(|at| self.is_on(at));
        let typed = self.typed.iter().map(|line| line.text.clone()).collect();
        Ok(PageFilled::new(picked, on.collect(), self.form.level).with_typed(typed))
    }

    pub(super) fn key(&mut self, key: &KeyEvent, ctrl: bool, plain: bool) -> Pressed {
        if let Spot::Field(at) = self.at
            && self.typed[at].key(key, ctrl, plain)
        {
            return Pressed::Changed;
        }
        match key.code {
            KeyCode::Up => self.step(false),
            KeyCode::Down => self.step(true),
            KeyCode::Char('k') if plain => self.step(false),
            KeyCode::Char('j') if plain => self.step(true),
            KeyCode::Char(' ') if plain => return self.press(self.at),
            KeyCode::Left | KeyCode::Right if matches!(self.at, Spot::Levels(_)) => {
                self.turn(key.code == KeyCode::Right);
            }
            KeyCode::Right | KeyCode::Tab
                if matches!(self.at, Spot::Item(_)) && self.has_settings() =>
            {
                self.at = self.setting;
            }
            KeyCode::Left | KeyCode::Tab | KeyCode::BackTab if self.is_in_settings() => {
                self.leaves_settings();
            }
            KeyCode::Tab => self.step(true),
            KeyCode::BackTab => self.step(false),
            _ => return Pressed::Ignored,
        }
        Pressed::Changed
    }

    /// The lines of the list or of the settings, whichever the person is in.
    fn stops(&self) -> Vec<Spot> {
        match self.at {
            Spot::Item(_) => (0..self.form.items.len()).map(Spot::Item).collect(),
            _ => {
                let fields = (0..self.typed.len()).map(Spot::Field);
                let switches = (0..self.form.switches.len()).map(Spot::Switch);
                let levels = (!self.form.levels.is_empty()).then_some(Spot::Levels(None));
                fields.chain(switches).chain(levels).collect()
            }
        }
    }

    /// Go one line on in the list or in the settings, from one end to the other.
    fn step(&mut self, down: bool) {
        let stops = self.stops();
        let at = stops.iter().position(|stop| *stop == self.at).unwrap_or(0);
        let len = stops.len().max(1);
        if let Some(next) = stops.get((at + if down { 1 } else { len - 1 }) % len) {
            self.at = *next;
        }
    }

    /// Go to the value after or before, from one end to the other.
    fn turn(&mut self, on: bool) {
        let len = self.form.levels.len().max(1);
        self.form.level = (self.form.level + if on { 1 } else { len - 1 }) % len;
    }

    fn press(&mut self, spot: Spot) -> Pressed {
        match spot {
            Spot::Item(at) => {
                let item = &mut self.form.items[at];
                item.picked = !item.picked;
            }
            Spot::Switch(at) if !self.is_live(at) => {
                let above = self.form.switches[at].under.unwrap_or_default();
                let above = &self.form.switches[above].label;
                return Pressed::Refused(format!("{above} has to be on for this"));
            }
            Spot::Switch(at) => {
                let switch = &mut self.form.switches[at];
                switch.on = !switch.on;
            }
            Spot::Field(_) => {}
            Spot::Levels(Some(level)) => self.form.level = level,
            Spot::Levels(None) => self.turn(true),
        }
        Pressed::Changed
    }

    /// Take a click. Whether it was on something.
    pub(super) fn click(&mut self, x: u16, y: u16) -> bool {
        let under = {
            let spots = self.spots.borrow();
            let mut spots = spots.iter();
            spots
                .find(|(spot, _)| spot.contains((x, y).into()))
                .map(|(_, spot)| *spot)
        };
        let Some(spot) = under else {
            return false;
        };
        self.at = match spot {
            Spot::Levels(_) => Spot::Levels(None),
            other => other,
        };
        // A click beside the values only goes to their line.
        spot == Spot::Levels(None) || self.press(spot) == Pressed::Changed
    }

    pub(super) fn hints(&self) -> Vec<(String, String)> {
        let hint = |key: &str, verb: &str| (key.to_owned(), verb.to_owned());
        if self.is_typed_in() {
            return match self.stops().len() {
                1 => Vec::new(),
                _ => vec![hint("Tab", "Other line")],
            };
        }
        let mut hints = vec![match self.at {
            Spot::Item(_) => hint("Space", "Pick"),
            Spot::Field(_) | Spot::Switch(_) => hint("Space", "Switch"),
            Spot::Levels(_) => hint("←→", "Choose"),
        }];
        hints.push(match self.at {
            Spot::Item(_) if self.has_settings() => hint("→", "Settings"),
            _ => hint("↑↓", "Move"),
        });
        hints
    }

    /// Its lines at `width`, and the one the person is on. `error` is said under a line that
    /// is typed in.
    pub(super) fn lines(
        &self,
        width: usize,
        error: Option<&str>,
        palette: &Palette,
    ) -> (Vec<Row>, usize) {
        let mut laid = Vec::new();
        let settings_alone = self.form.items.is_empty() || self.covers_list(width);
        let (lines, focus) = if settings_alone {
            self.settings(width.min(WIDEST), 0, error, palette, &mut laid)
        } else if width < BESIDE || !self.has_settings() {
            self.list(width, palette, &mut laid)
        } else {
            let left = width * 58 / 100;
            let divider = left + 1;
            let right = divider + 2;
            let (list, on_item) = self.list(left, palette, &mut laid);
            let room = (width - right).min(WIDEST);
            let (settings, on_setting) = self.settings(room, right, error, palette, &mut laid);
            let mut lines = Vec::new();
            for at in 0..list.len().max(settings.len()) {
                let mut line = list.get(at).cloned().unwrap_or_default();
                let used: usize = line.iter().map(Span::width).sum();
                line.push(Span::raw(" ".repeat(divider.saturating_sub(used))));
                line.push(Span::styled("│ ", palette.style(Role::Faint)));
                line.extend(settings.get(at).cloned().unwrap_or_default());
                lines.push(line);
            }
            let focus = match self.at {
                Spot::Item(_) => on_item,
                _ => on_setting,
            };
            (lines, focus)
        };
        *self.laid.borrow_mut() = laid;
        (lines, focus)
    }

    fn list(
        &self,
        width: usize,
        palette: &Palette,
        laid: &mut Vec<(usize, usize, usize, Spot)>,
    ) -> (Vec<Row>, usize) {
        let ink = |role: Role| palette.style(role);
        let names = self.form.items.iter().map(|item| cells(&item.name.text));
        let names = names.max().unwrap_or(0);
        let mut focus = 0;
        let mut lines = Vec::new();
        for (at, item) in self.form.items.iter().enumerate() {
            let on = self.at == Spot::Item(at);
            if on {
                focus = lines.len();
            }
            let used = 2 + names + GAP;
            let room = width.saturating_sub(used);
            // The note goes first where there is no room for both.
            let noted = cells(&item.note) + GAP;
            let note = match item.note.is_empty() || room < cells(&item.text).min(24) + noted {
                true => String::new(),
                false => item.note.clone(),
            };
            let text = fit(
                &item.text,
                match note.is_empty() {
                    true => room,
                    false => room - noted,
                },
            );
            let pad = room.saturating_sub(cells(&text) + cells(&note));
            let BrowserCell {
                text: name, tone, ..
            } = &item.name;
            let mut line = vec![
                mark(item.picked, palette),
                Span::raw(" "),
                Span::styled(name.clone(), ink(*tone)),
                Span::raw(" ".repeat(names - cells(name) + GAP)),
                Span::styled(text, ink(Role::Prose)),
                Span::raw(" ".repeat(pad)),
                Span::styled(note, ink(Role::Dim)),
            ];
            if on {
                select(&mut line, palette);
            }
            laid.push((lines.len(), 0, width, Spot::Item(at)));
            lines.push(line);
        }
        (lines, focus)
    }

    /// The settings, which begin at the cell `from`.
    fn settings(
        &self,
        width: usize,
        from: usize,
        error: Option<&str>,
        palette: &Palette,
        laid: &mut Vec<(usize, usize, usize, Spot)>,
    ) -> (Vec<Row>, usize) {
        let ink = |role: Role| palette.style(role);
        let mut focus = 0;
        let mut lines: Vec<Row> = Vec::new();
        if !self.form.items.is_empty() {
            let bold = ink(Role::Prose).add_modifier(Modifier::BOLD);
            lines.push(vec![Span::styled("Settings", bold)]);
            for line in wrap(&self.form.note, width) {
                lines.push(vec![Span::styled(line, ink(Role::Dim))]);
            }
            lines.push(Vec::new());
        }
        let names = self.form.fields.iter().map(|field| cells(&field.name));
        let names = names.max().unwrap_or(0).min(width / 2);
        for (at, field) in self.form.fields.iter().enumerate() {
            let on = self.at == Spot::Field(at);
            if on {
                focus = lines.len();
            }
            let name = fit(&field.name, names);
            let pad = names - cells(&name) + GAP;
            let room = width.saturating_sub(names + GAP);
            let mut line = vec![
                Span::styled(name, ink(if on { Role::Prose } else { Role::Dim })),
                Span::raw(" ".repeat(pad)),
            ];
            let typed = &self.typed[at];
            match on {
                true => line.extend(typed.line(true, room, palette)),
                false => {
                    let (text, tone) = match (typed.text.trim().is_empty(), field.needed) {
                        (true, true) => ("needed", Role::Warn),
                        (true, false) => ("none", Role::Faint),
                        (false, _) => (&*typed.text, Role::Prose),
                    };
                    // As far in as what is typed.
                    line.push(Span::raw("  "));
                    line.push(Span::styled(fit(text, room.saturating_sub(2)), ink(tone)));
                }
            }
            laid.push((lines.len(), from, width, Spot::Field(at)));
            lines.push(line);
            let (says, tone) = match error {
                Some(error) => (error, Role::Alert),
                None => (&*field.hint, Role::Dim),
            };
            if on && !says.is_empty() {
                for line in wrap(says, room.saturating_sub(2)) {
                    let indent = Span::raw(" ".repeat(names + GAP + 2));
                    lines.push(vec![indent, Span::styled(line, ink(tone))]);
                }
            }
        }
        if !self.form.fields.is_empty() && !self.form.switches.is_empty() {
            lines.push(Vec::new());
        }
        for (at, switch) in self.form.switches.iter().enumerate() {
            let on = self.at == Spot::Switch(at);
            if on {
                focus = lines.len();
            }
            let live = self.is_live(at);
            let indent = if switch.under.is_some() { "  " } else { "" };
            let label = fit(&switch.label, width.saturating_sub(2 + indent.len()));
            let pad = width.saturating_sub(cells(&label) + 2 + indent.len());
            let mut line = vec![
                Span::raw(indent),
                mark(self.is_on(at), palette),
                Span::raw(" "),
                Span::styled(label, ink(if live { Role::Prose } else { Role::Faint })),
                Span::raw(" ".repeat(pad)),
            ];
            if on {
                select(&mut line, palette);
            }
            laid.push((lines.len(), from, width, Spot::Switch(at)));
            lines.push(line);
        }
        let Some(chosen) = self.form.levels.get(self.form.level) else {
            return (lines, focus);
        };
        if !lines.is_empty() {
            lines.push(Vec::new());
        }
        let on = matches!(self.at, Spot::Levels(_));
        if on {
            focus = lines.len();
        }
        let mut line = vec![Span::styled(self.form.level_name.clone(), ink(Role::Prose))];
        let mut used = cells(&self.form.level_name);
        for (at, level) in self.form.levels.iter().enumerate() {
            line.push(Span::raw(" ".repeat(GAP)));
            used += GAP;
            let mut style = ink(level.tone);
            if at == self.form.level {
                style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            }
            laid.push((
                lines.len(),
                from + used,
                cells(&level.label),
                Spot::Levels(Some(at)),
            ));
            used += cells(&level.label);
            line.push(Span::styled(level.label.clone(), style));
        }
        laid.push((lines.len(), from, width, Spot::Levels(None)));
        line.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        if on {
            select(&mut line, palette);
        }
        lines.push(line);
        let mut note = chosen.note.clone();
        if !chosen.also.is_empty() && chosen.while_on.iter().all(|at| self.is_on(*at)) {
            note = format!("{note}. {}", chosen.also);
        }
        for line in wrap(&note, width) {
            lines.push(vec![Span::styled(line, ink(Role::Dim))]);
        }
        (lines, focus)
    }

    /// Say that its lines begin at `from` of those drawn in `area`, which starts at the line
    /// `first` of them.
    pub(super) fn place(&self, area: Rect, from: usize, first: usize) {
        let laid = self.laid.borrow();
        let spots = laid.iter().filter_map(|(line, start, width, spot)| {
            let y = (from + line).checked_sub(first)?;
            let shown = y < usize::from(area.height) && *start < usize::from(area.width);
            let width = (*width).min(usize::from(area.width).saturating_sub(*start));
            let at = Rect::new(area.x + *start as u16, area.y + y as u16, width as u16, 1);
            shown.then_some((at, *spot))
        });
        *self.spots.borrow_mut() = spots.collect();
    }
}

fn mark(on: bool, palette: &Palette) -> Span<'static> {
    match on {
        true => Span::styled(ON, palette.style(Role::Accent)),
        false => Span::styled(OFF, palette.style(Role::Dim)),
    }
}

/// Show that the person is on `line`.
fn select(line: &mut Row, palette: &Palette) {
    for span in line {
        span.style = span.style.patch(palette.style(Role::Selected));
    }
}
