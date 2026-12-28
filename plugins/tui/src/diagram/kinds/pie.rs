//! A pie chart as one bar cut into slices, with a legend.

use super::super::page::{Page, right, widest};
use super::super::read::{MOST, Source, line, number, said, word};
use super::{Part, Rows, series};

/// The columns of the bar where there is room for them.
const BAR: usize = 60;

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a share of the bar's columns"
)]
pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    let mut rest = std::mem::take(&mut source.rest);
    if let ("showData", after) = word(&rest) {
        rest = after.to_owned();
    }
    if !rest.is_empty() {
        source.lines.insert(0, rest);
    }
    source.lines.retain(|line| line.trim() != "showData");
    source.take_title();

    let mut slices = Vec::new();
    for entry in &source.lines {
        let (name, value) = entry.rsplit_once(':')?;
        let value = number(value).filter(|value| *value >= 0.0)?;
        slices.push((line(name), value));
    }
    let total: f64 = slices.iter().map(|(_, value)| value).sum();
    if slices.len() > MOST || total <= 0.0 {
        return None;
    }

    let mut page = Page::new();
    let mut y = page.title(source.title.as_deref());
    let columns = BAR.min(width);
    let (mut sum, mut x) = (0.0, 0);
    for (index, (_, value)) in slices.iter().enumerate() {
        sum += value;
        let end = (sum / total * columns as f64).round() as usize;
        x = page.put(x, y, &"█".repeat(end - x), series(index));
    }
    y += 2;
    let names = widest(slices.iter().map(|(name, _)| name.as_str()));
    let values: Vec<String> = slices.iter().map(|(_, value)| said(*value)).collect();
    let digits = widest(values.iter().map(String::as_str));
    for (index, ((name, value), said)) in slices.iter().zip(&values).enumerate() {
        page.put(0, y, "■", series(index));
        page.put(2, y, name, Part::Text);
        let share = format!("{:>3.0}%", value / total * 100.0);
        let after = page.put(4 + names, y, &share, series(index));
        page.put(after + 2, y, &right(said, digits), Part::Line);
        y += 1;
    }
    page.within(width)
}
