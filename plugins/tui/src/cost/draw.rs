//! Drawing the `/cost` screen.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{
    ModelNames, SessionId, SpendingEntry, SpendingLimit, SpendingLimitKind, SpendingReport,
    format_count,
};

use super::sum::{self, Sum, money};
use super::{Place, Screen, VIEWS, View};
use crate::app::plain;
use crate::list::{self, cells, fit};
use crate::palette_style::PaletteStyle;
use crate::panes::{
    Around, BESIDE, DOT, Drawn, MIN_HEIGHT, MIN_WIDTH, ROOMY, Spans, asked, bold, left_edge,
    row_of, sides, trail, wrapped,
};
use crate::picker;

/// The widest that the list is with the details beside it: a message is worth more room than
/// the name of a file.
const LIST: u16 = 58;

/// The cells of what a bar or a fact is of, and of the figure after a bar.
const NAME: usize = 14;
const FIGURE: usize = 10;

/// The longest bar.
const BAR: usize = 40;

/// The most rows of a message or of what an agent was told.
const SAID: usize = 3;

/// Where a price is set.
const PRICING: &str = "https://getservo.dev/reference/configuration/config-json/#pricing";

/// The least columns for the details beside the list.
pub(super) const ROOM: u16 = BESIDE as u16;

/// The columns of the list with the details beside it, on a terminal of `width`.
pub(super) fn list_width(width: u16) -> u16 {
    (width.saturating_sub(2) * 2 / 5).min(LIST)
}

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
    let edge = palette.style(Role::Dim);
    let mut drawn = vec![title(width, screen, around, palette)];
    let full = |row: Drawn| {
        let mut spans = vec![left_edge(row.picked, palette)];
        spans.extend(row.at(inner));
        spans.push(Span::styled("│", edge));
        Line::from(spans)
    };
    let beside = screen.wide();
    let open = screen.over_the_list();
    let roomy = area.height >= ROOMY;
    let head = head(screen, around, open, inner - 2, roomy, palette);
    drawn.extend(head.into_iter().map(full));
    let said = screen.notice.as_ref().map(|(said, failed)| {
        let role = if *failed { Role::Warn } else { Role::Dim };
        let said = fit(said, inner - 2);
        Drawn::plain(vec![Span::styled(said, palette.style(role))])
    });
    let room = (area.height as usize).saturating_sub(drawn.len() + 1 + usize::from(said.is_some()));
    let range = match screen.report() {
        Some(report) if beside => {
            let left = usize::from(list_width(area.width));
            let (rows, range) = listed(screen, report, left - 2, room, palette);
            let right = inner - left - 1;
            let (beside, _) = details(screen, report, right - 2, room, palette);
            for (row, beside) in rows.into_iter().zip(beside) {
                let mut spans = vec![left_edge(row.picked, palette)];
                spans.extend(row.at(left));
                spans.push(Span::styled("│", palette.style(Role::Faint)));
                spans.extend(beside.at(right));
                spans.push(Span::styled("│", edge));
                drawn.push(Line::from(spans));
            }
            range
        }
        Some(report) => {
            let (rows, range) = match open {
                true => details(screen, report, inner - 2, room, palette),
                false => listed(screen, report, inner - 2, room, palette),
            };
            drawn.extend(rows.into_iter().map(full));
            range
        }
        None => {
            let mut rows = text(empty(screen), Role::Dim, inner - 2, palette);
            rows.resize_with(room, Drawn::blank);
            drawn.extend(rows.into_iter().map(full));
            None
        }
    };
    drawn.extend(said.map(full));
    drawn.push(list::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// What there is to say with no figures to show.
fn empty(screen: &Screen) -> &str {
    match &screen.report {
        Some(Err(why)) => why,
        Some(Ok(_)) => {
            "Nothing keeps count of what is spent. /cost needs the budgeting plugin, which is off."
        }
        None => "",
    }
}

fn text(said: &str, role: Role, width: usize, palette: &Palette) -> Vec<Drawn> {
    wrapped(said, width)
        .into_iter()
        .map(|row| Drawn::plain(vec![Span::styled(row, palette.style(role))]))
        .collect()
}

/// The top edge: what everything cost, and how much of the limit that is.
fn title(width: usize, screen: &Screen, around: &Around<'_>, palette: &Palette) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    let mut spans = vec![
        Span::raw(" "),
        Span::styled("Cost", palette.style(Role::Prose)),
    ];
    if let Some(report) = screen.report() {
        let sum = sum::sum(report, &Place::Everything);
        let limit = sum::cost_limit(report);
        let role = match sum.cost().is_none() || limit.is_some_and(sum::near) {
            true => Role::Warn,
            false => Role::Dim,
        };
        spans.push(Span::styled(DOT, dim));
        spans.push(Span::styled(sum.money(), palette.style(role)));
        if let Some(limit) = limit {
            let of = format!(" of {}", money(Some(limit.limit)));
            spans.push(Span::styled(of, dim));
        }
    }
    if around.running {
        spans.push(Span::styled(DOT, dim));
        spans.push(Span::styled("still running", palette.style(Role::Accent)));
    }
    spans.push(Span::raw(" "));
    let used: usize = spans.iter().map(Span::width).sum();
    if used + 2 > width {
        spans.truncate(2);
        spans.push(Span::raw(" "));
    }
    picker::seam('╭', '╮', spans, Vec::new(), width, palette)
}

