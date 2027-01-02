//! How the page is drawn: the path to where the person is on its edge, the views, the rows,
//! and what is behind the one they are on.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{BrowserCell, BrowserRow, BrowserRowKind, Sheet};

use super::lay::{self, Act, Changed, Ink, Layout, Strip, Way, pad};
use super::{Browser, Raw, Sent, Shape, Spot, Zone};
use crate::changed::draw::{Window, drawn_lines};
use crate::list::{GAP, cells, fit, fit_spans};
use crate::markdown::Chrome;
use crate::palette_style::PaletteStyle;
use crate::trail::{self, Part, Trail};
use crate::view::spinner;

/// The fewest rows that leave room for a line between the views and the rows.
const ROOMY: usize = 18;

/// The room that the text of a row keeps in a table.
const NAMED: usize = 22;

/// The widest a cell is under a heading.
const FIGURE: usize = 5;

/// The most cells there are before the name of a row: its indent, its mark, and a space.
const LEAD: usize = 4;

/// Draw the page over `area`, which has room for it.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, browser: &Browser, palette: &Palette) {
    frame.render_widget(Clear, area);
    let pen = Pen { palette, browser };
    let width = area.width as usize;
    let height = area.height as usize;
    let inner = width.saturating_sub(4);
    let narrow = browser.at_width(area.width);
    let mut spots = Vec::new();
    let left = area.x + 2;

    let rows = browser.visible();
    let (trail, opened) = pen.path(area, &mut spots);
    // What the edge says in full needs no heading over the details.
    let is_named = browser.open && opened.is_some_and(|part| trail.says(part));
    let mut above: Vec<Vec<Span<'static>>> = Vec::new();
    let bare = browser.page.rows.is_empty();
    let whole = browser.open || bare;
    // One view needs no name, and leaves its place to what is looked for.
    let tabs = browser.page.views.len() > 1 || browser.typing || browser.finding();
    if !whole && tabs {
        let y = area.y + 1 + above.len() as u16;
        above.push(pen.views(inner, left, y, &mut spots));
        if height >= ROOMY {
            above.push(Vec::new());
        }
    }
    let body = height.saturating_sub(2 + above.len()).max(1);
    let top = area.y + 1 + above.len() as u16;

    // The two panes, with ` │ ` between them.
    let (list_width, sheet_width) = match (whole, narrow) {
        (true, _) => (0, inner),
        (false, true) => (inner, 0),
        (false, false) => {
            let room = inner - 3;
            let list = match browser.view().headings {
                true => room / 2,
                false => room * 5 / 12,
            };
            (list, room - list)
        }
    };
    let list = match list_width {
        0 => Vec::new(),
        _ => pen.list(&rows, list_width, body, (left, top), &mut spots),
    };
    let sheet_left = match list_width {
        0 => left,
        _ => left + list_width as u16 + 3,
    };
    let mut shape = Shape {
        rows: body,
        furthest: 0,
        narrow,
    };
    let mut read = None;
    let sheet = match sheet_width {
        0 => Vec::new(),
        _ => {
            let (lines, all) =
                pen.behind((sheet_width, is_named), body, (sheet_left, top), &mut spots);
            shape.furthest = all.saturating_sub(body);
            if whole && all > body {
                let first = browser.scroll.get().min(shape.furthest);
                read = Some(format!("{}–{} of {all}", first + 1, first + lines.len()));
            }
            lines
        }
    };

    let stops = browser.stops();
    let place = stops.iter().position(|row| *row == browser.at);
    let range = read.or_else(|| place.map(|place| format!("{} of {}", place + 1, stops.len())));
    let mut drawn = Vec::with_capacity(height);
    drawn.push(pen.top(width, &trail));
    for line in above {
        drawn.push(pen.boxed(line, inner, false));
    }
    for at in 0..body {
        let mut line = Vec::new();
        let mut on = false;
        if list_width > 0 {
            let (strip, chosen) = list.get(at).cloned().unwrap_or_default();
            on = chosen;
            line = pen.filled(strip, list_width, chosen);
        }
        if sheet_width > 0 {
            if list_width > 0 {
                line.push(pen.span(" │ ".to_owned(), Role::Faint));
            }
            line.extend(sheet.get(at).cloned().unwrap_or_default());
        }
        drawn.push(pen.boxed(line, inner, on));
    }
    drawn.push(crate::list::bottom(width, range, palette));
    drawn.truncate(height);
    frame.render_widget(Paragraph::new(drawn), area);
    browser.shape.set(shape);
    *browser.spots.borrow_mut() = spots;
}

