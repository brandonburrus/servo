//! A radar chart as one row for each axis, with a mark for each curve.

use super::super::page::{Page, right, widest};
use super::super::read::{MOST, Source, bracketed, line, number, said, split, word};
use super::{Part, Rows, series};

/// The columns of an axis where there is room for them, and the fewest that say anything.
const AXIS: usize = 41;
const SHORTEST: usize = 11;

const MARKS: [&str; 6] = ["●", "◆", "■", "▲", "○", "◇"];

struct Curve {
    name: String,
    values: Vec<f64>,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a place on an axis is between its ends"
)]
pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let mut axes: Vec<(String, String)> = Vec::new();
    let mut raw = Vec::new();
    let (mut least, mut most) = (0.0, None);
    for entry in joined(&source.lines) {
        let (first, rest) = word(&entry);
        match first {
            "axis" => {
                for axis in split(rest, ',') {
                    axes.push(named(axis)?);
                }
            }
            "curve" => {
                for curve in split(rest, ',') {
                    let (name, values) = bracketed(curve, '{', '}')?;
                    raw.push((named(name)?.1, values.to_owned()));
                }
            }
            "min" => least = number(rest)?,
            "max" => most = Some(number(rest)?),
            "ticks" | "graticule" | "showLegend" => {}
            _ => return None,
        }
    }
    let mut curves = Vec::new();
    for (name, values) in raw {
        let values = values_of(&values, &axes)?;
        curves.push(Curve { name, values });
    }
    if curves.is_empty() || axes.is_empty() || curves.len() > MARKS.len() || axes.len() > MOST {
        return None;
    }
    let values = || curves.iter().flat_map(|curve| curve.values.iter().copied());
    let most: f64 = most.unwrap_or_else(|| values().fold(f64::MIN, f64::max));
    if most <= least {
        return None;
    }

    let names = widest(axes.iter().map(|(_, name)| name.as_str()));
    let digits = values().map(|value| said(value).len()).max()?;
    let start = names + 2;
    let taken = start + curves.len() * (digits + 2);
    let columns = width
        .checked_sub(taken)
        .filter(|room| *room >= SHORTEST)?
        .min(AXIS);
    let place = |value: f64| {
        let share = ((value - least) / (most - least)).clamp(0.0, 1.0);
        start + (share * (columns - 1) as f64).round() as usize
    };

    let mut page = Page::new();
    let mut y = page.title(source.title.as_deref()).saturating_sub(1);
    let mut x = 0;
    for (index, curve) in curves.iter().enumerate() {
        x = page.put(x, y, MARKS[index], series(index));
        x = page.put(x + 1, y, &curve.name, Part::Text) + 3;
    }
    y += 2;
    for (axis, (_, name)) in axes.iter().enumerate() {
        page.put(0, y, name, Part::Text);
        page.put(start, y, &"┄".repeat(columns), Part::Group);
        let places = curves.iter().map(|curve| place(curve.values[axis]));
        let (first, last) = (places.clone().min()?, places.max()?);
        page.put(first, y, &"─".repeat(last - first), Part::Line);
        for (index, curve) in curves.iter().enumerate() {
            let value = curve.values[axis];
            page.put(place(value), y, MARKS[index], series(index));
            let at = start + columns + 2 + index * (digits + 2);
            page.put(at, y, &right(&said(value), digits), series(index));
        }
        y += 1;
    }
    page.put(start, y, &said(least), Part::Line);
    let end = said(most);
    page.put(
        start + columns - end.len().min(columns),
        y,
        &end,
        Part::Line,
    );
    page.within(width)
}

/// The lines, with one that opens a brace put together with those up to its end.
fn joined(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for line in lines {
        match out.last_mut() {
            Some(before) if open => {
                before.push(' ');
                before.push_str(line.trim());
            }
            _ => out.push(line.clone()),
        }
        let count = |glyph| out.last().map_or(0, |line| line.matches(glyph).count());
        open = count('{') > count('}');
    }
    out
}

/// The id and the name of `id["Name"]`, or an id that is its own name.
fn named(raw: &str) -> Option<(String, String)> {
    let (id, name) = match bracketed(raw, '[', ']') {
        Some((id, name)) => (id, line(name)),
        None => (raw.trim(), line(raw)),
    };
    (!id.is_empty()).then(|| (id.to_owned(), name))
}

/// One value for each axis: in their order, or each with the id of its axis.
fn values_of(raw: &str, axes: &[(String, String)]) -> Option<Vec<f64>> {
    let entries = split(raw, ',');
    if entries.len() != axes.len() {
        return None;
    }
    if !raw.contains(':') {
        return entries.into_iter().map(number).collect();
    }
    axes.iter()
        .map(|(id, _)| {
            entries.iter().find_map(|entry| {
                let (axis, value) = entry.split_once(':')?;
                (axis.trim() == id).then(|| number(value))?
            })
        })
        .collect()
}
