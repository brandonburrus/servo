//! What a command asks on the page it has up: a small list beside a row, a box over the
//! page, or a step that has the whole page.
//!
//! The list of everything that can be done to a row is one too, which the page itself
//! answers.

use std::cell::{Cell, RefCell};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{PageAct, PageAnswer, PageChoice, PagePreview, PageQuestion};
use tokio::sync::oneshot;

use super::Ask;
use super::form::{Form, Pressed};
use super::lay::{Layout, Read, Way};
use super::reading::{self, ReadFirst};
use crate::app::Standing;
use crate::keymap::{By, Context, Keymap};
use crate::list::{self, GAP, cells, fit};
use crate::markdown::Chrome;
use crate::pager::one_line;
use crate::palette_style::PaletteStyle;

/// The widest a box is. Lines longer than this are hard to read.
const WIDEST: usize = 76;

/// The narrowest a list of a few short words is.
const NARROWEST: usize = 24;

/// Who hears the answer.
enum To {
    Command(oneshot::Sender<PageAnswer>),
    /// Each choice does one of these.
    Page(Vec<PageAct>),
}

/// What a key came to.
#[derive(Debug)]
pub(crate) enum Said {
    Stay,
    Ask(Vec<Ask>),
    /// It is answered, or the person went back.
    Done,
    /// The person chose something to do.
    Act(PageAct),
}

/// What is being typed, and where in it the next letter goes.
struct Typed {
    text: String,
    at: usize,
    hint: String,
    secret: bool,
    preview: Option<PagePreview>,
    /// What the preview said last, and whether it is being asked now.
    says: Read,
    said_of: Option<String>,
    asking: bool,
}

impl Typed {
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

    /// The word before the cursor and the spaces after it.
    fn word(&self) -> usize {
        let before = self.text[..self.at].trim_end();
        let space = before.char_indices().rfind(|(_, ch)| ch.is_whitespace());
        space.map_or(0, |(at, ch)| at + ch.len_utf8())
    }

    fn wants(&mut self) -> Vec<Ask> {
        let Some(preview) = self.preview.clone().filter(|_| !self.asking) else {
            return Vec::new();
        };
        if self.said_of.as_ref() == Some(&self.text) {
            return Vec::new();
        }
        self.asking = true;
        vec![Ask::Preview(preview, self.text.clone())]
    }
}

pub(crate) struct Question {
    title: String,
    text: Read,
    field: Option<Typed>,
    choices: Vec<PageChoice>,
    path: Vec<String>,
    error: Option<String>,
    verb: Option<String>,
    /// What is set here, in place of a field and choices.
    form: Option<Form>,
    /// What is read before it is answered. It draws the choices then, and selects one.
    reading: Option<ReadFirst>,
    /// The choice that `Enter` takes. None while that is what is typed.
    on: Option<usize>,
    to: Option<To>,
    /// Whether it came of a key of the person, who then waits for it. One that comes by
    /// itself has to stand a while before `Enter` answers it.
    awaited: bool,
    pub(crate) standing: Standing,
    scroll: Cell<usize>,
    /// Whether the next frame brings what `Enter` takes into view.
    follow: Cell<bool>,
    /// The rows of the screen that hold a choice.
    spots: RefCell<Vec<(Rect, usize)>>,
}

impl Question {
    pub(crate) fn asked(
        question: PageQuestion,
        to: oneshot::Sender<PageAnswer>,
        awaited: bool,
    ) -> Self {
        Self::new(question, To::Command(to), awaited)
    }

    /// The list of what can be done, each with the key that does it.
    pub(crate) fn menu(actions: Vec<(String, String, PageAct)>) -> Self {
        let mut choices = Vec::new();
        let mut acts = Vec::new();
        for (label, key, act) in actions {
            choices.push(PageChoice::new(label).with_note(key));
            acts.push(act);
        }
        let question = PageQuestion::new("").with_choices(choices);
        Self::new(question, To::Page(acts), true)
    }

