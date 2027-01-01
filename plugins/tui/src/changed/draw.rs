//! Drawing changed lines, for every screen that shows them.

use std::ops::{Range, RangeInclusive};

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{LineCounts, LineSide};

use super::{Body, Line, Lines, Row, Run, Shown};
use crate::clicks::{Clicks, Zone};
use crate::list::{cells, fit};
use crate::palette_style::PaletteStyle;

pub(crate) type Spans = Vec<Span<'static>>;

/// A row between the edges: what it says and what fills it.
pub(crate) struct Drawn {
    pub(crate) spans: Spans,
    pub(crate) fill: Style,
    /// Whether the cursor is on it.
    pub(crate) picked: bool,
    /// What takes a click, with the cells of `spans` that it has.
    pub(crate) zones: Vec<(Range<usize>, Zone)>,
}

impl Drawn {
    pub(crate) fn plain(spans: Spans) -> Self {
        Self {
            spans,
            fill: Style::new(),
            picked: false,
            zones: Vec::new(),
        }
    }

    /// The row with all of it being `zone` to a click.
    pub(crate) fn takes(mut self, zone: Zone) -> Self {
        self.zones = vec![(0..usize::from(u16::MAX), zone)];
        self
    }

    /// Say what takes a click of the row, which is drawn in the first row of `area`.
    pub(crate) fn place(&self, clicks: &Clicks<Zone>, area: Rect) {
        for (cells, zone) in &self.zones {
            // One cell is the space before what the row says. What has all of it has that too.
            let from = match cells.start {
                0 if self.zones.len() == 1 => 0,
                start => (start + 1).min(usize::from(area.width)),
            };
            let to = (cells.end + 1).min(usize::from(area.width));
            let zoned = Rect {
                x: area.x + from as u16,
                width: to.saturating_sub(from) as u16,
                height: 1,
                ..area
            };
            clicks.add(zoned, *zone);
        }
    }

    pub(crate) fn blank() -> Self {
        Self::plain(Vec::new())
    }

    /// The row at exactly `width` cells, a space on each side of what it says.
    pub(crate) fn at(self, width: usize) -> Spans {
        let used: usize = self.spans.iter().map(Span::width).sum();
        let mut spans = vec![Span::raw(" ")];
        spans.extend(self.spans);
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + 1))));
        for span in &mut spans {
            // A part with a fill of its own keeps it.
            span.style = self.fill.patch(span.style);
        }
        spans
    }
}

pub(crate) fn bold(style: Style) -> Style {
    style.add_modifier(Modifier::BOLD)
}

/// `+33 -15`, without the side that is zero, in the colors of what came and went.
pub(crate) fn totals(counts: LineCounts, palette: &Palette) -> Spans {
    let LineCounts { added, removed, .. } = counts;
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

/// `text` in rows of `room` cells, broken between words.
pub(crate) fn wrapped(text: &str, room: usize) -> Vec<String> {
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

impl Body {
    /// What is said of a file that has no lines to show.
    pub(crate) fn said(&self) -> &'static str {
        match &self.shown {
            Shown::Lines(_) => "None of its lines changed.",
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
        }
    }
}

/// The part of a file's drawn rows that is in view.
pub(crate) struct Window {
    pub(crate) from: usize,
    pub(crate) room: usize,
    pub(crate) width: usize,
}

/// What is written under a line, in as many rows as that takes.
pub(crate) struct Note {
    pub(crate) row: usize,
    pub(crate) rows: Vec<Drawn>,
}

/// The rows of `lines` in `window`, with each of `notes` under its line and with the
/// lines `on` selected.
pub(crate) fn drawn_lines(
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
    // Without a line that is selected there is no cursor among them.
    let takes = on.is_some();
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
        let zone = matches!(each, Row::Line(_)).then_some(Zone::Row(row));
        drawn.extend(rows.into_iter().skip(skipped).map(|row| match zone {
            Some(zone) if takes => row.takes(zone),
            _ => row,
        }));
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
    line: &Line,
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
    let marked = match role {
        Some(role) if tint => palette.tint_marked_style(role),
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
                    .map(|run| inked(run, line.side == LineSide::Before, marked, palette)),
            );
            Drawn {
                spans,
                fill,
                picked: on,
                zones: Vec::new(),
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

/// `run` in its color. `marked` is the fill of what makes the line differ, and where there
/// is none that part is underlined.
fn inked(run: Run, gone: bool, marked: Style, palette: &Palette) -> Span<'static> {
    let mut style = match run.code {
        _ if gone && run.marked && marked.bg.is_some() => palette.style(Role::Prose),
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
        style = match marked.bg {
            Some(_) => style.patch(marked),
            None => bold(style).add_modifier(Modifier::UNDERLINED),
        };
    }
    Span::styled(run.text, style)
}