/// The rows over the figures: where the person is, what waits for them, and the views.
fn head(
    screen: &Screen,
    around: &Around<'_>,
    open: bool,
    room: usize,
    roomy: bool,
    palette: &Palette,
) -> Vec<Drawn> {
    let mut rows = vec![Drawn::plain(crumbs(screen, room, palette))];
    if roomy {
        let rule = Span::styled("─".repeat(room), palette.style(Role::Faint));
        rows.push(Drawn::plain(vec![rule]));
    }
    if let Some(asks) = around.asks {
        rows.push(asked(asks, room, palette));
    }
    if screen.report().is_some() && !open {
        let mut tabs = Vec::new();
        for view in VIEWS {
            if !tabs.is_empty() {
                tabs.push(Span::raw("  "));
            }
            let style = match view == screen.view {
                true => bold(palette.style(Role::Prose)).add_modifier(Modifier::UNDERLINED),
                false => palette.style(Role::Dim),
            };
            tabs.push(Span::styled(view.name(), style));
        }
        rows.push(Drawn::plain(tabs));
        if roomy {
            rows.push(Drawn::blank());
        }
    }
    rows
}

/// Where the person is, from the session down to the row under the cursor.
fn crumbs(screen: &Screen, room: usize, palette: &Palette) -> Spans {
    let mut parts = vec!["Cost".to_owned(), screen.view.name().to_owned()];
    let picked = screen.picked();
    if let Some(report) = screen.report()
        && picked != Place::Everything
    {
        let said = |place: &Place| match is_agent(report, place) {
            true => format!("Agent {}", named(report, place, &screen.names)),
            false => named(report, place, &screen.names),
        };
        if let Place::Session(id) = &picked {
            let above = sum::above(report, id).into_iter();
            parts.extend(above.map(|above| said(&Place::Session(above.id.clone()))));
        }
        parts.push(said(&picked));
    }
    let used: usize = parts.iter().map(|part| cells(part) + 3).sum::<usize>() - 3;
    if let Some(last) = parts.last_mut() {
        let kept = cells(last).saturating_sub(used.saturating_sub(room));
        *last = fit(last, kept.max(1));
    }
    trail(parts, palette)
}

fn is_agent(report: &SpendingReport, place: &Place) -> bool {
    let Place::Session(id) = place else {
        return false;
    };
    sum::session(report, id).is_some_and(|session| session.above.is_some())
}