    fn new(question: PageQuestion, to: To, awaited: bool) -> Self {
        let field = question.field.map(|field| {
            let text = one_line(&field.text);
            Typed {
                at: text.len(),
                text,
                hint: one_line(&field.hint),
                secret: field.secret,
                preview: field.preview,
                says: Read::default(),
                said_of: None,
                asking: false,
            }
        });
        let choices: Vec<PageChoice> = question
            .choices
            .into_iter()
            .map(|choice| {
                PageChoice::new(one_line(&choice.label)).with_note(one_line(&choice.note))
            })
            .collect();
        let last = choices.len().checked_sub(1);
        let reading = question.page.map(|page| {
            let labels = choices.iter().map(|choice| choice.label.clone());
            ReadFirst::of(*page, labels.collect())
        });
        Self {
            reading,
            title: one_line(&question.title),
            text: Read::of(question.text),
            on: match field {
                Some(_) => None,
                None => last.map(|last| question.start.min(last)),
            },
            field,
            choices,
            form: question.form.map(Form::new),
            path: question.path.iter().map(|step| one_line(step)).collect(),
            error: question.error.map(|error| one_line(&error)),
            verb: question.verb.map(|verb| one_line(&verb)),
            to: Some(to),
            awaited,
            standing: Standing::default(),
            scroll: Cell::new(0),
            follow: Cell::new(true),
            spots: RefCell::default(),
        }
    }

    /// Whether it is answered, and only there until the command goes on.
    pub(crate) fn is_answered(&self) -> bool {
        self.to.is_none()
    }

    /// Whether nobody waits for the answer any more.
    pub(crate) fn is_abandoned(&self) -> bool {
        matches!(&self.to, Some(To::Command(to)) if to.is_closed())
    }

    /// Whether it has the whole page.
    fn is_step(&self) -> bool {
        !self.path.is_empty()
    }

    fn is_menu(&self) -> bool {
        self.title.is_empty() && !self.is_step()
    }

    /// What the preview has to be asked.
    pub(crate) fn wants(&mut self) -> Vec<Ask> {
        self.field.as_mut().map(Typed::wants).unwrap_or_default()
    }

    /// `text` comes to `says`.
    pub(crate) fn previewed(&mut self, text: String, says: Read) -> Vec<Ask> {
        if let Some(field) = &mut self.field {
            field.asking = false;
            field.says = says;
            field.said_of = Some(text);
        }
        self.wants()
    }

    pub(crate) fn paste(&mut self, text: &str) -> Vec<Ask> {
        if self.is_answered() || !self.standing.seen() {
            return Vec::new();
        }
        if let Some(field) = &mut self.field {
            field.insert(one_line(text.trim_end_matches('\n')).as_str());
            self.on = None;
            self.follow.set(true);
        }
        self.wants()
    }

    /// Take a key. `Ctrl+C` is the page's.
    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Said {
        // It was typed at what was there before.
        if self.is_answered() || !self.standing.seen() {
            return Said::Stay;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !ctrl && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc if self.form.as_mut().is_some_and(Form::leaves_settings) => {}
            KeyCode::Esc => {
                self.to = None;
                return Said::Done;
            }
            KeyCode::Enter if plain => {
                if let Some(reading) = &self.reading {
                    self.on = Some(reading.pick());
                }
                return match self.awaited || self.standing.settled() {
                    true => self.answer(),
                    false => Said::Stay,
                };
            }
            _ if self.form.is_some() => return self.form_key(keymap, key, plain),
            _ if self.reading.is_some() => {
                if let Some(reading) = &self.reading {
                    reading.key(keymap, key);
                }
            }
            KeyCode::Up | KeyCode::BackTab => self.step(false),
            KeyCode::Down | KeyCode::Tab => self.step(true),
            _ if self.on.is_none() && self.type_key(key, ctrl, plain) => {
                self.error = None;
                self.follow.set(true);
                return Said::Ask(self.wants());
            }
            KeyCode::Char('j') if plain && self.field.is_none() => self.step(true),
            KeyCode::Char('k') if plain && self.field.is_none() => self.step(false),
            // Letters go back to the line they are for.
            KeyCode::Char(_) if plain && self.field.is_some() => {
                self.on = None;
                return self.key(keymap, key);
            }
            _ => {
                if let Some(scroll) = keymap.scroll(key, Context::Transcript) {
                    let lines = match scroll.by {
                        By::Line => 1,
                        By::HalfPage => 5,
                        By::Page => 10,
                        By::End => usize::MAX,
                    };
                    self.scroll_by(!scroll.up, lines);
                }
            }
        }
        Said::Stay
    }

