//! How the `/help` screen is drawn: the path to where the person is, the list, and what is
//! known of the row they are on.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};

use super::topics::{Item, Place, Topic, below};
use super::{BESIDE, Laid, Screen, Shape};
use crate::clicks::Zone;
use crate::list::{GAP, cells, fit};
use crate::markdown::{self, Chrome};
use crate::palette_style::PaletteStyle;
use crate::picker::seam;
use crate::view::wrap_styled;

/// The least the screen is drawn at: its edges, the path and the line under it, and three
/// rows.
const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 7;

/// The fewest rows that leave room for a blank one that only sets things apart.
const ROOMY: usize = 18;

/// The cells the topics have beside what is in one, and the most a name takes in the list
/// of what a search found.
const TOPICS: usize = 24;

/// The most cells a line of prose takes. A longer one is hard to read back from.
const MEASURE: usize = 78;

/// The fewest rows of a list that the words about its topic leave.
const LISTED: usize = 4;

/// Draw the screen over `area`, the band between the title and the status row.
///
/// Returns where the caret goes while something is looked for.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    palette: &Palette,
) -> Option<(u16, u16)> {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return None;
    }
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let pen = Pen { palette, screen };
    let width = area.width as usize;
    let height = area.height as usize;
    let inner = width - 4;
    let narrow = area.width < BESIDE;
    if !narrow {
        screen.reading.set(false);
    }
    let reading = screen.reading.get();

    let zone = |x: usize, width: usize| Rect {
        x: area.x + 2 + x as u16,
        width: width as u16,
        ..area
    };
    screen.clicks.clear();
    let mut above = vec![
        pen.path(zone(0, inner), narrow),
        vec![pen.span("─".repeat(inner), Role::Faint)],
    ];
    let mut caret = None;
    if let Some(find) = &screen.find {
        let typed = tail(find, inner.saturating_sub(3));
        caret = Some((
            area.x + 4 + cells(&typed) as u16,
            area.y + 1 + above.len() as u16,
        ));
        above.push(vec![
            pen.span("/ ", Role::Steer),
            pen.span(typed, Role::Prose),
        ]);
        if height >= ROOMY {
            above.push(Vec::new());
        }
    }
    let body = height.saturating_sub(2 + above.len()).max(1);

    // The two panes, with ` │ ` between them.
    let (list_width, beside_width) = match (narrow, reading) {
        (true, true) => (0, inner),
        (true, false) => (inner, 0),
        (false, _) => {
            let list = match (&screen.find, screen.item) {
                (Some(_), _) => (inner - 3) / 2,
                (None, None) => TOPICS,
                (None, Some(_)) => (names(&screen.topic().items) + 1).clamp(TOPICS, inner / 3),
            };
            (list, inner - 3 - list)
        }
    };
    let list = match list_width {
        0 => Vec::new(),
        width => pen.list(width, body),
    };
    let mut shape = Shape {
        narrow,
        rows: body,
        furthest: 0,
        beside: area.x + 2 + list_width as u16,
    };
    let mut range = None;
    let mut within = Vec::new();
    let beside = match beside_width {
        0 => Vec::new(),
        width => {
            let (rows, all, room) = pen.beside(width, body);
            // Beside the topics is what is in the one the person is on.
            if screen.find.is_none() && screen.item.is_none() {
                within = pen.stands(screen.topic(), width);
            }
            shape.rows = room;
            shape.furthest = all.saturating_sub(room);
            if all > room {
                let first = screen.scroll.get().min(shape.furthest);
                range = Some(format!("{}–{} of {all}", first + 1, first + room));
            }
            rows
        }
    };
    screen.shape.set(shape);

    let from = screen.scroll.get().min(shape.furthest);
    let (_, picked) = screen.rows();

    let mut drawn = vec![seam('╭', '╮', Vec::new(), Vec::new(), width, palette)];
    drawn.extend(above.into_iter().map(|line| pen.boxed(line, inner, false)));
    for at in 0..body {
        let mut line = Vec::new();
        let mut on = false;
        if list_width > 0 {
            let (row, place) = list.get(at).cloned().unwrap_or_default();
            if let Some(place) = place {
                let zone = zone(0, list_width);
                screen.clicks.add_row(zone, drawn.len(), Zone::Row(place));
            }
            on = place == Some(picked);
            line = pen.filled(row, list_width, on);
        }
        if beside_width > 0 {
            let item = within.get(from + at).filter(|_| at < shape.rows);
            if let Some((_, Some(item))) = item {
                let zone = zone(list_width + 3, beside_width);
                screen
                    .clicks
                    .add_row(zone, drawn.len(), Zone::Within(*item));
            }
            if list_width > 0 {
                line.push(pen.span(" │ ", Role::Faint));
            }
            line.extend(beside.get(at).cloned().unwrap_or_default());
        }
        drawn.push(pen.boxed(line, inner, on));
    }
    let edge = |text: Option<String>| match text {
        Some(text) => vec![
            Span::raw(" "),
            pen.span(fit(&text, inner / 2 - 2), Role::Faint),
            Span::raw(" "),
        ],
        None => Vec::new(),
    };
    let count = screen
        .find
        .as_ref()
        .map(|_| format!("{} found", screen.found.len()));
    drawn.push(seam('╰', '╯', edge(count), edge(range), width, palette));
    frame.render_widget(Paragraph::new(drawn), area);
    caret
}

