//! The `/keybinds` screen: every binding the surface has, searchable, and the keys
//! to move one.
//!
//! The screen is the other way to write `keybinds.json`. It lists each action with
//! the keys that run it, under the place they work in, narrows the list to what a
//! person searches for, and rebinds the row they are on: press Enter, press the key. A key that
//! another action of the same set already runs is named and asked about before it
//! moves, never swapped. The change is written to the file at once and the keys
//! the surface answers are swapped for the file's, so the next keypress already
//! means what the screen said.
//!
//! The list has the keyboard when the screen opens, and `/` begins a search, in which
//! every plain character is text. The screen's own keys are not bindings: the keys that
//! move, search, choose, and leave are fixed here whatever a person has given a picker.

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

use crate::clicks::{Clicked, Clicks, Zone};
use crate::keymap::{Context, DEFS, Def, Key, KeyAction, Keymap};
use crate::keymap_file;
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::picker;

/// The rows of the box that are not rows of the list: its two edges, the search
/// line, and the line a prompt or a refusal is said on.
const FRAME: usize = 4;

/// The blank rows an airy box has besides, above and below the search line.
const AIR: usize = 2;

/// A box that is shorter gives up its blank rows, to show more keys.
const AIRY: usize = 14;

/// The rows of the terminal the screen leaves to the surface: the title, the blank
/// row above the status line, and the status line.
const CHROME: usize = 3;

/// What the screen is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// In the list or its search: Enter rebinds the row.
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
    /// Whether what is typed goes to the search. The filter is empty otherwise.
    searching: bool,
    /// The action the cursor is on, counted among those the filter lets through.
    picked: usize,
    /// The first line of the list the box draws, headings and blank rows counted.
    first: usize,
    /// The rows of the band the terminal has for the box, set when the screen opens and
    /// again when the terminal changes size.
    band: usize,
    mode: Mode,
    notice: Option<Notice>,
    /// Whether vim editing is on, whose keys are not in the list.
    vim: bool,
    clicks: Clicks<Zone>,
}

/// Why a person who edits with vim keys does not find them here.
const VIM: &str = "Vim editing is on. Its keys are fixed and not listed.";

/// The rows of the band a terminal `height` rows tall has for the box.
fn band(height: u16) -> usize {
    (height as usize).saturating_sub(CHROME)
}

/// The rows of the list a box `band` rows tall has room for.
fn room(band: usize) -> usize {
    let air = if band >= AIRY { AIR } else { 0 };
    band.saturating_sub(FRAME + air).max(1)
}

