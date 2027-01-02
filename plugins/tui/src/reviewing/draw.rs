//! How a review is drawn: its name, its tabs, the part that is shown, and the box.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::protocol::{ReviewPart, TaskChange};

use super::tasks::{self, Row};
use super::{Review, Spot, Stage, window};
use crate::browser::question::way;
use crate::browser::reading::MISSING;
use crate::input::Input;
use crate::list::{self, cells, fit};
use crate::markdown::{self, Chrome};
use crate::pager::wrap;
use crate::palette_style::PaletteStyle;
use crate::pictures;
use crate::view::{prompt_cursor, prompt_lines};

/// The most cells that a line of what is read has.
const WIDE: usize = 88;

/// The most lines of the notes that are shown while they are written, and under the answers.
const NOTES: usize = 5;
const NOTES_UNDER: usize = 2;

/// The most choices of a field that are shown at a time.
const CHOICES: usize = 8;

/// The cells that the path leaves for the lines on screen, such as `101–140 of 480`.
const RANGE: usize = 18;

const NOTHING_PICKED: &str = "Choose what Servo does.";

/// A tab as it was laid out, and for what.
pub(super) struct Laid {
    tab: usize,
    width: usize,
    height: u16,
    shows: bool,
    chrome: Chrome,
    rows: Vec<Row>,
}

/// What the tabs are laid out for.
struct Way<'a> {
    width: usize,
    height: u16,
    palette: &'a Palette,
}

impl Way<'_> {
    fn said(&self, text: &str, role: Role) -> impl Iterator<Item = Row> + use<> {
        let style = self.palette.style(role);
        let lines = wrap(text, self.width).into_iter();
        lines.map(move |line| vec![Span::styled(line, style)])
    }

    fn markdown(&self, text: &str) -> Vec<Row> {
        let lines = markdown::render(text, self.width, Chrome::new(self.palette));
        lines.into_iter().map(|line| line.spans).collect()
    }
}

/// `1.4 MB`, as a file's size is told.
fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// What the image `![…](target)` leads to, when a line is nothing else.
fn image(line: &str) -> Option<&str> {
    let (_, target) = line.trim().strip_prefix("![")?.split_once("](")?;
    let target = target.strip_suffix(')')?;
    (!target.contains([')', ' '])).then_some(target)
}

/// `text` in a fence that nothing in it ends.
fn fenced(text: &str, language: &str) -> String {
    let mut fence = "```".to_owned();
    while text.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}{language}\n{text}\n{fence}")
}

impl Review {
    fn rows(&self, way: &Way<'_>) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        let mut labelled = true;
        let parts = self.review.tabs.get(self.tab).map(|tab| &tab.parts);
        // The path ends with the title of what is read, which then needs no heading.
        let title = self.path.last().map(|title| format!("# {title}"));
        let is_said = |part: &ReviewPart| match part {
            ReviewPart::Markdown { text, change: None } => Some(text) == title.as_ref(),
            _ => false,
        };
        let is_cut = cells(&self.path.join(" › ")) + RANGE > way.width;
        let skips =
            usize::from(!is_cut && parts.and_then(|parts| parts.first()).is_some_and(is_said));
        // The row above has the tabs with their notes, so the first line says none of them again.
        let is_a_tab = |part: &ReviewPart| match part {
            ReviewPart::Label { text, note, warns } => {
                let said = (text, note, warns);
                let mut tabs = self.review.tabs.iter();
                tabs.any(|tab| (&tab.name, &tab.note, &tab.warns) == said)
            }
            _ => false,
        };
        for part in parts.into_iter().flatten().skip(skips) {
            if rows.is_empty() && is_a_tab(part) {
                continue;
            }
            if !std::mem::replace(&mut labelled, matches!(part, ReviewPart::Label { .. })) {
                rows.push(Row::new());
            }
            rows.extend(self.part(part, way));
        }
        rows
    }

