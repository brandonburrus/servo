//! The form that asks for the inputs of something a command starts, such as a workflow.
//!
//! It takes the prompt field's place, as a list to choose from does, and shows every input at
//! once: the one that has the keyboard is open, with what it is for and what it can be.
//! `Enter` takes a value and goes to the next input that needs one. After the last, the form
//! is sent.

use std::collections::BTreeMap;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{
    Completions, FilledInputs, FormInput, InputForm, InputTakes, display_safe,
};

use crate::clicks::{Clicked, Clicks, Zone};
use crate::input::Input;
use crate::keybinds::{fit_spans, tail_fit};
use crate::keymap::Keymap;
use crate::list;
use crate::palette_style::PaletteStyle;

/// The most rows of choices or files that show at once.
const OFFERED: usize = 5;

/// The most cells that the names of the inputs take.
const NAMES: usize = 20;

/// What a key came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    /// Say which files finish this.
    Files(String),
    /// The form was sent, or left with what it had.
    Done(FilledInputs),
}

pub(crate) struct Fill {
    keymap: Arc<Keymap>,
    form: InputForm,
    /// The input that has the keyboard.
    at: usize,
    /// What is typed for it.
    text: Input,
    /// Where the cursor is among what is offered. Nowhere until an arrow or a letter puts it
    /// there, so that `Enter` does not take a file nobody looked at.
    picked: Option<usize>,
    /// The first of the rows offered that shows.
    first: usize,
    /// The files that finish what is typed, once the session said.
    files: Vec<String>,
    /// Whether it has yet to say, or is still reading the project.
    reading: bool,
    /// Where the last draw put its rows.
    clicks: Clicks<Zone>,
}

impl Fill {
    pub(crate) fn open(keymap: Arc<Keymap>, mut form: InputForm) -> Self {
        form.kind = display_safe(&form.kind).into_owned();
        form.title = display_safe(&form.title).into_owned();
        let at = form.inputs.iter().position(|input| !input.is_settled());
        let mut fill = Self {
            keymap,
            form,
            at: 0,
            text: Input::default(),
            picked: None,
            first: 0,
            files: Vec::new(),
            reading: false,
            clicks: Clicks::default(),
        };
        fill.go_to(at.unwrap_or(0));
        fill
    }

    /// The file that is being looked for, when the input takes one.
    pub(crate) fn wanted(&self) -> Option<String> {
        matches!(self.input()?.takes, InputTakes::File).then(|| bare(self.text.text()).to_owned())
    }

    /// Take the files that finish `typed`.
    pub(crate) fn offer(&mut self, typed: &str, offered: Completions) {
        if self.wanted().as_deref() != Some(typed) {
            return;
        }
        let rows = offered.rows.into_iter().filter(|row| row.kind.is_none());
        self.files = rows.map(|row| row.value).collect();
        self.reading = offered.reading;
        let typing = !typed.is_empty() && !self.files.is_empty();
        self.picked = typing.then_some(0);
        self.first = 0;
    }

    /// Whether `key` takes a value, which one typed before the form was there must not.
    pub(crate) fn answers(key: &KeyEvent) -> bool {
        key.code == KeyCode::Enter
    }

    fn input(&self) -> Option<&FormInput> {
        self.form.inputs.get(self.at)
    }

    fn go_to(&mut self, at: usize) {
        self.at = at;
        self.text = Input::default();
        self.first = 0;
        self.files.clear();
        let Some(input) = self.form.inputs.get(at) else {
            return;
        };
        self.reading = input.takes == InputTakes::File;
        self.picked = None;
        let has = input.values.first();
        match &input.takes {
            InputTakes::Choice { choices } => {
                let is = has.or(input.default.as_ref());
                let on = choices.iter().position(|choice| Some(choice) == is);
                self.picked = (!choices.is_empty()).then(|| on.unwrap_or(0));
            }
            InputTakes::Several => {}
            InputTakes::File => {
                if let Some(path) = has {
                    self.text.insert(&format!("@{}", bare(path)));
                }
            }
            _ => {
                if let Some(value) = has {
                    self.text.insert(value);
                }
            }
        }
    }

    /// What can be chosen for the input that has the keyboard.
    fn offered(&self) -> &[String] {
        match self.input().map(|input| &input.takes) {
            Some(InputTakes::Choice { choices }) => choices,
            Some(InputTakes::File) => &self.files,
            _ => &[],
        }
    }

