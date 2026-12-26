//! Drawing the `/diff` screen.

use std::ops::RangeInclusive;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{ChangeCause, ChangeStatus, ChangeView, ChangedFile, LineSide};

use super::comments::{Comment, Writing};
use super::text::{self, Body, Lines, Row, Run, Shown, spelled};
use super::{Copy, Place, Screen, file_name, folder, tab};
use crate::app::plain;
use crate::list::{self, cells, fit};
use crate::palette_style::PaletteStyle;
use crate::picker;

/// The narrowest and shortest the screen is drawn.
const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 8;

/// The width from which the file under the cursor is beside the list.
const BESIDE: usize = 110;

/// The cells of the list with a file beside it, at the most.
const LIST: usize = 46;

/// The height from which there is room for rows that only set things apart.
const ROOMY: u16 = 18;

/// The cells of a column of line counts.
const COUNT: usize = 6;

const DOT: &str = " \u{b7} ";
const DASH: &str = "\u{2013}";

/// What the screen shows of the session behind it.
pub(crate) struct Around<'a> {
    /// Whether a turn is running.
    pub(crate) running: bool,
    /// What waits for an answer.
    pub(crate) asks: Option<&'a str>,
}

type Spans = Vec<Span<'static>>;

/// A row between the edges: what it says and what fills it.
struct Drawn {
    spans: Spans,
    fill: Style,
    /// Whether the cursor is on it.
    picked: bool,
}

impl Drawn {
    fn plain(spans: Spans) -> Self {
        Self {
            spans,
            fill: Style::new(),
            picked: false,
        }
    }

    fn blank() -> Self {
        Self::plain(Vec::new())
    }

    /// The row at exactly `width` cells, a space on each side of what it says.
    fn at(self, width: usize) -> Spans {
        let used: usize = self.spans.iter().map(Span::width).sum();
        let mut spans = vec![Span::raw(" ")];
        spans.extend(self.spans);
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + 1))));
        for span in &mut spans {
            span.style = span.style.patch(self.fill);
        }
        spans
    }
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
    drawn.extend(
        head(screen, around, inner - 2, area.height >= ROOMY, palette)
            .into_iter()
            .map(full),
    );
    let said = screen.notice.as_ref().map(|notice| {
        let role = match notice.failed {
            true => Role::Warn,
            false => Role::Dim,
        };
        Drawn::plain(vec![Span::styled(
            fit(&notice.text, inner - 2),
            palette.style(role),
        )])
    });
    let room = (area.height as usize).saturating_sub(drawn.len() + 1 + usize::from(said.is_some()));
    let range = match screen.open {
        Some(line) => {
            screen.split.set(0);
            let (rows, range) = opened(screen, line, inner, room, palette);
            drawn.extend(rows.into_iter().map(full));
            range
        }
        None if width >= BESIDE && !screen.places().is_empty() => {
            let left = LIST.min(inner / 3);
            screen
                .split
                .set(area.x + u16::try_from(left).unwrap_or(0) + 2);
            let (rows, range) = listed(screen, left - 2, room, palette);
            let right = inner - left - 1;
            let mut beside = beside(screen, right, room, palette).into_iter();
            for row in rows {
                let mut spans = vec![left_edge(row.picked, palette)];
                spans.extend(row.at(left));
                spans.push(Span::styled("│", palette.style(Role::Faint)));
                spans.extend(beside.next().unwrap_or_else(Drawn::blank).at(right));
                spans.push(Span::styled("│", edge));
                drawn.push(Line::from(spans));
            }
            range
        }
        None => {
            screen.split.set(0);
            let (rows, range) = listed(screen, inner - 2, room, palette);
            drawn.extend(rows.into_iter().map(full));
            range
        }
    };
    drawn.extend(said.map(full));
    drawn.push(list::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

fn left_edge(picked: bool, palette: &Palette) -> Span<'static> {
    let style = match picked {
        true => palette
            .style(Role::Prose)
            .patch(palette.style(Role::Selected)),
        false => palette.style(Role::Dim),
    };
    Span::styled("│", style)
}

fn bold(style: Style) -> Style {
    style.add_modifier(Modifier::BOLD)
}

/// `one` for one of them, and `many` for any other number, with the number in front.
fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {many}"),
    }
}

