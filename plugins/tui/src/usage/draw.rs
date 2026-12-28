//! Drawing the `/usage` screen.

use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{Estimated, format_count};

use super::sum::{Fact, Sum};
use super::{Load, Place, SCOPES, Scope, Screen};
use crate::app::plain;
use crate::cost::{PRICING, one_line, tokens};
use crate::list::{self, cells, fit};
use crate::palette_style::PaletteStyle;
use crate::panes::{
    Around, DOT, Drawn, MIN_HEIGHT, MIN_WIDTH, ROOMY, Spans, asked, bold, counted, left_edge,
    row_of, sides, text, trail, window,
};
use crate::picker;

/// The columns from which each column of the table has the space around it, and those from
/// which it says how many tokens there were.
const WIDE: usize = 96;
const TOKENS: usize = 62;

/// The cells of a cost, and of the name of a day.
const COST: usize = 13;
const DAY: usize = 18;

/// The longest bar.
const BAR: usize = 40;

/// The most sessions that a note names.
const NAMED: usize = 3;

const OFF: &str =
    "Nothing keeps count of what is used. /usage needs the budgeting plugin, which is off.";

/// Draw the screen over `area`: the band between the title and the status row.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    around: &Around<'_>,
    palette: &Palette,
) {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return;
    }
    frame.render_widget(Clear, area);
    // Clearing puts back the terminal's own background, which would leave a hole
    // in a page the theme paints.
    frame.buffer_mut().set_style(area, palette.page_style());
    let width = area.width as usize;
    let inner = width - 2;
    let page = Page {
        screen,
        facts: screen.facts(),
        width: inner - 2,
        palette,
    };
    let mut rows = page.head(around, area.height >= ROOMY);
    // The two edges of the box are rows too.
    let room = (area.height as usize).saturating_sub(rows.len() + 2);
    let (body, range) = page.body(room);
    rows.extend(body);
    let mut drawn = vec![page.title(width, around)];
    drawn.extend(rows.into_iter().map(|row| {
        let mut spans = vec![left_edge(row.picked, palette)];
        spans.extend(row.at(inner));
        spans.push(Span::styled("│", palette.style(Role::Dim)));
        Line::from(spans)
    }));
    drawn.push(list::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

struct Page<'a> {
    screen: &'a Screen,
    facts: Option<Vec<Fact<'a>>>,
    width: usize,
    palette: &'a Palette,
}

