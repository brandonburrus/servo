//! One step of something the surface leads a person through: what is asked, a field to
//! type the answer in, and rows to choose it from.
//!
//! Each step is a screen of its own, over the band the `/model` screen takes, and its top
//! edge says which step of what it is. Whoever leads puts up the next one when this one
//! is answered. Its keys are fixed, as the other screens' that can be typed into.

use std::borrow::Cow;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Span;
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};

use crate::clicks::{Clicked, Clicks, Zone};
use crate::keybinds::{fit_spans, tail_fit};
use crate::keymap::{Context, Keymap, Scroll};
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::picker;

/// How a step was answered.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// One of the rows was taken.
    Row(usize),
    /// Something was typed.
    Typed(String),
    /// The rows that were ticked when `Enter` was pressed.
    Ticked(Vec<usize>),
    /// All there is of one row is to be shown, with these rows ticked.
    Read(usize, Vec<usize>),
    /// Go to the step before.
    Back,
    /// Leave all of it.
    Leave,
}

/// What was typed can be a key, so it is never printed.
impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Row(row) => f.debug_tuple("Row").field(row).finish(),
            Self::Typed(_) => f.write_str("Typed(..)"),
            Self::Ticked(rows) => f.debug_tuple("Ticked").field(rows).finish(),
            Self::Read(row, ticked) => f.debug_tuple("Read").field(row).field(ticked).finish(),
            Self::Back => f.write_str("Back"),
            Self::Leave => f.write_str("Leave"),
        }
    }
}

/// What the field of a step takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Field {
    #[default]
    None,
    /// It narrows the rows, once `/` gives it the keyboard.
    Search,
    /// It is an answer, which this names.
    Text(&'static str),
    /// It is one that nobody may read off the screen: only its length is shown.
    Secret(&'static str),
}

/// The mark before a row of a step whose rows are ticked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tick {
    On,
    Off,
    /// It needs no tick, because it is there already.
    Done,
    /// It cannot have one.
    Never,
}

impl Tick {
    fn mark(self) -> (&'static str, Role) {
        match self {
            Self::On => ("✓ ", Role::Accent),
            Self::Off => ("○ ", Role::Dim),
            Self::Done => ("✓ ", Role::Dim),
            Self::Never => ("– ", Role::Dim),
        }
    }
}

/// A row that answers a step.
#[derive(Clone, Debug, Default)]
pub(crate) struct Choice {
    pub(crate) label: String,
    /// What is said of it at the right.
    pub(crate) note: String,
    /// Whether `note` is a reason to choose it.
    pub(crate) good: bool,
    /// Whether it is only there when it is searched for.
    pub(crate) searched: bool,
    /// What is said in place of `note` where that does not fit beside the label.
    brief: Option<String>,
    /// The heading that it is the first one below.
    under: Option<String>,
    /// What is said of it below the list while the cursor is on it, each by what it is.
    detail: Vec<(&'static str, String, Role)>,
    /// Its mark, on a step whose rows are ticked.
    tick: Option<Tick>,
    /// Of the rows with the same word here, only one is ticked at a time.
    one_of: Option<String>,
    /// What `v` does on it.
    reads: Option<&'static str>,
}

impl Choice {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }

    pub(crate) fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    pub(crate) fn good(mut self) -> Self {
        self.good = true;
        self
    }

    pub(crate) fn tick(mut self, tick: Tick) -> Self {
        self.tick = Some(tick);
        self
    }

    pub(crate) fn one_of(mut self, word: Option<String>) -> Self {
        self.one_of = word;
        self
    }

    /// Have `v` show all there is of it, which `verb` says.
    pub(crate) fn reads(mut self, verb: &'static str) -> Self {
        self.reads = Some(verb);
        self
    }

    pub(crate) fn searched(mut self) -> Self {
        self.searched = true;
        self
    }

    pub(crate) fn brief(mut self, brief: impl Into<String>) -> Self {
        self.brief = Some(brief.into());
        self
    }

    pub(crate) fn under(mut self, heading: impl Into<String>) -> Self {
        self.under = Some(heading.into());
        self
    }