/// `+33 -15`, without the side that is zero, in the colors of what came and went.
fn totals<'a>(files: impl Iterator<Item = &'a ChangedFile>, palette: &Palette) -> Spans {
    let (mut added, mut removed) = (0, 0);
    for counts in files.filter_map(|file| file.counts) {
        added += counts.added;
        removed += counts.removed;
    }
    let mut spans = Vec::new();
    if added > 0 {
        spans.push(Span::styled(format!("+{added}"), palette.style(Role::User)));
    }
    if removed > 0 {
        if added > 0 {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(
            format!("-{removed}"),
            palette.style(Role::Alert),
        ));
    }
    spans
}

/// The top edge: how much changed.
fn title(width: usize, screen: &Screen, around: &Around<'_>, palette: &Palette) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    let mut spans = vec![
        Span::raw(" "),
        Span::styled("Diff", palette.style(Role::Prose)),
    ];
    if let Some(set) = screen.level.files() {
        let files = screen.files();
        let all = counted(set.files.len(), "file", "files");
        let said = match screen.find.is_empty() {
            true => all,
            false => format!("{} of {all}", files.len()),
        };
        spans.push(Span::styled(format!("{DOT}{said}"), dim));
        let totals = totals(files.iter().map(|(_, file)| *file), palette);
        if !totals.is_empty() {
            spans.push(Span::styled(DOT, dim));
            spans.extend(totals);
        }
    }
    if around.running && screen.outer.is_none() && screen.level.view == ChangeView::Turn {
        spans.push(Span::styled(DOT, dim));
        spans.push(Span::styled("still running", palette.style(Role::Accent)));
    }
    spans.push(Span::raw(" "));
    let used: usize = spans.iter().map(Span::width).sum();
    if used + 2 > width {
        spans.truncate(2);
        spans.push(Span::raw(" "));
    }
    let unsent = match screen.comments.len() {
        0 => Vec::new(),
        count => {
            let said = counted(count, "comment", "comments");
            let said = format!(" {said} not sent ");
            vec![Span::styled(said, palette.style(Role::Steer))]
        }
    };
    let held: usize = spans.iter().chain(&unsent).map(Span::width).sum();
    let unsent = match held + 4 > width {
        true => Vec::new(),
        false => unsent,
    };
    picker::seam('╭', '╮', spans, unsent, width, palette)
}

/// Where the person is, from the session down to the change under the cursor.
fn crumbs(screen: &Screen, room: usize, palette: &Palette) -> Spans {
    let mut parts = vec!["Diff".to_owned()];
    parts.push(match &screen.level.agent {
        Some(agent) => format!("Agent {agent}"),
        None => tab(&screen.level.view).to_owned(),
    });
    let mut path = None;
    if let Some((_, file)) = screen.file() {
        path = Some(parts.len());
        parts.push(spelled(&file.path));
        if let (Some(line), Some(lines)) = (screen.open, screen.lines()) {
            let at = lines.changes.partition_point(|start| *start <= line);
            if at > 0 {
                parts.push(format!("change {at} of {}", lines.changes.len()));
            }
        }
    }
    // The path is what can be long, and both its ends say something.
    let used: usize = parts.iter().map(|part| cells(part) + 3).sum::<usize>() - 3;
    if let Some(path) = path.filter(|_| used > room) {
        let kept = cells(&parts[path]).saturating_sub(used - room);
        parts[path] = list::mid(&parts[path], kept);
    }
    let last = parts.len() - 1;
    let mut spans = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" › ", palette.style(Role::Faint)));
        }
        let style = match index == last {
            true => bold(palette.style(Role::Prose)),
            false => palette.style(Role::Dim),
        };
        spans.push(Span::styled(part, style));
    }
    spans
}

