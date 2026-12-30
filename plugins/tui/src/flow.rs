//! A page that draws boxes and arrows from left to right, larger than the screen if it has
//! to be. The arrow keys go from box to box and the view follows.
//!
//! The renderer for Mermaid places the boxes. It is given a letter of its own for every text,
//! repeated for the cells that the text has, so that a clock can go on without a new layout,
//! and so that every text is found again and gets its colour.

use std::cell::Cell;
use std::collections::HashMap;

use crate::diagram::{Part, Piece};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::Span;
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{Diagram, DiagramBox, PageAct, PageAction, PageKey};
use unicode_width::UnicodeWidthChar;

use crate::browser::{key_name, spell_action};
use crate::keymap::{By, Context, Keymap};
use crate::list::{self, cells, fit};
use crate::pager::{Control, one_line, wrap};
use crate::palette_style::PaletteStyle;

/// The widest a diagram is drawn. The renderer has a limit of its own too.
const WIDEST: usize = 4_000;

/// The first of the letters that stand for texts. They are in no text themselves, since they
/// are for private use and a page spells them out.
const LETTERS: u32 = 0xE000;

/// The cells that a text in a box has, at the least and at the most. A step between, so that
/// a text that grows by a letter moves nothing.
const TEXT: (usize, usize) = (12, 40);
const STEP: usize = 4;

/// The most cells that the title of a group has.
const TITLE_MAX: usize = 60;

/// The rows under the diagram that say what the box is.
const ABOUT: usize = 3;

/// The rows from which on there is room for that.
const ROOMY: usize = 12;

/// How far the box that the person goes to stays from the edges.
const MARGIN: (usize, usize) = (3, 1);

/// Where a text or a box is, in cells of the whole diagram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Place {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

/// A layout, which stays as long as nothing but words changes.
struct Laid {
    /// What it was made from.
    source: String,
    /// Each cell, and how it looks unless it is a stand-in for a text.
    rows: Vec<Vec<(char, Role)>>,
    boxes: Vec<Place>,
}

/// One cell: what is in it, and how it looks.
type Drawn = (String, Role, bool);

pub(crate) struct Flow {
    title: String,
    diagram: Diagram,
    laid: Option<Laid>,
    /// The box the person is on.
    at: usize,
    /// The first column and the first row that are on the screen.
    scroll: Cell<(usize, usize)>,
    /// Whether the next frame brings the box into view, and then whether to its middle.
    aim: Cell<Option<bool>>,
    /// The part of the screen that the diagram has.
    room: Cell<Rect>,
    told: Option<String>,
}

fn spelled(mut diagram: Diagram) -> Diagram {
    for each in &mut diagram.boxes {
        each.name = one_line(&each.name);
        for cell in &mut each.state {
            cell.text = one_line(&cell.text);
        }
        each.actions.iter_mut().for_each(spell_action);
    }
    for group in &mut diagram.groups {
        group.title = one_line(&group.title);
    }
    diagram.actions.iter_mut().for_each(spell_action);
    diagram.start = diagram.start.min(diagram.boxes.len().saturating_sub(1));
    diagram
}

/// The cells for a text of `wide` cells.
fn roomed(wide: usize, most: usize) -> usize {
    wide.next_multiple_of(STEP).clamp(TEXT.0, most)
}

fn letters(slot: usize, width: usize) -> String {
    let letter = u32::try_from(slot)
        .ok()
        .and_then(|slot| char::from_u32(LETTERS + slot));
    letter.unwrap_or('\u{F8FF}').to_string().repeat(width)
}

