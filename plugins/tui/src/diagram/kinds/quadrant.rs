//! A quadrant chart: four named quarters with a point for each item.

use unicode_width::UnicodeWidthStr;

use super::super::page::{Page, right, widest, wrapped};
use super::super::read::{MOST, Source, bracketed, line, number, split, word};
use super::{Part, Rows};

/// The columns between the outer lines where there is room, and the fewest that hold
/// four quarters.
const WIDEST: usize = 61;
const NARROWEST: usize = 31;
/// The rows of one quarter.
const ROWS: usize = 6;
/// The columns a name beside the chart is broken at.
const SIDE: usize = 14;

#[derive(Default)]
struct Chart {
    /// The names at the left, the right, the bottom and the top.
    ends: [String; 4],
    /// Top right, top left, bottom left, bottom right, as mermaid counts them.
    quarters: [String; 4],
    points: Vec<(String, f64, f64)>,
}

fn read(source: &Source) -> Option<Chart> {
    let mut chart = Chart::default();
    for entry in &source.lines {
        let (first, rest) = word(entry);
        let mut ends = |low: usize| {
            let (from, to) = rest.split_once("-->").unwrap_or((rest, ""));
            chart.ends[low] = line(from);
            chart.ends[low + 1] = line(to);
        };
        match first {
            "x-axis" => ends(0),
            "y-axis" => ends(2),
            "quadrant-1" => chart.quarters[0] = line(rest),
            "quadrant-2" => chart.quarters[1] = line(rest),
            "quadrant-3" => chart.quarters[2] = line(rest),
            "quadrant-4" => chart.quarters[3] = line(rest),
            "classDef" => {}
            _ => {
                let (name, place) = bracketed(entry, '[', ']')?;
                let name = name.strip_suffix(':')?;
                let name = name.split_once(":::").map_or(name, |(name, _)| name);
                let [x, y] = <[&str; 2]>::try_from(split(place, ',')).ok()?;
                let share = |raw| number(raw).filter(|at| (0.0..=1.0).contains(at));
                chart.points.push((line(name), share(x)?, share(y)?));
            }
        }
    }
    let is_empty = chart.points.is_empty() && chart.quarters.iter().all(String::is_empty);
    (!is_empty && chart.points.len() <= MOST).then_some(chart)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a point is between the lines of the chart"
)]
pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let chart = read(&source)?;
    let [near, far, low, high] = &chart.ends;
    let (low, high) = (wrapped(low, SIDE), wrapped(high, SIDE));
    let side = widest(low.iter().chain(&high).map(String::as_str));
    let left = if side == 0 { 0 } else { side + 1 };
    // An odd number of columns has one in the middle for the line.
    let columns = width.checked_sub(left)?.min(WIDEST).saturating_sub(1) | 1;
    let columns = if left + columns > width {
        columns.checked_sub(2)?
    } else {
        columns
    };
    if columns < NARROWEST || low.len().max(high.len()) > ROWS {
        return None;
    }
    let half = columns / 2;

    let mut page = Page::new();
    let top = page.title(source.title.as_deref());
    let (middle, bottom) = (top + ROWS + 1, top + 2 * ROWS + 2);
    page.frame(left, top, columns, bottom - top + 1, Part::Group);
    for row in top + 1..bottom {
        page.put(left + half, row, "│", Part::Group);
    }
    let across = "─".repeat(columns - 2);
    page.put(left, middle, &format!("├{across}┤"), Part::Group);
    for (row, joint) in [(top, "┬"), (middle, "┼"), (bottom, "┴")] {
        page.put(left + half, row, joint, Part::Group);
    }

    let corners = [
        (left + half, top, Part::Terminal),
        (left, top, Part::Step),
        (left, middle, Part::Line),
        (left + half, middle, Part::Decision),
    ];
    for (name, (x, y, tone)) in chart.quarters.iter().zip(corners) {
        for (row, text) in (y + 1..).zip(wrapped(name, half - 3)) {
            if row >= y + ROWS {
                return None;
            }
            page.bold(x + 2, row, &text, tone);
        }
    }
    for (row, text) in (top + 1..).zip(&high) {
        page.put(0, row, &right(text, side), Part::Line);
    }
    for (row, text) in (bottom - low.len()..).zip(&low) {
        page.put(0, row, &right(text, side), Part::Line);
    }
    if !near.is_empty() || !far.is_empty() {
        let room = half - 1;
        for (row, text) in (bottom + 1..).zip(wrapped(near, room)) {
            page.put(left, row, &text, Part::Line);
        }
        for (row, text) in (bottom + 1..).zip(wrapped(far, room)) {
            page.put(left + columns - text.width(), row, &text, Part::Line);
        }
    }

    // Every point is placed before the first name, so no name covers one.
    let mut placed = Vec::new();
    for (name, x, y) in &chart.points {
        let x = left + 1 + (x * (columns - 3) as f64).round() as usize;
        let y = bottom - 1 - (y * (bottom - top - 2) as f64).round() as usize;
        let near = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1), (2, 0), (-2, 0)];
        let (x, y) = near
            .into_iter()
            .map(|(right, down)| {
                (
                    x.saturating_add_signed(right),
                    y.saturating_add_signed(down),
                )
            })
            .find(|(x, y)| {
                is_inside(*x, *y, left, top, columns, bottom)
                    && !placed.iter().any(|(_, at)| at == &(*x, *y))
            })?;
        page.put(x, y, "●", Part::Other);
        placed.push((name, (x, y)));
    }
    let mut unnamed = Vec::new();
    for (name, (x, y)) in placed {
        let columns_of = name.width();
        let start = x.checked_sub(columns_of + 1);
        let centre = x.checked_sub(columns_of / 2);
        let spots = [
            (Some(x + 2), y),
            (start, y),
            (centre, y.saturating_sub(1)),
            (centre, y + 1),
            (Some(x + 2), y.saturating_sub(1)),
            (Some(x + 2), y + 1),
        ];
        let spot = spots.into_iter().find_map(|(at, row)| {
            let at = at.filter(|at| *at > left)?;
            let ends = at + columns_of < left + columns;
            let apart = page.is_free(at - 1, row, columns_of + 2) || {
                // The point itself may stand next to its name.
                row == y && page.is_free(at, row, columns_of)
            };
            (ends && row > top && row < bottom && apart).then_some((at, row))
        });
        match spot {
            Some((at, row)) => {
                page.put(at, row, name, Part::Text);
            }
            None => unnamed.push((name, (x, y))),
        }
    }
    // A name with no room beside its point is said under the chart by a letter.
    let mut row = bottom + 3;
    for (letter, (name, (x, y))) in ('a'..='z').map(String::from).zip(&unnamed) {
        page.bold(*x, *y, &letter, Part::Other);
        page.bold(left, row, &letter, Part::Other);
        page.put(left + 2, row, name, Part::Text);
        row += 1;
    }
    if unnamed.len() > 26 {
        return None;
    }
    page.within(width)
}

fn is_inside(x: usize, y: usize, left: usize, top: usize, columns: usize, bottom: usize) -> bool {
    x > left && x < left + columns - 1 && y > top && y < bottom
}