    fn step(&mut self, down: bool) {
        let len = self.offered().len();
        if len == 0 {
            return;
        }
        self.picked = Some(match (self.picked, down) {
            (None, true) => 0,
            (None, false) => len - 1,
            (Some(at), true) => (at + 1) % len,
            (Some(at), false) => (at + len - 1) % len,
        });
        let picked = self.picked.unwrap_or(0);
        self.first = self
            .first
            .min(picked)
            .max((picked + 1).saturating_sub(OFFERED));
    }

    pub(crate) fn wheel(&mut self, down: bool) {
        let len = self.offered().len();
        let on = self.picked;
        let ends = if down { len.checked_sub(1) } else { Some(0) };
        if len > 0 && on != ends {
            self.step(down);
        }
    }

    /// Text typed or pasted into the input.
    pub(crate) fn write(&mut self, text: &str) {
        let line = text.split(['\n', '\r']).filter(|line| !line.is_empty());
        let line = display_safe(&line.collect::<Vec<_>>().join(" ")).into_owned();
        self.edit(|input, _| input.insert(&line));
    }

    fn edit(&mut self, change: impl FnOnce(&mut Input, &Keymap)) {
        let Some(input) = self.form.inputs.get_mut(self.at) else {
            return;
        };
        if matches!(input.takes, InputTakes::Choice { .. }) {
            return;
        }
        let before = self.text.text().to_owned();
        change(&mut self.text, &self.keymap);
        if self.text.text() != before {
            input.wrong = None;
            self.picked = None;
            self.reading = input.takes == InputTakes::File;
        }
    }

    pub(crate) fn key(&mut self, key: &KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let before = (self.at, self.wanted());
        match key.code {
            KeyCode::Esc => return self.leave(),
            KeyCode::Char('c') if ctrl => return self.leave(),
            KeyCode::Enter => {
                if let Some(done) = self.enter() {
                    return done;
                }
            }
            KeyCode::Tab => self.hop(!key.modifiers.contains(KeyModifiers::SHIFT)),
            KeyCode::BackTab => self.hop(false),
            KeyCode::Up | KeyCode::Down => self.step(key.code == KeyCode::Down),
            KeyCode::Char('u') if ctrl => self.edit(|input, _| input.replace("")),
            KeyCode::Backspace if self.text.is_empty() => {
                // The last of several comes off, as one typed letter would.
                if let Some(input) = self.form.inputs.get_mut(self.at)
                    && input.takes == InputTakes::Several
                {
                    input.values.pop();
                }
            }
            _ => self.edit(|input, keymap| input.edit_line(keymap, key)),
        }
        self.asks_since(before)
    }

    /// Ask for files, when what is looked for is not what it was `before`.
    fn asks_since(&self, before: (usize, Option<String>)) -> Outcome {
        match self.wanted() {
            Some(typed) if before != (self.at, Some(typed.clone())) => Outcome::Files(typed),
            _ => Outcome::Stay,
        }
    }