    fn part(&self, part: &ReviewPart, way: &Way<'_>) -> Vec<Row> {
        let palette = way.palette;
        match part {
            ReviewPart::Markdown { text, change: None } => self.with_images(text, way),
            ReviewPart::Markdown { text, change } => {
                let is_new = *change == Some(TaskChange::New);
                let way = Way {
                    width: way.width.saturating_sub(2).max(1),
                    ..*way
                };
                let mut rows = self.with_images(text, &way);
                let bar = Span::styled("▎ ", palette.style(Role::User));
                for row in &mut rows {
                    if is_new {
                        row.insert(0, bar.clone());
                        continue;
                    }
                    let gone = palette.style(Role::Dim).add_modifier(Modifier::CROSSED_OUT);
                    row.iter_mut().for_each(|span| span.style = gone);
                    row.insert(0, Span::raw("  "));
                }
                rows
            }
            ReviewPart::Said { title, text } => {
                let bold = palette.style(Role::User).add_modifier(Modifier::BOLD);
                let title = wrap(title, way.width).into_iter();
                let mut rows: Vec<Row> = title.map(|line| vec![Span::styled(line, bold)]).collect();
                rows.extend(way.said(text, Role::Prose));
                rows
            }
            ReviewPart::Label { text, note, warns } => {
                let mut row = vec![Span::styled(text.clone(), palette.style(Role::Dim))];
                for (text, role) in [(note, Role::Dim), (warns, Role::Alert)] {
                    if !text.is_empty() {
                        row.push(Span::raw(" "));
                        row.push(Span::styled(text.clone(), palette.style(role)));
                    }
                }
                vec![row]
            }
            ReviewPart::Tasks { tasks } => tasks::rows(tasks, way.width, palette),
            ReviewPart::Code { text, language } => {
                way.markdown(&fenced(text, language.as_deref().unwrap_or_default()))
            }
            ReviewPart::Picture {
                name,
                path,
                width,
                height,
                bytes,
            } => {
                let mut about = vec![name.clone()];
                if width * height > 0 {
                    about.push(format!("{width} × {height}"));
                }
                about.push(size(*bytes));
                let mut rows = shown(path, way);
                let is_shown = !rows.is_empty();
                rows.extend(way.said(&about.join("  "), Role::Dim));
                if !is_shown {
                    rows.extend(way.said("Ctrl+O opens it.", Role::Dim));
                }
                rows
            }
            ReviewPart::Rule => vec![vec![Span::styled(
                "─".repeat(way.width),
                palette.style(Role::Faint),
            )]],
            _ => way.said(MISSING, Role::Warn).collect(),
        }
    }

    /// Markdown with the pictures it embeds, or their names where none can be shown.
    fn with_images(&self, text: &str, way: &Way<'_>) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut before = String::new();
        let mut fence = false;
        let flush = |before: &mut String, rows: &mut Vec<Row>| {
            if !before.trim().is_empty() {
                if !rows.is_empty() {
                    rows.push(Row::new());
                }
                rows.extend(way.markdown(before));
            }
            before.clear();
        };
        for line in text.lines() {
            let start = line.trim_start();
            fence ^= start.starts_with("```") || start.starts_with("~~~");
            let found = image(line).filter(|_| !fence);
            match found.and_then(|target| self.embedded(target)) {
                Some(ReviewPart::Picture { name, path, .. }) => {
                    flush(&mut before, &mut rows);
                    if !rows.is_empty() {
                        rows.push(Row::new());
                    }
                    match shown(path, way) {
                        picture if picture.is_empty() => rows.extend(way.said(name, Role::Steer)),
                        picture => rows.extend(picture),
                    }
                }
                _ => {
                    before.push_str(line);
                    before.push('\n');
                }
            }
        }
        flush(&mut before, &mut rows);
        rows
    }