impl Page<'_> {
    fn dim(&self, said: impl Into<String>) -> Span<'static> {
        Span::styled(said.into(), self.palette.style(Role::Dim))
    }

    /// Whether the known part of a cost is said when that is not all of it. Of one session
    /// it is not, as in `/cost`. Over many sessions one model would hide the rest for good.
    fn partly(&self) -> bool {
        self.screen.scope != Scope::Session
    }

    fn sum(&self, facts: &[Fact<'_>], place: &Place) -> Sum {
        let mut sum = Sum::of(facts, place);
        // What was in a log that cannot be read may have been for any model.
        let spending = self.screen.spending();
        sum.unknown |= !self.partly() && spending.is_some_and(|it| !it.unreadable.is_empty());
        sum
    }

    fn cost_role(sum: &Sum, known: Role) -> Role {
        if sum.unknown { Role::Warn } else { known }
    }

    /// The top edge: what everything that is shown cost.
    fn title(&self, width: usize, around: &Around<'_>) -> Line<'static> {
        let name = Span::styled("Usage", self.palette.style(Role::Prose));
        let mut spans = vec![Span::raw(" "), name];
        if let Some(facts) = &self.facts {
            let sum = self.sum(facts, &Place::Total);
            let role = Self::cost_role(&sum, Role::Dim);
            spans.push(self.dim(DOT));
            let cost = sum.money(self.partly()).long();
            spans.push(Span::styled(cost, self.palette.style(role)));
        }
        if around.running {
            let running = self.palette.style(Role::Accent);
            spans.push(self.dim(DOT));
            spans.push(Span::styled("still running", running));
        }
        spans.push(Span::raw(" "));
        let used: usize = spans.iter().map(Span::width).sum();
        if used + 2 > width {
            spans.truncate(2);
            spans.push(Span::raw(" "));
        }
        picker::seam('╭', '╮', spans, Vec::new(), width, self.palette)
    }

    /// The rows over the table: where the person is, the scopes, and what is counted.
    fn head(&self, around: &Around<'_>, roomy: bool) -> Vec<Drawn> {
        let mut rows = vec![Drawn::plain(self.crumbs())];
        if roomy {
            let rule = "─".repeat(self.width);
            let rule = Span::styled(rule, self.palette.style(Role::Faint));
            rows.push(Drawn::plain(vec![rule]));
        }
        if let Some(asks) = around.asks {
            rows.push(asked(asks, self.width, self.palette));
        }
        if self.screen.inside.is_none() {
            let mut tabs = Vec::new();
            for scope in SCOPES {
                if !tabs.is_empty() {
                    tabs.push(Span::raw("  "));
                }
                let style = match scope == self.screen.scope {
                    true => {
                        bold(self.palette.style(Role::Prose)).add_modifier(Modifier::UNDERLINED)
                    }
                    false => self.palette.style(Role::Dim),
                };
                tabs.push(Span::styled(scope.name(), style));
            }
            rows.push(Drawn::plain(tabs));
        }
        if let Some((what, when)) = self.counted() {
            let what = fit(&what, self.width.saturating_sub(cells(&when) + 2));
            let said = sides(vec![self.dim(what)], vec![self.dim(when)], self.width);
            rows.push(Drawn::plain(said));
        }
        if roomy {
            rows.push(Drawn::blank());
        }
        rows
    }

    /// Where the person is, down to the row that was gone into.
    fn crumbs(&self) -> Spans {
        let mut parts = vec!["Usage".to_owned(), self.screen.scope.name().to_owned()];
        if let Some(inside) = &self.screen.inside {
            let used: usize = parts.iter().map(|part| cells(part) + 3).sum();
            let room = self.width.saturating_sub(used).max(1);
            parts.push(fit(&self.named(inside), room));
        }
        trail(parts, self.palette)
    }

    /// Which sessions are counted, and how much of them.
    fn counted(&self) -> Option<(String, String)> {
        let screen = self.screen;
        if screen.scope == Scope::Session {
            let report = screen.spending()?;
            let title = screen.title.as_deref().map(one_line);
            let title = title.filter(|title| !title.is_empty());
            let title = title.unwrap_or_else(|| "Untitled".to_owned());
            let what = match report.sessions.len().saturating_sub(1) {
                0 => title,
                agents => format!("{title}, with {}", counted(agents, "agent", "agents")),
            };
            let messages = counted(report.messages.len(), "message", "messages");
            return Some((what, messages));
        }
        let what = match screen.load() {
            None | Some(Load::Reading { of: 0, .. }) => "Reading the sessions".to_owned(),
            Some(Load::Reading { done, of }) => format!("Reading {done} of {of} sessions"),
            Some(Load::Done(report)) => {
                let sessions = counted(report.sessions, "session", "sessions");
                match report.deleted {
                    0 => format!("{sessions}, agents included"),
                    deleted => {
                        let deleted = counted(deleted, "deleted one", "deleted ones");
                        format!("{sessions} and {deleted}, agents included")
                    }
                }
            }
            Some(Load::Failed(_)) => return None,
        };
        let when = match screen.has_periods() && !screen.reading() {
            true => screen.period().name(),
            false => String::new(),
        };
        Some((what, when))
    }

    fn named(&self, place: &Place) -> String {
        match place {
            Place::Total => "Total".to_owned(),
            Place::Model(model) => one_line(&self.screen.names.text(model)),
            Place::Day(day) => match day.parse::<Date>() {
                Ok(date) if date.year() == self.screen.today.year() => {
                    date.strftime("%a %b %-d").to_string()
                }
                Ok(date) => date.strftime("%a %b %-d, %Y").to_string(),
                Err(_) => plain(day),
            },
        }
    }

    /// The table and what is to be said of it, `room` rows of that, and which those are when
    /// they are not all.
    fn body(&self, room: usize) -> (Vec<Drawn>, Option<String>) {
        let Some(facts) = &self.facts else {
            let mut rows = text(self.empty(), Role::Dim, self.width, self.palette);
            rows.resize_with(room, Drawn::blank);
            return (rows, None);
        };
        let places = self.screen.places();
        let picked = self.screen.picked();
        let days = places.iter().filter(|place| matches!(place, Place::Day(_)));
        let most = days.map(|day| self.sum(facts, day).cost).max().unwrap_or(0);
        let mut rows = vec![self.columns()];
        let mut at = 0;
        let mut in_days = false;
        for (index, place) in places.iter().enumerate() {
            let day = matches!(place, Place::Day(_));
            if day && !in_days {
                in_days = true;
                rows.push(Drawn::blank());
                rows.push(self.day_columns());
            } else if index == 1 {
                // The total is set apart from what it is made of.
                rows.push(Drawn::blank());
            }
            let on = *place == picked;
            if on {
                at = rows.len();
            }
            let sum = self.sum(facts, place);
            rows.push(match day {
                true => self.day(place, &sum, most, on),
                false => self.model(place, &sum, on),
            });
        }
        let notes = self.notes(facts);
        // The first row brings what is above it, and the last one what is below.
        let last = places.last() == Some(&picked);
        rows.extend(notes);
        let from = match places.first() == Some(&picked) {
            true => 0,
            false => at,
        };
        let to = if last { rows.len() } else { at + 1 };
        let first = self.screen.first.get();
        let first = first.max(to.saturating_sub(room)).min(from);
        self.screen.room.set(room);
        let (shown, first, range) = window(rows, first, room);
        self.screen.first.set(first);
        (shown, range)
    }

    /// What there is to say with no figures to show.
    fn empty(&self) -> &str {
        match (self.screen.load(), &self.screen.session) {
            (Some(Load::Failed(why)), _) => why,
            _ if self.screen.scope != Scope::Session => "",
            (_, Some(Err(why))) => why,
            (_, Some(Ok(None))) => OFF,
            _ => "",
        }
    }

    /// `texts` in the columns of the table, as many as there is room for: requests, input,
    /// output, share from cache, and cost.
    fn cells(&self, texts: [String; 5], role: Role, cost: Role) -> Spans {
        let widths = match self.width {
            WIDE.. => [11, 11, 11, 14, COST],
            TOKENS.. => [10, 8, 8, 8, COST - 1],
            _ => [10, 0, 0, 0, COST - 1],
        };
        let columns = texts.into_iter().zip(widths).enumerate();
        columns
            .filter(|(_, (_, width))| *width > 0)
            .map(|(index, (said, width))| {
                let role = if index == 4 { cost } else { role };
                Span::styled(format!("{said:>width$}"), self.palette.style(role))
            })
            .collect()
    }

    /// The names of the columns of the models.
    fn columns(&self) -> Drawn {
        let cached = match self.width {
            WIDE.. => "From cache",
            _ => "Cached",
        };
        let names = ["Requests", "Input", "Output", cached, "Cost"].map(str::to_owned);
        let name = match self.screen.inside {
            Some(Place::Model(_)) => "",
            _ => "Model",
        };
        let right = self.cells(names, Role::Faint, Role::Faint);
        let name = Span::styled(name, self.palette.style(Role::Faint));
        Drawn::plain(sides(vec![name], right, self.width))
    }

    fn model(&self, place: &Place, sum: &Sum, on: bool) -> Drawn {
        let mark = match place {
            Place::Total => "≡",
            _ => " ",
        };
        let texts = [
            format_count(sum.requests),
            tokens(sum.input),
            tokens(sum.output),
            sum.cached_share(),
            sum.money(self.partly()).short(),
        ];
        let right = self.cells(texts, Role::Dim, Self::cost_role(sum, Role::Prose));
        let mark = Span::styled(mark, self.palette.style(Role::Accent));
        row_of(
            mark,
            &self.named(place),
            right,
            on,
            self.width,
            self.palette,
        )
    }

    /// The names of the columns of the days.
    fn day_columns(&self) -> Drawn {
        let faint = self.palette.style(Role::Faint);
        let right = format!("{:>10}{:>COST$}", "Requests", "Cost");
        let left = vec![Span::styled("Day (UTC)", faint)];
        Drawn::plain(sides(left, vec![Span::styled(right, faint)], self.width))
    }

    fn day(&self, place: &Place, sum: &Sum, most: u64, on: bool) -> Drawn {
        let role = Self::cost_role(sum, Role::Prose);
        let cost = sum.money(self.partly()).short();
        let right = vec![
            self.dim(format!("{:>10}", format_count(sum.requests))),
            Span::styled(format!("{cost:>COST$}"), self.palette.style(role)),
        ];
        let mark = Span::raw(" ");
        let mut row = row_of(
            mark,
            &self.named(place),
            right,
            on,
            self.width,
            self.palette,
        );
        // The bar goes in the space between the name and the figures.
        let room = self.width.saturating_sub(DAY + 2 + 10 + COST).min(BAR);
        let share = sum.cost as f64 / most.max(1) as f64;
        let least = usize::from(sum.cost > 0).min(room);
        let full = ((share * room as f64).round() as usize).max(least);
        if let Some(at) = row
            .spans
            .iter()
            .position(|span| span.content.trim().is_empty() && span.width() > 2)
        {
            let gap = row.spans[at].width();
            let before = (DAY + 2).saturating_sub(row.spans[..at].iter().map(Span::width).sum());
            if before + full <= gap {
                let bar = Span::styled("█".repeat(full), self.palette.style(Role::Accent));
                let after = Span::raw(" ".repeat(gap - before - full));
                row.spans
                    .splice(at..=at, [Span::raw(" ".repeat(before)), bar, after]);
            }
        }
        row
    }

    /// What the figures leave out, and what to do about it.
    fn notes(&self, facts: &[Fact<'_>]) -> Vec<Drawn> {
        let mut notes = Vec::new();
        let note = |said: &str, role| text(said, role, self.width, self.palette);
        if facts.is_empty() {
            let said = match self.screen.scope {
                Scope::Session => "Nothing was asked of a model yet.",
                _ => "Nothing was asked of a model in this time.",
            };
            notes.push(note(said, Role::Dim));
        }
        let unpriced = facts.iter().filter(|fact| fact.cost.is_none());
        let mut unpriced: Vec<&str> = unpriced.map(|fact| fact.model).collect();
        unpriced.sort_unstable();
        unpriced.dedup();
        if !unpriced.is_empty() {
            let mut rows = Vec::new();
            for model in &unpriced {
                let said = format!("{} has no known price.", plain(model));
                rows.extend(note(&said, Role::Warn));
            }
            let set = match unpriced.len() {
                1 => "Set one in your config:",
                _ => "Set them in your config:",
            };
            rows.extend(note(set, Role::Dim));
            // It is there to be copied or opened, so it is never cut.
            let link: Vec<char> = PRICING.chars().collect();
            rows.extend(link.chunks(self.width.max(1)).map(|part| {
                let part: String = part.iter().collect();
                Drawn::plain(vec![Span::styled(part, self.palette.style(Role::Accent))])
            }));
            notes.push(rows);
        }
        let mut estimated = Estimated::default();
        for fact in facts {
            estimated.add(&fact.estimated);
        }
        if let Some(said) = estimated.note() {
            notes.push(note(&said, Role::Dim));
        }
        let unread: Vec<String> = match (self.screen.scope, self.screen.report()) {
            (Scope::Session, _) => {
                let ids = self.screen.spending().map(|it| it.unreadable.as_slice());
                ids.unwrap_or_default()
                    .iter()
                    .map(|id| id.to_string())
                    .collect()
            }
            (_, report) => {
                let unread = report.map(|it| it.unread.as_slice());
                let unread = unread.unwrap_or_default().iter();
                unread.map(|skipped| skipped.id.to_string()).collect()
            }
        };
        if !unread.is_empty() {
            let more = match unread.len().saturating_sub(NAMED) {
                0 => String::new(),
                more => format!(", and {more} more"),
            };
            let (what, is) = match unread.len() {
                1 => ("1 session".to_owned(), "is"),
                many => (format!("{many} sessions"), "are"),
            };
            let named = plain(&unread[..unread.len().min(NAMED)].join(", "));
            let said = format!("{what} could not be read and {is} not counted: {named}{more}");
            notes.push(note(&said, Role::Warn));
        }
        match self.screen.report().map_or(0, |report| report.unplaced) {
            0 => {}
            1 => notes.push(note(
                "1 session is left out, because its folder is gone.",
                Role::Dim,
            )),
            many => {
                let said = format!("{many} sessions are left out, because their folders are gone.");
                notes.push(note(&said, Role::Dim));
            }
        }
        let apart = notes.into_iter();
        apart
            .flat_map(|note| std::iter::once(Drawn::blank()).chain(note))
            .collect()
    }
}