    /// Take a key that is for the form.
    fn form_key(&mut self, keymap: &Keymap, key: &KeyEvent, plain: bool) -> Said {
        let Some(form) = self.form.as_mut() else {
            return Said::Stay;
        };
        match form.key(key, plain) {
            Pressed::Changed => {
                self.error = None;
                self.follow.set(true);
            }
            Pressed::Refused(why) => self.error = Some(why),
            Pressed::Ignored => {
                if let Some(scroll) = keymap.scroll(key, Context::Transcript) {
                    self.scroll_by(!scroll.up, 1);
                }
            }
        }
        Said::Stay
    }

    /// Change what is typed. `false` when the key does not.
    fn type_key(&mut self, key: &KeyEvent, ctrl: bool, plain: bool) -> bool {
        let Some(field) = &mut self.field else {
            return false;
        };
        match key.code {
            KeyCode::Char('u') if ctrl => {
                field.text.drain(..field.at);
                field.at = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let from = field.word();
                field.text.drain(from..field.at);
                field.at = from;
            }
            KeyCode::Char('a') if ctrl => field.at = 0,
            KeyCode::Char('e') if ctrl => field.at = field.text.len(),
            KeyCode::Char(ch) if plain => field.insert(ch.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace => {
                let from = field.before();
                field.text.drain(from..field.at);
                field.at = from;
            }
            KeyCode::Delete => {
                let to = field.after();
                field.text.drain(field.at..to);
            }
            KeyCode::Left => field.at = field.before(),
            KeyCode::Right => field.at = field.after(),
            KeyCode::Home => field.at = 0,
            KeyCode::End => field.at = field.text.len(),
            _ => return false,
        }
        true
    }

    fn answer(&mut self) -> Said {
        if let Some(form) = &self.form {
            let filled = match form.filled() {
                Ok(filled) => filled,
                Err(why) => {
                    self.error = Some(why);
                    return Said::Stay;
                }
            };
            if let Some(To::Command(to)) = self.to.take() {
                let _ = to.send(PageAnswer::Filled(filled));
            }
            return Said::Done;
        }
        let answer = match (self.on, &self.field) {
            (Some(on), _) => PageAnswer::Chosen(on),
            (None, Some(field)) => PageAnswer::Typed(field.text.clone()),
            (None, None) => return Said::Stay,
        };
        match self.to.take() {
            Some(To::Command(to)) => {
                let _ = to.send(answer);
                Said::Done
            }
            Some(To::Page(mut acts)) => match self.on {
                Some(on) if on < acts.len() => Said::Act(acts.swap_remove(on)),
                _ => Said::Done,
            },
            None => Said::Stay,
        }
    }

    /// Go to the choice after or before, from one end to the other. A field is before the
    /// first one.
    fn step(&mut self, down: bool) {
        let mut stops: Vec<Option<usize>> = (0..self.choices.len()).map(Some).collect();
        if self.field.is_some() {
            stops.insert(0, None);
        }
        let len = stops.len();
        let Some(at) = stops.iter().position(|stop| *stop == self.on) else {
            return;
        };
        self.on = stops[(at + if down { 1 } else { len - 1 }) % len];
        self.follow.set(true);
    }

    pub(crate) fn scroll_by(&self, down: bool, lines: usize) {
        if let Some(reading) = &self.reading {
            reading.scroll_by(down, lines);
            return;
        }
        self.scroll.set(match down {
            true => self.scroll.get().saturating_add(lines),
            false => self.scroll.get().saturating_sub(lines),
        });
    }

    /// Take a click, which answers with the choice under it.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Said {
        if self.is_answered() || !self.standing.seen() {
            return Said::Stay;
        }
        if let Some(form) = &mut self.form {
            if form.click(x, y) {
                self.error = None;
            }
            return Said::Stay;
        }
        if let Some(reading) = &self.reading {
            if !reading.click(x, y) {
                return Said::Stay;
            }
            self.on = Some(reading.pick());
            return self.answer();
        }
        let under = {
            let spots = self.spots.borrow();
            let mut spots = spots.iter();
            spots
                .find(|(spot, _)| spot.contains((x, y).into()))
                .map(|(_, choice)| *choice)
        };
        match under {
            Some(choice) => {
                self.on = Some(choice);
                self.answer()
            }
            None => Said::Stay,
        }
    }

