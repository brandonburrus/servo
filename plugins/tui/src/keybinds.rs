//! The `/keybinds` screen: every binding the surface has, searchable, and the keys
//! to move one.
//!
//! The screen is the other way to write `keybinds.json`. It lists each action with
//! the keys that run it and the place they work in, narrows the list as a person
//! types, and rebinds the row they are on: press Enter, press the key. A key that
//! another action of the same set already runs is named and asked about before it
//! moves, never swapped. The change is written to the file at once and the keys
//! the surface answers are swapped for the file's, so the next keypress already
//! means what the screen said.
//!
//! The screen's own keys are not bindings: typing is the filter, so a letter cannot
//! also be a command, and the keys that move, choose, and leave are fixed here
//! whatever a person has given a picker.

use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use unicode_width::UnicodeWidthChar;

use crate::keymap::{DEFS, Def, Key, KeyAction, Keymap};
use crate::keymap_file;
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::picker;

/// The rows of the box that are not rows of the list: its two edges, the filter
/// line, and the line a prompt or a refusal is said on.
const FRAME: usize = 4;

/// The rows of the terminal the screen leaves to the surface: the title, the blank
/// row above the status line, and the status line.
const CHROME: usize = 3;

/// What the screen is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Browsing: typing narrows the list and Enter rebinds the row.
    Browse,
    /// Waiting for the key that `action` should run.
    Capture(KeyAction),
    /// The key is another action's: waiting for Enter to move it or Esc to keep it.
    Confirm {
        action: KeyAction,
        key: Key,
        holder: KeyAction,
    },
}

/// What a keypress did to the screen, for the surface that holds it.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// Nothing the surface has to act on.
    Stay,
    /// The screen is done.
    Close,
    /// The file changed, and these are the keys the surface answers from now on.
    Changed(Arc<Keymap>),
}

/// A line the screen said about what just happened.
#[derive(Clone, Debug)]
struct Notice {
    text: String,
    /// Whether it says something was refused rather than done.
    refused: bool,
}

/// The `/keybinds` screen.
#[derive(Debug)]
pub(crate) struct Editor {
    keymap: Arc<Keymap>,
    /// Where `keybinds.json` is kept, when there is a home to keep it in.
    home: Option<PathBuf>,
    filter: String,
    window: list::Window,
    /// The rows of the list the terminal has room for: what scrolling is measured
    /// in, set when the screen opens and again when the terminal changes size.
    room: usize,
    mode: Mode,
    notice: Option<Notice>,
}

/// The rows of the list a terminal `height` rows tall has room for.
pub(crate) fn room(height: u16) -> usize {
    (height as usize).saturating_sub(CHROME + FRAME).max(1)
}

impl Editor {
    /// The screen over `keymap`, narrowed to `filter`, on a terminal `height` rows
    /// tall.
    pub(crate) fn open(
        keymap: Arc<Keymap>,
        home: Option<PathBuf>,
        filter: &str,
        height: u16,
    ) -> Self {
        Self {
            keymap,
            home,
            filter: filter.trim().to_owned(),
            window: list::Window::default(),
            room: room(height),
            mode: Mode::Browse,
            notice: None,
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }

    /// Take a new terminal height: the list may now hold a different number of rows.
    pub(crate) fn resize(&mut self, height: u16) {
        self.room = room(height);
        self.follow();
    }

    /// Text typed or pasted into the filter.
    pub(crate) fn type_filter(&mut self, text: &str) {
        if self.mode != Mode::Browse {
            return;
        }
        self.filter
            .extend(text.chars().filter(|ch| !ch.is_control()));
        self.refilter();
    }

    /// The actions the filter lets through, in the order the table has them.
    ///
    /// Every word of the filter has to be found somewhere in a row, so `prompt
    /// newline` finds the one row and `ctrl` finds every row that runs on it. A
    /// key is found by either spelling, `Ctrl+B` or `ctrl+b`.
    fn visible(&self) -> Vec<&'static Def> {
        let needle = self.filter.to_lowercase();
        let words: Vec<&str> = needle.split_whitespace().collect();
        DEFS.iter()
            .filter(|def| {
                let mut text = vec![
                    def.label.to_lowercase(),
                    def.id.to_owned(),
                    def.context.id().to_owned(),
                ];
                for key in self.keymap.keys(def.action) {
                    text.push(key.to_string());
                    text.push(key.spelled().to_lowercase());
                }
                words
                    .iter()
                    .all(|word| text.iter().any(|text| text.contains(word)))
            })
            .collect()
    }