/// The rows over the files: where the person is, what they should know, and the views.
fn head(
    screen: &Screen,
    around: &Around<'_>,
    room: usize,
    roomy: bool,
    palette: &Palette,
) -> Vec<Drawn> {
    let (dim, faint) = (palette.style(Role::Dim), palette.style(Role::Faint));
    let mut rows = vec![Drawn::plain(crumbs(screen, room, palette))];
    if roomy {
        rows.push(Drawn::plain(vec![Span::styled("─".repeat(room), faint)]));
    }
    let news = |text: String, role, then: &str| {
        let then = format!("  {then}");
        let text = fit(&text, room.saturating_sub(cells(&then)));
        Drawn::plain(vec![
            Span::styled(text, palette.style(role)),
            Span::styled(then, dim),
        ])
    };
    if let Some(asks) = around.asks {
        rows.push(news(
            format!("? Servo asks: {asks}"),
            Role::Warn,
            "Close this screen to answer",
        ));
    }
    if screen.level.stale {
        rows.push(news(
            "Files changed since you opened this".to_owned(),
            Role::Accent,
            &screen
                .refresh
                .as_ref()
                .map_or_else(String::new, |key| format!("{key} shows them")),
        ));
    }
    if screen.open.is_some() {
        return rows;
    }
    if screen.outer.is_none() && screen.views().len() > 1 {
        rows.push(Drawn::plain(tabs(screen, room, palette)));
    } else if screen.finding || !screen.find.is_empty() {
        rows.push(Drawn::plain(looked_for(screen, room, palette)));
    }
    if let Some(set) = screen.level.files() {
        // Both have what the person wrote or what git was told in them.
        for (text, style) in std::iter::once((&set.about, dim)).chain(
            set.notes
                .iter()
                .map(|note| (note, palette.style(Role::Warn))),
        ) {
            rows.extend(
                wrapped(&plain(text), room)
                    .into_iter()
                    .map(|text| Drawn::plain(vec![Span::styled(text, style)])),
            );
        }
        if roomy {
            rows.push(Drawn::blank());
        }
    }
    rows
}

fn looked_for(screen: &Screen, room: usize, palette: &Palette) -> Spans {
    let caret = if screen.finding { "▏" } else { "" };
    let mut said = format!("/ {}{caret}", spelled(&screen.find));
    if screen.searching() && screen.slow() {
        said.push_str("  Still looking");
    }
    vec![Span::styled(fit(&said, room), palette.style(Role::Steer))]
}

/// The views, with the one that is shown marked, and what is looked for.
fn tabs(screen: &Screen, room: usize, palette: &Palette) -> Spans {
    let mut spans = Vec::new();
    for view in screen.views() {
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
        }
        let style = match *view == screen.level.view {
            true => bold(palette.style(Role::Prose)).add_modifier(Modifier::UNDERLINED),
            false => palette.style(Role::Dim),
        };
        spans.push(Span::styled(tab(view), style));
    }
    if screen.finding || !screen.find.is_empty() {
        let used: usize = spans.iter().map(Span::width).sum();
        // It is what is being typed, so with no room for both the views give way.
        if used + 14 > room {
            return looked_for(screen, room, palette);
        }
        spans.push(Span::raw("   "));
        spans.extend(looked_for(screen, room - used - 3, palette));
    }
    spans
}

/// `text` in rows of `room` cells, broken between words.
fn wrapped(text: &str, room: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    for word in text.split(' ') {
        let row = rows.last_mut().expect("there is always one");
        if row.is_empty() {
            *row = fit(word, room);
        } else if cells(row) + 1 + cells(word) <= room {
            row.push(' ');
            row.push_str(word);
        } else {
            rows.push(fit(word, room));
        }
    }
    rows
}

/// What the list says when it has no row.
fn empty(screen: &Screen) -> &str {
    if screen.views.as_ref().is_some_and(Vec::is_empty) {
        return "There is nothing to compare here. /diff needs a git checkout, and the \
                checkpoints or the worktree plugin.";
    }
    match &screen.level.set {
        None if screen.slow() => "Comparing the files",
        None => "",
        Some(Err(why)) => why,
        Some(Ok(_)) if screen.searching() => "",
        Some(Ok(_)) if !screen.find.is_empty() => "Nothing matches",
        Some(Ok(_)) => match screen.level.view {
            ChangeView::Turn if screen.views().contains(&ChangeView::Uncommitted) => {
                "The last turn changed no files. Tab shows what is not committed."
            }
            ChangeView::Turn => "The last turn changed no files.",
            ChangeView::Uncommitted => "Everything is committed.",
            _ => "No files changed.",
        },
    }
}