/// `diagram` with a run of a letter in place of every text. Box `n` has the slots `2n` and
/// `2n + 1`, and the titles come after those of all boxes.
fn stand_in(diagram: &Diagram) -> Diagram {
    let mut stands = diagram.clone();
    for (at, each) in stands.boxes.iter_mut().enumerate() {
        let wide = cells(&each.name).max(cells(&each.standing()));
        let width = roomed(wide, TEXT.1);
        each.name = letters(2 * at, width);
        each.kind = Default::default();
        each.state.truncate(1);
        if each.state.is_empty() {
            each.state.push(Default::default());
        }
        each.state[0].text = letters(2 * at + 1, width);
    }
    let from = 2 * stands.boxes.len();
    for (at, group) in stands.groups.iter_mut().enumerate() {
        group.title = letters(from + at, roomed(cells(&group.title), TITLE_MAX));
    }
    stands
}

/// Where everything goes, or `None` when the renderer cannot place it all.
fn lay(source: String, boxes: usize) -> Option<Laid> {
    let rows = crate::diagram::draw(&source, WIDEST)?;
    let cells = |piece: &Piece| {
        let role = match piece.part {
            Part::Group => Role::Faint,
            _ => Role::Dim,
        };
        let letters: Vec<_> = piece.text.chars().map(|letter| (letter, role)).collect();
        letters
    };
    let rows: Vec<Vec<(char, Role)>> = rows
        .iter()
        .map(|row| row.iter().flat_map(cells).collect())
        .collect();
    let mut found: HashMap<u32, Place> = HashMap::new();
    for (y, row) in rows.iter().enumerate() {
        for (x, (letter, _)) in row.iter().enumerate() {
            let Some(slot) = slot(*letter) else {
                continue;
            };
            let first = Place {
                x,
                y,
                width: 0,
                height: 1,
            };
            found.entry(slot).or_insert(first).width += 1;
        }
    }
    let boxes = (0..boxes).map(|at| {
        // Its name is in it with one line for the state under it, and an edge around both.
        let name = found.get(&u32::try_from(2 * at).ok()?)?;
        Some(Place {
            x: name.x.checked_sub(2)?,
            y: name.y.checked_sub(1)?,
            width: name.width + 4,
            height: 4,
        })
    });
    let boxes = boxes.collect::<Option<Vec<_>>>()?;
    Some(Laid {
        source,
        rows,
        boxes,
    })
}

fn slot(letter: char) -> Option<u32> {
    ('\u{E000}'..'\u{F8FF}')
        .contains(&letter)
        .then(|| u32::from(letter) - LETTERS)
}

impl Flow {
    pub(crate) fn new(title: String, diagram: Diagram) -> Self {
        let diagram = spelled(diagram);
        let laid = lay(stand_in(&diagram).mermaid(), diagram.boxes.len());
        Self {
            title,
            at: diagram.start,
            diagram,
            laid,
            scroll: Cell::default(),
            aim: Cell::new(Some(true)),
            room: Cell::default(),
            told: None,
        }
    }

    /// Be `diagram`, where the person was on this one.
    pub(crate) fn show(&mut self, title: String, diagram: Diagram) {
        let diagram = spelled(diagram);
        let was = self.on().map(|each| each.id.clone());
        let same = diagram
            .boxes
            .iter()
            .position(|each| Some(&each.id) == was.as_ref());
        let stays = same.filter(|_| diagram.start == 0);
        self.at = stays.unwrap_or(diagram.start);
        self.title = title;
        let source = stand_in(&diagram).mermaid();
        if self.laid.as_ref().is_none_or(|laid| laid.source != source) {
            self.laid = lay(source, diagram.boxes.len());
            self.aim.set(Some(stays.is_none()));
        } else if stays.is_none() {
            self.aim.set(Some(true));
        }
        self.diagram = diagram;
    }

    pub(crate) fn tell(&mut self, text: &str) {
        self.told = Some(one_line(text));
    }

    fn on(&self) -> Option<&DiagramBox> {
        self.diagram.boxes.get(self.at)
    }

