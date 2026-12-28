//! A Sankey diagram as each source with a bar for every flow out of it.

use std::collections::HashMap;

use super::super::page::{Page, bar, widest};
use super::super::read::{MOST, Source, number, said};
use super::{Part, Rows, series, shaded};

/// The columns of the longest bar where there is room for them.
const LONGEST: usize = 40;

struct Flow {
    from: usize,
    to: usize,
    value: f64,
}

#[allow(clippy::cast_precision_loss, reason = "a count of columns")]
pub(super) fn draw(source: Source, width: usize) -> Rows {
    let mut names: Vec<String> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut place = |name: String| {
        *places.entry(name.clone()).or_insert_with(|| {
            names.push(name);
            names.len() - 1
        })
    };
    let mut flows = Vec::new();
    for entry in &source.lines {
        let [from, to, value] = <[String; 3]>::try_from(fields(entry)?).ok()?;
        flows.push(Flow {
            from: place(from),
            to: place(to),
            value: number(&value).filter(|value| *value >= 0.0)?,
        });
    }
    let most = flows.iter().map(|flow| flow.value).fold(0.0, f64::max);
    if flows.len() > MOST || most <= 0.0 {
        return None;
    }

    let mut order: Vec<(usize, usize)> = depths(&flows, names.len())
        .into_iter()
        .zip(0..)
        .filter(|(_, node)| flows.iter().any(|flow| flow.from == *node))
        .collect();
    order.sort_unstable();
    let through = |node: usize| {
        let sum = |side: fn(&Flow) -> usize| -> f64 {
            let flows = flows.iter().filter(|flow| side(flow) == node);
            flows.map(|flow| flow.value).sum()
        };
        sum(|flow| flow.from).max(sum(|flow| flow.to))
    };

    let label = widest(names.iter().map(String::as_str));
    let start = 5 + label + 2;
    let digits = flows.iter().map(|flow| said(flow.value).len()).max()?;
    let room = width
        .checked_sub(start + digits + 1)
        .filter(|room| *room >= 8)?;
    let scale = room.min(LONGEST) as f64 / most;
    let mut page = Page::new();
    let mut y = page.title(source.title.as_deref());
    for (index, (_, node)) in order.into_iter().enumerate() {
        page.bold(0, y, &names[node], series(index));
        page.put(start, y, &said(through(node)), Part::Line);
        y += 1;
        let mut out = flows.iter().filter(|flow| flow.from == node).peekable();
        let mut row = 0;
        while let Some(flow) = out.next() {
            let line = if out.peek().is_some() {
                "├─▶"
            } else {
                "╰─▶"
            };
            page.put(1, y, line, Part::Line);
            page.put(5, y, &names[flow.to], Part::Text);
            let end = page.put(start, y, &bar(flow.value * scale), shaded(index, row));
            row += 1;
            page.put(end + 1, y, &said(flow.value), Part::Line);
            y += 1;
        }
    }
    page.within(width)
}

/// The fields of a line of CSV, where `""` is a quote inside of quotes.
fn fields(line: &str) -> Option<Vec<String>> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut glyphs = line.trim().chars().peekable();
    while let Some(glyph) = glyphs.next() {
        match glyph {
            '"' if quoted && glyphs.next_if_eq(&'"').is_some() => fields.last_mut()?.push('"'),
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(String::new()),
            _ => fields.last_mut()?.push(glyph),
        }
    }
    Some(fields.iter().map(|field| field.trim().to_owned()).collect())
}

/// How many flows lead up to each node, so a node comes after what flows into it. A
/// circle of flows stops where every node has been passed once.
fn depths(flows: &[Flow], nodes: usize) -> Vec<usize> {
    let mut depths = vec![0; nodes];
    for _ in 0..nodes {
        let mut moved = false;
        for flow in flows {
            let after = depths[flow.from] + 1;
            if depths[flow.to] < after && after < nodes {
                depths[flow.to] = after;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    depths
}