/// The list, `room` rows of it, and which of the files those are when they are not all.
fn listed(
    screen: &Screen,
    width: usize,
    room: usize,
    palette: &Palette,
) -> (Vec<Drawn>, Option<String>) {
    let picked = screen.picked();
    let heading = |text: String| Drawn::plain(vec![Span::styled(text, palette.style(Role::Faint))]);
    let mut rows = Vec::new();
    let mut at = 0;
    let mut group = None;
    for (_, file) in screen.files() {
        let folder = folder(&file.path);
        if group != Some(folder) {
            if group.is_some() {
                rows.push(Drawn::blank());
            }
            group = Some(folder);
            let name = match folder {
                "" => "./".to_owned(),
                folder => format!("{}/", spelled(folder)),
            };
            rows.push(heading(list::mid(&name, width)));
        }
        let on = picked == Some(Place::File(file.path.clone()));
        if on {
            at = rows.len();
        }
        let comments = screen.comments.on(screen.agent(), &file.path).count();
        rows.push(file_row(file, comments, on, width, palette));
    }
    let copies = screen.copies();
    if !copies.is_empty() {
        if !rows.is_empty() {
            rows.push(Drawn::blank());
        }
        rows.push(heading("In an agent's own copy".to_owned()));
    }
    for copy in copies {
        let on = picked == Some(Place::Copy(copy.agent.id.clone()));
        if on {
            at = rows.len();
        }
        rows.push(copy_row(copy, on, width, palette));
    }
    // With no file of the view's own it says so, also over the agents that have some.
    if screen.files().is_empty() {
        let mut said: Vec<Drawn> = wrapped(empty(screen), width)
            .into_iter()
            .map(|text| Drawn::plain(vec![Span::styled(text, palette.style(Role::Dim))]))
            .collect();
        if !rows.is_empty() {
            said.push(Drawn::blank());
        }
        at += said.len();
        said.append(&mut rows);
        rows = said;
    }
    screen.room.set(room);
    let total = rows.len();
    let mut first = screen.level.first.get().min(total.saturating_sub(room));
    // The heading of the first row is worth a row.
    if at < first + 1 {
        first = at.saturating_sub(1);
    } else if at >= first + room {
        first = at + 1 - room;
    }
    screen.level.first.set(first);
    let mut shown: Vec<Drawn> = rows.into_iter().skip(first).take(room).collect();
    let range = picker::range(first, first + shown.len().max(1) - 1, total);
    shown.resize_with(room, Drawn::blank);
    (shown, range)
}

/// `left` against the edge and `right` against the other end of `width` cells.
fn sides(mut left: Spans, right: Spans, width: usize) -> Spans {
    let used: usize = left.iter().chain(&right).map(Span::width).sum();
    left.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    left.extend(right);
    left
}

fn row_of(
    mark: Span<'static>,
    name: &str,
    right: Spans,
    on: bool,
    width: usize,
    palette: &Palette,
) -> Drawn {
    let held: usize = right.iter().map(Span::width).sum();
    let name = list::mid(name, width.saturating_sub(held + 3));
    let left = vec![
        mark,
        Span::raw(" "),
        Span::styled(name, palette.style(Role::Prose)),
    ];
    Drawn {
        spans: sides(left, right, width),
        fill: match on {
            true => palette.style(Role::Selected),
            false => Style::new(),
        },
        picked: on,
    }
}

/// The two columns of counts.
fn counts(added: u64, removed: u64, palette: &Palette) -> Spans {
    let column = |sign: char, count: u64, role| {
        let text = match count {
            0 => String::new(),
            count => format!("{sign}{count}"),
        };
        Span::styled(format!("{text:>COUNT$}"), palette.style(role))
    };
    vec![
        column('+', added, Role::User),
        column('-', removed, Role::Alert),
    ]
}

fn file_row(
    file: &ChangedFile,
    comments: usize,
    on: bool,
    width: usize,
    palette: &Palette,
) -> Drawn {
    let (letter, role) = match file.status {
        ChangeStatus::Added => ("A", Role::User),
        ChangeStatus::Deleted => ("D", Role::Alert),
        ChangeStatus::Renamed => ("R", Role::Dim),
        _ => ("M", Role::Dim),
    };
    let mut right = match file.counts {
        Some(counted) => counts(counted.added, counted.removed, palette),
        None if file.filtered => vec![Span::styled("filtered", palette.style(Role::Faint))],
        None => vec![Span::styled("binary", palette.style(Role::Faint))],
    };
    if comments > 0 {
        let said = format!(" {}", counted(comments, "comment", "comments"));
        right.insert(0, Span::styled(said, palette.style(Role::Steer)));
    }
    row_of(
        Span::styled(letter, palette.style(role)),
        &spelled(file_name(&file.path)),
        right,
        on,
        width,
        palette,
    )
}

fn copy_row(copy: &Copy, on: bool, width: usize, palette: &Palette) -> Drawn {
    let (added, removed) = sum(copy);
    row_of(
        Span::styled("◇", palette.style(Role::Paste)),
        &plain(&copy.agent.label),
        counts(added, removed, palette),
        on,
        width,
        palette,
    )
}