    /// What can be done now, those of the box first.
    pub(crate) fn actions(&self) -> Vec<&PageAction> {
        let own = self.on().into_iter().flat_map(|each| &each.actions);
        let mut actions: Vec<&PageAction> = own.collect();
        for action in &self.diagram.actions {
            let taken = |other: &&PageAction| action.key.is_some() && other.key == action.key;
            if !actions.iter().any(taken) {
                actions.push(action);
            }
        }
        actions
    }

    pub(crate) fn act_on(&self, action: &PageAction) -> PageAct {
        let rows = self.on().map(|each| each.id.clone()).into_iter().collect();
        PageAct::new(&action.id, rows)
    }

    fn act(&self, key: PageKey) -> Control {
        let actions = self.actions();
        let action = actions.iter().find(|action| action.key == Some(key));
        action.map_or(Control::Stay, |action| Control::Act(self.act_on(action)))
    }

    pub(crate) fn hints(&self) -> Vec<(String, String)> {
        let hint = |key: &str, verb: &str| (key.to_owned(), verb.to_owned());
        let mut hints = vec![match self.laid {
            Some(_) => hint("↑↓←→", "Move"),
            None => hint("↑↓←→", "Scroll"),
        }];
        for action in self.actions() {
            if let Some(key) = action.key {
                hints.push(hint(&key_name(key), &action.label));
            }
        }
        hints.push(hint("c", "Copy as Mermaid"));
        hints.push(hint("Esc", "Close"));
        hints
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Control {
        self.told = None;
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let room = self.room.get();
        let page = usize::from(room.height).saturating_sub(1).max(1);
        if let Some(scroll) = keymap.scroll(key, Context::Transcript) {
            let rows = match scroll.by {
                By::Line => 1,
                By::HalfPage => (page / 2).max(1),
                By::Page => page,
                By::End => usize::MAX,
            };
            self.scroll_by(!scroll.up, rows);
            return Control::Stay;
        }
        match key.code {
            KeyCode::Esc => return Control::Close,
            KeyCode::Enter if plain => return self.act(PageKey::Enter),
            KeyCode::Left => self.go(false, true),
            KeyCode::Right => self.go(true, true),
            KeyCode::Up => self.go(false, false),
            KeyCode::Down => self.go(true, false),
            KeyCode::PageUp => self.scroll_by(false, page),
            KeyCode::PageDown => self.scroll_by(true, page),
            KeyCode::Home => self.across(false, usize::MAX),
            KeyCode::End => self.across(true, usize::MAX),
            KeyCode::Char(ch) if plain => {
                let done = self.act(PageKey::Letter(ch));
                match (done, ch) {
                    (Control::Stay, 'c') => return Control::Copy(self.diagram.mermaid()),
                    (Control::Stay, 'h') => self.go(false, true),
                    (Control::Stay, 'l') => self.go(true, true),
                    (Control::Stay, 'k') => self.go(false, false),
                    (Control::Stay, 'j') => self.go(true, false),
                    (done, _) => return done,
                }
            }
            _ => {}
        }
        Control::Stay
    }

    /// Go to the nearest box that way: right or down when `on`, and sideways or not.
    fn go(&mut self, on: bool, sideways: bool) {
        let Some(laid) = &self.laid else {
            return match sideways {
                true => self.across(on, STEP),
                false => self.scroll_by(on, 1),
            };
        };
        let Some(here) = laid.boxes.get(self.at) else {
            return;
        };
        // Twice the middle, so that it is whole. A cell is about twice as tall as it is wide.
        let middle = |place: &Place| {
            let middle = (2 * place.x + place.width, 2 * (2 * place.y + place.height));
            (middle.0.cast_signed(), middle.1.cast_signed())
        };
        let from = middle(here);
        let costs = laid.boxes.iter().enumerate().filter_map(|(at, place)| {
            let to = middle(place);
            let (ahead, aside) = match sideways {
                true => (to.0 - from.0, (to.1 - from.1).abs()),
                false => (to.1 - from.1, (to.0 - from.0).abs()),
            };
            let ahead = if on { ahead } else { -ahead };
            // One above another counts as such only while it is about over it.
            let is_there = ahead > 4 && (sideways || aside <= 28);
            let cost = 2 * ahead + aside * if sideways { 3 } else { 6 };
            is_there.then_some((cost, at))
        });
        if let Some((_, to)) = costs.min() {
            self.at = to;
            self.aim.set(Some(false));
        }
    }

    pub(crate) fn scroll_by(&self, down: bool, rows: usize) {
        let (x, y) = self.scroll.get();
        let y = match down {
            true => y.saturating_add(rows),
            false => y.saturating_sub(rows),
        };
        self.scroll.set((x, y));
        self.clamp();
    }

    /// Scroll sideways.
    pub(crate) fn across(&self, right: bool, columns: usize) {
        let (x, y) = self.scroll.get();
        let x = match right {
            true => x.saturating_add(columns),
            false => x.saturating_sub(columns),
        };
        self.scroll.set((x, y));
        self.clamp();
    }

    /// The columns and rows of all of it.
    fn size(&self) -> (usize, usize) {
        match &self.laid {
            Some(laid) => {
                let widest = laid.rows.iter().map(Vec::len).max();
                (widest.unwrap_or(0), laid.rows.len())
            }
            None => {
                let text = self.diagram.mermaid();
                let widest = text.lines().map(cells).max();
                (widest.unwrap_or(0), text.lines().count())
            }
        }
    }

    /// The columns and rows left free before a drawing that is smaller than its room, so that
    /// it stands in the middle.
    fn before(&self) -> (usize, usize) {
        if self.laid.is_none() {
            return (0, 0);
        }
        let (wide, tall) = self.size();
        let room = self.room.get();
        (
            usize::from(room.width).saturating_sub(wide) / 2,
            usize::from(room.height).saturating_sub(tall) / 2,
        )
    }

    fn clamp(&self) {
        let (wide, tall) = self.size();
        let room = self.room.get();
        let (x, y) = self.scroll.get();
        self.scroll.set((
            x.min(wide.saturating_sub(room.width.into())),
            y.min(tall.saturating_sub(room.height.into())),
        ));
    }

    /// Bring the box into view: to the middle at first, and just far enough after that.
    fn aimed(&self) {
        let place = self.laid.as_ref().and_then(|laid| laid.boxes.get(self.at));
        if let (Some(place), Some(to_middle)) = (place, self.aim.take()) {
            let room = self.room.get();
            let (x, y) = self.scroll.get();
            let seen = |from: usize, size: usize, first: usize, room: u16, margin: usize| {
                let room = usize::from(room);
                if to_middle {
                    return (from + size / 2).saturating_sub(room / 2);
                }
                let last = (from + size + margin).saturating_sub(room);
                first.max(last).min(from.saturating_sub(margin))
            };
            self.scroll.set((
                seen(place.x, place.width, x, room.width, MARGIN.0),
                seen(place.y, place.height, y, room.height, MARGIN.1),
            ));
        }
        self.clamp();
    }

    /// Go to the box at a cell of the screen. A click on the one the person is on opens it.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Control {
        let room = self.room.get();
        if !room.contains((x, y).into()) {
            return Control::Stay;
        }
        let first = self.scroll.get();
        let before = self.before();
        let from_edge = (usize::from(x - room.x), usize::from(y - room.y));
        let (Some(x), Some(y)) = (
            from_edge.0.checked_sub(before.0),
            from_edge.1.checked_sub(before.1),
        ) else {
            return Control::Stay;
        };
        let at = (x + first.0, y + first.1);
        let is_in = |place: &Place| {
            (place.x..place.x + place.width).contains(&at.0)
                && (place.y..place.y + place.height).contains(&at.1)
        };
        let boxes = self.laid.as_ref().map(|laid| &laid.boxes);
        match boxes.and_then(|boxes| boxes.iter().position(is_in)) {
            Some(to) if to == self.at => self.act(PageKey::Enter),
            Some(to) => {
                self.at = to;
                self.aim.set(Some(false));
                Control::Stay
            }
            None => Control::Stay,
        }
    }