    /// Say `text` of it below the list. Nothing is said of an empty one.
    pub(crate) fn detail(
        mut self,
        name: &'static str,
        text: impl Into<String>,
        role: Role,
    ) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.detail.push((name, text, role));
        }
        self
    }

    /// Its details in lines of at most `width` cells, the names in a column of their own.
    fn details(&self, width: usize, palette: &Palette) -> Vec<Vec<Span<'static>>> {
        let names = self.detail.iter().map(|(name, ..)| list::cells(name));
        let column = match names.max().unwrap_or(0) {
            0 => 0,
            widest => widest + list::GAP,
        };
        let mut lines = Vec::new();
        for (name, text, role) in &self.detail {
            for (at, line) in wrap(text, width.saturating_sub(column))
                .into_iter()
                .enumerate()
            {
                let name = if at == 0 { *name } else { "" };
                lines.push(vec![
                    Span::styled(format!("{name:column$}"), palette.style(Role::Dim)),
                    Span::styled(line, palette.style(*role)),
                ]);
            }
        }
        lines
    }
}

/// What to say of the rows that are ticked, if anything.
type Warns = Arc<dyn Fn(&[usize]) -> Option<String> + Send + Sync>;

pub(crate) struct Form {
    keymap: Arc<Keymap>,
    /// What is being done, and the way to this step of it.
    path: Vec<String>,
    /// What is asked, a paragraph each.
    said: Vec<(String, Role)>,
    field: Field,
    text: String,
    /// Whether what is typed goes to the search. The search is empty otherwise.
    searching: bool,
    rows: Vec<Choice>,
    /// Where the cursor is and what the list starts at, both among the rows shown.
    window: list::Window,
    room: usize,
    /// What `Enter` does, for the status row.
    verb: &'static str,
    /// What `Esc` does, where it is more than a step back.
    leaves: Option<&'static str>,
    /// Whether something is being waited for, so that `Enter` answers nothing.
    busy: bool,
    /// Asked for `warning` whenever a tick changes.
    warns: Option<Warns>,
    warning: Option<String>,
    clicks: Clicks<Zone>,
}

/// The rows of the box that hold neither text nor a row: its two edges.
const EDGES: usize = 2;

impl Form {
    pub(crate) fn new(keymap: Arc<Keymap>, path: &[&str]) -> Self {
        Self {
            keymap,
            path: path.iter().map(|&part| part.to_owned()).collect(),
            said: Vec::new(),
            field: Field::None,
            text: String::new(),
            searching: false,
            rows: Vec::new(),
            window: list::Window::default(),
            room: usize::MAX,
            verb: "Next",
            leaves: None,
            busy: false,
            warns: None,
            warning: None,
            clicks: Clicks::default(),
        }
    }

    pub(crate) fn say(mut self, text: impl Into<String>) -> Self {
        self.said.push((text.into(), Role::Prose));
        self
    }

    pub(crate) fn hint(mut self, text: impl Into<String>) -> Self {
        self.said.push((text.into(), Role::Dim));
        self
    }

    pub(crate) fn warn(mut self, text: impl Into<String>) -> Self {
        self.said.push((text.into(), Role::Warn));
        self
    }

    /// One point of a list.
    pub(crate) fn item(self, text: &str) -> Self {
        self.say(format!("• {text}"))
    }

    pub(crate) fn alert(mut self, text: impl Into<String>) -> Self {
        self.said.push((text.into(), Role::Alert));
        self
    }

    pub(crate) fn field(mut self, field: Field, text: impl Into<String>) -> Self {
        self.field = field;
        self.text = text.into();
        self
    }

    pub(crate) fn rows(mut self, rows: Vec<Choice>) -> Self {
        self.rows = rows;
        self
    }

    /// The same step with the cursor on `row`, when it is one that shows.
    pub(crate) fn at(mut self, row: usize) -> Self {
        let shown = self.shown();
        self.window.picked = shown.iter().position(|&shown| shown == row).unwrap_or(0);
        self
    }

    pub(crate) fn verb(mut self, verb: &'static str) -> Self {
        self.verb = verb;
        self
    }

    pub(crate) fn leaves(mut self, leaves: &'static str) -> Self {
        self.leaves = Some(leaves);
        self
    }

    pub(crate) fn busy(mut self) -> Self {
        self.busy = true;
        self
    }

    /// Say under the rows what `warns` has to say of those that are ticked.
    pub(crate) fn warns(mut self, warns: Warns) -> Self {
        self.warning = warns(&self.ticked());
        self.warns = Some(warns);
        self
    }