    /// Take a click: on another input it goes there, and on something offered it picks that,
    /// or takes it when it is picked already.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> (Clicked, Outcome) {
        let before = (self.at, self.wanted());
        let clicked = match self.clicks.at(x, y) {
            Some((Zone::Row(at), _)) if at != self.at && self.lets_go() => {
                self.go_to(at);
                Clicked::Moved
            }
            Some((Zone::Row(at), _)) if at != self.at => Clicked::Moved,
            Some((Zone::Within(at), _)) if self.picked == Some(at) => Clicked::code(KeyCode::Enter),
            Some((Zone::Within(at), _)) => {
                self.picked = Some(at);
                Clicked::Moved
            }
            _ => Clicked::Missed,
        };
        (clicked, self.asks_since(before))
    }

    /// Take what is typed or picked for the input that has the keyboard. Says whether there is
    /// nothing against it.
    fn keep(&mut self) -> bool {
        let picked = self.picked.and_then(|at| self.offered().get(at)).cloned();
        let typed = self.text.text().trim().to_owned();
        let Some(input) = self.form.inputs.get_mut(self.at) else {
            return true;
        };
        let value = match &input.takes {
            InputTakes::Choice { .. } => picked.unwrap_or_default(),
            InputTakes::File => picked.unwrap_or_else(|| bare(&typed).to_owned()),
            _ => typed,
        };
        input.wrong = None;
        if input.takes == InputTakes::Several {
            if !value.is_empty() {
                input.values.push(value);
            }
        } else {
            input.values = Some(value)
                .filter(|value| !value.is_empty())
                .into_iter()
                .collect();
        }
        if input.takes == InputTakes::Number
            && let Some(value) = input.values.first()
            && value.parse::<f64>().is_err()
        {
            input.wrong = Some(format!("{value} is not a number"));
        } else if !input.is_settled() {
            input.wrong = Some(format!("{} is needed", input.name));
        }
        input.wrong.is_none()
    }

    /// Take the value and go on. Something when that was the last one.
    fn enter(&mut self) -> Option<Outcome> {
        let several = self
            .input()
            .is_some_and(|input| input.takes == InputTakes::Several);
        let another = several && !self.text.text().trim().is_empty();
        if self.opens_folder() || !self.keep() {
            return None;
        }
        if another {
            self.text = Input::default();
            return None;
        }
        let next = self
            .form
            .inputs
            .iter()
            .position(|input| !input.is_settled());
        match next {
            Some(next) => {
                self.go_to(next);
                None
            }
            None => Some(self.done(true)),
        }
    }

    /// Go into the folder that is picked, when one is.
    fn opens_folder(&mut self) -> bool {
        let picked = self.picked.and_then(|at| self.offered().get(at)).cloned();
        let folder = picked.filter(|path| path.ends_with('/'));
        let Some(folder) = folder.filter(|_| self.wanted().is_some()) else {
            return false;
        };
        self.edit(|input, _| {
            input.replace("");
            input.insert(&format!("@{folder}"));
        });
        true
    }

    /// Go to the next input or the one before, unless something is against what is typed.
    fn hop(&mut self, on: bool) {
        let len = self.form.inputs.len();
        if len > 0 && self.lets_go() {
            self.go_to((self.at + if on { 1 } else { len - 1 }) % len);
        }
    }

    /// Keep what is typed before another input gets the keyboard. Says whether nothing is
    /// against it.
    fn lets_go(&mut self) -> bool {
        let typed = !self.text.text().trim().is_empty();
        let had = self.input().is_some_and(|input| !input.values.is_empty());
        let chooses = matches!(
            self.input().map(|it| &it.takes),
            Some(InputTakes::Choice { .. })
        );
        // A choice that only has the cursor on it was not made.
        !(typed || had) || chooses || self.keep()
    }

    fn leave(&mut self) -> Outcome {
        let chooses = matches!(
            self.input().map(|it| &it.takes),
            Some(InputTakes::Choice { .. })
        );
        if !chooses && !self.text.text().trim().is_empty() {
            // Files are only picked with `Enter`.
            self.picked = None;
            if !self.keep()
                && let Some(input) = self.form.inputs.get_mut(self.at)
            {
                input.values.clear();
            }
        }
        self.done(false)
    }

    fn done(&mut self, sent: bool) -> Outcome {
        let inputs = std::mem::take(&mut self.form.inputs);
        let values: BTreeMap<_, _> = inputs
            .into_iter()
            .filter(|input| !input.values.is_empty())
            .map(|input| (input.name, input.values))
            .collect();
        Outcome::Done(FilledInputs::new(sent, values))
    }

    /// The keys that do something here, and what.
    pub(crate) fn hints(&self) -> Vec<(&'static [&'static str], &'static str)> {
        let mut others = self.form.inputs.iter().enumerate();
        let left = others.any(|(at, input)| at != self.at && !input.is_settled());
        let another = self.input().is_some_and(|input| {
            input.takes == InputTakes::Several && !self.text.text().trim().is_empty()
        });
        let mut hints: Vec<(&'static [&'static str], &'static str)> = Vec::new();
        if !self.offered().is_empty() {
            hints.push((&["↑/↓"], "Move"));
        }
        hints.push((
            &["Enter"],
            match (another, left) {
                (true, _) => "Add",
                (false, true) => "Next",
                (false, false) => "Start",
            },
        ));
        if self.form.inputs.len() > 1 {
            hints.push((&["Tab"], "Other input"));
        }
        hints.push((&["Esc"], "Back"));
        hints
    }

    /// The rows it takes on a terminal `width` wide, its edges left out.
    pub(crate) fn height(&self, width: usize) -> usize {
        self.lines(width, &Palette::default()).0.len()
    }

    /// The cells for the names, with the gap after them.
    fn names(&self) -> usize {
        let names = self
            .form
            .inputs
            .iter()
            .map(|input| list::cells(&input.name));
        names.max().unwrap_or(0).min(NAMES) + 2
    }

    /// The rows between the edges, the first and the last of the input that has the
    /// keyboard, and the cell of the caret in the first of them.
    fn lines(&self, width: usize, palette: &Palette) -> (Vec<Line<'static>>, usize, usize, usize) {
        let inner = width.saturating_sub(4);
        let names = self.names();
        let room = inner.saturating_sub(names);
        let dim = palette.style(Role::Dim);
        let mut lines = Vec::new();
        let (mut open, mut closed, mut caret) = (0, 0, names);
        for (at, input) in self.form.inputs.iter().enumerate() {
            let name = list::fit(&display_safe(&input.name), names - 2);
            let name = format!("{name}{}", " ".repeat(names - list::cells(&name)));
            if at != self.at {
                let mut said = vec![Span::styled(name, dim)];
                said.extend(self.value(input, palette));
                let said = fit_spans(said, inner, dim);
                lines.push(list::row(width, said, Vec::new(), false, palette));
                continue;
            }
            open = lines.len();
            let mut said = vec![Span::styled(name, palette.style(Role::Workflow))];
            let (typed, cell) = self.typed(input, room, palette);
            caret = names + cell;
            said.extend(typed);
            lines.push(list::row(width, said, Vec::new(), true, palette));
            let about = match &input.wrong {
                Some(wrong) => (display_safe(wrong), Role::Warn),
                None => (display_safe(&input.about), Role::Dim),
            };
            let indent = || Span::raw(" ".repeat(names));
            for text in crate::form::wrap(&about.0, room) {
                if !text.is_empty() {
                    let said = vec![indent(), Span::styled(text, palette.style(about.1))];
                    lines.push(list::row(width, said, Vec::new(), false, palette));
                }
            }
            for row in self.offers(input, room, palette) {
                let mut said = vec![indent()];
                said.extend(row);
                lines.push(list::row(width, said, Vec::new(), false, palette));
            }
            closed = lines.len() - 1;
        }
        (lines, open, closed, caret)
    }

    /// What a click on the row `line` is for, when the input that has the keyboard takes the
    /// rows from `open` to `closed`.
    fn zone(&self, line: usize, open: usize, closed: usize) -> Option<Zone> {
        if line <= open {
            return Some(Zone::Row(line));
        }
        if line > closed {
            return Some(Zone::Row(self.at + line - closed));
        }
        // What is offered comes last, and under it how many more there are.
        let left = self.offered().len() - self.first;
        let shown = left.min(OFFERED);
        let from = closed + 1 - shown - usize::from(left > shown);
        let at = line.checked_sub(from).filter(|at| *at < shown)?;
        Some(Zone::Within(self.first + at))
    }

    /// What an input that has not the keyboard is.
    fn value(&self, input: &FormInput, palette: &Palette) -> Vec<Span<'static>> {
        if !input.values.is_empty() {
            return spans(input, &input.values, palette);
        }
        let (text, role) = match (&input.default, input.optional) {
            (Some(default), _) => (display_safe(default).into_owned(), Role::Faint),
            (None, true) => ("optional".to_owned(), Role::Faint),
            (None, false) => ("needed".to_owned(), Role::Warn),
        };
        vec![Span::styled(text, palette.style(role))]
    }

    /// What is typed for the input that has the keyboard, in `room` cells, and where in them
    /// the caret is.
    fn typed(
        &self,
        input: &FormInput,
        room: usize,
        palette: &Palette,
    ) -> (Vec<Span<'static>>, usize) {
        if let InputTakes::Choice { .. } = input.takes {
            let picked = self.picked.and_then(|at| self.offered().get(at));
            let text = picked.map(|text| display_safe(text).into_owned());
            let text = list::fit(&text.unwrap_or_default(), room);
            return (vec![Span::styled(text, palette.style(Role::Prose))], 0);
        }
        let mut said = Vec::new();
        let several = input.takes == InputTakes::Several;
        if several && !input.values.is_empty() {
            let mut has = spans(input, &input.values, palette);
            has.push(Span::styled(", ", palette.style(Role::Dim)));
            // What is typed keeps half of the row.
            said = fit_spans(has, room / 2, palette.style(Role::Dim));
        }
        let start: usize = said.iter().map(Span::width).sum();
        let room = room.saturating_sub(start + 1);
        let text = self.text.text();
        if text.is_empty() {
            let empty = match (&input.takes, &input.default) {
                (InputTakes::File, _) => "Type to search".to_owned(),
                (InputTakes::Several, _) if input.values.is_empty() => "One at a time".to_owned(),
                (InputTakes::Several, _) => "Another, or Enter to go on".to_owned(),
                (_, Some(default)) => display_safe(default).into_owned(),
                (_, None) => String::new(),
            };
            let empty = Span::styled(list::fit(&empty, room), palette.style(Role::Faint));
            said.push(empty);
            return (said, start);
        }
        let (before, after) = text.split_at(self.text.cursor());
        let before = tail_fit(before, room);
        let caret = list::cells(&before);
        let after = list::fit(after, room.saturating_sub(caret));
        let role = match input.takes {
            InputTakes::File => Role::Steer,
            _ => Role::Prose,
        };
        said.push(Span::styled(
            format!("{before}{after}"),
            palette.style(role),
        ));
        (said, start + caret)
    }

    /// The rows of what is offered, without the room before them.
    fn offers(&self, input: &FormInput, room: usize, palette: &Palette) -> Vec<Vec<Span<'static>>> {
        let faint = palette.style(Role::Faint);
        let files = input.takes == InputTakes::File;
        let offered = self.offered();
        if files && offered.is_empty() {
            let said = match self.reading {
                true => "Looking for files…",
                false => "No file matches",
            };
            return vec![vec![Span::styled(said, faint)]];
        }
        let shown = offered.iter().enumerate().skip(self.first).take(OFFERED);
        let mut rows: Vec<Vec<Span<'static>>> = shown
            .map(|(at, value)| {
                let text = display_safe(value);
                let (text, role) = match files {
                    true => (format!("@{text}"), Role::Steer),
                    false => (text.into_owned(), Role::Prose),
                };
                let on = self.picked == Some(at);
                let note = match input.default.as_ref() == Some(value) {
                    true => "  default",
                    false => "",
                };
                let text = list::fit(&text, room.saturating_sub(2 + list::cells(note)));
                let fill = room.saturating_sub(1 + list::cells(&text) + list::cells(note));
                let mut row = vec![
                    Span::raw(" "),
                    Span::styled(text, palette.style(role)),
                    Span::styled(note, faint),
                    Span::raw(" ".repeat(fill)),
                ];
                if on {
                    for span in &mut row {
                        span.style = span.style.patch(palette.style(Role::Selected));
                    }
                }
                row
            })
            .collect();
        let more = offered.len().saturating_sub(self.first + rows.len());
        if more > 0 {
            rows.push(vec![Span::styled(format!(" {more} more"), faint)]);
        }
        rows
    }
}