    /// The cells of row `y` of the whole diagram.
    fn row(&self, laid: &Laid, y: usize) -> Vec<Drawn> {
        let Some(row) = laid.rows.get(y) else {
            return Vec::new();
        };
        let mut drawn: Vec<Drawn> = Vec::with_capacity(row.len());
        while let Some((letter, role)) = row.get(drawn.len()).copied() {
            let Some(slot) = slot(letter) else {
                drawn.push((letter.to_string(), role, false));
                continue;
            };
            let rest = &row[drawn.len()..];
            let width = rest.iter().take_while(|other| other.0 == letter).count();
            self.text(slot as usize, width, &mut drawn);
        }
        if let Some(place) = laid.boxes.get(self.at)
            && (place.y..place.y + place.height).contains(&y)
        {
            let across = y == place.y || y + 1 == place.y + place.height;
            for x in place.x..place.x + place.width {
                let is_edge = across || x == place.x || x + 1 == place.x + place.width;
                if let Some(cell) = drawn.get_mut(x).filter(|_| is_edge) {
                    (cell.1, cell.2) = (Role::Accent, true);
                }
            }
        }
        drawn
    }

    /// Put the text of a slot into its `width` cells.
    fn text(&self, slot: usize, width: usize, drawn: &mut Vec<Drawn>) {
        let end = drawn.len() + width;
        let boxes = &self.diagram.boxes;
        if let Some(group) = slot
            .checked_sub(2 * boxes.len())
            .and_then(|at| self.diagram.groups.get(at))
        {
            let from = drawn.len();
            put(&fit(&group.title, width), Role::Dim, drawn);
            drawn[from..].iter_mut().for_each(|cell| cell.2 = true);
            // It stands in the edge of the group, which goes on after it.
            if drawn.len() < end {
                put(" ", Role::Dim, drawn);
            }
            drawn.resize(end, ("─".to_owned(), Role::Faint, false));
            return;
        }
        let blank = (" ".to_owned(), Role::Prose, false);
        let each = &boxes[(slot / 2).min(boxes.len().saturating_sub(1))];
        let of = match slot % 2 {
            0 => vec![(each.name.clone(), Role::Steer)],
            _ => each
                .state
                .iter()
                .map(|cell| (cell.text.clone(), cell.tone))
                .collect(),
        };
        let taken = of.iter().map(|(text, _)| cells(text)).sum::<usize>() + of.len().max(1) - 1;
        drawn.resize(drawn.len() + width.saturating_sub(taken) / 2, blank.clone());
        for (at, (text, role)) in of.iter().enumerate() {
            let gap = usize::from(at > 0);
            let room = end.saturating_sub(drawn.len() + gap);
            if room > 0 {
                put(&" ".repeat(gap), Role::Prose, drawn);
                put(&fit(text, room), *role, drawn);
            }
        }
        drawn.resize(end, blank);
    }
}