fn one_line(text: &str) -> String {
    plain(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// What `place` is called, in one line.
fn named(report: &SpendingReport, place: &Place, names: &ModelNames) -> String {
    let name = match place {
        Place::Everything => "Whole session",
        Place::Message(None) => "Before the first message",
        Place::Message(Some(id)) => report
            .messages
            .iter()
            .find(|message| message.id == *id)
            .map_or("", |message| message.text.as_str()),
        Place::Model(model) => return one_line(&names.text(model)),
        Place::Session(id) => match sum::session(report, id) {
            Some(session) if session.above.is_none() => "This session only",
            // One that a plugin started has no name.
            Some(session) if session.label.is_empty() => session.task.as_str(),
            Some(session) => session.label.as_str(),
            None => "",
        },
    };
    match one_line(name) {
        name if name.is_empty() => "Untitled".to_owned(),
        name => name,
    }
}

/// `rows` from about `first` on, `room` of them, where that begins, and which those are
/// when they are not all.
fn window(rows: Vec<Drawn>, first: usize, room: usize) -> (Vec<Drawn>, usize, Option<String>) {
    let total = rows.len();
    let first = first.min(total.saturating_sub(room));
    let mut shown: Vec<Drawn> = rows.into_iter().skip(first).take(room).collect();
    let range = picker::range(first, first + shown.len().max(1) - 1, total);
    shown.resize_with(room, Drawn::blank);
    (shown, first, range)
}

/// The list, `room` rows of it, and which of the rows those are when they are not all.
fn listed(
    screen: &Screen,
    report: &SpendingReport,
    width: usize,
    room: usize,
    palette: &Palette,
) -> (Vec<Drawn>, Option<String>) {
    let picked = screen.picked();
    let mut rows = Vec::new();
    let mut at = 0;
    for (index, place) in screen.places().into_iter().enumerate() {
        // The whole session is set apart from what it is made of.
        if index == 1 {
            rows.push(Drawn::blank());
        }
        let on = place == picked;
        if on {
            at = rows.len();
        }
        rows.push(place_row(report, &place, &screen.names, on, width, palette));
    }
    screen.room.set(room);
    let first = screen.first.get().clamp((at + 1).saturating_sub(room), at);
    let (shown, first, range) = window(rows, first, room);
    screen.first.set(first);
    (shown, range)
}

fn place_row(
    report: &SpendingReport,
    place: &Place,
    names: &ModelNames,
    on: bool,
    width: usize,
    palette: &Palette,
) -> Drawn {
    let sum = sum::sum(report, place);
    let role = match sum.cost() {
        Some(_) => Role::Dim,
        None => Role::Warn,
    };
    let figure = Span::styled(format!("{:>FIGURE$}", sum.money()), palette.style(role));
    let agent = is_agent(report, place);
    let (mark, tone) = match place {
        Place::Everything => ("≡", Role::Accent),
        Place::Session(_) if agent => ("◇", Role::Paste),
        Place::Session(_) => ("●", Role::Accent),
        Place::Message(_) => ("◆", Role::User),
        Place::Model(_) => (" ", Role::Dim),
    };
    // An agent of the session is below it, and an agent of that one below that.
    let deep = match place {
        Place::Session(id) if agent => 1 + sum::above(report, id).len(),
        _ => 0,
    };
    let indent = (2 * deep).min(width / 4);
    let mark = Span::styled(mark, palette.style(tone));
    let name = named(report, place, names);
    // What a message or a task starts with says more than how it ends.
    let name = match place {
        Place::Model(_) => name,
        _ => fit(&name, (width - indent).saturating_sub(FIGURE + 3)),
    };
    let mut row = row_of(mark, &name, vec![figure], on, width - indent, palette);
    row.spans.insert(0, Span::raw(" ".repeat(indent)));
    row
}

/// Everything there is to say of the row under the cursor, `room` rows of it, and which
/// those are when they are not all.
fn details(
    screen: &Screen,
    report: &SpendingReport,
    width: usize,
    room: usize,
    palette: &Palette,
) -> (Vec<Drawn>, Option<String>) {
    let details = Details {
        report,
        names: &screen.names,
        place: screen.picked(),
        by: screen.view,
        width,
        palette,
    };
    screen.room_beside.set(room);
    let (shown, first, range) = window(details.rows(), screen.beside.get(), room);
    screen.beside.set(first);
    (shown, range)
}

struct Details<'a> {
    report: &'a SpendingReport,
    names: &'a ModelNames,
    place: Place,
    by: View,
    width: usize,
    palette: &'a Palette,
}

impl Details<'_> {
    fn rows(&self) -> Vec<Drawn> {
        let sum = sum::sum(self.report, &self.place);
        let mut rows = self.about(&sum);
        rows.extend(self.unknown(&sum));
        rows.extend(self.limits());
        rows.extend(self.parts(&sum));
        rows.extend(self.tokens(&sum));
        rows.extend(self.shares());
        rows
    }

    fn heading(&self, name: &str) -> Vec<Drawn> {
        let style = bold(self.palette.style(Role::Prose));
        let name = Span::styled(name.to_owned(), style);
        vec![Drawn::blank(), Drawn::plain(vec![name])]
    }

    fn text(&self, said: &str, role: Role) -> Vec<Drawn> {
        text(said, role, self.width, self.palette)
    }

    /// What it is and what it cost.
    fn about(&self, sum: &Sum) -> Vec<Drawn> {
        let figure = sum.money();
        let role = match sum.cost() {
            Some(_) => Role::Prose,
            None => Role::Warn,
        };
        let left = self.width.saturating_sub(cells(&figure) + 2);
        // The list has the beginning of a message, and here is room for more of it.
        let names = clipped(
            wrapped(&named(self.report, &self.place, self.names), left),
            left,
        );
        let strong = bold(self.palette.style(Role::Prose));
        let figure = Span::styled(figure, bold(self.palette.style(role)));
        let mut names = names.into_iter().map(|name| Span::styled(name, strong));
        let first = names.next().into_iter().collect();
        let mut rows = vec![Drawn::plain(sides(first, vec![figure], self.width))];
        rows.extend(names.map(|name| Drawn::plain(vec![name])));
        if let Place::Session(id) = &self.place
            && let Some(agent) = sum::session(self.report, id).filter(|it| it.above.is_some())
        {
            let dim = self.palette.style(Role::Dim);
            let task = clipped(wrapped(&one_line(&agent.task), self.width), self.width);
            // The name of one without a label is its task already.
            if !agent.label.is_empty() {
                let task = task.into_iter().map(|row| vec![Span::styled(row, dim)]);
                rows.extend(task.map(Drawn::plain));
            }
            rows.extend(self.with_below(id));
        }
        rows
    }

    /// What an agent cost together with the ones it started.
    fn with_below(&self, id: &SessionId) -> Vec<Drawn> {
        let below = sum::below(self.report, id);
        let with = |one: &SessionId| one == id || below.contains(&one);
        let entries = self.report.entries.iter();
        let all = Sum::of(entries.filter(|entry| with(&entry.session)));
        let figure = match self.report.unreadable.iter().any(with) {
            true => money(None),
            false => all.money(),
        };
        let agents = match below.len() {
            0 => return Vec::new(),
            1 => "the agent".to_owned(),
            count => format!("the {count} agents"),
        };
        self.text(&format!("{figure} with {agents} it started"), Role::Dim)
    }

    /// Why there is no figure, and what to do about it.
    fn unknown(&self, sum: &Sum) -> Vec<Drawn> {
        if sum.cost().is_some() {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let mut unpriced: Vec<&str> = Vec::new();
        for entry in sum::entries(self.report, &self.place) {
            if entry.cost.is_none() && !unpriced.contains(&entry.model.as_str()) {
                unpriced.push(&entry.model);
            }
        }
        if !unpriced.is_empty() {
            let total = match self.place {
                Place::Everything => ", so there is no total",
                _ => "",
            };
            rows.push(Drawn::blank());
            for model in &unpriced {
                let said = format!("{} has no known price{total}.", plain(model));
                rows.extend(self.text(&said, Role::Warn));
            }
            let set = match unpriced.len() {
                1 => "Set one in your config:",
                _ => "Set them in your config:",
            };
            rows.extend(self.text(set, Role::Dim));
            // It is there to be copied or opened, so it is never cut.
            let link: Vec<char> = PRICING.chars().collect();
            rows.extend(link.chunks(self.width.max(1)).map(|part| {
                let part: String = part.iter().collect();
                Drawn::plain(vec![Span::styled(part, self.palette.style(Role::Accent))])
            }));
        }
        let unread = self
            .report
            .unreadable
            .iter()
            .filter(|id| match &self.place {
                Place::Session(own) => *id == own,
                _ => true,
            });
        let unread: Vec<String> = unread
            .map(|id| named(self.report, &Place::Session(id.clone()), self.names))
            .collect();
        if !unread.is_empty() {
            rows.push(Drawn::blank());
            let said = format!(
                "The log of {} could not be read, so what it spent is not known.",
                unread.join(", ")
            );
            rows.extend(self.text(&said, Role::Warn));
        }
        rows
    }

    fn limits(&self) -> Vec<Drawn> {
        let (id, name) = match &self.place {
            Place::Everything => match self.report.sessions.first() {
                Some(top) => (&top.id, "Limits"),
                None => return Vec::new(),
            },
            Place::Session(id) if is_agent(self.report, &self.place) => (id, "Its own limits"),
            _ => return Vec::new(),
        };
        let limits = sum::limits(self.report, id);
        if limits.is_empty() {
            return Vec::new();
        }
        let mut rows = self.heading(name);
        rows.extend(limits.into_iter().flat_map(|limit| self.limit(limit)));
        rows
    }

    fn limit(&self, limit: &SpendingLimit) -> [Drawn; 2] {
        let name = match limit.kind {
            SpendingLimitKind::Cost => "Cost",
            SpendingLimitKind::Requests => "Requests",
            SpendingLimitKind::Tokens => "Tokens",
            SpendingLimitKind::Turns => "Turns",
            _ => "Limit",
        };
        let written = |amount: u64| match limit.kind {
            SpendingLimitKind::Cost => money(Some(amount)),
            _ => format_count(amount),
        };
        let share = limit
            .used
            .map(|used| used as f64 / limit.limit.max(1) as f64);
        // Down, so that it is not all used before it is.
        let figure =
            share.map_or_else(String::new, |share| format!("{}%", (share * 100.0).floor()));
        let (role, tone) = match sum::near(limit) {
            true => (Role::Warn, Role::Warn),
            false => (Role::Accent, Role::Prose),
        };
        let bar = Bar {
            share: share.unwrap_or(0.0),
            role,
            track: true,
        };
        let used = limit.used.map_or_else(|| "Unknown".to_owned(), written);
        let of = format!("{:NAME$}{used} of {}", "", written(limit.limit));
        let of = Span::styled(fit(&of, self.width), self.palette.style(Role::Dim));
        [
            self.bar(name, &bar, Span::styled(figure, self.palette.style(tone))),
            Drawn::plain(vec![of]),
        ]
    }

    /// `name`, `bar`, and `figure`.
    fn bar(&self, name: &str, bar: &Bar, figure: Span<'static>) -> Drawn {
        let room = self.width.saturating_sub(NAME + FIGURE).min(BAR);
        let share = bar.share.clamp(0.0, 1.0);
        // The least amount is an amount.
        let least = usize::from(share > 0.0).min(room);
        let full = ((share * room as f64).round() as usize).max(least);
        let rest = if bar.track { "░" } else { " " };
        let faint = self.palette.style(Role::Faint);
        let gap = " ".repeat(FIGURE.saturating_sub(figure.width()));
        Drawn::plain(vec![
            Span::styled(format!("{name:<NAME$}"), faint),
            Span::styled("█".repeat(full), self.palette.style(bar.role)),
            Span::styled(rest.repeat(room - full), faint),
            Span::raw(gap),
            figure,
        ])
    }

    /// What the money went on.
    fn parts(&self, sum: &Sum) -> Vec<Drawn> {
        let Some(cost) = sum.cost().filter(|cost| cost.total() > 0) else {
            return Vec::new();
        };
        let parts = [
            ("Output", cost.output, Role::User),
            ("Cache reads", cost.cache_reads, Role::Accent),
            ("Cache writes", cost.cache_writes, Role::Warn),
            ("New input", cost.input, Role::Steer),
            ("As billed", cost.charged, Role::Prose),
        ];
        let most = parts.iter().map(|(_, units, _)| *units).max().unwrap_or(1);
        let mut rows = self.heading("What it went on");
        for (name, units, role) in parts {
            if units > 0 {
                let bar = Bar {
                    share: units as f64 / most as f64,
                    role,
                    track: false,
                };
                let figure = Span::styled(money(Some(units)), self.palette.style(Role::Prose));
                rows.push(self.bar(name, &bar, figure));
            }
        }
        rows
    }

    fn tokens(&self, sum: &Sum) -> Vec<Drawn> {
        let fact = |name: &str, said: String| {
            let said = fit(&said, self.width.saturating_sub(NAME));
            Drawn::plain(vec![
                Span::styled(format!("{name:<NAME$}"), self.palette.style(Role::Faint)),
                Span::styled(said, self.palette.style(Role::Prose)),
            ])
        };
        let mut rows = self.heading("Tokens");
        let share = u128::from(sum.cached.min(sum.input)) * 100 / u128::from(sum.input.max(1));
        let cached = match sum.cached {
            0 => String::new(),
            _ => format!(", {share}% from cache"),
        };
        rows.push(fact("In", format!("{}{cached}", tokens(sum.input))));
        rows.push(fact("Out", tokens(sum.output)));
        if let Some(cost) = sum.cost().filter(|cost| cost.saved != 0) {
            let sign = if cost.saved < 0 { "-" } else { "" };
            let saved = money(Some(cost.saved.unsigned_abs()));
            rows.push(fact("Cache saved", format!("{sign}{saved}")));
        }
        rows
    }

    /// What it is made of: the models of an agent, and the agents of a message or a model.
    fn shares(&self) -> Vec<Drawn> {
        let entries: Vec<&SpendingEntry> = sum::entries(self.report, &self.place).collect();
        let of = |entry: &SpendingEntry| match self.by {
            View::Agents => Place::Model(entry.model.clone()),
            _ => Place::Session(entry.session.clone()),
        };
        let mut shares: Vec<Place> = Vec::new();
        for entry in &entries {
            let share = of(entry);
            if !shares.contains(&share) {
                shares.push(share);
            }
        }
        let name = match self.by {
            View::Agents if !shares.is_empty() => "Models",
            // That one worked on all of it says nothing.
            View::Messages | View::Models if shares.len() > 1 => "Who worked on it",
            _ => return Vec::new(),
        };
        let mut rows = self.heading(name);
        rows.extend(shares.iter().map(|share| {
            let own = entries.iter().copied();
            self.share(share, &Sum::of(own.filter(|entry| of(entry) == *share)))
        }));
        rows
    }

    fn share(&self, share: &Place, sum: &Sum) -> Drawn {
        let role = match sum.cost() {
            Some(_) => Role::Prose,
            None => Role::Warn,
        };
        let requests = [
            (sum.requests, "request", "requests"),
            (sum.reviews, "review", "reviews"),
        ];
        let requests =
            requests
                .into_iter()
                .filter(|(count, ..)| *count > 0)
                .map(|(count, one, many)| match count {
                    1 => format!("1 {one}"),
                    _ => format!("{} {many}", format_count(count)),
                });
        let requests = format!("  {}", requests.collect::<Vec<_>>().join(", "));
        let room = self.width.saturating_sub(FIGURE + 1 + cells(&requests));
        let name = list::mid(&named(self.report, share, self.names), room);
        let figure = format!("{:<FIGURE$} ", sum.money());
        Drawn::plain(vec![
            Span::styled(figure, self.palette.style(role)),
            Span::styled(name, self.palette.style(Role::Prose)),
            Span::styled(requests, self.palette.style(Role::Dim)),
        ])
    }
}

/// How full a bar is, and in which color.
struct Bar {
    share: f64,
    role: Role,
    /// Whether what is left of it is drawn too.
    track: bool,
}

/// The first of `rows`, with a mark when there are more.
fn clipped(mut rows: Vec<String>, width: usize) -> Vec<String> {
    if rows.len() > SAID {
        rows.truncate(SAID);
        rows[SAID - 1].push_str(" …");
        rows[SAID - 1] = fit(&rows[SAID - 1], width);
    }
    rows
}

/// A count at a glance, which over a session goes into the millions.
fn tokens(count: u64) -> String {
    match count {
        0..1_000_000 => crate::view::count(count),
        _ => format!("{:.2}M", count as f64 / 1_000_000.0),
    }
}