/// `values` as they show, files as mentions.
fn spans(input: &FormInput, values: &[String], palette: &Palette) -> Vec<Span<'static>> {
    let mut said = Vec::new();
    for value in values {
        if !said.is_empty() {
            said.push(Span::styled(", ", palette.style(Role::Dim)));
        }
        let value = display_safe(value);
        said.push(match input.takes {
            InputTakes::File => {
                Span::styled(format!("@{}", bare(&value)), palette.style(Role::Steer))
            }
            _ => Span::styled(value.into_owned(), palette.style(Role::Prose)),
        });
    }
    said
}

/// A path without the `@` that can be typed before it.
fn bare(path: &str) -> &str {
    path.strip_prefix('@').unwrap_or(path)
}

/// Draw the form over `area`, the prompt field's place. Returns where the caret goes.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    fill: &Fill,
    palette: &Palette,
) -> Option<(u16, u16)> {
    if area.width < 12 || area.height < 3 {
        return None;
    }
    let width = area.width as usize;
    let room = area.height as usize - 2;
    let (lines, open, closed, caret) = fill.lines(width, palette);
    // The whole of the input that has the keyboard, and as much of the others as goes.
    let first = (closed + 1).saturating_sub(room).min(open);
    fill.clicks.clear();
    let inside = Rect {
        y: area.y + 1,
        height: room as u16,
        ..area
    };
    for (row, line) in (first..lines.len()).take(room).enumerate() {
        if let Some(zone) = fill.zone(line, open, closed) {
            fill.clicks.add_row(inside, row, zone);
        }
    }
    let dim = palette.style(Role::Dim);
    let title = vec![
        Span::raw(" "),
        Span::styled(format!("{} › ", fill.form.kind), dim),
        Span::styled(fill.form.title.clone(), palette.style(Role::Workflow)),
    ];
    let mut title = fit_spans(title, width.saturating_sub(5), dim);
    title.push(Span::raw(" "));
    let mut drawn = vec![list::seam('╭', '╮', title, Vec::new(), width, palette)];
    drawn.extend(lines.into_iter().skip(first).take(room));
    while drawn.len() < room + 1 {
        drawn.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    drawn.push(list::bottom(width, None, palette));
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    frame.render_widget(Paragraph::new(drawn), area);
    let types = !matches!(fill.input()?.takes, InputTakes::Choice { .. });
    let row = area.y + 1 + (open - first) as u16;
    types.then_some((area.x + 2 + caret as u16, row))
}

#[cfg(test)]
mod tests;