type Spans = Vec<Span<'static>>;

struct Pen<'a> {
    palette: &'a Palette,
    screen: &'a Screen,
}

impl Pen<'_> {
    fn span(&self, text: impl Into<String>, role: Role) -> Span<'static> {
        Span::styled(text.into(), self.palette.style(role))
    }

    fn bold(&self, text: impl Into<String>, role: Role) -> Span<'static> {
        let style = self.palette.style(role).add_modifier(Modifier::BOLD);
        Span::styled(text.into(), style)
    }

    /// `line` between the edges of the box, the left one marked beside the row the person
    /// is on.
    fn boxed(&self, line: Spans, inner: usize, on: bool) -> Line<'static> {
        let edge = self.palette.style(Role::Dim);
        let mark = match on {
            true => self.palette.style(Role::Prose),
            false => edge,
        };
        let mut spans = vec![Span::styled("│", mark), Span::raw(" ")];
        let taken = width_of(&line);
        spans.extend(line);
        spans.push(Span::raw(" ".repeat(inner.saturating_sub(taken) + 1)));
        spans.push(Span::styled("│", edge));
        Line::from(spans)
    }

    /// `line` at exactly `width` cells, filled when the person is on it.
    fn filled(&self, mut line: Spans, width: usize, on: bool) -> Spans {
        line.push(Span::raw(" ".repeat(width.saturating_sub(width_of(&line)))));
        if on {
            let fill = self.palette.style(Role::Selected);
            for span in &mut line {
                span.style = span.style.patch(fill);
            }
        }
        line
    }

    /// Where the person is, from the whole of the help down, on the row under the edge of
    /// `area`.
    fn path(&self, area: Rect, narrow: bool) -> Spans {
        let width = usize::from(area.width);
        let screen = self.screen;
        let mut path = vec!["Help".to_owned()];
        match (&screen.find, screen.place()) {
            (Some(_), Some(place)) => self.extend(&mut path, &place),
            (Some(_), None) => {}
            (None, place) => match place.filter(|_| !narrow || screen.reading.get()) {
                Some(place) => self.extend(&mut path, &place),
                None if !narrow || screen.item.is_some() => {
                    path.push(screen.topic().name.clone());
                }
                None => {}
            },
        }
        let last = path.len() - 1;
        let mut spans = Spans::new();
        let mut room = width;
        for (at, text) in path.into_iter().enumerate() {
            if at > 0 {
                if room <= 3 {
                    break;
                }
                spans.push(self.span(" › ", Role::Faint));
                room -= 3;
            }
            let text = fit(&text, room);
            if at < last {
                let part = Rect {
                    x: area.x + (width - room) as u16,
                    width: cells(&text) as u16,
                    ..area
                };
                screen.clicks.add_row(part, 1, Zone::Path(at));
            }
            room -= cells(&text);
            spans.push(match at == last {
                true => self.bold(text, Role::Prose),
                false => self.span(text, Role::Dim),
            });
        }
        spans
    }

    fn extend(&self, path: &mut Vec<String>, place: &Place) {
        let topics = &self.screen.topics;
        match place {
            Place::Sign(topic, sign) => {
                path.push(topics[*topic].name.clone());
                path.push(topics[*topic].signs[*sign].sign.to_owned());
            }
            Place::Item(topic, item, subs) => {
                path.push(topics[*topic].name.clone());
                let item = &topics[*topic].items[*item];
                path.push(item.name.clone());
                for upto in 1..=subs.len() {
                    let sub = below(item, &subs[..upto]);
                    let last = sub.name.rsplit(' ').next().unwrap_or(&sub.name);
                    path.push(last.to_owned());
                }
            }
        }
    }

    /// The rows of the list that fit in `body`, each with its place when it has one.
    fn list(&self, width: usize, body: usize) -> Vec<(Spans, Option<usize>)> {
        let screen = self.screen;
        let narrow = screen.reading.get() || width > TOPICS && screen.item.is_none();
        let mut pinned = Vec::new();
        let mut rows: Vec<(Spans, Option<usize>)> = Vec::new();
        let (_, on) = screen.rows();
        if screen.find.is_some() {
            if screen.found.is_empty() {
                let text = "Nothing matches. Keys are in `/keybinds`.";
                let said = self.markdown(text, width);
                rows.extend(said.into_iter().map(|line| (line, None)));
            }
            let names = screen.found.iter().map(|place| self.named(place).0);
            let names = names.map(|name| cells(&name)).max().unwrap_or(0);
            for (at, place) in screen.found.iter().enumerate() {
                let (name, role, summary) = self.named(place);
                let row = self.row(&name, role, &summary, names.min(TOPICS), width);
                rows.push((self.marked(row), Some(at)));
            }
        } else if screen.item.is_some() {
            let topic = screen.topic();
            // Beside its help the name says enough. Alone, the list says what each does.
            let alone = width > TOPICS.max(names(&topic.items) + 1);
            rows = match alone {
                true => self.stands(topic, width),
                false => self.stand(topic, width, &|_| ""),
            };
            if alone {
                pinned = self.about(topic, width);
            }
        } else {
            let commands = screen.topics.iter().filter(|topic| !topic.set_up).count();
            let apart = body > screen.topics.len();
            let names = screen.topics.iter().map(|topic| cells(&topic.name));
            let names = names.max().unwrap_or(0);
            for (at, topic) in screen.topics.iter().enumerate() {
                if at == commands && apart {
                    rows.push((Spans::new(), None));
                }
                let mut within = String::new();
                if narrow {
                    let items: Vec<&str> =
                        topic.items.iter().map(|item| item.name.as_str()).collect();
                    within = match items.is_empty() {
                        true => "None yet".to_owned(),
                        false => items.join("  "),
                    };
                }
                let row = self.row(&topic.name, Role::Prose, &within, names, width);
                rows.push((dimmed(row, self.palette), Some(at)));
            }
        }
        if body < pinned.len() + LISTED {
            pinned.clear();
        }
        let room = body - pinned.len();
        // The row the person is on is always one of those that are drawn.
        let at = rows.iter().position(|(_, at)| *at == Some(on)).unwrap_or(0);
        let mut first = screen.first.get().min(rows.len().saturating_sub(room));
        if at < first {
            first = at;
        } else if at >= first + room {
            first = at + 1 - room;
        }
        screen.first.set(first);
        let mut drawn: Vec<(Spans, Option<usize>)> =
            rows.into_iter().skip(first).take(room).collect();
        if !pinned.is_empty() {
            drawn.resize(room, (Spans::new(), None));
            drawn.extend(pinned.into_iter().map(|line| (line, None)));
        }
        drawn
    }

    /// The rows of what is in `topic`, each with its place when it is an item.
    fn stands(&self, topic: &Topic, width: usize) -> Vec<(Spans, Option<usize>)> {
        self.stand(topic, width, &|item| &item.summary)
    }

    fn stand<'t>(
        &self,
        topic: &'t Topic,
        width: usize,
        says: &dyn Fn(&'t Item) -> &'t str,
    ) -> Vec<(Spans, Option<usize>)> {
        let mut rows = Vec::new();
        // Those that stand apart are not the person's own.
        if topic.items.iter().all(|item| !item.group.is_empty()) {
            let said = self.markdown(&topic.empty, width.min(MEASURE));
            rows.extend(said.into_iter().map(|line| (line, None)));
        }
        let mut group = "";
        for (at, item) in topic.items.iter().enumerate() {
            if item.group != group {
                group = &item.group;
                if !rows.is_empty() {
                    rows.push((Spans::new(), None));
                }
                rows.push((self.heading(group, width), None));
            }
            let names = names(&topic.items);
            let row = self.row(&item.name, ink(item), says(item), names, width);
            rows.push((row, Some(at)));
        }
        rows
    }

    /// What a search found, as its row says it.
    fn named(&self, place: &Place) -> (String, Role, String) {
        match place {
            Place::Sign(topic, sign) => {
                let sign = self.screen.topics[*topic].signs[*sign];
                (sign.sign.to_owned(), sign.role, sign.does.to_owned())
            }
            Place::Item(topic, item, subs) => {
                let item = self.screen.item(*topic, *item, subs);
                (item.name.clone(), ink(item), item.summary.clone())
            }
        }
    }

    /// A name in a column of `names` cells, and what is said of it, on one line.
    fn row(&self, name: &str, role: Role, says: &str, names: usize, width: usize) -> Spans {
        let name = fit(name, names.min(width));
        let pad = names - cells(&name).min(names) + GAP;
        let room = width.saturating_sub(cells(&name) + pad);
        let mut spans = vec![self.span(name, role)];
        if !says.is_empty() && room > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(self.span(fit(says, room), Role::Prose));
        }
        spans
    }

    /// The words about a topic, under a rule, for the end of a pane.
    fn about(&self, topic: &Topic, width: usize) -> Vec<Spans> {
        let mut lines = Vec::new();
        if !topic.about.is_empty() {
            lines.push(vec![self.span("─".repeat(width), Role::Faint)]);
            lines.extend(self.prose(&topic.about, Role::Dim, width));
        }
        if !topic.signs.is_empty() {
            lines.push(Spans::new());
        }
        for sign in topic.signs {
            let mut does = self
                .prose(sign.does, Role::Dim, width.saturating_sub(3))
                .into_iter();
            let mut first = vec![self.span(sign.sign, sign.role), Span::raw("  ")];
            first.extend(does.next().unwrap_or_default());
            lines.push(first);
            lines.extend(does.map(|line| indented(line, 3)));
        }
        lines
    }

    /// The rows beside the list, or in its place: all that is drawn, how many there are in
    /// all, and how many of those are shown at once.
    fn beside(&self, width: usize, body: usize) -> (Vec<Spans>, usize, usize) {
        let screen = self.screen;
        let mut pinned = Vec::new();
        let lines: Vec<Spans> = if let Some(place) = screen.place() {
            self.laid(place, width)
        } else if screen.find.is_some() {
            Vec::new()
        } else {
            let topic = screen.topic();
            pinned = self.about(topic, width);
            let stands = self.stands(topic, width).into_iter();
            stands.map(|(row, _)| row).collect()
        };
        if body < pinned.len() + LISTED {
            pinned.clear();
        }
        let room = body - pinned.len();
        let all = lines.len();
        let first = screen.scroll.get().min(all.saturating_sub(room));
        let mut drawn: Vec<Spans> = lines.into_iter().skip(first).take(room).collect();
        if !pinned.is_empty() {
            drawn.resize(room, Spans::new());
            drawn.extend(pinned);
        }
        (drawn, all, room)
    }

    /// The help of `place`, laid out again only when it or the room for it has changed.
    fn laid(&self, place: Place, width: usize) -> Vec<Spans> {
        let find = self.screen.find.clone().unwrap_or_default();
        let mut kept = self.screen.laid.borrow_mut();
        let same = kept
            .as_ref()
            .is_some_and(|laid| laid.place == place && laid.find == find && laid.width == width);
        if !same {
            let lines = self.explained(&place, width);
            let lines = lines.into_iter().map(|line| Line::from(self.marked(line)));
            *kept = Some(Laid {
                lines: lines.collect(),
                place,
                find,
                width,
            });
        }
        let lines = kept.iter().flat_map(|laid| &laid.lines);
        lines.map(|line| line.spans.clone()).collect()
    }

    fn explained(&self, place: &Place, width: usize) -> Vec<Spans> {
        let (topic, item, subs) = match place {
            Place::Sign(topic, sign) => {
                let sign = self.screen.topics[*topic].signs[*sign];
                let mut lines = vec![vec![self.bold(sign.sign, sign.role)]];
                lines.extend(self.prose(sign.does, Role::Prose, width));
                return lines;
            }
            Place::Item(topic, item, subs) => (*topic, *item, subs),
        };
        let top = &self.screen.topics[topic].items[item];
        let mut lines = Vec::new();
        let mut on = None;
        if let Some(sub) = subs.first() {
            on = Some(*sub);
            lines.extend(self.said_of(below(top, subs), width, None));
            lines.push(Spans::new());
            lines.push(self.heading(&format!("All of {}", top.name), width));
        }
        lines.extend(self.said_of(top, width, on));
        lines
    }

    /// Everything that is known of `item`, with the subcommand `on` standing out.
    fn said_of(&self, item: &Item, width: usize, on: Option<usize>) -> Vec<Spans> {
        let mut head = vec![self.bold(item.name.clone(), ink(item))];
        if !item.usage.is_empty() {
            head.push(self.span(format!(" {}", item.usage), Role::Dim));
        }
        let mut lines = wrapped(head, width);
        lines.extend(self.prose(&item.summary, Role::Prose, width));
        if !item.aliases.is_empty() {
            let mut also = vec![self.span("Also ", Role::Dim)];
            for (at, alias) in item.aliases.iter().enumerate() {
                if at > 0 {
                    also.push(self.span(", ", Role::Dim));
                }
                also.push(self.span(alias.clone(), Role::Accent));
            }
            lines.extend(wrapped(also, width.min(MEASURE)));
        }
        if !item.facts.is_empty() {
            lines.push(Spans::new());
            let labels = item.facts.iter().map(|(label, _)| cells(label));
            let labels = labels.max().unwrap_or(0).min(width / 3);
            for (label, says) in &item.facts {
                let label = self.span(fit(label, labels), Role::Faint);
                lines.extend(self.beside_label(vec![label], says, labels, width));
            }
        }
        if !item.text.is_empty() {
            lines.push(Spans::new());
            lines.push(self.heading("Instructions", width));
            lines.extend(self.markdown(&item.text, width));
        }
        if !item.details.is_empty() {
            lines.push(Spans::new());
            lines.extend(self.markdown(&item.details, width.min(MEASURE)));
        }
        if !item.subcommands.is_empty() {
            lines.push(Spans::new());
            lines.push(self.heading("Subcommands", width));
            let taken = |sub: &Item| match sub.usage.is_empty() {
                true => cells(&sub.name),
                false => cells(&sub.name) + 1 + cells(&sub.usage),
            };
            // One that is longer than the rest has a line of its own.
            let most = (width / 2).max(1);
            let names = item
                .subcommands
                .iter()
                .map(taken)
                .filter(|cells| *cells <= most);
            let names = names.max().unwrap_or(most / 2);
            for (at, sub) in item.subcommands.iter().enumerate() {
                let mut name = vec![match on == Some(at) {
                    true => self.bold(sub.name.clone(), Role::Accent),
                    false => self.span(sub.name.clone(), Role::Accent),
                }];
                if !sub.usage.is_empty() {
                    name.push(self.span(format!(" {}", sub.usage), Role::Dim));
                }
                if taken(sub) > names {
                    lines.extend(wrapped(name, width));
                    name = Spans::new();
                }
                lines.extend(self.beside_label(name, &sub.summary, names, width));
            }
        }
        lines
    }

    /// `says` in a column of its own after `label`, which has `labels` cells.
    fn beside_label(&self, label: Spans, says: &str, labels: usize, width: usize) -> Vec<Spans> {
        let column = labels + GAP;
        let mut says = self
            .prose(says, Role::Prose, width.saturating_sub(column))
            .into_iter();
        let pad = column.saturating_sub(width_of(&label));
        let mut first = label;
        first.push(Span::raw(" ".repeat(pad)));
        first.extend(says.next().unwrap_or_default());
        let mut lines = vec![first];
        lines.extend(says.map(|line| indented(line, column)));
        lines
    }

    fn heading(&self, text: &str, width: usize) -> Spans {
        let text = fit(text, width);
        let rule = width.saturating_sub(cells(&text) + 1);
        vec![
            self.bold(text, Role::Steer),
            Span::raw(" "),
            self.span("─".repeat(rule), Role::Faint),
        ]
    }

    fn prose(&self, text: &str, role: Role, width: usize) -> Vec<Spans> {
        wrapped(vec![self.span(text, role)], width.min(MEASURE))
    }

    fn markdown(&self, text: &str, width: usize) -> Vec<Spans> {
        let lines = markdown::render(text, width, Chrome::new(self.palette));
        lines.into_iter().map(|line| line.spans).collect()
    }

    /// `line` with what is looked for standing out in it.
    fn marked(&self, line: Spans) -> Spans {
        let find = self.screen.find.as_deref().unwrap_or_default().trim();
        if find.is_empty() {
            return line;
        }
        let find: Vec<char> = find.chars().map(lower).collect();
        let mut cells = chars(&line);
        let mark = self
            .palette
            .style(Role::Warn)
            .add_modifier(Modifier::REVERSED);
        let mut at = 0;
        while at + find.len() <= cells.len() {
            let here = &mut cells[at..at + find.len()];
            if here
                .iter()
                .zip(&find)
                .all(|((ch, _), find)| lower(*ch) == *find)
            {
                for (_, style) in here {
                    *style = mark;
                }
                at += find.len();
            } else {
                at += 1;
            }
        }
        spans(cells)
    }
}