    /// The names of the tabs in at most `room` cells, with the one on screen among them.
    fn bar(&self, room: usize, palette: &Palette) -> (Row, Vec<(Range, usize)>) {
        let tabs = &self.review.tabs;
        let wide = |at: usize| {
            let tab = &tabs[at];
            let beside = [&tab.note, &tab.warns].into_iter();
            let beside = beside.filter(|text| !text.is_empty());
            cells(&tab.name) + beside.map(|text| cells(text) + 1).sum::<usize>()
        };
        // As many before it as fit with it.
        let mut first = self.tab.min(tabs.len().saturating_sub(1));
        let mut used = tabs.get(first).map_or(0, |_| wide(first));
        while first > 0 && used + 3 + wide(first - 1) + 2 * usize::from(first > 1) <= room {
            first -= 1;
            used += 3 + wide(first);
        }
        let faint = palette.style(Role::Faint);
        let mut row = Row::new();
        let mut spots = Vec::new();
        let mut x = 0;
        if first > 0 {
            row.push(Span::styled("‹ ", faint));
            x = 2;
        }
        for at in first..tabs.len() {
            let tab = &tabs[at];
            let gap = if at == first { 0 } else { 3 };
            if at > self.tab && x + gap + wide(at) + 2 * usize::from(at + 1 < tabs.len()) > room {
                row.push(Span::styled(" ›", faint));
                break;
            }
            row.push(Span::raw(" ".repeat(gap)));
            x += gap;
            let (name, weight) = match at == self.tab {
                true => (Role::Prose, Modifier::BOLD),
                false => (Role::Dim, Modifier::empty()),
            };
            let said = |text: &str, role| {
                Span::styled(text.to_owned(), palette.style(role).add_modifier(weight))
            };
            row.push(said(&tab.name, name));
            for (text, role) in [(&tab.note, Role::Dim), (&tab.warns, Role::Alert)] {
                if !text.is_empty() {
                    row.extend([Span::raw(" "), said(text, role)]);
                }
            }
            spots.push((x..x + wide(at), at));
            x += wide(at);
        }
        (row, spots)
    }

    /// The box: its title, its rows with what a click on each finds, and where the cursor is.
    fn boxed(&self, inner: usize, palette: &Palette) -> Boxed {
        let dim = |text: &str| vec![Span::styled(text.to_owned(), palette.style(Role::Dim))];
        let mut boxed = Boxed::default();
        match &self.stage {
            Stage::Notes => {
                boxed.title = "Notes".to_owned();
                let hint = self.told.as_deref().unwrap_or(&self.review.hint);
                let typed = Typed::of(&self.notes, hint, inner, NOTES);
                boxed.caret = Some((0, typed.caret));
                boxed.rows = typed.rows(palette, Role::Prose);
            }
            Stage::Answers { pick, edits, wants } => {
                boxed.title = "Your answer".to_owned();
                let notes = self.notes();
                let noted = !notes.trim().is_empty();
                for (at, answer) in self.review.answers.iter().enumerate() {
                    let (label, _) = answer.words(noted, self.given(at));
                    boxed.picked = boxed.picked.or((*pick == Some(at)).then_some(at));
                    let row = vec![Span::styled(label.to_owned(), palette.style(Role::Prose))];
                    boxed.rows.push((row, Some(Spot::Answer(at))));
                }
                boxed.rows.push((Row::new(), None));
                let says = pick.and_then(|at| {
                    let answer = self.answer(at)?;
                    Some(answer.words(noted, self.given(at)).1)
                });
                let says = says.as_deref().unwrap_or(NOTHING_PICKED);
                let says = wrap(says, inner).into_iter();
                boxed.rows.extend(says.map(|line| (dim(&line), None)));
                if noted || *edits {
                    const LABEL: usize = 7;
                    let hint = if *wants { &self.review.wanted } else { "" };
                    let room = inner.saturating_sub(LABEL).max(1);
                    let most = if *edits { NOTES } else { NOTES_UNDER };
                    let typed = Typed::of(&self.notes, hint, room, most);
                    if *edits {
                        boxed.caret =
                            Some((boxed.rows.len(), (typed.caret.0 + LABEL, typed.caret.1)));
                    }
                    let role = if *edits { Role::Prose } else { Role::Dim };
                    for (at, (mut row, _)) in typed.rows(palette, role).into_iter().enumerate() {
                        let label = if at == 0 { "Notes  " } else { "       " };
                        row.insert(0, Span::styled(label, palette.style(Role::Dim)));
                        boxed.rows.push((row, Some(Spot::Notes)));
                    }
                }
            }
            Stage::More { pick, at, fields } => {
                let more = self.answer(*pick).and_then(|answer| answer.more.as_ref());
                let Some(more) = more else {
                    return boxed;
                };
                boxed.title.clone_from(&more.title);
                if !more.asks.is_empty() {
                    let asks = wrap(&more.asks, inner).into_iter();
                    boxed.rows.extend(asks.map(|line| (dim(&line), None)));
                }
                let label = more.fields.iter().map(|field| cells(&field.label)).max();
                let label = label.unwrap_or(0) + 2;
                for (here, (field, filled)) in more.fields.iter().zip(fields).enumerate() {
                    if field.choices.is_empty() {
                        let room = inner.saturating_sub(label).max(1);
                        let typed = Typed::of(&filled.line, &field.hint, room, 1);
                        if here == *at {
                            let (x, y) = typed.caret;
                            boxed.caret = Some((boxed.rows.len(), (x + label, y)));
                        }
                        let name = format!("{:<label$}", field.label);
                        let mut rows = typed.rows(palette, Role::Prose);
                        let (row, _) = &mut rows[0];
                        row.insert(0, Span::styled(name, palette.style(Role::Dim)));
                        boxed.rows.append(&mut rows);
                        continue;
                    }
                    if !field.label.is_empty() && more.fields.len() > 1 {
                        boxed.rows.push((dim(&field.label), None));
                    }
                    let seen = window(filled.pick, field.choices.len(), CHOICES);
                    for (to, choice) in field.choices.iter().enumerate() {
                        if !seen.contains(&to) {
                            continue;
                        }
                        if here == *at && to == filled.pick {
                            boxed.picked = Some(boxed.rows.len());
                        }
                        let words = Span::styled(choice.clone(), palette.style(Role::Prose));
                        boxed.rows.push((vec![words], Some(Spot::Choice(to))));
                    }
                }
            }
        }
        boxed
    }
}