fn sum(copy: &Copy) -> (u64, u64) {
    let counts = copy.set.files.iter().filter_map(|file| file.counts);
    counts.fold((0, 0), |(added, removed), counts| {
        (added + counts.added, removed + counts.removed)
    })
}

/// What the cursor is on, beside the list.
fn beside(screen: &Screen, width: usize, room: usize, palette: &Palette) -> Vec<Drawn> {
    // A space on each side.
    let inner = width - 2;
    if let Some(copy) = screen.copy() {
        return about_copy(copy, screen.now_ms, inner, palette);
    }
    let Some((index, file)) = screen.file() else {
        return Vec::new();
    };
    let mut rows = file_head(file, &screen.zone, inner, palette);
    let left = room.saturating_sub(rows.len());
    screen.room_beside.set(left);
    match body(screen, index, file, inner, palette) {
        Ok(lines) => {
            let cells = lines.room(inner);
            let notes = notes(screen, file, lines, inner, palette);
            let below: usize = notes.iter().map(|note| note.rows.len()).sum();
            let total = below + lines.starts(cells, |starts| starts.last().copied().unwrap_or(0));
            let from = screen.level.beside.get().min(total.saturating_sub(left));
            screen.level.beside.set(from);
            let window = Window {
                from,
                room: left,
                width: inner,
            };
            rows.extend(drawn_lines(
                lines,
                notes,
                &window,
                None,
                screen.tint,
                palette,
            ));
        }
        Err(said) => rows.extend(said),
    }
    rows
}

/// An agent that has its own copy, before the person goes into it.
fn about_copy(copy: &Copy, now_ms: u64, width: usize, palette: &Palette) -> Vec<Drawn> {
    let faint = palette.style(Role::Faint);
    let fact = |name: &str, said: String| {
        let said = fit(&said, width.saturating_sub(8));
        Drawn::plain(vec![
            Span::styled(format!("{name:<8}"), faint),
            Span::styled(said, palette.style(Role::Prose)),
        ])
    };
    let agent = &copy.agent;
    let (added, removed) = sum(copy);
    let files = counted(copy.set.files.len(), "file", "files");
    let mut rows = vec![
        Drawn::plain(vec![Span::styled(
            fit(&format!("Agent {}", plain(&agent.label)), width),
            bold(palette.style(Role::Prose)),
        )]),
        Drawn::plain(vec![Span::styled(
            fit(&format!("{files}, {added} added, {removed} removed"), width),
            faint,
        )]),
        Drawn::blank(),
        fact("Task", plain(&agent.task)),
    ];
    if let Some(branch) = &agent.branch {
        rows.push(fact("Branch", plain(branch)));
    }
    let mut state = agent.state.to_string();
    state[..1].make_ascii_uppercase();
    rows.push(fact(
        "State",
        match agent.ended_at_ms {
            Some(ended) => format!("{state} {}", ago(now_ms.saturating_sub(ended))),
            None => state,
        },
    ));
    rows.push(Drawn::blank());
    let said = "Its work is in its own copy of the project. Enter shows the changes.";
    rows.extend(
        wrapped(said, width)
            .into_iter()
            .map(|text| Drawn::plain(vec![Span::styled(text, palette.style(Role::Dim))])),
    );
    rows
}

fn ago(ms: u64) -> String {
    match ms / 1_000 {
        seconds @ 0..60 => format!("{seconds}s ago"),
        seconds @ 60..3_600 => format!("{}m ago", seconds / 60),
        seconds => format!("{}h ago", seconds / 3_600),
    }
}