    /// The row the cursor is on.
    fn selected(&self) -> Option<&'static Def> {
        self.visible().get(self.window.picked).copied()
    }

    fn refilter(&mut self) {
        self.window = list::Window::default();
        self.notice = None;
    }

    fn follow(&mut self) {
        let len = self.visible().len();
        self.window.picked = self.window.picked.min(len.saturating_sub(1));
        self.window.follow(|_| 1, self.room.max(1));
        self.window.first = self.window.first.min(len.saturating_sub(self.room));
    }

    /// Move the cursor `rows` down (negative is up), stopping at the ends.
    fn shift(&mut self, rows: isize) {
        let len = self.visible().len();
        if len == 0 {
            return;
        }
        let last = len - 1;
        self.window.picked = self.window.picked.saturating_add_signed(rows).min(last);
        self.follow();
    }

    /// What a keypress does on the screen.
    pub(crate) fn key(&mut self, event: &KeyEvent) -> Outcome {
        // A held key repeats, and a repeat is how a key held down for the question
        // before this one would answer this one: only a press chooses. Browsing
        // takes the repeat, since a held Backspace is how a filter is cleared.
        if event.kind != KeyEventKind::Press && self.mode != Mode::Browse {
            return Outcome::Stay;
        }
        match self.mode {
            Mode::Browse => self.browse(event),
            Mode::Capture(action) => self.capture(action, event),
            Mode::Confirm {
                action,
                key,
                holder,
            } => self.confirm(action, key, holder, event),
        }
    }

    fn browse(&mut self, event: &KeyEvent) -> Outcome {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        let alt = event.modifiers.contains(KeyModifiers::ALT);
        match event.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Char('c') if ctrl => Outcome::Close,
            KeyCode::Up => {
                let len = self.visible().len();
                self.window.step(len, self.room, false);
                self.follow();
                Outcome::Stay
            }
            KeyCode::Down => {
                let len = self.visible().len();
                self.window.step(len, self.room, true);
                self.follow();
                Outcome::Stay
            }
            KeyCode::PageUp => {
                self.shift(-(self.room as isize));
                Outcome::Stay
            }
            KeyCode::PageDown => {
                self.shift(self.room as isize);
                Outcome::Stay
            }
            KeyCode::Home => {
                self.shift(isize::MIN / 2);
                Outcome::Stay
            }
            KeyCode::End => {
                self.shift(isize::MAX / 2);
                Outcome::Stay
            }
            KeyCode::Enter => self.begin(),
            KeyCode::Char('r') if ctrl => self.reset(),
            KeyCode::Backspace => {
                self.filter.pop();
                self.refilter();
                Outcome::Stay
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                self.filter.push(ch);
                self.refilter();
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }

    /// Start waiting for the key the row under the cursor should run.
    fn begin(&mut self) -> Outcome {
        let Some(def) = self.selected() else {
            return Outcome::Stay;
        };
        if def.fixed {
            self.refuse(format!("{} is fixed and cannot be changed", def.label));
            return Outcome::Stay;
        }
        self.notice = None;
        self.mode = Mode::Capture(def.action);
        Outcome::Stay
    }

    fn capture(&mut self, action: KeyAction, event: &KeyEvent) -> Outcome {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        if event.code == KeyCode::Esc || (ctrl && event.code == KeyCode::Char('c')) {
            self.mode = Mode::Browse;
            self.notice = None;
            return Outcome::Stay;
        }
        // A modifier going down on its own is the start of a chord, not the key.
        if matches!(event.code, KeyCode::Modifier(_)) {
            return Outcome::Stay;
        }
        let key = Key::of(event);
        if !key.bindable() {
            self.refuse("That key cannot be bound".to_owned());
            return Outcome::Stay;
        }
        let def = action.def();
        if let Err(why) = keymap_file::usable(key, def.context) {
            self.refuse(why);
            return Outcome::Stay;
        }
        if self.keymap.keys(action) == [key] {
            self.mode = Mode::Browse;
            self.say(format!("{} already runs on {}", def.label, key.spelled()));
            return Outcome::Stay;
        }
        match self.keymap.holder(action, key) {
            Some(holder) => {
                self.mode = Mode::Confirm {
                    action,
                    key,
                    holder,
                };
                self.notice = None;
                Outcome::Stay
            }
            None => self.change(
                vec![(action, vec![key])],
                format!("{} is now {}", def.label, key.spelled()),
            ),
        }
    }

    fn confirm(
        &mut self,
        action: KeyAction,
        key: Key,
        holder: KeyAction,
        event: &KeyEvent,
    ) -> Outcome {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        if event.code == KeyCode::Esc || (ctrl && event.code == KeyCode::Char('c')) {
            self.mode = Mode::Browse;
            self.say(format!("{} keeps {}", holder.def().label, key.spelled()));
            return Outcome::Stay;
        }
        if event.code != KeyCode::Enter || !event.modifiers.is_empty() {
            return Outcome::Stay;
        }
        self.change(
            vec![(holder, self.kept(holder, key)), (action, vec![key])],
            format!(
                "{} is now {}, and {} no longer runs on it",
                action.def().label,
                key.spelled(),
                holder.def().label
            ),
        )
    }

    /// Put the row under the cursor back on the keys it started with.
    fn reset(&mut self) -> Outcome {
        let Some(def) = self.selected() else {
            return Outcome::Stay;
        };
        if def.fixed {
            self.refuse(format!("{} is fixed and cannot be changed", def.label));
            return Outcome::Stay;
        }
        let defaults = Keymap::default_keys().swap_remove(def.action as usize);
        if self.keymap.keys(def.action) == defaults {
            self.say(format!("{} is already on its own keys", def.label));
            return Outcome::Stay;
        }
        // A default another action has since taken is not taken back on the quiet:
        // it is that action's to give up, on its own row.
        for key in &defaults {
            if let Some(holder) = self.keymap.holder(def.action, *key) {
                self.refuse(format!(
                    "{} is held by {}; move that first",
                    key.spelled(),
                    holder.def().label
                ));
                return Outcome::Stay;
            }
        }
        let said = format!("{} is back on {}", def.label, spell(&defaults));
        self.change(vec![(def.action, defaults)], said)
    }

    /// Write `changes` to the file and read it back as the keys now in force.
    fn change(&mut self, changes: Vec<(KeyAction, Vec<Key>)>, said: String) -> Outcome {
        let Some(home) = &self.home else {
            self.mode = Mode::Browse;
            self.refuse("There is no home directory to keep keybinds.json in".to_owned());
            return Outcome::Stay;
        };
        if let Err(problem) = keymap_file::write(home, &changes) {
            self.mode = Mode::Browse;
            self.refuse(problem);
            return Outcome::Stay;
        }
        // What is in force is what the file says, not what this screen believes it
        // wrote: the two cannot disagree for as long as the file is the source.
        let (keymap, _) = keymap_file::load(Some(home));
        self.keymap = Arc::new(keymap);
        self.mode = Mode::Browse;
        self.say(said);
        self.follow();
        Outcome::Changed(Arc::clone(&self.keymap))
    }

    /// The keys `holder` keeps once `key` is moved off it.
    fn kept(&self, holder: KeyAction, key: Key) -> Vec<Key> {
        self.keymap
            .keys(holder)
            .iter()
            .copied()
            .filter(|held| *held != key)
            .collect()
    }

    fn say(&mut self, text: String) {
        self.notice = Some(Notice {
            text,
            refused: false,
        });
    }

    fn refuse(&mut self, text: String) {
        self.notice = Some(Notice {
            text,
            refused: true,
        });
    }

    /// The one line under the list: what the screen is waiting for, or what it just
    /// did or refused.
    fn message(&self) -> Option<(String, Role)> {
        match self.mode {
            Mode::Capture(action) => {
                let def = action.def();
                let keys = self.keymap.keys(action);
                let replaces = match keys.is_empty() {
                    true => String::new(),
                    false => format!(", replacing {}", spell(keys)),
                };
                let ahead = self
                    .notice
                    .as_ref()
                    .map_or(String::new(), |notice| format!("{}. ", notice.text));
                // A refusal rides ahead of the prompt it came from, in the tone it
                // would have had alone, so the reason is not the easy thing to miss.
                let refused = self.notice.as_ref().is_some_and(|notice| notice.refused);
                Some((
                    format!("{ahead}Press the new key for {}{replaces}", def.label),
                    if refused { Role::Warn } else { Role::Prose },
                ))
            }
            Mode::Confirm { key, holder, .. } => {
                let left = self.kept(holder, key);
                let afterwards = match left.is_empty() {
                    true => format!("{} will have no key", holder.def().label),
                    false => format!("{} keeps {}", holder.def().label, spell(&left)),
                };
                Some((
                    format!(
                        "{} already runs {}. Move it here? ({afterwards})",
                        key.spelled(),
                        holder.def().label,
                    ),
                    Role::Prose,
                ))
            }
            Mode::Browse => self.notice.as_ref().map(|notice| {
                (
                    notice.text.clone(),
                    if notice.refused {
                        Role::Warn
                    } else {
                        Role::Dim
                    },
                )
            }),
        }
    }

    /// The rows the box draws when it has `capacity` rows to spend, with the index
    /// each has in the list.
    ///
    /// The window the cursor scrolled to is what is drawn, unless the frame is
    /// shorter than the room the terminal last reported: then the window is pulled
    /// up rather than cut, so the row the cursor is on is never the one that falls
    /// off.
    fn shown(&self, capacity: usize) -> (Vec<(usize, &'static Def)>, usize) {
        let all = self.visible();
        let len = all.len();
        let room = capacity.min(self.room).max(1);
        let mut first = self.window.first.min(len);
        if first + room <= self.window.picked {
            first = (self.window.picked + 1).saturating_sub(room);
        }
        first = first.min(len.saturating_sub(room));
        let rows = all.into_iter().enumerate().skip(first).take(room).collect();
        (rows, len)
    }
}

/// Keys in the key column: each cap in the key tone, the `+` between caps in
/// prose, and the list cut with `…` when the column is narrower than the chord.
fn key_spans(keys: &[Key], room: usize, palette: &Palette) -> Vec<Span<'static>> {
    let faint = palette.style(Role::Faint);
    if keys.is_empty() {
        return vec![Span::styled(list::fit("no key", room), faint)];
    }
    let key_style = palette.style(Role::Key);
    let prose = palette.style(Role::Prose);
    let mut spans = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(", ", prose));
        }
        for (cap_index, cap) in key.caps().into_iter().enumerate() {
            if cap_index > 0 {
                spans.push(Span::styled("+", prose));
            }
            spans.push(Span::styled(cap, key_style));
        }
    }
    fit_spans(spans, room, prose)
}

