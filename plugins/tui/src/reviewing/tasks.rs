//! The tasks of a plan, drawn as a list whose lines say what comes after what.
//!
//! A line joins a task to the one that is done after it, and a bent one leads to those below
//! it. Tasks in a frame don't need each other, so none is joined to the next.

use ratatui::style::Modifier;
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::protocol::{PlanItem, PlanTask, TaskChange, TaskState};

use crate::markdown::{self, Chrome};
use crate::pager::wrap;
use crate::palette_style::PaletteStyle;

pub(super) type Row = Vec<Span<'static>>;

/// The fewest cells that words get. Deeper ones run out of the screen.
const NARROW: usize = 12;

/// The cells before a mark, which hold what leads to it or the edge of a frame.
const GUTTER: usize = 2;

/// One line: its gutter, and what is in it.
struct Lined {
    /// `None` where nothing is yet, so that a line can lead through it.
    edge: Option<Span<'static>>,
    row: Row,
    /// Whether a line from above leads here.
    entry: bool,
}

pub(super) fn rows(items: &[PlanItem], width: usize, palette: &Palette) -> Vec<Row> {
    let framed = items
        .iter()
        .any(|item| matches!(item, PlanItem::AnyOrder { .. }));
    let gutter = if framed { GUTTER } else { 0 };
    let lines = siblings(items, width.saturating_sub(gutter), palette);
    let row = |line: Lined| {
        let mut row = Row::new();
        if framed {
            row.push(line.edge.unwrap_or_else(|| Span::raw("  ")));
        }
        row.extend(line.row);
        row
    };
    lines.into_iter().map(row).collect()
}

fn faint(text: impl Into<String>, palette: &Palette) -> Span<'static> {
    Span::styled(text.into(), palette.style(Role::Faint))
}

fn siblings(items: &[PlanItem], width: usize, palette: &Palette) -> Vec<Lined> {
    let mut lines = Vec::new();
    for (at, item) in items.iter().enumerate() {
        let is_last = at + 1 == items.len();
        match item {
            PlanItem::Task(one) => lines.extend(task(one, !is_last, width, palette)),
            PlanItem::AnyOrder { tasks } => lines.extend(frame(tasks, width, palette)),
            _ => {}
        }
        if !is_last {
            lines.push(Lined {
                edge: None,
                row: vec![faint("│", palette)],
                entry: false,
            });
        }
    }
    lines
}

/// Tasks that can be done in any order.
fn frame(tasks: &[PlanTask], width: usize, palette: &Palette) -> Vec<Lined> {
    // The other edge has a space before it as well.
    let inner = width.saturating_sub(2).max(NARROW);
    let edge = |ends: &'static str, close: &str| Lined {
        edge: Some(faint(ends, palette)),
        row: vec![faint(format!("{}{close}", "─".repeat(inner + 1)), palette)],
        entry: false,
    };
    let mut lines = vec![edge("╭─", "╮")];
    let within = tasks
        .iter()
        .flat_map(|one| task(one, false, inner, palette));
    for (at, line) in within.enumerate() {
        let mut row = line.row;
        let used: usize = row.iter().map(Span::width).sum();
        row.push(Span::raw(" ".repeat((inner + 1).saturating_sub(used))));
        row.push(faint("│", palette));
        lines.push(Lined {
            edge: Some(faint("│ ", palette)),
            row,
            entry: at == 0,
        });
    }
    lines.push(edge("╰─", "╯"));
    lines
}

fn mark(state: TaskState, palette: &Palette) -> Span<'static> {
    let role = match state {
        TaskState::Done => Role::Accent,
        TaskState::Failed => Role::Alert,
        TaskState::Waiting => Role::Warn,
        _ => Role::Dim,
    };
    Span::styled(state.mark().to_string(), palette.style(role))
}

/// `task` with those below it. `goes_on` says that a line leads on from it to the next one.
fn task(task: &PlanTask, goes_on: bool, width: usize, palette: &Palette) -> Vec<Lined> {
    let has_below = !task.below.is_empty();
    let mut lines = Vec::new();
    let room = width.saturating_sub(2).max(NARROW);
    for (at, words) in words(task, room, palette).into_iter().enumerate() {
        let start = match at {
            0 => mark(task.state, palette),
            _ if goes_on || has_below => faint("│", palette),
            _ => Span::raw(" "),
        };
        let mut row = vec![start, Span::raw(" ")];
        row.extend(words);
        lines.push(Lined {
            edge: None,
            row,
            entry: at == 0,
        });
    }
    let below = siblings(&task.below, width.saturating_sub(2 + GUTTER), palette);
    let mut entered = false;
    for line in below {
        let enters = line.entry && !entered;
        entered |= enters;
        let lead = match (enters, goes_on, entered) {
            (true, true, _) => "├─",
            (true, false, _) => "╰─",
            (false, true, _) | (false, false, false) => "│ ",
            (false, false, true) => "  ",
        };
        let edge = line.edge.unwrap_or_else(|| match enters {
            true => faint("─ ", palette),
            false => Span::raw("  "),
        });
        let mut row = vec![faint(lead, palette), edge];
        row.extend(line.row);
        lines.push(Lined {
            edge: None,
            row,
            entry: false,
        });
    }
    lines
}

/// `words` so that what they begin with makes no list, title, or quote of them.
fn inline(words: &str) -> String {
    let digits = words.trim_start_matches(|letter: char| letter.is_ascii_digit());
    let numbered = digits.len() < words.len() && digits.starts_with(['.', ')']);
    let split = match numbered {
        true => words.len() - digits.len(),
        false => 0,
    };
    let listed = ["- ", "+ ", "* "]
        .iter()
        .any(|start| words.starts_with(start));
    match numbered || listed || words.starts_with(['#', '>', '|', '=']) {
        true => format!("{}\\{}", &words[..split], &words[split..]),
        false => words.to_owned(),
    }
}

/// What the task is, and then how it changes and why it stands as it does.
fn words(task: &PlanTask, room: usize, palette: &Palette) -> Vec<Row> {
    let mut base = palette.style(match task.state {
        TaskState::Done | TaskState::Dropped => Role::Dim,
        _ => Role::Prose,
    });
    if task.state == TaskState::Done || task.change == Some(TaskChange::Removed) {
        base = palette.style(Role::Dim).add_modifier(Modifier::CROSSED_OUT);
    }
    let lines = markdown::render_styled(&inline(&task.words), room, Chrome::new(palette), base, 0);
    let mut rows: Vec<Row> = lines.into_iter().map(|line| line.spans).collect();
    if rows.is_empty() {
        rows.push(Row::new());
    }
    let change = task.change.map(|change| match change {
        TaskChange::New => ("new", Role::User),
        _ => ("removed", Role::Dim),
    });
    let why = task.why.as_deref().map(|why| (why, Role::Dim));
    for (text, role) in change.into_iter().chain(why) {
        let style = palette.style(role);
        let mut lines = wrap(text, room).into_iter();
        let first = lines.next().unwrap_or_default();
        if let Some(last) = rows.last_mut() {
            let used: usize = last.iter().map(Span::width).sum();
            let whole = crate::list::cells(text);
            if used + 2 + whole <= room {
                last.extend([Span::raw("  "), Span::styled(text.to_owned(), style)]);
                continue;
            }
        }
        rows.push(vec![Span::styled(first, style)]);
        rows.extend(lines.map(|line| vec![Span::styled(line, style)]));
    }
    rows
}