    /// The keys worth teaching now.
    pub(crate) fn hints(&self) -> Vec<(String, String)> {
        let hint = |key: &str, verb: &str| (key.to_owned(), verb.to_owned());
        if let Some(form) = &self.form {
            let mut hints = form.hints();
            hints.push(hint("Enter", self.verb.as_deref().unwrap_or("Done")));
            let back = match form.is_in_settings() {
                true => "Back to list",
                false => "Cancel",
            };
            hints.push(hint("Esc", back));
            return hints;
        }
        let mut hints = Vec::new();
        if self.reading.is_some() {
            hints.extend(ReadFirst::KEYS.map(|(key, verb)| hint(key, verb)));
            hints.extend([hint("Enter", "Answer"), hint("Esc", "No")]);
            return hints;
        }
        if self.choices.len() + usize::from(self.field.is_some()) > 1 {
            hints.push(hint("↑↓", "Move"));
        }
        let verb = match (&self.verb, self.on) {
            (Some(verb), _) => verb,
            (None, Some(_)) => "Choose",
            (None, None) => "Done",
        };
        hints.push(hint("Enter", verb));
        hints.push(hint("Esc", if self.is_step() { "Back" } else { "Cancel" }));
        hints
    }

    /// The lines it takes at `width`, the choice of each that has one, and the line that
    /// `Enter` is about.
    fn lines(&self, width: usize, palette: &Palette) -> Drawn {
        let mut drawn = Drawn::default();
        let ink = |role: Role| palette.style(role);
        let laid = |read: &Read| -> Vec<Vec<Span<'static>>> {
            let way = Way {
                width,
                all: false,
                turned: &Default::default(),
                lines: false,
                chrome: Chrome::new(palette),
                read,
            };
            let mut lines: Vec<_> = Layout::of(&way)
                .lines
                .into_iter()
                .map(|strip| {
                    let spans = strip.into_iter().map(|(text, how)| {
                        let style = match (how.drawn, how.bold) {
                            (Some(drawn), _) => drawn,
                            (None, true) => ink(how.role).add_modifier(Modifier::BOLD),
                            (None, false) => ink(how.role),
                        };
                        Span::styled(text, style)
                    });
                    spans.collect()
                })
                .collect();
            while lines.last().is_some_and(Vec::is_empty) {
                lines.pop();
            }
            lines
        };
        if self.is_step() && !self.title.is_empty() {
            let bold = ink(Role::Prose).add_modifier(Modifier::BOLD);
            for line in crate::pager::wrap(&self.title, width) {
                drawn.push(vec![Span::styled(line, bold)]);
            }
        }
        if !self.text.is_empty() {
            drawn.gap();
            laid(&self.text)
                .into_iter()
                .for_each(|line| drawn.push(line));
        }
        if let Some(field) = &self.field {
            drawn.gap();
            drawn.focus = drawn.lines.len();
            drawn.push(typed(field, self.on.is_none(), width, palette));
        }
        if let Some(error) = &self.error {
            for line in crate::pager::wrap(error, width) {
                drawn.push(vec![Span::styled(line, ink(Role::Alert))]);
            }
        }
        if let Some(field) = self.field.as_ref().filter(|field| !field.says.is_empty()) {
            drawn.gap();
            laid(&field.says)
                .into_iter()
                .for_each(|line| drawn.push(line));
        }
        if !self.choices.is_empty() {
            drawn.gap();
        }
        if let Some(form) = &self.form {
            drawn.gap();
            drawn.form_from = drawn.lines.len();
            let (lines, focus) = form.lines(width, palette);
            drawn.focus = drawn.form_from + focus;
            lines.into_iter().for_each(|line| drawn.push(line));
        }
        let labels = self.choices.iter().map(|choice| cells(&choice.label)).max();
        let labels = labels.unwrap_or(0).min(width);
        for (at, choice) in self.choices.iter().enumerate() {
            let on = self.on == Some(at);
            if on {
                drawn.focus = drawn.lines.len();
            }
            let label = fit(&choice.label, width);
            let gap = (labels - cells(&label) + GAP).min(width - cells(&label));
            let note = fit(&choice.note, width.saturating_sub(labels + GAP));
            let mut line = vec![
                Span::styled(label, ink(Role::Prose)),
                Span::raw(" ".repeat(gap)),
                Span::styled(note, ink(Role::Dim)),
            ];
            let used: usize = line.iter().map(Span::width).sum();
            line.push(Span::raw(" ".repeat(width.saturating_sub(used))));
            if on {
                for span in &mut line {
                    span.style = span.style.patch(ink(Role::Selected));
                }
            }
            drawn.choices.push((drawn.lines.len(), at));
            drawn.push(line);
        }
        drawn
    }

    /// The width that everything it says fits in, when that is all it is made of.
    fn natural(&self) -> usize {
        let labels = self.choices.iter().map(|choice| cells(&choice.label)).max();
        let notes = self.choices.iter().map(|choice| cells(&choice.note)).max();
        let notes = notes
            .filter(|notes| *notes > 0)
            .map_or(0, |notes| notes + GAP);
        (labels.unwrap_or(0) + notes).max(NARROWEST)
    }
}