fn fit_spans(spans: Vec<Span<'static>>, room: usize, tail: Style) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|span| list::cells(&span.content)).sum();
    if total <= room {
        return spans;
    }
    if room == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut used = 0;
    let limit = room - 1;
    for span in spans {
        if used >= limit {
            break;
        }
        let left = limit - used;
        let width = list::cells(&span.content);
        if width <= left {
            used += width;
            out.push(span);
            continue;
        }
        let mut kept = String::new();
        let mut kept_width = 0;
        for ch in span.content.chars() {
            let width = list::cells(&ch.to_string());
            if kept_width + width > left {
                break;
            }
            kept.push(ch);
            kept_width += width;
        }
        if !kept.is_empty() {
            out.push(Span::styled(kept, span.style));
        }
        break;
    }
    out.push(Span::styled("…", tail));
    out
}

/// Keys as a person reads a list of them: `Ctrl+B, PageUp`.
fn spell(keys: &[Key]) -> String {
    match keys.is_empty() {
        true => "no key".to_owned(),
        false => keys
            .iter()
            .map(|key| key.spelled())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// Draw the screen over `area`: the band between the title and the status row.
///
/// Returns where the filter's caret goes while the screen is listening for text.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    editor: &Editor,
    palette: &Palette,
) -> Option<(u16, u16)> {
    if area.width < 12 || (area.height as usize) < FRAME + 1 {
        return None;
    }
    frame.render_widget(Clear, area);
    // Clearing puts back the terminal's own background, which would leave a hole
    // in a page the theme paints.
    frame.buffer_mut().set_style(area, palette.page_style());
    let width = area.width as usize;
    let capacity = (area.height as usize) - FRAME;
    let (rows, total) = editor.shown(capacity);
    let first = rows.first().map_or(0, |(index, _)| *index);
    let last = rows.last().map_or(0, |(index, _)| *index);
    let dim = palette.style(Role::Dim);
    let faint = palette.style(Role::Faint);
    let prose = palette.style(Role::Prose);

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    lines.push(picker::seam(
        '╭',
        '╮',
        vec![
            Span::raw(" "),
            Span::styled("Keybinds", prose),
            Span::raw(" "),
        ],
        Vec::new(),
        width,
        palette,
    ));

    // The filter line: what is typed, and how many rows it leaves. What is typed
    // gives up its beginning when the box is too narrow for it, because the caret
    // is after its end.
    let inner = width.saturating_sub(4);
    let count = match editor.filter.is_empty() {
        true => String::new(),
        false => format!("{total} of {}", DEFS.len()),
    };
    let label = "Search ";
    let room = inner.saturating_sub(label.len() + list::cells(&count) + list::GAP);
    let typed = tail_fit(&editor.filter, room);
    let caret = list::cells(&typed);
    let typed = match editor.filter.is_empty() {
        true => Span::styled(list::fit("by key, action, or context", room), faint),
        false => Span::styled(typed, prose),
    };
    let counted = match count.is_empty() {
        true => Vec::new(),
        false => vec![Span::styled(count, faint)],
    };
    lines.push(list::row(
        width,
        vec![Span::styled(label, dim), typed],
        counted,
        false,
        palette,
    ));

    // One width for each column, from every row rather than the ones on screen, so
    // the columns do not jump as the list scrolls.
    let widest = DEFS
        .iter()
        .map(|def| list::cells(&spell(editor.keymap.keys(def.action))))
        .max()
        .unwrap_or(0);
    let context = DEFS
        .iter()
        .map(|def| list::cells(def.context.id()))
        .max()
        .unwrap_or(0);
    let columns = Columns::of(inner, widest, context);

    let defaults = Keymap::default_keys();
    for (index, def) in &rows {
        let held = editor.keymap.keys(def.action);
        let changed = held != defaults[def.action as usize];
        let keys = columns.keys;
        let text_cells = list::cells(&spell(held));
        let mut left = key_spans(held, keys, palette);
        left.push(Span::raw(
            " ".repeat(keys.saturating_sub(text_cells) + list::GAP),
        ));
        if columns.context > 0 {
            left.push(Span::styled(
                format!("{:<1$}", def.context.id(), columns.context),
                dim,
            ));
            left.push(Span::raw(" ".repeat(list::GAP)));
        }
        let marker = if def.fixed && columns.mark > 0 {
            FIXED
        } else {
            ""
        };
        let room = inner.saturating_sub(columns.spent());
        let label_tone = match changed && !held.is_empty() {
            true => palette.style(Role::Accent),
            false => prose,
        };
        left.push(Span::styled(list::fit(def.label, room), label_tone));
        let right = match def.fixed {
            true => vec![Span::styled(marker.to_owned(), faint)],
            false => Vec::new(),
        };
        lines.push(list::row(
            width,
            left,
            right,
            *index == editor.window.picked,
            palette,
        ));
    }
    if rows.is_empty() {
        lines.push(list::row(
            width,
            vec![Span::styled("No binding matches that", faint)],
            Vec::new(),
            false,
            palette,
        ));
    }
    // The box is exactly the band it was given, so the line and the edge under the
    // list stay where they are however short the list is.
    while lines.len() < area.height as usize - 2 {
        lines.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }

    let (said, role) = editor
        .message()
        .unwrap_or_else(|| (String::new(), Role::Dim));
    lines.push(list::row(
        width,
        vec![Span::styled(list::fit(&said, inner), palette.style(role))],
        Vec::new(),
        false,
        palette,
    ));
    let range =
        (first > 0 || last + 1 < total).then(|| format!("{}–{} of {total}", first + 1, last + 1));
    lines.push(picker::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(lines), area);

    (editor.mode == Mode::Browse)
        .then(|| (area.x + 2 + label.len() as u16 + caret as u16, area.y + 1))
}

/// The mark on a row a person cannot move.
const FIXED: &str = "Fixed";

/// The cells a row keeps for the action's name before another column gives way.
const LABEL_MIN: usize = 10;

/// The fewest cells the keys are cut to: the box is drawn from 12 cells wide, and
/// this and the gap after it are what is left of the least of them.
const KEYS_MIN: usize = 6;

/// How the cells of a row are shared: the keys, the context they are in, and the
/// mark of a fixed row. A column that is `0` wide is not drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Columns {
    keys: usize,
    context: usize,
    mark: usize,
}