type Range = std::ops::Range<usize>;

#[derive(Default)]
struct Boxed {
    title: String,
    rows: Vec<(Row, Option<Spot>)>,
    /// The row that is selected.
    picked: Option<usize>,
    /// The row that is written in begins here, and where in it the cursor is.
    caret: Option<(usize, (usize, usize))>,
}

/// What is typed as it is drawn, with the line that the cursor is on in it.
struct Typed {
    lines: Vec<String>,
    is_hint: bool,
    /// The column, and the line of those in it.
    caret: (usize, usize),
}

impl Typed {
    fn of(input: &Input, hint: &str, room: usize, most: usize) -> Self {
        // A character that a terminal acts on takes a cell, as the cursor counts it.
        let seen = |letter: char| match letter {
            '\n' => '\n',
            letter if letter.is_control() => ' ',
            letter => letter,
        };
        let text: String = input.text().chars().map(seen).collect();
        if text.is_empty() {
            return Self {
                lines: wrap(hint, room).into_iter().take(most).collect(),
                is_hint: true,
                caret: (0, 0),
            };
        }
        // Each control character has the length of its stand-in, but for those of two bytes.
        let before: String = input.text()[..input.cursor()].chars().map(seen).collect();
        let lines = prompt_lines(&text, room);
        let (row, column) = prompt_cursor(&text, before.len(), room);
        let count = lines.len().max(row + 1);
        let shown = window(row, count, most);
        let caret = (column, row - shown.start);
        let lines = shown.map(|at| lines.get(at).cloned().unwrap_or_default());
        Self {
            lines: lines.collect(),
            is_hint: false,
            caret,
        }
    }

    fn rows(self, palette: &Palette, role: Role) -> Vec<(Row, Option<Spot>)> {
        let style = palette.style(if self.is_hint { Role::Faint } else { role });
        let mut lines = self.lines;
        if lines.is_empty() {
            lines.push(String::new());
        }
        let row = |line| (vec![Span::styled(line, style)], Some(Spot::Notes));
        lines.into_iter().map(row).collect()
    }
}

/// The rows of a picture, or none where the terminal shows none.
fn shown(path: &std::path::Path, way: &Way<'_>) -> Vec<Row> {
    let room = pictures::cell().and_then(|cell| pictures::Room::new(cell, way.height));
    let rows = room.map(|room| pictures::rows(path, way.width, room));
    rows.into_iter().flatten().map(|row| vec![row]).collect()
}

/// `row` cut to `room` cells.
fn cut(row: Row, room: usize) -> Row {
    let wide: usize = row.iter().map(Span::width).sum();
    match wide > room {
        true => list::fit_spans(row, room),
        false => row,
    }
}