/// The lines of a question.
#[derive(Default)]
struct Drawn {
    lines: Vec<Vec<Span<'static>>>,
    /// The lines that hold a choice, and which.
    choices: Vec<(usize, usize)>,
    focus: usize,
    /// The line that a form begins at.
    form_from: usize,
}

impl Drawn {
    fn push(&mut self, line: Vec<Span<'static>>) {
        self.lines.push(line);
    }

    fn gap(&mut self) {
        if !self.lines.is_empty() {
            self.lines.push(Vec::new());
        }
    }
}

/// The line that is typed in, with its cursor in view.
fn typed(field: &Typed, on: bool, width: usize, palette: &Palette) -> Vec<Span<'static>> {
    let mark = Span::styled("› ", palette.style(Role::Accent));
    let caret = match on {
        true => Span::styled("▏", palette.style(Role::Prose)),
        false => Span::raw(""),
    };
    let room = width.saturating_sub(4);
    if field.text.is_empty() {
        let hint = Span::styled(fit(&field.hint, room), palette.style(Role::Faint));
        return vec![mark, caret, hint];
    }
    let hidden = |text: &str| "•".repeat(text.chars().count());
    let (before, after) = field.text.split_at(field.at);
    let (before, after) = match field.secret {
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

/// Draw `question` over the page that is in `area` and called `title`. A small list goes
/// beside the row at `near`.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    question: &Question,
    title: &str,
    near: Option<(u16, u16)>,
    palette: &Palette,
) {
    if let Some(reading) = &question.reading {
        return {
            let ready = question.awaited || question.standing.settled();
            reading::draw(frame, area, reading, ready, palette)
        };
    }
    let most = (area.width as usize).saturating_sub(4);
    if most < 8 || area.height < 5 {
        return;
    }
    let step = question.is_step();
    let inner = match (step, question.is_menu()) {
        (true, _) => most,
        (false, true) if question.field.is_none() && question.text.is_empty() => {
            question.natural().min(most)
        }
        (false, _) => most.min(WIDEST),
    };
    let widest = match (&question.form, step) {
        (None, true) => WIDEST,
        _ => inner,
    };
    let drawn = question.lines(inner.min(widest), palette);
    let mut head = Vec::new();
    if step {
        let count = question.form.as_ref().and_then(Form::count);
        let count = count.unwrap_or_default();
        let room = inner.saturating_sub(cells(&count) + 1);
        let mut path = question.path.clone();
        // Where the settings have the page to themselves, they are one step further.
        path.extend(
            question
                .form
                .as_ref()
                .filter(|form| form.covers_list(inner))
                .map(|_| "Settings".to_owned()),
        );
        let mut steps = way(&path, room, palette);
        let used: usize = steps.iter().map(Span::width).sum();
        steps.push(Span::raw(
            " ".repeat(inner.saturating_sub(used + cells(&count))),
        ));
        steps.push(Span::styled(count, palette.style(Role::Dim)));
        head.push(steps);
        head.push(vec![Span::styled(
            "─".repeat(inner),
            palette.style(Role::Faint),
        )]);
        head.push(Vec::new());
    }
    let chrome = 2 + head.len();
    let all = drawn.lines.len();
    let height = match step {
        true => area.height as usize,
        false => (all + chrome).min(area.height as usize),
    };
    let room = height.saturating_sub(chrome).max(1);
    let area = match step {
        true => area,
        false => placed(area, inner + 4, height, near.filter(|_| question.is_menu())),
    };

    let mut first = question.scroll.get().min(all.saturating_sub(room));
    if question.follow.replace(false) {
        let focus = drawn.focus;
        first = first.min(focus).max((focus + 1).saturating_sub(room));
    }
    question.scroll.set(first);

    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let width = area.width as usize;
    let top = if step { title } else { &question.title };
    let mut lines = vec![match top.is_empty() {
        true => list::edge('╭', '╮', width, palette.style(Role::Dim)),
        false => list::top(width, top, "", palette),
    }];
    let from = area.y + 1 + head.len() as u16;
    let body = drawn.lines.into_iter().skip(first).take(room);
    for line in head.into_iter().chain(body) {
        lines.push(list::row(width, line, Vec::new(), false, palette));
    }
    while lines.len() + 1 < height {
        lines.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    let last = (first + room).min(all);
    let range = (all > room).then(|| format!("{}–{last} of {all}", first + 1));
    lines.push(list::bottom(width, range, palette));
    lines.truncate(height);
    frame.render_widget(Paragraph::new(lines), area);

    if let Some(form) = &question.form {
        let shown = Rect::new(area.x + 2, from, inner as u16, room as u16);
        form.place(shown, drawn.form_from, first);
    }
    let spots = drawn.choices.into_iter().filter_map(|(line, choice)| {
        let y = line.checked_sub(first).filter(|line| *line < room)?;
        let spot = Rect::new(area.x + 1, from + y as u16, area.width - 2, 1);
        Some((spot, choice))
    });
    *question.spots.borrow_mut() = spots.collect();
}

/// The way to a step, the last of it standing out.
pub(super) fn way(path: &[String], width: usize, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut room = width;
    for (at, step) in path.iter().enumerate() {
        if at > 0 {
            spans.push(Span::styled(" › ", palette.style(Role::Faint)));
            room = room.saturating_sub(3);
        }
        let style = match at + 1 == path.len() {
            true => palette.style(Role::Prose).add_modifier(Modifier::BOLD),
            false => palette.style(Role::Dim),
        };
        let step = fit(step, room);
        room -= cells(&step);
        spans.push(Span::styled(step, style));
        if room < 6 {
            break;
        }
    }
    Line::from(spans).spans
}

/// Where a box of this size goes in `area`: under the row at `near`, or over it where there
/// is no room, and in the middle when there is none.
fn placed(area: Rect, width: usize, height: usize, near: Option<(u16, u16)>) -> Rect {
    let (width, height) = (width as u16, height as u16);
    let (x, y) = match near {
        Some((x, y)) => {
            let below = y + 1 + height <= area.bottom();
            let y = match below {
                true => y + 1,
                false => y.saturating_sub(height).max(area.y),
            };
            ((x + 2).min(area.right() - width), y)
        }
        None => (
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
        ),
    };
    Rect::new(x, y, width, height)
}

#[cfg(test)]
mod tests;