    /// Whether `Enter` answers with the rows that are ticked.
    fn ticks(&self) -> bool {
        self.rows.iter().any(|row| row.tick.is_some())
    }

    fn ticked(&self) -> Vec<usize> {
        let on = self.rows.iter().enumerate();
        let on = on.filter(|(_, row)| row.tick == Some(Tick::On));
        on.map(|(at, _)| at).collect()
    }

    /// The row that the cursor is on.
    fn on(&self) -> Option<usize> {
        self.shown().get(self.window.picked).copied()
    }

    fn toggle(&mut self) {
        let Some(on) = self.on() else { return };
        let ticked = match self.rows[on].tick {
            Some(Tick::On) => Tick::Off,
            Some(Tick::Off) => Tick::On,
            _ => return,
        };
        if ticked == Tick::On
            && let Some(word) = self.rows[on].one_of.clone()
        {
            for row in &mut self.rows {
                if row.one_of.as_ref() == Some(&word) && row.tick == Some(Tick::On) {
                    row.tick = Some(Tick::Off);
                }
            }
        }
        self.rows[on].tick = Some(ticked);
        if let Some(warns) = &self.warns {
            self.warning = warns(&self.ticked());
        }
    }

    /// How many lines the row at `index` of those shown takes with its heading.
    fn lines_of(&self, shown: &[usize], index: usize) -> usize {
        match self.ticks() && self.rows[shown[index]].under.is_some() {
            true => 2 + usize::from(index > 0),
            false => 1,
        }
    }