/// Draw `review` in `area`, and say where the cursor goes.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    review: &Review,
    palette: &Palette,
) -> Option<(u16, u16)> {
    review.clicks.clear();
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let (width, height) = (usize::from(area.width), usize::from(area.height));
    if width < 24 || height < 8 {
        let small = fit("Make the window larger to read this", width);
        frame.render_widget(Paragraph::new(small), area);
        return None;
    }
    let inner = width - 4;
    let mut boxed = review.boxed(inner, palette);
    // What is read keeps a line, at least.
    let roomy = height >= 16;
    let head = if roomy { 4 } else { 2 };
    boxed.rows.truncate(height - head - 3);
    let room = height - head - boxed.rows.len() - 2 - usize::from(roomy);

    let way_there = Way {
        width: inner.min(WIDE),
        height: area.height,
        palette,
    };
    let chrome = Chrome::new(palette);
    let shows = pictures::cell().is_some();
    let mut laid = review.laid.borrow_mut();
    let is_same = laid.as_ref().is_some_and(|laid| {
        laid.tab == review.tab
            && (laid.width, laid.height) == (way_there.width, area.height)
            && (laid.shows, laid.chrome) == (shows, chrome)
    });
    if !is_same {
        *laid = Some(Laid {
            tab: review.tab,
            width: way_there.width,
            height: area.height,
            shows,
            chrome,
            rows: review.rows(&way_there),
        });
    }
    let rows = laid.as_ref().map_or(&[][..], |laid| &laid.rows);
    let furthest = rows.len().saturating_sub(room);
    let scroll = review.scrolls.get(review.tab);
    let first = scroll.map_or(0, std::cell::Cell::get).min(furthest);
    if let Some(scroll) = scroll {
        scroll.set(first);
    }
    review.furthest.set(furthest);
    review.room.set(room);

    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(height);
    let margin = |mut row: Row| {
        row.insert(0, Span::raw("  "));
        Line::from(row)
    };
    let end = (first + room).min(rows.len());
    let range = (furthest > 0).then(|| format!("{}–{end} of {}", first + 1, rows.len()));
    let range = range.unwrap_or_default();
    let path = way(
        &review.path,
        inner.saturating_sub(cells(&range) + 2),
        palette,
    );
    let mut top = path.spans;
    // No box is around it whose edge would make it a title.
    if let Some(title) = top.last_mut() {
        title.style = title.style.add_modifier(Modifier::BOLD);
    }
    let used: usize = top.iter().map(Span::width).sum();
    top.push(Span::raw(
        " ".repeat(inner.saturating_sub(used + cells(&range))),
    ));
    top.push(Span::styled(range, palette.style(Role::Faint)));
    drawn.push(margin(top));
    if roomy {
        drawn.push(Line::default());
    }
    let (bar, tabs) = review.bar(inner, palette);
    for (cells, tab) in tabs {
        let spot = Rect {
            x: area.x + 2 + cells.start as u16,
            y: area.y + drawn.len() as u16,
            width: cells.len() as u16,
            height: 1,
        };
        review.clicks.add(spot.intersection(area), Spot::Tab(tab));
    }
    drawn.push(margin(cut(bar, inner)));
    if roomy {
        drawn.push(Line::default());
    }
    for row in &rows[first..end] {
        let text: String = row.iter().map(|span| span.content.as_ref()).collect();
        for (tab, name) in review.files().filter(|(tab, _)| *tab != review.tab) {
            if let Some(at) = text.find(name) {
                let spot = Rect {
                    x: area.x + 2 + cells(&text[..at]) as u16,
                    y: area.y + drawn.len() as u16,
                    width: cells(name) as u16,
                    height: 1,
                };
                review.clicks.add(spot.intersection(area), Spot::Tab(tab));
            }
        }
        drawn.push(margin(cut(row.clone(), inner)));
    }
    drawn.resize(height - boxed.rows.len() - 2, Line::default());

    let dim = palette.style(Role::Dim);
    drawn.push(list::titled_edge('╭', '╮', width, &boxed.title, dim));
    let from = drawn.len();
    let count = boxed.rows.len();
    for (at, (row, spot)) in boxed.rows.into_iter().enumerate() {
        if let Some(spot) = spot {
            review.clicks.add_row(area, drawn.len(), spot);
        }
        let is_picked = boxed.picked == Some(at);
        drawn.push(list::row(width, row, Vec::new(), is_picked, palette));
    }
    drawn.push(list::bottom(width, None, palette));
    frame.render_widget(Paragraph::new(drawn), area);
    let (start, (column, line)) = boxed.caret?;
    let row = start + line;
    (row < count).then(|| {
        let x = area.x + 2 + column.min(inner) as u16;
        (x, area.y + (from + row) as u16)
    })
}