/// Add `text`, a cell for each column that it takes.
fn put(text: &str, role: Role, drawn: &mut Vec<Drawn>) {
    for letter in text.chars() {
        match letter.width() {
            // It joins the letter before it.
            None | Some(0) => {
                if let Some(last) = drawn.last_mut() {
                    last.0.push(letter);
                }
            }
            Some(wide) => {
                drawn.push((letter.to_string(), role, false));
                for _ in 1..wide {
                    drawn.push((String::new(), role, false));
                }
            }
        }
    }
}

/// The part of `row` from column `first` on that has room in `width` cells.
fn window(row: &[Drawn], first: usize, width: usize, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let seen = row.iter().enumerate().skip(first).take(width);
    for (x, (text, role, bold)) in seen {
        // Half of a wide letter is no letter.
        let is_cut = text.is_empty() && x == first
            || x + 1 == first + width && row.get(x + 1).is_some_and(|next| next.0.is_empty());
        let mut style = palette.style(*role);
        if *bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        spans.push(match is_cut {
            true => Span::raw(" "),
            false => Span::styled(text.clone(), style),
        });
    }
    spans
}

pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, flow: &Flow, palette: &Palette) {
    frame.render_widget(Clear, area);
    let width = usize::from(area.width);
    let inner = width.saturating_sub(4);
    let height = usize::from(area.height);
    let about = match height >= ROOMY {
        true => ABOUT + 1,
        false => 0,
    };
    let body = height.saturating_sub(2 + about).max(1);
    flow.room.set(Rect {
        x: area.x + 2,
        y: area.y + 1,
        width: area.width.saturating_sub(4),
        height: u16::try_from(body).unwrap_or(u16::MAX),
    });
    flow.aimed();
    let (x, y) = flow.scroll.get();
    let (left, above) = flow.before();
    let boxed = |line| list::row(width, line, Vec::new(), false, palette);

    let mut drawn = vec![list::top_with(
        width,
        &flow.title,
        flow.diagram.workflow.as_deref(),
        "",
        palette,
    )];
    let text = flow.laid.is_none().then(|| flow.diagram.mermaid());
    let source: Vec<&str> = text.iter().flat_map(|text| text.lines()).collect();
    drawn.extend((0..above).map(|_| boxed(Vec::new())));
    for y in y..y + body - above {
        let row = match (&flow.laid, source.get(y)) {
            (Some(laid), _) => flow.row(laid, y),
            (None, Some(line)) => {
                let mut row = Vec::new();
                put(line, Role::Prose, &mut row);
                row
            }
            (None, None) => Vec::new(),
        };
        let mut line = vec![Span::raw(" ".repeat(left))];
        line.extend(window(&row, x, inner - left, palette));
        drawn.push(boxed(line));
    }
    if about > 0 {
        let rule = Span::styled("─".repeat(inner), palette.style(Role::Faint));
        drawn.push(boxed(vec![rule]));
        let mut lines = flow.about(inner, palette);
        lines.resize(ABOUT, Vec::new());
        drawn.extend(lines.into_iter().map(boxed));
    }
    let (wide, tall) = flow.size();
    let is_all = wide <= inner && tall <= body;
    let count = flow.diagram.boxes.len();
    let range = (!is_all && count > 0).then(|| format!("{} of {count}", flow.at + 1));
    drawn.push(list::bottom(width, range, palette));
    drawn.truncate(height);
    frame.render_widget(Paragraph::new(drawn), area);
}

impl Flow {
    /// What is said under the diagram: what just happened, or what the box is.
    fn about(&self, width: usize, palette: &Palette) -> Vec<Vec<Span<'static>>> {
        if self.laid.is_none() {
            let why = "This is too large to draw here. c copies it for a program that can.";
            return vec![vec![Span::styled(
                fit(why, width),
                palette.style(Role::Dim),
            )]];
        }
        let Some(each) = self.on() else {
            return Vec::new();
        };
        let mut row = Vec::new();
        put(&each.name, Role::Steer, &mut row);
        put("  ", Role::Prose, &mut row);
        for cell in &each.state {
            put(&cell.text, cell.tone, &mut row);
            put(" ", Role::Prose, &mut row);
        }
        let mut lines = vec![window(&row, 0, width, palette)];
        let (text, role) = match &self.told {
            Some(told) => (told.as_str(), Role::Prose),
            None => (each.about.text.as_str(), each.about.tone),
        };
        let text = crate::pager::spell(text);
        let more = wrap(&text, width.max(1)).into_iter().take(ABOUT - 1);
        lines.extend(more.map(|line| vec![Span::styled(line, palette.style(role))]));
        lines
    }
}

#[cfg(test)]
mod tests;