/// What a file is and what changed it, over its lines.
fn file_head(file: &ChangedFile, zone: &TimeZone, width: usize, palette: &Palette) -> Vec<Drawn> {
    let (dim, faint) = (palette.style(Role::Dim), palette.style(Role::Faint));
    let mut facts = Vec::new();
    let totals = totals(std::iter::once(file), palette);
    if !totals.is_empty() {
        facts.push(Span::raw("  "));
        facts.extend(totals);
    }
    let kind = match (file.status, &file.renamed_from) {
        (ChangeStatus::Added, _) => Some("New file".to_owned()),
        (ChangeStatus::Deleted, _) => Some("Deleted".to_owned()),
        (_, Some(from)) => Some(format!("Was {}", spelled(from))),
        _ => None,
    };
    let held: usize = facts.iter().map(Span::width).sum();
    let mut spans = vec![Span::styled(
        list::mid(&spelled(&file.path), width.saturating_sub(held)),
        bold(palette.style(Role::Prose)),
    )];
    spans.extend(facts);
    let used: usize = spans.iter().map(Span::width).sum();
    if let Some(kind) = kind.filter(|_| used + 8 < width) {
        spans.push(Span::styled(
            format!("  {}", list::mid(&kind, width - used - 2)),
            dim,
        ));
    }
    let mut rows = vec![Drawn::plain(spans)];
    if let Some(causes) = &file.causes {
        rows.extend(changed_by(causes, zone, width, palette));
    }
    if file.counts.is_none() {
        let size = |size: Option<u64>| size.map_or_else(|| "None".to_owned(), bytes);
        rows.push(Drawn::plain(vec![
            Span::styled("Before  ", faint),
            Span::styled(size(file.sizes.0), palette.style(Role::Prose)),
            Span::styled("   After  ", faint),
            Span::styled(size(file.sizes.1), palette.style(Role::Prose)),
        ]));
    }
    rows.push(Drawn::blank());
    rows
}

/// The command that last changed the file, and whether something else did after it.
fn changed_by(
    causes: &[ChangeCause],
    zone: &TimeZone,
    width: usize,
    palette: &Palette,
) -> Vec<Drawn> {
    let faint = palette.style(Role::Faint);
    let say = |text: &str| Drawn::plain(vec![Span::styled(fit(text, width), faint)]);
    let known = causes.iter().rposition(|cause| !cause.label.is_empty());
    let Some(at) = known else {
        return vec![say(match causes.is_empty() {
            true => "Changed before this session",
            false => "Not changed by a command. You or another program did.",
        })];
    };
    let time = Timestamp::from_millisecond(i64::try_from(causes[at].at_ms).unwrap_or(0))
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(zone.clone())
        .strftime("%H:%M")
        .to_string();
    let label = fit(&plain(&causes[at].label), width.saturating_sub(12 + 7));
    let mut rows = vec![Drawn::plain(vec![
        Span::styled("Changed by  ", faint),
        Span::styled(label, palette.style(Role::Accent)),
        Span::styled(format!("  {time}"), faint),
    ])];
    if at + 1 < causes.len() {
        rows.push(say("Changed again after that, by you or another program"));
    }
    rows
}

fn bytes(size: u64) -> String {
    match size {
        0..1_024 => format!("{size} B"),
        1_024..1_048_576 => format!("{:.1} KB", size as f64 / 1_024.0),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0),
    }
}

/// The lines of a file, or what is said when there are none to show.
fn body<'a>(
    screen: &'a Screen,
    index: usize,
    file: &ChangedFile,
    width: usize,
    palette: &Palette,
) -> Result<&'a Lines, Vec<Drawn>> {
    let said = |text: &str, role| {
        wrapped(text, width)
            .into_iter()
            .map(|text| Drawn::plain(vec![Span::styled(text, palette.style(role))]))
            .collect()
    };
    let body: &Body = match screen.body(index) {
        None if screen.slow() => return Err(said("Reading the file", Role::Dim)),
        None => return Err(Vec::new()),
        Some(Err(why)) => return Err(said(why, Role::Warn)),
        Some(Ok(body)) => body,
    };
    if let Some(lines) = body.lines() {
        return Ok(lines);
    }
    let text = match &body.shown {
        Shown::Lines(_) => match file.status {
            ChangeStatus::Added => "The file is empty.",
            ChangeStatus::Deleted => "The file was empty.",
            ChangeStatus::Renamed => "Only its name changed.",
            _ => "Only its permissions changed.",
        },
        Shown::Binary => "This is not a text file, so there are no lines to show.",
        Shown::Filtered => {
            "A git filter changes this file on its way in and out of git, as Git LFS does. \
             Servo does not run it, so there are no lines to show."
        }
        Shown::TooLarge => {
            "This file is over 1 MB, or more than 20,000 of its lines changed. Open it in \
             your editor."
        }
        Shown::Unknown => "This version of Servo cannot show how the file changed.",
    };
    Err(said(text, Role::Dim))
}