/// One line of the list.
#[derive(Clone, Copy, Debug)]
enum Drawn {
    Blank,
    Heading(Context),
    /// An action, with its place among those the filter lets through.
    Action(usize, &'static Def),
}

impl Editor {
    /// The screen over `keymap` on a terminal `height` rows tall, in a search for
    /// `filter` unless that is empty.
    pub(crate) fn open(
        keymap: Arc<Keymap>,
        home: Option<PathBuf>,
        filter: &str,
        height: u16,
    ) -> Self {
        let filter = filter.trim().to_owned();
        Self {
            keymap,
            home,
            searching: !filter.is_empty(),
            filter,
            picked: 0,
            first: 0,
            band: band(height),
            mode: Mode::Browse,
            notice: None,
            vim: false,
            clicks: Clicks::default(),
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
        self.band = band(height);
        self.follow();
    }

    /// Whether the search has the keyboard, rather than the list.
    pub(crate) fn searching(&self) -> bool {
        self.searching
    }

    /// Text typed or pasted into the search.
    pub(crate) fn type_filter(&mut self, text: &str) {
        if self.mode != Mode::Browse || !self.searching {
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
    /// key is found by each spelling, `Ctrl+B`, `ctrl+b` or `⌃B`, whichever is drawn.
    fn visible(&self) -> Vec<&'static Def> {
        let needle = self.filter.to_lowercase();
        let words: Vec<&str> = needle.split_whitespace().collect();
        DEFS.iter()
            .filter(|def| {
                let mut text = vec![
                    def.label.to_lowercase(),
                    def.id.to_owned(),
                    def.context.id().to_owned(),
                    def.context.title().to_lowercase(),
                ];
                for key in self.keymap.keys(def.action) {
                    text.push(key.to_string());
                    text.push(key.in_words().join("+").to_lowercase());
                    text.push(key.in_symbols().to_lowercase());
                }
                words
                    .iter()
                    .all(|word| text.iter().any(|text| text.contains(word)))
            })
            .collect()
    }

    /// The row the cursor is on.
    fn selected(&self) -> Option<&'static Def> {
        self.visible().get(self.picked).copied()
    }

    fn refilter(&mut self) {
        self.picked = 0;
        self.first = 0;
        self.notice = None;
    }

    /// Go back to the whole list, with the cursor on the action it is on now.
    fn end_search(&mut self) {
        let held = self.selected().map(|def| def.action);
        self.searching = false;
        self.filter.clear();
        self.refilter();
        self.picked = DEFS
            .iter()
            .position(|def| Some(def.action) == held)
            .unwrap_or(0);
        self.follow();
    }

    /// The lines of the whole list in a box `band` rows tall: the actions the filter lets
    /// through, each context's under its name.
    fn lines(&self, band: usize) -> Vec<Drawn> {
        let mut lines = Vec::with_capacity(DEFS.len() + 16);
        let mut above = None;
        for (at, def) in self.visible().into_iter().enumerate() {
            if above != Some(def.context) {
                if above.is_some() && band >= AIRY {
                    lines.push(Drawn::Blank);
                }
                above = Some(def.context);
                lines.push(Drawn::Heading(def.context));
            }
            lines.push(Drawn::Action(at, def));
        }
        lines
    }

    /// The first of `lines` to draw in `room` rows: the one the box was left on, moved no
    /// further than it takes to show the cursor's row, and the heading right above it.
    fn first_line(&self, lines: &[Drawn], room: usize) -> usize {
        let at = lines
            .iter()
            .position(|line| matches!(line, Drawn::Action(at, _) if *at == self.picked))
            .unwrap_or(0);
        let headed = at
            .checked_sub(1)
            .is_some_and(|above| matches!(lines[above], Drawn::Heading(_)));
        let top = if headed && room > 1 { at - 1 } else { at };
        self.first
            .min(top)
            .max((at + 1).saturating_sub(room))
            .min(lines.len().saturating_sub(room))
    }

    fn follow(&mut self) {
        let len = self.visible().len();
        self.picked = self.picked.min(len.saturating_sub(1));
        self.first = self.first_line(&self.lines(self.band), room(self.band));
    }

    /// How many actions are on screen, which is what a page is.
    fn page(&self) -> usize {
        self.lines(self.band)
            .iter()
            .skip(self.first)
            .take(room(self.band))
            .filter(|line| matches!(line, Drawn::Action(..)))
            .count()
            .max(1)
    }

    /// Move the cursor `rows` down (negative is up), stopping at the ends.
    fn shift(&mut self, rows: isize) {
        self.picked = self.picked.saturating_add_signed(rows);
        self.follow();
    }

    /// Move the cursor one row, wrapping at the ends.
    fn step(&mut self, down: bool) {
        let len = self.visible().len();
        if len > 0 {
            self.picked = (self.picked + if down { 1 } else { len - 1 }) % len;
            self.follow();
        }
    }

    /// Move the cursor a row for a notch of the wheel, while the screen is
    /// browsing: a key being waited for is not asked about another row.
    pub(crate) fn wheel(&mut self, down: bool) {
        if self.mode == Mode::Browse {
            self.shift(if down { 1 } else { -1 });
        }
    }

    /// Take a click at a cell of the screen. A key being waited for is not asked about
    /// another row.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Clicked {
        if self.mode != Mode::Browse {
            return Clicked::Missed;
        }
        match self.clicks.at(x, y) {
            Some((Zone::Row(row), _)) if row == self.picked => Clicked::code(KeyCode::Enter),
            Some((Zone::Row(row), _)) => {
                self.picked = row;
                self.notice = None;
                self.follow();
                Clicked::Moved
            }
            Some((Zone::Find, _)) if !self.searching => Clicked::code(KeyCode::Char('/')),
            _ => Clicked::Missed,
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
            let mut window = list::Window {
                picked: self.picked,
                first: 0,
            };
            window.scroll(self.visible().len(), self.page(), scroll);
            self.picked = window.picked;
            self.follow();
            return Outcome::Stay;
        }
        let leaves = event.code == KeyCode::Esc || (ctrl && event.code == KeyCode::Char('c'));
        if leaves && self.searching {
            self.end_search();
            return Outcome::Stay;
        }
        if leaves {
            return Outcome::Close;
        }
        let plain = !ctrl && !alt;
        match event.code {
            KeyCode::Up => {
                self.step(false);
                Outcome::Stay
            }
            KeyCode::Down => {
                self.step(true);
                Outcome::Stay
            }
            KeyCode::PageUp => {
                self.shift(-(self.page() as isize));
                Outcome::Stay
            }
            KeyCode::PageDown => {
                self.shift(self.page() as isize);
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
            KeyCode::Backspace if self.searching => {
                self.filter.pop();
                self.refilter();
                Outcome::Stay
            }
            KeyCode::Char(ch) if plain && self.searching => {
                self.filter.push(ch);
                self.refilter();
                Outcome::Stay
            }
            KeyCode::Char('/') if plain => {
                self.searching = true;
                self.notice = None;
                Outcome::Stay
            }
            KeyCode::Char('k') if plain => {
                self.step(false);
                Outcome::Stay
            }
            KeyCode::Char('j') if plain => {
                self.step(true);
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
/// Returns where the search's caret goes while the screen is listening for text.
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
    editor.clicks.clear();
    let width = area.width as usize;
    // The frame can be shorter than what the terminal last reported, so what is drawn is
    // measured from it.
    let band = area.height as usize;
    let all = editor.lines(band);
    let total = editor.visible().len();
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

    let airy = band >= AIRY;
    let blank = || list::row(width, Vec::new(), Vec::new(), false, palette);
    if airy {
        lines.push(blank());
    }
    let caret_row = area.y + lines.len() as u16;

    // The search line: what is typed, and how many rows it leaves. What is typed
    // gives up its beginning when the box is too narrow for it, because the caret
    // is after its end.
    let inner = width.saturating_sub(4);
    let count = match editor.filter.is_empty() {
        true => String::new(),
        false => format!("{total} of {}", DEFS.len()),
    };
    let room = inner.saturating_sub(list::cells(&count) + list::GAP);
    let typed = tail_fit(&editor.filter, room);
    let caret = list::cells(&typed);
    let typed = match editor.filter.is_empty() {
        true if editor.searching => Span::styled(list::fit("Key, action, or context", room), faint),
        true => Span::styled(list::fit("/ to search", room), faint),
        false => Span::styled(typed, prose),
    };
    let counted = match count.is_empty() {
        true => Vec::new(),
        false => vec![Span::styled(count, faint)],
    };
    editor.clicks.add_row(area, lines.len(), Zone::Find);
    lines.push(list::row(width, vec![typed], counted, false, palette));
    if airy {
        lines.push(blank());
    }

    // One width for each column, from every row rather than the ones on screen, so
    // the columns do not jump as the list scrolls.
    let widest = DEFS
        .iter()
        .map(|def| list::cells(&spell(editor.keymap.keys(def.action))))
        .max()
        .unwrap_or(0);
    let columns = Columns::of(inner, widest);

    let defaults = Keymap::default_keys();
    let fits = self::room(band);
    let mut on_screen = Vec::new();
    for line in all.iter().skip(editor.first_line(&all, fits)).take(fits) {
        let (index, def) = match line {
            Drawn::Blank => {
                lines.push(blank());
                continue;
            }
            Drawn::Heading(context) => {
                let title = Span::styled(list::fit(context.title(), inner), dim);
                lines.push(list::row(width, vec![title], Vec::new(), false, palette));
                continue;
            }
            Drawn::Action(index, def) => (index, def),
        };
        on_screen.push(*index);
        editor.clicks.add_row(area, lines.len(), Zone::Row(*index));
        let held = editor.keymap.keys(def.action);
        let changed = held != defaults[def.action as usize];
        let keys = columns.keys;
        let text_cells = list::cells(&spell(held));
        let mut left = key_spans(held, keys, palette);
        left.push(Span::raw(
            " ".repeat(keys.saturating_sub(text_cells) + list::GAP),
        ));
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
            *index == editor.picked,
            palette,
        ));
    }
    if all.is_empty() {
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
        lines.push(blank());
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
    let first = on_screen.first().copied().unwrap_or(0);
    let last = on_screen.last().copied().unwrap_or(0);
    let range =
        (first > 0 || last + 1 < total).then(|| format!("{}–{} of {total}", first + 1, last + 1));
    lines.push(picker::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(lines), area);

    (editor.mode == Mode::Browse && editor.searching)
        .then(|| (area.x + 2 + caret as u16, caret_row))
}

/// The mark on a row a person cannot move.
const FIXED: &str = "Fixed";

/// The cells a row keeps for the action's name before another column gives way.
const LABEL_MIN: usize = 10;

/// The fewest cells the keys are cut to: the box is drawn from 12 cells wide, and
/// this and the gap after it are what is left of the least of them.
const KEYS_MIN: usize = 6;

/// How the cells of a row are shared: the keys and the mark of a fixed row, which is
/// not drawn when it is `0` wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Columns {
    keys: usize,
    mark: usize,
}

impl Columns {
    /// The columns of a box `inner` cells wide, with the keys as wide as the
    /// longest list of them.
    ///
    /// The name of the action is what a person came for, so it keeps
    /// [`LABEL_MIN`] cells and the others give way for it: the mark first, and then the
    /// keys, which are cut down to [`KEYS_MIN`] before the row would leave the box.
    fn of(inner: usize, widest: usize) -> Self {
        for mark in [list::cells(FIXED), 0] {
            let columns = Self { keys: widest, mark };
            if columns.spent() + LABEL_MIN <= inner {
                return columns;
            }
        }
        Self {
            keys: inner
                .saturating_sub(list::GAP + LABEL_MIN)
                .clamp(KEYS_MIN, widest.max(KEYS_MIN)),
            mark: 0,
        }
    }

    /// The cells a row takes before its label, with the gap after the keys and the one
    /// that holds the mark away from the label.
    fn spent(self) -> usize {
        let mark = if self.mark > 0 {
            self.mark + list::GAP
        } else {
            0
        };
        self.keys + list::GAP + mark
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