struct Pen<'a> {
    palette: &'a Palette,
    browser: &'a Browser,
}

impl Pen<'_> {
    fn span(&self, text: String, role: Role) -> Span<'static> {
        Span::styled(text, self.palette.style(role))
    }

    /// `line` between the edges of the box, the left one marked when a row is on it.
    fn boxed(&self, line: Vec<Span<'static>>, inner: usize, on: bool) -> Line<'static> {
        let taken: usize = line.iter().map(Span::width).sum();
        let edge = self.palette.style(Role::Dim);
        let mark = match on {
            true => self.palette.style(Role::Prose),
            false => edge,
        };
        let mut spans = vec![Span::styled("│", mark), Span::raw(" ")];
        spans.extend(line);
        spans.push(Span::raw(" ".repeat(inner.saturating_sub(taken) + 1)));
        spans.push(Span::styled("│", edge));
        Line::from(spans)
    }

    /// `line` at exactly `width` cells, filled when the person is on it.
    fn filled(&self, mut line: Vec<Span<'static>>, width: usize, on: bool) -> Vec<Span<'static>> {
        let taken: usize = line.iter().map(Span::width).sum();
        line.push(Span::raw(" ".repeat(width.saturating_sub(taken))));
        if on {
            let fill = self.palette.style(Role::Selected);
            for span in &mut line {
                span.style = span.style.patch(fill);
            }
        }
        line
    }

    /// The top edge: the path to where the person is, and what the level they are at comes to.
    fn top(&self, width: usize, trail: &Trail) -> Line<'static> {
        let browser = self.browser;
        // They are about the list, and so is the path then.
        let listed = !self.is_deep();
        let whole = browser
            .page
            .rows
            .iter()
            .find(|row| row.kind == BrowserRowKind::Whole && row.within == browser.within)
            .filter(|_| listed);
        let taken: usize = trail.spans.iter().map(Span::width).sum();
        let mut room = width.saturating_sub(trail::EDGES + 1 + taken);
        // What went wrong is said last, so the facts before it are what gives way.
        let mut kept = Vec::new();
        for fact in whole.into_iter().flat_map(|row| row.facts.iter().rev()) {
            let taken = 3 + cells(&fact.text);
            if taken > room {
                break;
            }
            room -= taken;
            kept.push(fact);
        }
        let facts = kept.into_iter().rev().flat_map(|fact| {
            [
                self.span(" · ".to_owned(), Role::Faint),
                self.span(fact.text.clone(), fact.tone),
            ]
        });
        let mut behind = Vec::new();
        if listed && !browser.page.facts.is_empty() {
            behind.extend(browser.page.facts.iter().flat_map(|fact| {
                let text = self.span(fact.text.clone(), fact.tone);
                [Span::raw(" "), text]
            }));
            behind.push(Span::raw(" "));
        }
        trail::top(width, trail, facts.collect(), behind, self.palette)
    }

    /// Whether the person is at one row, and no longer at the list that has it.
    fn is_deep(&self) -> bool {
        let browser = self.browser;
        browser.open || browser.sent.is_some() || browser.raw != Raw::No
    }

    /// The path from the top to where the person is, and which part of it is the row that they
    /// opened.
    ///
    /// A message and a step are cut before anything else is, because they are long and
    /// the list has them in full. What the person went into is never cut.
    fn path(&self, area: Rect, spots: &mut Vec<Spot>) -> (Trail, Option<usize>) {
        let browser = self.browser;
        let rows = &browser.page.rows;
        let whole = |level: Option<usize>| {
            rows.iter()
                .position(|row| row.kind == BrowserRowKind::Whole && row.within == level)
        };
        let of_row = |part: Part, row: usize| Part {
            tone: rows[row].tone,
            ..part
        };
        // Each with the row that it leads to.
        let under = browser.trail.iter();
        let mut path: Vec<(Part, Option<usize>)> =
            under.map(|title| (Part::long(title), None)).collect();
        // With no row for the whole, the way back to the top is to what was gone into there.
        let levels = match self.is_deep() {
            true => browser.above(browser.at),
            false => browser.levels(),
        };
        let title = Part {
            workflow: browser.page.workflow.clone(),
            ..Part::new(&browser.title)
        };
        path.push((title, whole(None).or(levels.first().copied())));
        for level in levels {
            let stands = whole(Some(level)).unwrap_or(level);
            path.push((
                of_row(Part::new(called(&rows[stands])), stands),
                Some(stands),
            ));
        }
        let row = rows.get(browser.at).filter(|_| self.is_deep());
        if let Some(head) = row.and_then(|row| browser.head(row)) {
            path.push((of_row(Part::long(&rows[head].text), head), Some(head)));
        }
        let opened = row.map(|_| path.len());
        if let Some(row) = row {
            // One that stands for a level is what that level is called one step before.
            let text = match row.kind {
                BrowserRowKind::Whole => &row.text,
                _ => called(row),
            };
            let part = of_row(Part::long(text.trim_start()), browser.at);
            path.push((part, Some(browser.at)));
        }
        let says = browser.sent.map(|sent| match sent {
            Sent::Model => "Sent to the model",
            Sent::Reviewer => "Sent to the reviewer",
        });
        let raw = match (browser.sent, browser.raw) {
            (_, Raw::No) => None,
            (Some(Sent::Reviewer), _) => Some("As kept"),
            (Some(Sent::Model), _) => Some("Exact body"),
            (_, Raw::Records) => Some("Records"),
            (_, Raw::Lines) => Some("Exact lines"),
        };
        let says = says.into_iter().chain(raw);
        path.extend(says.map(|says| (Part::new(says), None)));

        let (parts, leads): (Vec<Part>, Vec<Option<usize>>) = path.into_iter().unzip();
        let room = usize::from(area.width).saturating_sub(trail::EDGES);
        let trail = trail::trail(parts, room, self.palette);
        let title = browser.trail.len();
        for (at, (place, row)) in trail.places(area).zip(leads).enumerate() {
            let zone = match row {
                Some(row) => Zone::Path(row),
                None if at == title && self.is_deep() => Zone::List,
                None => continue,
            };
            spots.push(Spot {
                y: place.y,
                from: place.x,
                to: place.right(),
                zone,
            });
        }
        (trail, opened)
    }

    /// The views with how many rows each has, and what is looked for.
    fn views(&self, width: usize, x: u16, y: u16, spots: &mut Vec<Spot>) -> Vec<Span<'static>> {
        let browser = self.browser;
        let find = match (browser.typing, browser.finding()) {
            (true, _) => format!("/ {}▏", browser.find),
            (false, true) => format!("/ {}", browser.find),
            (false, false) => String::new(),
        };
        let names: Vec<(usize, String)> = browser
            .page
            .views
            .iter()
            .enumerate()
            .filter(|_| browser.page.views.len() > 1)
            .map(|(at, view)| (at, format!("{} {}", view.name, browser.count(at))))
            .collect();
        let all: usize = names.iter().map(|(_, name)| cells(name) + GAP).sum();
        let mut spans = Vec::new();
        let mut used = 0;
        for (at, name) in names {
            let on = at == browser.view;
            // With no room for them all, what is typed is worth more than the others.
            if all + cells(&find) > width && !find.is_empty() && !on {
                continue;
            }
            let name = fit(&name, width.saturating_sub(used));
            let taken = cells(&name);
            if taken == 0 {
                break;
            }
            spots.push(Spot {
                y,
                from: x + used as u16,
                to: x + (used + taken) as u16,
                zone: Zone::View(at),
            });
            let style = match on {
                true => self
                    .palette
                    .style(Role::Prose)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                false => self.palette.style(Role::Dim),
            };
            spans.push(Span::styled(name, style));
            let gap = GAP.min(width.saturating_sub(used + taken));
            spans.push(Span::raw(" ".repeat(gap)));
            used += taken + gap;
        }
        if !find.is_empty() {
            spans.push(self.span(fit(&find, width.saturating_sub(used)), Role::Steer));
        }
        spans
    }

    /// The rows in view, each with whether the person is on it.
    fn list(
        &self,
        rows: &[usize],
        width: usize,
        room: usize,
        (x, y): (u16, u16),
        spots: &mut Vec<Spot>,
    ) -> Vec<(Vec<Span<'static>>, bool)> {
        let browser = self.browser;
        let view = browser.view();
        let heads = view.headings || view.table.is_some();
        let mut columns = view.columns.clone();
        let mut widths = match heads {
            true => self.widths(rows, &columns),
            false => Vec::new(),
        };
        if heads {
            self.make_room(&mut columns, &mut widths, width);
        }
        let mut drawn = Vec::new();
        if heads {
            drawn.push((self.headings(&columns, &widths, width), false));
        }
        if rows.is_empty() {
            let none = match browser.finding() {
                true => "Nothing matches",
                false => "Nothing here",
            };
            drawn.push((vec![self.span(none.to_owned(), Role::Dim)], false));
            return drawn;
        }
        // Room before each message, so that what belongs to it stands together.
        let mut lines: Vec<Option<usize>> = Vec::with_capacity(rows.len());
        for row in rows {
            let kind = browser.page.rows[*row].kind;
            let heads = matches!(kind, BrowserRowKind::Head | BrowserRowKind::Label);
            if heads && !lines.is_empty() {
                lines.push(None);
            }
            lines.push(Some(*row));
        }
        let room = room.saturating_sub(drawn.len()).max(1);
        let on = lines
            .iter()
            .position(|line| *line == Some(browser.at))
            .unwrap_or(0);
        // A row or two past the one the person is on, so that they see where they go.
        let margin = 2.min(room.saturating_sub(1) / 2);
        let mut first = browser.first.get();
        first = first.min(on.saturating_sub(margin));
        if on + margin >= first + room {
            first = on + margin + 1 - room;
        }
        first = first.min(lines.len().saturating_sub(room));
        browser.first.set(first);
        for line in lines.into_iter().skip(first).take(room) {
            let Some(row) = line else {
                drawn.push((Vec::new(), false));
                continue;
            };
            if browser.page.rows[row].kind != BrowserRowKind::Label {
                spots.push(Spot {
                    y: y + drawn.len() as u16,
                    from: x.saturating_sub(1),
                    to: x + width as u16,
                    zone: Zone::Row(row),
                });
            }
            drawn.push((self.row(row, &columns, &widths, width), row == browser.at));
        }
        drawn
    }

    /// Leave optional columns out until the rows can say what they are, and then cut the
    /// widest of the others.
    fn make_room(&self, columns: &mut Vec<usize>, widths: &mut Vec<usize>, width: usize) {
        let page = &self.browser.page;
        let over = |widths: &[usize]| {
            let taken: usize = widths.iter().map(|wide| wide + GAP).sum();
            (taken + NAMED).saturating_sub(width)
        };
        while over(widths) > 0 {
            let optional = |column: &usize| page.columns.get(*column).is_some_and(|c| c.optional);
            let Some(at) = columns.iter().rposition(optional) else {
                break;
            };
            columns.remove(at);
            widths.remove(at);
        }
        let over = over(widths);
        if let Some(widest) = widths.iter_mut().max() {
            *widest = widest.saturating_sub(over).max(FIGURE);
        }
    }

    /// How wide each column is under its heading.
    fn widths(&self, rows: &[usize], columns: &[usize]) -> Vec<usize> {
        let browser = self.browser;
        columns
            .iter()
            .map(|column| {
                let name = browser.page.columns.get(*column);
                let name = name.map_or(0, |column| cells(&column.name));
                rows.iter()
                    .filter_map(|row| browser.page.rows[*row].cells.get(*column))
                    .map(|cell| cells(&cell.text))
                    .fold(name.max(FIGURE), usize::max)
            })
            .collect()
    }

    fn headings(&self, columns: &[usize], widths: &[usize], width: usize) -> Vec<Span<'static>> {
        let browser = self.browser;
        let order = browser
            .sort
            .and_then(|column| browser.page.columns.get(column))
            .and_then(|column| column.sorted.clone())
            .or_else(|| {
                browser
                    .view()
                    .table
                    .as_ref()
                    .map(|name| format!("  {name}"))
            })
            .unwrap_or_else(|| "In order".to_owned());
        let table = browser.view().table.is_some();
        let mut after = String::new();
        for (column, wide) in columns.iter().zip(widths) {
            let name = browser.page.columns.get(*column);
            let name = name.map_or("", |column| column.name.as_str());
            let (gap, wide) = (GAP, *wide);
            after.push_str(&match table {
                true => format!("{:gap$}{name:<wide$}", ""),
                false => format!("{:gap$}{name:>wide$}", ""),
            });
        }
        let room = width.saturating_sub(cells(&after));
        let order = fit(&order, room);
        let gap = room.saturating_sub(cells(&order));
        vec![self.span(format!("{order}{}{after}", " ".repeat(gap)), Role::Faint)]
    }

    fn row(
        &self,
        at: usize,
        columns: &[usize],
        widths: &[usize],
        width: usize,
    ) -> Vec<Span<'static>> {
        let browser = self.browser;
        let view = browser.view();
        let row = &browser.page.rows[at];
        let head = row.kind == BrowserRowKind::Head;
        let mut after = Vec::new();
        for (place, column) in columns.iter().enumerate() {
            let cell = row.cells.get(*column).cloned().unwrap_or_default();
            match widths.get(place) {
                Some(wide) => {
                    let tone = match browser.sort == Some(*column) {
                        true => Role::Warn,
                        false => cell.tone,
                    };
                    if view.table.is_some() {
                        let text = pad(&fit(&cell.text, *wide), *wide);
                        after.push(self.span(format!("{}{text}", " ".repeat(GAP)), tone));
                        continue;
                    }
                    let text = fit(&cell.text, *wide);
                    let gap = GAP + wide.saturating_sub(cells(&text));
                    after.push(self.span(format!("{}{text}", " ".repeat(gap)), tone));
                }
                None if cell.text.is_empty() => {}
                None => {
                    let folded = head && browser.folded.contains(&at) && !browser.finding();
                    let sign = match folded && place + 1 == columns.len() {
                        true => "▸ ",
                        false => "",
                    };
                    after.push(self.span(format!("  {sign}{}", cell.text), cell.tone));
                }
            }
        }
        // What the row says of itself keeps to its end, and leaves its name room to be read.
        let label = row.kind == BrowserRowKind::Label;
        let (named, ahead) = match label {
            true => (&*row.text, 0),
            false => (self.says(row, view.other), LEAD),
        };
        let room = width.saturating_sub(ahead + cells(named).min(NAMED));
        let after = fit_spans(after, room);
        let taken: usize = after.iter().map(Span::width).sum();
        if label {
            let room = width.saturating_sub(taken);
            let text = fit(&row.text, room);
            let gap = room.saturating_sub(cells(&text));
            let mut line = vec![self.span(text, Role::Dim), Span::raw(" ".repeat(gap))];
            line.extend(after);
            return line;
        }
        let indent = match browser.head(row).is_some() && browser.sort.is_none() {
            true if row.faded => "┊ ",
            true => "  ",
            false => "",
        };
        let mark = match row.mark.text.is_empty() {
            true => BrowserCell::new(" ", Role::Faint),
            false => match browser.turning(row) {
                Some(phase) => {
                    let mark = pad(&spinner(phase).to_string(), cells(&row.mark.text));
                    BrowserCell::new(mark, Role::Accent)
                }
                None => row.mark.clone(),
            },
        };
        let mut room = width.saturating_sub(taken + cells(indent) + cells(&mark.text) + 1);
        let mut line = vec![
            self.span(indent.to_owned(), Role::Faint),
            self.span(mark.text, mark.tone),
            Span::raw(" "),
        ];
        // Whose it is, for one that belongs to a level further in.
        if row.within != browser.within
            && (head || browser.sort.is_some() || browser.head(row).is_none())
            && let Some(level) = row.within
        {
            let whose = &browser.page.rows[level];
            let whose = fit(&format!("{}: ", called(whose)), room / 2);
            room -= cells(&whose);
            let tone = browser.page.rows[level].tone;
            line.push(self.span(whose, tone.unwrap_or_else(whose_tone)));
        }
        let text = self.says(row, view.other);
        let tone = if row.quiet || row.faded {
            Role::Dim
        } else {
            row.tone.unwrap_or(Role::Prose)
        };
        let mut style = self.palette.style(tone);
        if head {
            style = style.add_modifier(Modifier::BOLD);
        }
        let text = fit(text, room);
        let gap = room.saturating_sub(cells(&text));
        // One that was cut has lost its number.
        let sign = text.rfind('#').filter(|at| {
            row.numbered && text[at + 1..].bytes().all(|digit| digit.is_ascii_digit())
        });
        match sign {
            Some(at) => {
                line.extend(self.lit(&text[..at], style));
                line.push(self.span("#".to_owned(), Role::Faint));
                line.extend(self.lit(&text[at + 1..], style));
            }
            None => line.extend(self.lit(&text, style)),
        }
        line.push(Span::raw(" ".repeat(gap)));
        line.extend(after);
        line
    }

    fn says<'a>(&self, row: &'a BrowserRow, other: bool) -> &'a str {
        match &row.other {
            Some(text) if other => text,
            _ => &row.text,
        }
    }

    /// `text` with each place that says what is looked for standing out.
    fn lit(&self, text: &str, style: Style) -> Vec<Span<'static>> {
        let whole = vec![Span::styled(text.to_owned(), style)];
        let find = self.browser.find.to_lowercase();
        let lower = text.to_lowercase();
        // Where a letter takes more room in the other case, the places do not line up.
        if find.is_empty() || lower.len() != text.len() {
            return whole;
        }
        let mark = self
            .palette
            .style(Role::Warn)
            .add_modifier(Modifier::REVERSED);
        let mut spans = Vec::new();
        let mut from = 0;
        for (at, found) in lower.match_indices(&find) {
            let to = at + found.len();
            let (Some(before), Some(said)) = (text.get(from..at), text.get(at..to)) else {
                return whole;
            };
            spans.push(Span::styled(before.to_owned(), style));
            spans.push(Span::styled(said.to_owned(), mark));
            from = to;
        }
        spans.push(Span::styled(text[from..].to_owned(), style));
        spans
    }

    /// The lines in view of what is behind the row, and how many there are.
    fn behind(
        &self,
        (width, is_named): (usize, bool),
        room: usize,
        (x, y): (u16, u16),
        spots: &mut Vec<Spot>,
    ) -> (Vec<Vec<Span<'static>>>, usize) {
        let browser = self.browser;
        let mut held = browser.laid.borrow_mut();
        if held
            .as_ref()
            .is_none_or(|(laid, _)| *laid != (width, is_named))
        {
            *held = Some(((width, is_named), self.lay(width, is_named)));
        }
        let Some((_, layout)) = &*held else {
            return (Vec::new(), 0);
        };
        let furthest = layout.lines.len().saturating_sub(room);
        if browser.open && browser.focus.get().is_none() {
            // The first of several things to take is the one the person is on.
            let mut targets = layout.targets.iter();
            let first = targets.position(|target| matches!(target.act, Act::Tell(..)));
            browser.focus.set(first);
        }
        if browser.read().is_some() && browser.seek.replace(false) {
            let find = browser.find.to_lowercase();
            let says = |line: &Strip| {
                line.iter()
                    .any(|(text, _)| text.to_lowercase().contains(&find))
            };
            let changed = layout.changed.iter().filter_map(|changed| {
                let lines = changed.body.lines()?;
                let row = lines.saying(&find)?;
                let within = lines.starts(lines.room(changed.width), |starts| starts[row]);
                Some(changed.lines.start + within)
            });
            let at = layout.lines.iter().position(says).into_iter();
            let at = at.chain(changed).min();
            if let Some(at) = at.filter(|at| !find.is_empty() && at + 2 >= room) {
                browser.scroll.set(at.saturating_sub(4));
            }
        }
        if browser.read().is_some()
            && browser.begin.replace(false)
            && let Some(start) = layout.start.filter(|start| start + 2 >= room)
        {
            browser.scroll.set(start.saturating_sub(4));
        }
        let first = browser.scroll.get().min(furthest);
        let mut drawn = Vec::new();
        for (at, line) in layout.lines.iter().enumerate().skip(first).take(room) {
            let target = layout.targets.iter().position(|target| target.line == at);
            spots.push(Spot {
                y: y + drawn.len() as u16,
                from: x,
                to: x + width as u16,
                zone: target.map_or(Zone::Behind, Zone::Target),
            });
            let mut spans = Vec::new();
            for (text, ink) in line {
                spans.extend(self.lit(text, self.inked(*ink)));
            }
            let changed = layout
                .changed
                .iter()
                .find(|changed| changed.lines.contains(&at));
            if let Some(changed) = changed {
                spans.extend(self.changed_line(changed, at));
            }
            let on = target.is_some() && target == browser.focus.get() && browser.open;
            drawn.push(self.filled(spans, width, on));
        }
        (drawn, layout.lines.len())
    }

    /// The line `at` of the layout, one of a file's changed lines.
    fn changed_line(&self, changed: &Changed, at: usize) -> Vec<Span<'static>> {
        let Some(lines) = changed.body.lines() else {
            return Vec::new();
        };
        let window = Window {
            from: at - changed.lines.start,
            room: 1,
            width: changed.width,
        };
        let drawn = drawn_lines(
            lines,
            Vec::new(),
            &window,
            None,
            self.browser.tint,
            self.palette,
        );
        let Some(row) = drawn.into_iter().next() else {
            return Vec::new();
        };
        let taken: usize = row.spans.iter().map(Span::width).sum();
        let rest = Span::raw(" ".repeat(changed.width.saturating_sub(taken)));
        let spans = row.spans.into_iter().chain([rest]);
        spans
            .flat_map(|span| self.lit(&span.content, row.fill.patch(span.style)))
            .collect()
    }

    fn inked(&self, ink: Ink) -> Style {
        ink.style(self.palette)
    }

    /// What is behind the row the person is on, under what the row is called unless that
    /// `is_named` over it.
    fn lay(&self, width: usize, is_named: bool) -> Layout {
        let browser = self.browser;
        let mut layout = Layout::default();
        let Some(row) = browser.row(browser.at) else {
            let way = Way {
                width,
                all: false,
                turned: &browser.turned,
                lines: false,
                chrome: Chrome::new(self.palette),
                read: &browser.empty,
            };
            return Layout::of(&way);
        };
        let faint = lay::ink(Role::Faint);
        let title = row.title.as_ref().unwrap_or(&row.text);
        let says = match row.kind {
            BrowserRowKind::Whole => &row.text,
            _ => called(row),
        };
        let is_named = is_named && says.trim() == title.trim();
        let title = fit(title, width.saturating_sub(cells(&row.at) + GAP));
        let clock = match row.at.as_str() {
            "" => String::new(),
            at => format!(" {at}"),
        };
        let title = if is_named { String::new() } else { title };
        let has_head = !is_named || !clock.is_empty();
        if has_head {
            let line = lay::rule(cells(&title), width.saturating_sub(cells(&clock)));
            layout.push(vec![
                (title, lay::bold(row.tone.unwrap_or(lay::HEADED))),
                line,
                (clock, faint),
            ]);
        }
        if row.within != browser.within
            && let Some(level) = row.within
        {
            let text = format!("In {}. Go into it ›", called(&browser.page.rows[level]));
            layout.target(Act::Into);
            let tone = lay::ink(whose_tone());
            layout.push(vec![(fit(&text, width), tone)]);
        }
        if !layout.lines.is_empty() {
            layout.push(Vec::new());
        }
        let Some(read) = browser.read() else {
            return layout;
        };
        let way = Way {
            width,
            all: browser.all && matches!(browser.sheet(), Sheet::Request | Sheet::Review),
            turned: &browser.turned,
            lines: browser.raw == Raw::Lines,
            chrome: Chrome::new(self.palette),
            read,
        };
        let mut said = Layout::of(&way);
        // The title has the line over a heading that comes first.
        let from = layout.lines.len();
        layout.lines.append(&mut said.lines);
        layout.start = said.start.map(|start| start + from);
        for mut changed in said.changed {
            changed.lines = changed.lines.start + from..changed.lines.end + from;
            layout.changed.push(changed);
        }
        for mut target in said.targets {
            target.line += from;
            layout.targets.push(target);
        }
        layout
    }
}

/// What a row is called where it is not the one that says its text.
fn called(row: &BrowserRow) -> &str {
    row.name.as_ref().unwrap_or(&row.text)
}

/// The colour of what belongs to another level. No other words on a page have it.
fn whose_tone() -> Role {
    Role::Agent
}