/// The open file over the whole screen, with the cursor on `line`.
fn opened(
    screen: &Screen,
    line: usize,
    width: usize,
    room: usize,
    palette: &Palette,
) -> (Vec<Drawn>, Option<String>) {
    let inner = width - 2;
    let Some((index, file)) = screen.file() else {
        let mut rows = Vec::new();
        rows.resize_with(room, Drawn::blank);
        return (rows, None);
    };
    let mut rows = file_head(file, &screen.zone, inner, palette);
    rows.truncate(room);
    let left = room - rows.len();
    let mut range = None;
    match body(screen, index, file, inner, palette) {
        Ok(lines) => {
            screen.room.set(left);
            let line = lines.line_near(line);
            let cells = lines.room(inner);
            let notes = notes(screen, file, lines, inner, palette);
            let height = |most: usize| -> usize {
                let above = notes.iter().take_while(|note| note.row < most);
                above.map(|note| note.rows.len()).sum()
            };
            let (from, total) = lines.starts(cells, |starts| {
                let total = starts[starts.len() - 1] + height(usize::MAX);
                // What is written under the line is part of it.
                let (at, end) = (
                    starts[line] + height(line),
                    starts[line + 1] + height(line + 1),
                );
                // Some of what is around the cursor stays in view with it.
                let margin = (left / 4).min(3);
                let mut from = screen.top.get();
                from = from.max((end + margin).saturating_sub(left));
                from = from.min(at.saturating_sub(margin));
                (from.min(total.saturating_sub(left)), total)
            });
            screen.top.set(from);
            let window = Window {
                from,
                room: left,
                width: inner,
            };
            rows.extend(drawn_lines(
                lines,
                notes,
                &window,
                screen.selected(),
                screen.tint,
                palette,
            ));
            if total > left {
                range = Some(format!(
                    "{}{DASH}{} of {total}",
                    from + 1,
                    (from + left).min(total)
                ));
            }
        }
        Err(said) => rows.extend(said),
    }
    rows.truncate(room);
    rows.resize_with(room, Drawn::blank);
    (rows, range)
}

/// The part of a file's drawn rows that is in view.
struct Window {
    from: usize,
    room: usize,
    width: usize,
}

/// What is written under a line, in as many rows as that takes.
struct Note {
    row: usize,
    rows: Vec<Drawn>,
}

/// The comments on `file` in the order of its lines, with the one that is being written.
fn notes(
    screen: &Screen,
    file: &ChangedFile,
    lines: &Lines,
    width: usize,
    palette: &Palette,
) -> Vec<Note> {
    let indent = lines.digits + 3;
    let cells = lines.room(width);
    let writing = screen.writing.as_ref();
    let mut notes: Vec<Note> = screen
        .comments
        .placed(screen.agent(), &file.path, lines)
        .into_iter()
        .filter(|(_, _, comment)| !writing.is_some_and(|writing| writing.replaces(comment)))
        .map(|(row, exact, comment)| Note {
            row,
            rows: comment_rows(comment, exact, indent, cells, palette),
        })
        .collect();
    if let (Some(writing), Some(row)) = (writing, screen.open) {
        let at = notes.partition_point(|note| note.row <= row);
        let rows = writing_rows(writing, indent, cells, palette);
        notes.insert(at, Note { row, rows });
    }
    notes
}

fn comment_rows(
    comment: &Comment,
    exact: bool,
    indent: usize,
    cells: usize,
    palette: &Palette,
) -> Vec<Drawn> {
    let mut about = String::new();
    if !exact {
        about = format!(" on line {}", comment.number());
    } else if comment.count() > 1 {
        about = format!(" on {} lines", comment.count());
    }
    let pad = "You".len() + about.len() + 2;
    let mut rows: Vec<Drawn> =
        crate::pager::wrap(&spelled(comment.text()), cells.saturating_sub(pad))
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                let mut spans = vec![Span::raw(" ".repeat(indent))];
                match index {
                    0 => spans.extend([
                        Span::styled("You", palette.style(Role::Steer)),
                        Span::styled(format!("{about}  "), palette.style(Role::Faint)),
                    ]),
                    _ => spans.push(Span::raw(" ".repeat(pad))),
                }
                spans.push(Span::styled(text, palette.style(Role::Prose)));
                Drawn::plain(spans)
            })
            .collect();
    if comment.outdated() {
        let said = "The file changed here since, so this may be out of date";
        rows.push(Drawn::plain(vec![
            Span::raw(" ".repeat(indent)),
            Span::styled(fit(said, cells), palette.style(Role::Warn)),
        ]));
    }
    rows
}

fn writing_rows(writing: &Writing, indent: usize, cells: usize, palette: &Palette) -> Vec<Drawn> {
    let field = &writing.field;
    let (before, after) = field.text().split_at(field.cursor());
    let (text, role) = match field.is_empty() {
        true => ("▏Your comment".to_owned(), Role::Faint),
        false => (format!("{before}▏{after}"), Role::Prose),
    };
    crate::pager::wrap(&text, cells)
        .into_iter()
        .map(|text| {
            Drawn::plain(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(text, palette.style(role)),
            ])
        })
        .collect()
}

