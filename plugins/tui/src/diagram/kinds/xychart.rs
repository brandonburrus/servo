//! An XY chart: bars and lines on one pair of axes.

use unicode_width::UnicodeWidthStr;

use super::super::page::{Page, bar, right, widest};
use super::super::read::{MOST, Source, bracketed, line, number, said, split, word};
use super::{Part, Rows, series, shaded};

/// The rows of the plot, and the most columns it takes.
const ROWS: usize = 10;
const WIDEST: usize = 72;

/// The tones in the order they are taken: a line has to stand out from the bars.
const TONES: [usize; 6] = [0, 5, 1, 3, 2, 4];

struct Plot {
    is_bar: bool,
    name: String,
    values: Vec<f64>,
}

#[derive(Default)]
struct Chart {
    x_title: String,
    y_title: String,
    names: Vec<String>,
    range: Option<(f64, f64)>,
    plots: Vec<Plot>,
}

#[allow(clippy::cast_precision_loss, reason = "a chart has few values")]
fn read(source: &Source) -> Option<Chart> {
    let mut chart = Chart::default();
    let mut x_range = None;
    for entry in &source.lines {
        let (first, rest) = word(entry);
        match first {
            "x-axis" => {
                if let Some((title, names)) = bracketed(rest, '[', ']') {
                    chart.x_title = line(title);
                    chart.names = split(names, ',').into_iter().map(line).collect();
                } else {
                    (chart.x_title, x_range) = titled_range(rest)?;
                }
            }
            "y-axis" => (chart.y_title, chart.range) = titled_range(rest)?,
            "bar" | "line" => {
                let (name, values) = bracketed(rest, '[', ']')?;
                let values = split(values, ',').into_iter().map(number);
                chart.plots.push(Plot {
                    is_bar: first == "bar",
                    name: line(name),
                    values: values.collect::<Option<_>>()?,
                });
            }
            _ => return None,
        }
    }
    let longest = chart.plots.iter().map(|plot| plot.values.len()).max()?;
    if longest > MOST || chart.names.len() > MOST || chart.plots.len() > TONES.len() {
        return None;
    }
    if chart.names.is_empty() {
        let (from, to) = x_range.unwrap_or((1.0, longest as f64));
        let step = (to - from) / longest.saturating_sub(1).max(1) as f64;
        chart.names = (0..longest)
            .map(|at| said(step.mul_add(at as f64, from)))
            .collect();
    }
    // A value with no place on the axis would be left out without a word.
    (chart.names.len() >= longest).then_some(chart)
}

/// A range of numbers and the title before it, either of which may be missing.
fn titled_range(raw: &str) -> Option<(String, Option<(f64, f64)>)> {
    let Some((before, to)) = raw.split_once("-->") else {
        return Some((line(raw), None));
    };
    let before = before.trim();
    let (title, from) = before.rsplit_once([' ', '"']).unwrap_or(("", before));
    let title = title.trim().trim_matches('"').to_owned();
    let (from, to) = (number(from)?, number(to)?);
    (from < to).then_some((title, Some((from, to))))
}

pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let is_horizontal = source.rest.trim() == "horizontal";
    let chart = read(&source)?;
    let title = source.title.as_deref();
    let upright = if is_horizontal {
        None
    } else {
        upright(&chart, title, width)
    };
    upright.or_else(|| lying(&chart, title, width))
}

impl Chart {
    fn tone(&self, plot: usize) -> Part {
        series(TONES[plot])
    }

    /// The ends of the value axis. Without a range of its own it starts at nothing,
    /// so the length of a bar is its value.
    fn ends(&self) -> (f64, f64) {
        self.range.unwrap_or_else(|| {
            let values = || {
                self.plots
                    .iter()
                    .flat_map(|plot| plot.values.iter().copied())
            };
            let low = values().fold(0.0, f64::min);
            let high = values().fold(0.0, f64::max);
            let step = step_of(high - low);
            ((low / step).floor() * step, (high / step).ceil() * step)
        })
    }

    /// The title, and a row that says which tone is which plot when they have names.
    fn head(&self, page: &mut Page, title: Option<&str>) -> usize {
        let y = page.title(title);
        if self.plots.iter().all(|plot| plot.name.is_empty()) {
            return y;
        }
        let y = y.saturating_sub(1);
        let mut x = 0;
        for (index, plot) in self.plots.iter().enumerate() {
            let mark = if plot.is_bar { "■" } else { "●" };
            x = page.put(x, y, mark, self.tone(index));
            x = page.put(x + 1, y, &plot.name, Part::Text) + 3;
        }
        y + 2
    }
}

/// A round step that divides `span` into about five.
fn step_of(span: f64) -> f64 {
    if span <= 0.0 {
        return 1.0;
    }
    let rough = span / 5.0;
    let scale = 10_f64.powf(rough.log10().floor());
    let nice = [1.0, 2.0, 5.0, 10.0];
    nice.into_iter()
        .find(|step| step * scale >= rough)
        .unwrap_or(10.0)
        * scale
}

