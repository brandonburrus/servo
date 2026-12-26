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

use crate::keymap::{Context, DEFS, Def, Key, KeyAction, Keymap};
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
    /// Whether vim editing is on, whose keys are not in the list.
    vim: bool,
}

/// Why a person who edits with vim keys does not find them here.
const VIM: &str = "Vim editing is on. Its keys are fixed and not listed.";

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
            vim: false,
        }
    }

    /// The same screen for a person who edits as `vim` says.
    pub(crate) fn with_vim(mut self, vim: bool) -> Self {
        self.vim = vim;
        self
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

    /// Move the cursor a row for a notch of the wheel, while the screen is
    /// browsing: a key being waited for is not asked about another row.
    pub(crate) fn wheel(&mut self, down: bool) {
        if self.mode == Mode::Browse {
            self.shift(if down { 1 } else { -1 });
        }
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

    /// Whether `key` starts to bind the row under the cursor, or resets it. The screen
    /// takes Enter with whatever is held beside it.
    pub(crate) fn changes_a_row(key: &KeyEvent) -> bool {
        match key.code {
            KeyCode::Enter => true,
            KeyCode::Char('r') => key.modifiers.contains(KeyModifiers::CONTROL),
            _ => false,
        }
    }

    fn browse(&mut self, event: &KeyEvent) -> Outcome {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        let alt = event.modifiers.contains(KeyModifiers::ALT);
        // The screen's own keys are fixed, so one of them a person scrolls with is still
        // the screen's.
        if !Self::changes_a_row(event)
            && let Some(scroll) = self.keymap.scroll(event, Context::Transcript)
        {
            self.window.scroll(self.visible().len(), self.room, scroll);
            self.follow();
            return Outcome::Stay;
        }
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
            Mode::Browse => match &self.notice {
                Some(notice) => Some((
                    notice.text.clone(),
                    if notice.refused {
                        Role::Warn
                    } else {
                        Role::Dim
                    },
                )),
                None => self.vim.then(|| (VIM.to_owned(), Role::Dim)),
            },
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

/// `spans` cut to `room` cells, with a mark in `tail` where they were cut.
pub(crate) fn fit_spans(spans: Vec<Span<'static>>, room: usize, tail: Style) -> Vec<Span<'static>> {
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
pub(crate) fn tail_fit(text: &str, room: usize) -> String {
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
mod tests;