    /// The rows on offer, by where they are among all of them.
    fn shown(&self) -> Vec<usize> {
        let words: Vec<String> = match self.field {
            Field::Search => self
                .text
                .to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        let found = |choice: &Choice| {
            let label = choice.label.to_lowercase();
            words.iter().all(|word| label.contains(word))
        };
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, choice)| match words.is_empty() {
                true => !choice.searched,
                false => found(choice),
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Whether a letter is text here, and not a key that moves in the rows.
    fn takes_text(&self) -> bool {
        match self.field {
            Field::None => false,
            Field::Search => self.searching,
            Field::Text(_) | Field::Secret(_) => true,
        }
    }

    /// Go back to the whole list, with the cursor on the row it is on now.
    fn ends_search(&mut self) {
        let on = self.shown().get(self.window.picked).copied();
        self.searching = false;
        if self.text.is_empty() {
            return;
        }
        self.text.clear();
        self.window = list::Window::default();
        if let Some(on) = on {
            // One that only a search finds has been found.
            self.rows[on].searched = false;
            let shown = self.shown();
            self.window.picked = shown.iter().position(|&row| row == on).unwrap_or(0);
        }
    }

    /// Text typed or pasted into the field.
    pub(crate) fn write(&mut self, text: &str) {
        if self.busy || !self.takes_text() {
            return;
        }
        self.text
            .extend(text.chars().filter(|character| !character.is_control()));
        self.written();
    }

    fn written(&mut self) {
        if self.field == Field::Search {
            self.window = list::Window::default();
        }
    }

    pub(crate) fn wheel(&mut self, down: bool) {
        let last = self.shown().len().saturating_sub(1);
        self.window.picked = match down {
            true => (self.window.picked + 1).min(last),
            false => self.window.picked.saturating_sub(1),
        };
    }

    /// Whether what was typed is the answer, so that no row is.
    fn typed(&self) -> bool {
        matches!(self.field, Field::Text(_) | Field::Secret(_)) && !self.text.trim().is_empty()
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Clicked {
        match self.clicks.at(x, y) {
            _ if self.busy => Clicked::Missed,
            Some((Zone::Row(_), _)) if self.typed() => Clicked::Missed,
            Some((Zone::Row(row), _)) if self.ticks() => {
                self.window.picked = row;
                Clicked::code(KeyCode::Char(' '))
            }
            Some((Zone::Row(row), _)) if row == self.window.picked => Clicked::code(KeyCode::Enter),
            Some((Zone::Row(row), _)) => {
                self.window.picked = row;
                Clicked::Moved
            }
            Some((Zone::Find, _)) if !self.searching => Clicked::code(KeyCode::Char('/')),
            _ => Clicked::Missed,
        }
    }

    fn scroll(&mut self, scroll: Scroll) {
        let (len, room) = (self.shown().len(), self.room.min(10));
        self.window.scroll(len, room, scroll);
    }

    /// Whether it comes after another step. What was typed before it was on screen was typed
    /// at that one, and may be a key, so it must not land in the line being written.
    ///
    /// The first one there is only says what is being looked at.
    pub(crate) fn follows(&self) -> bool {
        !self.busy || self.path.len() > 1
    }

    /// Whether `key` answers, which one typed before the step was there must not.
    pub(crate) fn answers(key: &KeyEvent) -> bool {
        key.code == KeyCode::Enter
    }

    pub(crate) fn key(&mut self, event: &KeyEvent) -> Option<Answer> {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        let alt = event.modifiers.contains(KeyModifiers::ALT);
        match event.code {
            KeyCode::Char('c') if ctrl => return Some(Answer::Leave),
            KeyCode::Esc if self.searching => {
                self.ends_search();
                return None;
            }
            KeyCode::Esc => return Some(Answer::Back),
            _ if self.busy => return None,
            KeyCode::Enter => return self.answer(),
            KeyCode::Char('u') if ctrl && self.takes_text() => {
                self.text.clear();
                self.written();
                return None;
            }
            _ => {}
        }
        if let Some(scroll) = self.keymap.scroll(event, Context::Transcript) {
            self.scroll(scroll);
            return None;
        }
        let len = self.shown().len();
        if self.ticks() && !ctrl && !alt {
            match event.code {
                KeyCode::Char(' ') => {
                    self.toggle();
                    return None;
                }
                KeyCode::Char('v') => {
                    let on = self.on().filter(|&on| self.rows[on].reads.is_some());
                    return on.map(|on| Answer::Read(on, self.ticked()));
                }
                _ => {}
            }
        }
        match event.code {
            KeyCode::Up | KeyCode::Down => {
                self.window.step(len, len, event.code == KeyCode::Down);
            }
            KeyCode::Home => self.window.picked = 0,
            KeyCode::End => self.window.picked = len.saturating_sub(1),
            KeyCode::Backspace if self.takes_text() => {
                self.text.pop();
                self.written();
            }
            KeyCode::Char(letter @ ('j' | 'k')) if !ctrl && !alt && !self.takes_text() => {
                self.window.step(len, len, letter == 'j');
            }
            KeyCode::Char('/') if self.field == Field::Search && !self.searching => {
                self.searching = true;
            }
            KeyCode::Char(character) if !ctrl && !alt => {
                self.write(character.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        None
    }

    fn answer(&mut self) -> Option<Answer> {
        if self.ticks() {
            return Some(Answer::Ticked(self.ticked()));
        }
        let typed = self.text.trim();
        if matches!(self.field, Field::Text(_) | Field::Secret(_)) && !typed.is_empty() {
            return Some(Answer::Typed(typed.to_owned()));
        }
        let shown = self.shown();
        shown.get(self.window.picked).map(|&row| Answer::Row(row))
    }

    /// The keys that do something here, and what.
    pub(crate) fn hints(&self) -> Vec<(&'static [&'static str], Cow<'static, str>)> {
        let mut hints: Vec<(&'static [&'static str], Cow<'static, str>)> = Vec::new();
        let ticks = self.ticks();
        if ticks && !self.busy {
            let on = self.on().map(|on| &self.rows[on]);
            if let Some(verb) = on.and_then(|row| row.reads) {
                hints.push((&["v"], verb.into()));
            }
            if on.is_some_and(|row| matches!(row.tick, Some(Tick::On | Tick::Off))) {
                hints.push((&["Space"], "Toggle".into()));
            }
        }
        if !self.busy {
            hints.push((
                &["Enter"],
                match (ticks, self.ticked().len()) {
                    (false, _) => self.verb.into(),
                    (true, 0) => "Close".into(),
                    (true, ticked) => format!("{} {ticked}", self.verb).into(),
                },
            ));
        }
        hints.push((
            &["Esc"],
            match (self.searching, self.path.len()) {
                (true, _) => "End search",
                _ if self.leaves.is_some() => self.leaves.unwrap_or_default(),
                (false, 0 | 1) if ticks => "Cancel",
                (false, 0 | 1) => "Leave",
                (false, _) => "Back",
            }
            .into(),
        ));
        hints
    }
}

/// `text` in lines of at most `width` cells, broken between words where that is possible.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().expect("there is always one");
        if line.is_empty() {
            line.push_str(word);
        } else if list::cells(line) + 1 + list::cells(word) <= width {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(word.to_owned());
        }
    }
    let mut out = Vec::new();
    for line in lines {
        // A word longer than the box, such as an address.
        let mut rest = line;
        while list::cells(&rest) > width.max(1) {
            let mut cut = String::new();
            while let Some(character) = rest.chars().next() {
                let mut wider = cut.clone();
                wider.push(character);
                if !cut.is_empty() && list::cells(&wider) > width {
                    break;
                }
                cut = wider;
                rest.drain(..character.len_utf8());
            }
            out.push(cut);
        }
        out.push(rest);
    }
    out
}

/// Draw the step over `area`: the band between the title and the status row.
///
/// Returns where the field's caret goes, when it has one.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    form: &Form,
    palette: &Palette,
) -> Option<(u16, u16)> {
    let height = area.height as usize;
    if area.width < 12 || height < EDGES + 1 {
        return None;
    }
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    form.clicks.clear();
    let width = area.width as usize;
    let inner = width.saturating_sub(4);
    let dim = palette.style(Role::Dim);
    let faint = palette.style(Role::Faint);
    let prose = palette.style(Role::Prose);
    let blank = || list::row(width, Vec::new(), Vec::new(), false, palette);

    let mut title = vec![Span::raw(" ")];
    for (index, part) in form.path.iter().enumerate() {
        if index > 0 {
            title.push(Span::styled(" › ", faint));
        }
        let last = index + 1 == form.path.len();
        title.push(Span::styled(part.clone(), if last { prose } else { dim }));
    }
    let mut title = fit_spans(title, width.saturating_sub(5), dim);
    title.push(Span::raw(" "));
    let mut lines = vec![picker::seam('╭', '╮', title, Vec::new(), width, palette)];

    for (text, role) in &form.said {
        lines.extend(wrap(text, inner).into_iter().map(|line| {
            let said = vec![Span::styled(line, palette.style(*role))];
            list::row(width, said, Vec::new(), false, palette)
        }));
    }
    if !form.said.is_empty() && (form.field != Field::None || !form.rows.is_empty()) {
        lines.push(blank());
    }
    // The field and one row are worth more than all that is said over them.
    let needed =
        EDGES + usize::from(form.field != Field::None) + usize::from(!form.rows.is_empty());
    lines.truncate(
        (height - 1)
            .saturating_sub(needed.saturating_sub(EDGES))
            .max(1),
    );

    let mut caret = None;
    if form.field != Field::None {
        let label = match form.field {
            Field::Text(label) | Field::Secret(label) => format!("{label}  "),
            Field::Search | Field::None => String::new(),
        };
        let start = list::cells(&label);
        let room = inner.saturating_sub(start + 1);
        let (typed, empty) = match form.field {
            Field::Secret(_) => {
                let count = form.text.trim().chars().count();
                let noun = if count == 1 {
                    "character"
                } else {
                    "characters"
                };
                (list::fit(&format!("{count} {noun}"), room), "Paste it here")
            }
            Field::Search if form.searching => (tail_fit(&form.text, room), "Type a name"),
            Field::Search => (String::new(), "/ to search"),
            _ => (tail_fit(&form.text, room), "Type it here"),
        };
        let shown = match form.text.is_empty() {
            true => Span::styled(list::fit(empty, room), faint),
            false => Span::styled(typed.clone(), prose),
        };
        let at = match form.text.is_empty() {
            true => 0,
            false => list::cells(&typed),
        };
        caret = Some((
            area.x + 2 + (start + at) as u16,
            area.y + lines.len() as u16,
        ));
        if form.field == Field::Search {
            form.clicks.add_row(area, lines.len(), Zone::Find);
        }
        lines.push(list::row(
            width,
            vec![Span::styled(label, dim), shown],
            Vec::new(),
            false,
            palette,
        ));
        if form.field != Field::Search && !form.rows.is_empty() && lines.len() + EDGES < height {
            lines.push(blank());
        }
    }

    let shown = form.shown();
    let ticks = form.ticks();
    let warning = form.warning.as_ref().map(|warning| {
        let said = wrap(&format!("▲ {warning}"), inner).into_iter();
        said.map(|line| vec![Span::styled(line, palette.style(Role::Warn))])
    });
    let warning: Vec<_> = warning.into_iter().flatten().collect();
    let room = (height - 1).saturating_sub(lines.len());
    // Headings and details are there when they leave every row its place. The details take
    // the room of the longest, so that nothing moves while the cursor does.
    let headings = shown.iter().filter(|&&row| form.rows[row].under.is_some());
    let headings = 2 * headings.count();
    let details = shown
        .iter()
        .map(|&row| form.rows[row].details(inner, palette).len())
        .max()
        // The list of rows to tick can be long, and what is said of one matters more there.
        .map(|most| if ticks { (most + warning.len()).min(room / 2) } else { most })
        .filter(|&most| most > 0)
        .map_or(0, |most| most + 1);
    let shows_headings = shown.len() + headings <= room;
    let shows_headings = shows_headings || ticks;
    let shows_details = details > 0 && (ticks || shown.len() + headings + details <= room);
    // Beside details that always show, the rows scroll in what is left.
    let room = if ticks { room - details } else { room };
    let mut window = form.window;
    window.follow(|index| form.lines_of(&shown, index), room.max(1));
    let above = lines.len();
    let mut last = window.first;
    // A field that has text answers with that, so no row is marked beside it.
    let typing = form.typed();
    for (index, &row) in shown.iter().enumerate().skip(window.first).take(room) {
        let choice = &form.rows[row];
        if ticks && lines.len() - above + form.lines_of(&shown, index) > room {
            break;
        }
        last = index + 1;
        if let Some(heading) = choice.under.as_ref().filter(|_| shows_headings) {
            if !ticks || index > 0 {
                lines.push(blank());
            }
            let heading = Span::styled(list::fit(heading, inner), dim);
            lines.push(list::row(width, vec![heading], Vec::new(), false, palette));
        }
        let fits = |note: &str| list::cells(&choice.label) + list::GAP + list::cells(note) <= inner;
        let note = match &choice.brief {
            Some(brief) if !fits(&choice.note) => brief,
            _ => &choice.note,
        };
        // Names are what a row to tick is about, and stand in the same column.
        let (mark, inner) = match choice.tick {
            Some(tick) => (Some(tick.mark()), inner.saturating_sub(2)),
            None => (None, inner),
        };
        let note = list::fit(note, if ticks { inner * 2 / 3 } else { inner / 2 });
        let label_room = inner.saturating_sub(list::cells(&note) + list::GAP);
        let tone = if choice.good { Role::User } else { Role::Dim };
        form.clicks.add_row(area, lines.len(), Zone::Row(index));
        lines.push(list::row(
            width,
            mark.map(|(mark, role)| Span::styled(mark, palette.style(role)))
                .into_iter()
                .chain([Span::styled(list::fit(&choice.label, label_room), prose)])
                .collect(),
            vec![Span::styled(note, palette.style(tone))],
            index == window.picked && !typing,
            palette,
        ));
    }
    if shown.is_empty() && !form.rows.is_empty() && room > 0 {
        let none = Span::styled(list::fit("Nothing matches", inner), dim);
        lines.push(list::row(width, vec![none], Vec::new(), false, palette));
    }
    if let Some(&on) = shown.get(window.picked).filter(|_| shows_details) {
        lines.push(picker::seam(
            '├',
            '┤',
            Vec::new(),
            Vec::new(),
            width,
            palette,
        ));
        let mut said = form.rows[on].details(inner, palette);
        if ticks {
            said.splice(0..0, warning);
            said.truncate(details - 1);
            // The rows end where they do, and what is said of them stays in one place.
            let seam = lines.pop();
            while lines.len() + details < height - 1 {
                lines.push(blank());
            }
            lines.extend(seam);
        }
        for said in said {
            lines.push(list::row(width, said, Vec::new(), false, palette));
        }
    }
    while lines.len() < height - 1 {
        lines.push(blank());
    }
    let range = (last - window.first < shown.len())
        .then(|| format!("{}–{last} of {}", window.first + 1, shown.len()));
    let behind = range.map_or_else(Vec::new, |range| {
        vec![Span::styled(format!(" {range} "), faint)]
    });
    lines.push(picker::seam('╰', '╯', Vec::new(), behind, width, palette));
    frame.render_widget(Paragraph::new(lines), area);
    caret.filter(|_| !form.busy && form.takes_text())
}

#[cfg(test)]
mod tests;