/// The chart with its values going up, when each name has room under its place.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a place in the plot is between its ends"
)]
fn upright(chart: &Chart, title: Option<&str>, width: usize) -> Rows {
    let (low, high) = chart.ends();
    if high <= low {
        return None;
    }
    let ticks: Vec<String> = (0..=ROWS / 2)
        .map(|at| said((high - low).mul_add(at as f64 / (ROWS / 2) as f64, low)))
        .collect();
    let left = widest(ticks.iter().map(String::as_str)) + 1;
    let bars = chart.plots.iter().filter(|plot| plot.is_bar).count();
    let names = widest(chart.names.iter().map(String::as_str));
    let count = chart.names.len();
    let room = width.checked_sub(left + 2)?.min(WIDEST);
    let slot = (room / count).min(12);
    if slot < names + 1 || slot < bars + 1 || slot < 3 {
        return None;
    }

    let mut page = Page::new();
    let mut top = chart.head(&mut page, title);
    if !chart.y_title.is_empty() {
        page.put(0, top, &chart.y_title, Part::Line);
        top += 1;
    }
    let base = top + ROWS;
    for (at, tick) in ticks.iter().enumerate() {
        page.put(0, base - 2 * at, &right(tick, left - 1), Part::Line);
    }
    for row in top..base {
        let tick = if (base - row).is_multiple_of(2) {
            "┤"
        } else {
            "│"
        };
        page.put(left, row, tick, Part::Line);
    }
    let axis = "─".repeat(slot * count + 1);
    page.put(left, base, &format!("┴{axis}"), Part::Line);

    let share = |value: f64| ((value - low) / (high - low)).clamp(0.0, 1.0);
    let wide = if bars == 0 { 0 } else { (slot - 1) / bars };
    let start = |at: usize| left + 2 + at * slot;
    for (at, name) in chart.names.iter().enumerate() {
        page.centred(start(at), base + 1, slot - 1, name, Part::Line);
    }
    let is_bar = |(_, plot): &(usize, &Plot)| plot.is_bar;
    for (nth, (index, plot)) in chart.plots.iter().enumerate().filter(is_bar).enumerate() {
        for (at, value) in plot.values.iter().enumerate() {
            const PARTS: [&str; 8] = ["", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
            let eighths = (share(*value) * (ROWS * 8) as f64).round() as usize;
            let inset = (slot - 1 - wide * bars) / 2;
            let x = start(at) + inset + nth * wide;
            for row in 0..eighths / 8 {
                page.put(x, base - 1 - row, &"█".repeat(wide), chart.tone(index));
            }
            if !eighths.is_multiple_of(8) {
                let top = PARTS[eighths % 8].repeat(wide);
                page.put(x, base - 1 - eighths / 8, &top, chart.tone(index));
            }
        }
    }
    for (index, plot) in chart.plots.iter().enumerate().filter(|plot| !is_bar(plot)) {
        let tone = chart.tone(index);
        let place = |at: usize| {
            let row = (share(plot.values[at]) * ROWS as f64).round() as usize;
            (start(at) + (slot - 1) / 2, base - row.max(1))
        };
        for at in 1..plot.values.len() {
            let ((x, y), (next, to)) = (place(at - 1), place(at));
            let turn = x + slot / 2;
            page.across(x, y, &"─".repeat(turn - x), tone);
            page.across(turn, to, &"─".repeat(next - turn), tone);
            if y != to {
                let (from_up, to_up) = if to < y {
                    ("╯", "╭")
                } else {
                    ("╮", "╰")
                };
                page.across(turn, y, from_up, tone);
                page.across(turn, to, to_up, tone);
                for row in y.min(to) + 1..y.max(to) {
                    page.across(turn, row, "│", tone);
                }
            }
        }
        for at in 0..plot.values.len() {
            let (x, y) = place(at);
            page.across(x, y, "●", tone);
        }
    }
    if !chart.x_title.is_empty() {
        page.centred(left + 2, base + 2, slot * count, &chart.x_title, Part::Line);
    }
    page.within(width)
}

/// The chart with its values going right: a row for each value, which it says.
#[allow(clippy::cast_precision_loss, reason = "a count of columns")]
fn lying(chart: &Chart, title: Option<&str>, width: usize) -> Rows {
    let (low, high) = chart.ends();
    if high <= low {
        return None;
    }
    let names = widest(chart.names.iter().map(String::as_str));
    let values = || chart.plots.iter().flat_map(|plot| plot.values.iter());
    let digits = values().map(|value| said(*value).len()).max()?;
    let room = width
        .checked_sub(names + 2 + digits + 2)
        .filter(|room| *room >= 8)?;
    let room = room.min(48) as f64;

    let mut page = Page::new();
    let mut y = chart.head(&mut page, title);
    let axes = [&chart.x_title, &chart.y_title];
    if axes.iter().any(|title| !title.is_empty()) {
        page.put(0, y, &chart.x_title, Part::Line);
        page.put(
            names.max(chart.x_title.width()) + 2,
            y,
            &chart.y_title,
            Part::Line,
        );
        y += 1;
    }
    for (at, name) in chart.names.iter().enumerate() {
        page.put(0, y, name, Part::Text);
        for (index, plot) in chart.plots.iter().enumerate() {
            let Some(value) = plot.values.get(at) else {
                continue;
            };
            let cells = ((value - low) / (high - low)).clamp(0.0, 1.0) * room;
            let filled = bar(cells);
            let mark = if plot.is_bar {
                filled
            } else {
                filled.replace('█', "─") + "●"
            };
            // Bars of one series are neighbours when it is the only one.
            let tone = if plot.is_bar && chart.plots.len() == 1 {
                shaded(TONES[index], at)
            } else {
                chart.tone(index)
            };
            let end = page.put(names + 2, y, &mark, tone);
            page.put(end + 1, y, &said(*value), Part::Line);
            y += 1;
        }
    }
    page.within(width)
}