/// The rows of `lines` in `window`, with each of `notes` under its line and with the
/// lines `on` selected.
fn drawn_lines(
    lines: &Lines,
    notes: Vec<Note>,
    window: &Window,
    on: Option<RangeInclusive<usize>>,
    tint: bool,
    palette: &Palette,
) -> Vec<Drawn> {
    let &Window { from, room, width } = window;
    let cells = lines.room(width);
    let mut notes = notes.into_iter().peekable();
    let (mut row, mut skipped) = lines.starts(cells, |starts| {
        // The rows of the notes that end above what is in view.
        let mut above = 0;
        while let Some(note) =
            notes.next_if(|note| starts[note.row + 1] + above + note.rows.len() <= from)
        {
            above += note.rows.len();
        }
        let from = from - above;
        let row = starts
            .partition_point(|start| *start <= from)
            .saturating_sub(1);
        let row = notes.peek().map_or(row, |note| row.min(note.row));
        (row, from - starts[row])
    });
    let mut drawn = Vec::with_capacity(room);
    while drawn.len() < room
        && let Some(each) = lines.rows.get(row)
    {
        let mut rows = match each {
            Row::Gap(under) => vec![gap(under, lines.digits, width, palette)],
            Row::Line(line) => {
                let on = on.as_ref().is_some_and(|on| on.contains(&row));
                line_rows(line, lines.digits, cells, on, tint, palette)
            }
        };
        while let Some(note) = notes.next_if(|note| note.row == row) {
            rows.extend(note.rows);
        }
        drawn.extend(rows.into_iter().skip(skipped));
        skipped = 0;
        row += 1;
    }
    drawn.truncate(room);
    drawn
}

fn gap(under: &str, digits: usize, width: usize, palette: &Palette) -> Drawn {
    let faint = palette.style(Role::Faint);
    let text = format!("{:>digits$}   {under}", "⋯");
    Drawn::plain(vec![Span::styled(fit(text.trim_end(), width), faint)])
}

fn line_rows(
    line: &text::Line,
    digits: usize,
    cells: usize,
    on: bool,
    tint: bool,
    palette: &Palette,
) -> Vec<Drawn> {
    let faint = palette.style(Role::Faint);
    let (sign, role) = match line.side {
        LineSide::Before => ("-", Some(Role::Alert)),
        LineSide::After => ("+", Some(Role::User)),
        _ => (" ", None),
    };
    let fill = match (on, role) {
        (true, _) => palette.style(Role::Selected),
        (false, Some(role)) if tint => palette.tint_style(role),
        _ => Style::new(),
    };
    let sign_style = role.map_or_else(Style::new, |role| bold(palette.style(role)));
    let mut rows: Vec<Drawn> = line
        .wrapped(cells)
        .into_iter()
        .enumerate()
        .map(|(index, runs)| {
            let mut spans = match index {
                0 => vec![
                    Span::styled(format!("{:>digits$}", line.number), faint),
                    Span::raw(" "),
                    Span::styled(sign, sign_style),
                    Span::raw(" "),
                ],
                _ => vec![Span::raw(" ".repeat(digits + 3))],
            };
            spans.extend(
                runs.into_iter()
                    .map(|run| inked(run, line.side == LineSide::Before, palette)),
            );
            Drawn {
                spans,
                fill,
                picked: on,
            }
        })
        .collect();
    if line.unended
        && let Some(last) = rows.last_mut()
    {
        let used: usize = last.spans.iter().map(Span::width).sum();
        let room = (cells + digits + 3).saturating_sub(used + 2);
        let said = fit("No line break at the end", room);
        last.spans.push(Span::styled(format!("  {said}"), faint));
    }
    rows
}

fn inked(run: Run, gone: bool, palette: &Palette) -> Span<'static> {
    let mut style = match run.code {
        _ if gone => palette.style(Role::Dim),
        Some(code) => {
            let style = palette.code_style(code);
            match code.italic() {
                true => style.add_modifier(Modifier::ITALIC),
                false => style,
            }
        }
        None => palette.style(Role::Prose),
    };
    if run.marked {
        style = bold(style).add_modifier(Modifier::UNDERLINED);
    }
    Span::styled(run.text, style)
}