impl Columns {
    /// The columns of a box `inner` cells wide, with the keys as wide as the
    /// longest list of them and the context as wide as the longest name.
    ///
    /// The name of the action is what a person came for, so it keeps
    /// [`LABEL_MIN`] cells and the others give way for it: the context first, then
    /// the mark, and last the keys, which are cut down to [`KEYS_MIN`] before the
    /// row would leave the box.
    fn of(inner: usize, widest: usize, context: usize) -> Self {
        let mark = list::cells(FIXED);
        for (context, mark) in [(context, mark), (0, mark), (0, 0)] {
            let columns = Self {
                keys: widest,
                context,
                mark,
            };
            if columns.spent() + LABEL_MIN <= inner {
                return columns;
            }
        }
        Self {
            keys: inner
                .saturating_sub(list::GAP + LABEL_MIN)
                .clamp(KEYS_MIN, widest.max(KEYS_MIN)),
            context: 0,
            mark: 0,
        }
    }

    /// The cells a row takes before its label, with the gap that follows each
    /// column and the one that holds the mark away from it.
    fn spent(self) -> usize {
        let gapped = |width: usize| if width > 0 { width + list::GAP } else { 0 };
        self.keys + list::GAP + gapped(self.context) + gapped(self.mark)
    }
}

/// The end of `text` that fits in `room` cells, with a mark where the front was cut.
fn tail_fit(text: &str, room: usize) -> String {
    if list::cells(text) <= room {
        return text.to_owned();
    }
    let mut kept: Vec<char> = Vec::new();
    // The mark takes a cell, and a wide character takes two, so the count is in
    // cells and never in characters.
    let mut used = 1;
    for ch in text.chars().rev() {
        let wide = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > room {
            break;
        }
        used += wide;
        kept.push(ch);
    }
    kept.reverse();
    format!("…{}", kept.into_iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    /// A directory of its own for one test, cleared if an earlier run left it.
    fn temporary() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "servo-agent-tui-keybinds-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn editor(home: &std::path::Path) -> Editor {
        let (keymap, _) = keymap_file::load(Some(home));
        Editor::open(Arc::new(keymap), Some(home.to_owned()), "", 40)
    }

    /// Move the cursor to the row for `action`, the way a person would: by typing
    /// what finds it and taking the first row.
    fn on(editor: &mut Editor, action: KeyAction) {
        let def = action.def();
        for ch in format!("{} {}", def.context.id(), def.id).chars() {
            editor.key(&press(KeyCode::Char(ch)));
        }
        assert_eq!(
            editor.selected().map(|def| def.action),
            Some(action),
            "the filter `{}` finds the row",
            editor.filter
        );
    }

    fn file(home: &std::path::Path) -> String {
        std::fs::read_to_string(home.join("keybinds.json")).unwrap_or_default()
    }

    fn keys_of(editor: &Editor, action: KeyAction) -> Vec<String> {
        editor
            .keymap
            .keys(action)
            .iter()
            .map(Key::to_string)
            .collect()
    }

    #[test]
    fn the_screen_opens_on_every_action_in_the_order_of_the_table() {
        let home = temporary();
        let editor = editor(&home);
        let seen: Vec<KeyAction> = editor.visible().iter().map(|def| def.action).collect();
        let table: Vec<KeyAction> = DEFS.iter().map(|def| def.action).collect();
        assert_eq!(seen, table);
        assert_eq!(editor.mode(), Mode::Browse);
    }

    #[test]
    fn typing_narrows_the_list_by_key_context_and_action_and_backspace_widens_it() {
        let home = temporary();
        let mut editor = editor(&home);
        let found = |editor: &Editor| -> Vec<&'static str> {
            editor.visible().iter().map(|def| def.id).collect()
        };
        for ch in "ctrl+o".chars() {
            editor.key(&press(KeyCode::Char(ch)));
        }
        assert_eq!(found(&editor), ["toggle_output"], "a key, as it is written");

        editor.type_filter("");
        for _ in 0.."ctrl+o".len() {
            editor.key(&press(KeyCode::Backspace));
        }
        assert_eq!(
            editor.visible().len(),
            DEFS.len(),
            "an empty filter shows all"
        );

        editor.type_filter("Ctrl O");
        assert!(
            found(&editor).contains(&"toggle_output"),
            "a key, as it is read: {:?}",
            found(&editor)
        );

        let mut by_words = self::editor(&home);
        by_words.type_filter("approval deny");
        assert_eq!(found(&by_words), ["deny"], "every word has to be found");

        let mut nothing = self::editor(&home);
        nothing.type_filter("zzz");
        assert!(nothing.visible().is_empty());
        assert_eq!(nothing.selected().map(|def| def.id), None);
    }

    #[test]
    fn the_screen_can_be_opened_already_narrowed() {
        let home = temporary();
        let (keymap, _) = keymap_file::load(Some(&home));
        let editor = Editor::open(Arc::new(keymap), Some(home), "  scroll  ", 40);
        assert_eq!(editor.filter, "scroll");
        assert!(editor.visible().iter().all(|def| def.id.contains("scroll")));
    }

    #[test]
    fn the_cursor_moves_wraps_and_pages_within_the_rows_that_match() {
        let home = temporary();
        let mut editor = editor(&home);
        editor.resize(14);
        assert_eq!(editor.room, 7);
        editor.key(&press(KeyCode::Up));
        assert_eq!(
            editor.window.picked,
            DEFS.len() - 1,
            "up from the top wraps"
        );
        editor.key(&press(KeyCode::Down));
        assert_eq!(editor.window.picked, 0, "and down from the bottom");
        editor.key(&press(KeyCode::PageDown));
        assert_eq!(editor.window.picked, 7);
        editor.key(&press(KeyCode::End));
        assert_eq!(editor.window.picked, DEFS.len() - 1);
        assert!(editor.window.first + editor.room > editor.window.picked);
        editor.key(&press(KeyCode::Home));
        assert_eq!((editor.window.picked, editor.window.first), (0, 0));
    }

    #[test]
    fn a_fixed_row_cannot_be_rebound_or_reset() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Interrupt);
        editor.key(&press(KeyCode::Enter));
        assert_eq!(editor.mode(), Mode::Browse);
        assert!(editor.message().unwrap().0.contains("is fixed"));
        editor.key(&ctrl('r'));
        assert!(editor.message().unwrap().0.contains("is fixed"));
        assert_eq!(file(&home), "", "nothing was written");
    }

    /// The whole journey: find the row, ask to rebind it, press the key, and have
    /// the keys the surface answers from change with the file.
    #[test]
    fn pressing_a_new_key_for_a_row_writes_it_and_changes_the_keys_in_force() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        assert_eq!(editor.mode(), Mode::Capture(KeyAction::Newline));
        assert!(
            editor
                .message()
                .unwrap()
                .0
                .contains("replacing Shift+Enter"),
            "{:?}",
            editor.message()
        );

        let outcome = editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
        let Outcome::Changed(live) = outcome else {
            panic!("the key was taken: {outcome:?}");
        };
        assert_eq!(editor.mode(), Mode::Browse);
        assert_eq!(keys_of(&editor, KeyAction::Newline), ["alt+j"]);
        assert_eq!(
            live.focus(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT)),
            Some(KeyAction::Newline),
            "the keys in force are the file's"
        );
        assert_eq!(live.focus(&press(KeyCode::Enter)), Some(KeyAction::Submit));
        assert!(file(&home).contains("alt+j"), "{}", file(&home));
        assert!(
            editor
                .message()
                .unwrap()
                .0
                .contains(&format!("New line is now {}+J", crate::keymap::ALT))
        );

        // And the file is what a new session would start from.
        let (restarted, warnings) = keymap_file::load(Some(&home));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            restarted.keys(KeyAction::Newline),
            live.keys(KeyAction::Newline)
        );
    }

    #[test]
    fn escape_stops_waiting_for_a_key_and_changes_nothing() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        editor.key(&press(KeyCode::Esc));
        assert_eq!(editor.mode(), Mode::Browse);
        assert_eq!(file(&home), "");
        // A modifier going down alone is not the key, and the wait goes on.
        editor.key(&press(KeyCode::Enter));
        editor.key(&KeyEvent::new(
            KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
            KeyModifiers::NONE,
        ));
        assert_eq!(editor.mode(), Mode::Capture(KeyAction::Newline));
    }

    #[test]
    fn a_key_that_cannot_be_given_is_refused_and_the_wait_goes_on() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        for (key, said) in [
            (press(KeyCode::Char('x')), "types a character"),
            (press(KeyCode::F(15)), "cannot be bound"),
        ] {
            assert!(matches!(editor.key(&key), Outcome::Stay));
            assert_eq!(editor.mode(), Mode::Capture(KeyAction::Newline));
            assert!(editor.message().unwrap().0.contains(said), "{said}");
        }
        assert_eq!(file(&home), "");
        editor.key(&ctrl('c'));
        assert_eq!(editor.mode(), Mode::Browse, "Ctrl+C leaves the wait");
    }

    #[test]
    fn the_key_a_row_already_has_is_not_a_change() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        editor.key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(editor.mode(), Mode::Browse);
        assert!(editor.message().unwrap().0.contains("already runs"));
        assert_eq!(file(&home), "");
    }

    #[test]
    fn a_key_another_action_runs_is_asked_about_and_kept_on_escape() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::CursorLeft);
        editor.key(&press(KeyCode::Enter));
        editor.key(&ctrl('b'));
        assert!(matches!(
            editor.mode(),
            Mode::Confirm {
                action: KeyAction::CursorLeft,
                holder: KeyAction::PageUp,
                ..
            }
        ));
        let said = editor.message().unwrap().0;
        assert!(
            said.contains("Ctrl+B already runs Page up") && said.contains("Page up keeps PageUp"),
            "{said}"
        );
        editor.key(&press(KeyCode::Esc));
        assert_eq!(editor.mode(), Mode::Browse);
        assert_eq!(file(&home), "", "nothing moved");
        assert_eq!(keys_of(&editor, KeyAction::PageUp), ["pageup", "ctrl+b"]);
    }

    #[test]
    fn confirming_moves_only_that_key_and_writes_both_actions() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::CursorLeft);
        editor.key(&press(KeyCode::Enter));
        editor.key(&ctrl('b'));
        let outcome = editor.key(&press(KeyCode::Enter));
        let Outcome::Changed(live) = outcome else {
            panic!("the move was confirmed: {outcome:?}");
        };
        assert_eq!(keys_of(&editor, KeyAction::CursorLeft), ["ctrl+b"]);
        assert_eq!(keys_of(&editor, KeyAction::PageUp), ["pageup"]);
        assert_eq!(
            live.focus(&ctrl('b')),
            Some(KeyAction::CursorLeft),
            "the key runs the action it was moved to"
        );
        let (restarted, warnings) = keymap_file::load(Some(&home));
        assert!(
            warnings.is_empty(),
            "no conflict is left to warn about: {warnings:?}"
        );
        assert_eq!(
            restarted.keys(KeyAction::PageUp),
            live.keys(KeyAction::PageUp)
        );
    }

    #[test]
    fn an_action_that_loses_its_only_key_is_told_so_and_left_with_none() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        editor.key(&ctrl('w'));
        let said = editor.message().unwrap().0;
        assert!(said.contains("Delete word will have no key"), "{said}");
        editor.key(&press(KeyCode::Enter));
        assert!(editor.keymap.keys(KeyAction::DeleteWord).is_empty());
        assert!(file(&home).contains("[]"), "{}", file(&home));
    }

    #[test]
    fn reset_puts_a_row_back_on_its_own_keys_and_drops_its_entry() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&ctrl('r'));
        assert!(
            editor
                .message()
                .unwrap()
                .0
                .contains("already on its own keys")
        );

        editor.key(&press(KeyCode::Enter));
        editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
        assert_eq!(keys_of(&editor, KeyAction::Newline), ["alt+j"]);
        let outcome = editor.key(&ctrl('r'));
        assert!(matches!(outcome, Outcome::Changed(_)), "{outcome:?}");
        assert_eq!(keys_of(&editor, KeyAction::Newline), ["shift+enter"]);
        assert!(!file(&home).contains("newline"), "{}", file(&home));
    }

    #[test]
    fn reset_does_not_take_a_default_back_from_the_action_that_has_it_now() {
        let home = temporary();
        std::fs::write(
            home.join("keybinds.json"),
            r#"{ "prompt": { "newline": "ctrl+t" }, "transcript": { "top": "shift+enter" } }"#,
        )
        .unwrap();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        let before = file(&home);
        editor.key(&ctrl('r'));
        let said = editor.message().unwrap();
        assert!(
            said.0.contains("Shift+Enter is held by Jump to top"),
            "{}",
            said.0
        );
        assert_eq!(said.1, Role::Warn);
        assert_eq!(file(&home), before);
    }

    #[test]
    fn a_broken_file_is_left_alone_and_the_screen_says_why() {
        let home = temporary();
        std::fs::write(home.join("keybinds.json"), "{ nope").unwrap();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        let outcome = editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
        assert!(matches!(outcome, Outcome::Stay));
        let said = editor.message().unwrap();
        assert!(said.0.contains("not valid JSONC"), "{}", said.0);
        assert_eq!(said.1, Role::Warn);
        assert_eq!(file(&home), "{ nope");
        assert_eq!(keys_of(&editor, KeyAction::Newline), ["shift+enter"]);
    }

    #[test]
    fn with_no_home_there_is_nowhere_to_keep_a_change() {
        let (keymap, _) = keymap_file::load(None);
        let mut editor = Editor::open(Arc::new(keymap), None, "", 40);
        on(&mut editor, KeyAction::Newline);
        editor.key(&press(KeyCode::Enter));
        let outcome = editor.key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
        assert!(matches!(outcome, Outcome::Stay));
        assert!(editor.message().unwrap().0.contains("no home directory"));
    }

    #[test]
    fn escape_and_ctrl_c_close_the_screen() {
        let home = temporary();
        for event in [press(KeyCode::Esc), ctrl('c')] {
            let mut editor = editor(&home);
            assert!(matches!(editor.key(&event), Outcome::Close));
        }
    }

    #[test]
    fn a_chord_the_file_cannot_spell_is_refused_not_written_as_another_key() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::SubmitAlternate);
        editor.key(&press(KeyCode::Enter));
        // Super+Enter would be written as `enter`, which `submit` already runs.
        let outcome = editor.key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER));
        assert!(matches!(outcome, Outcome::Stay));
        assert_eq!(editor.mode(), Mode::Capture(KeyAction::SubmitAlternate));
        assert!(editor.message().unwrap().0.contains("cannot be bound"));
        assert_eq!(file(&home), "");

        // A capital in a picker is not the letter the file would spell it as.
        let mut picker = self::editor(&home);
        on(&mut picker, KeyAction::PickerPrevious);
        picker.key(&press(KeyCode::Enter));
        picker.key(&KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT));
        assert_eq!(picker.mode(), Mode::Capture(KeyAction::PickerPrevious));
        assert!(picker.message().unwrap().0.contains("cannot be bound"));
        assert_eq!(keys_of(&picker, KeyAction::PickerNext), ["down", "j"]);
        // The letter itself is fine, and takes the key from the action that had it.
        picker.key(&press(KeyCode::Char('j')));
        assert!(matches!(picker.mode(), Mode::Confirm { .. }));
    }

    /// A key held down repeats, and a repeat must not answer the question the press
    /// before it asked: holding Enter on a row would otherwise start a rebind, take
    /// `submit`'s key, and confirm the move before a hand was lifted.
    #[test]
    fn a_repeat_does_not_answer_while_the_screen_waits_for_a_key() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::SubmitAlternate);
        editor.key(&press(KeyCode::Enter));
        let repeat = KeyEvent::new_with_kind(
            KeyCode::Enter,
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Repeat,
        );
        assert!(matches!(editor.key(&repeat), Outcome::Stay));
        assert_eq!(editor.mode(), Mode::Capture(KeyAction::SubmitAlternate));
        // A press of the same key is the key.
        editor.key(&press(KeyCode::Enter));
        assert!(matches!(editor.mode(), Mode::Confirm { .. }));
        assert!(matches!(editor.key(&repeat), Outcome::Stay));
        assert!(
            matches!(editor.mode(), Mode::Confirm { .. }),
            "still asking"
        );
        assert_eq!(file(&home), "");

        // Browsing takes a repeat: a held Backspace is how a filter is cleared.
        let mut browsing = self::editor(&home);
        browsing.type_filter("abc");
        let backspace = KeyEvent::new_with_kind(
            KeyCode::Backspace,
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Repeat,
        );
        browsing.key(&backspace);
        assert_eq!(browsing.filter, "ab");
    }

    #[test]
    fn text_pasted_while_waiting_for_a_key_is_not_a_filter() {
        let home = temporary();
        let mut editor = editor(&home);
        on(&mut editor, KeyAction::Newline);
        let before = editor.filter.clone();
        editor.key(&press(KeyCode::Enter));
        editor.type_filter("pasted");
        assert_eq!(editor.filter, before);
    }

    /// Keys are green key caps, while the `+` and comma between them keep the
    /// plain prose ink.
    #[test]
    fn key_caps_are_green_and_separators_stay_plain() {
        let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
        let keys = [
            Key::parse("ctrl+enter").unwrap(),
            Key::parse("pageup").unwrap(),
        ];
        let spans = key_spans(&keys, 40, &palette);
        let found = |text: &str| {
            spans
                .iter()
                .find(|span| span.content == text)
                .unwrap_or_else(|| panic!("no span {text:?}: {spans:#?}"))
        };
        assert_eq!(found("Ctrl").style, palette.style(Role::Key));
        assert_eq!(found("Enter").style, palette.style(Role::Key));
        assert_eq!(found("PageUp").style, palette.style(Role::Key));
        assert_eq!(found("+").style, palette.style(Role::Prose));
        assert_eq!(found(", ").style, palette.style(Role::Prose));
        let arrow = key_spans(&keys, 4, &palette);
        assert_eq!(
            arrow.last().unwrap().style,
            palette.style(Role::Prose),
            "a cut key ends in the plain ellipsis: {arrow:#?}"
        );
    }

    #[test]
    fn a_long_filter_gives_up_its_front_and_keeps_what_the_caret_is_after() {
        assert_eq!(tail_fit("short", 10), "short");
        assert_eq!(tail_fit("a longer filter", 8), "… filter");
        // A wide character takes two cells, and the mark one.
        assert_eq!(tail_fit("日本語のラベル", 6), "…ベル");
        for room in 0..12 {
            let kept = tail_fit("日本語 and the rest", room);
            assert!(
                room == 0 || list::cells(&kept) <= room,
                "{room}: {kept:?} takes {} cells",
                list::cells(&kept)
            );
        }
    }
}