/// The tone a name is in: an agent is known by its own.
fn ink(item: &Item) -> Role {
    match item.command {
        true => Role::Accent,
        false if item.group.is_empty() => Role::Agent,
        false => Role::of_agent(&item.name),
    }
}

/// The cells of the widest name.
fn names(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| cells(&item.name))
        .max()
        .unwrap_or(0)
}

fn lower(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

fn width_of(line: &[Span<'_>]) -> usize {
    line.iter().map(Span::width).sum()
}

fn indented(mut line: Spans, by: usize) -> Spans {
    line.insert(0, Span::raw(" ".repeat(by)));
    line
}

/// The names of the commands of a topic, less loud than the topic.
fn dimmed(mut row: Spans, palette: &Palette) -> Spans {
    if let Some(within) = row.get_mut(2) {
        within.style = palette.style(Role::Dim);
    }
    row
}

fn chars(line: &[Span<'static>]) -> Vec<(char, Style)> {
    line.iter()
        .flat_map(|span| span.content.chars().map(|ch| (ch, span.style)))
        .collect()
}

/// Characters as one span for each stretch of a style.
fn spans(cells: Vec<(char, Style)>) -> Spans {
    let mut spans: Spans = Vec::new();
    for (ch, style) in cells {
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push(ch),
            _ => spans.push(Span::styled(ch.to_string(), style)),
        }
    }
    spans
}

pub(super) fn wrapped(line: Spans, width: usize) -> Vec<Spans> {
    let mut rows = wrap_styled(&chars(&line), width);
    // The space a row broke at can begin the next one.
    for row in rows.iter_mut().skip(1) {
        let words = row.iter().position(|(ch, _)| *ch != ' ');
        row.drain(..words.unwrap_or(row.len()));
    }
    let mut first = true;
    rows.retain(|row| std::mem::take(&mut first) || !row.is_empty());
    rows.into_iter().map(spans).collect()
}

/// The end of `text`, where the caret is, in at most `room` cells.
fn tail(text: &str, room: usize) -> String {
    let mut from = 0;
    while cells(&text[from..]) > room {
        from += text[from..].chars().next().map_or(1, char::len_utf8);
    }
    text[from..].to_owned()
}
