//! A treemap as frames inside of frames, each as large as its value, or as a list with
//! bars where the frames would be too small for their names.

use unicode_width::UnicodeWidthStr;

use super::super::page::{Page, bar, widest};
use super::super::read::{Entry, Source, line, number, said, tree};
use super::{Part, Rows, series, shaded};

/// The most columns the frames take, and the rows they are tried with.
const WIDEST: usize = 90;
const ROWS: [usize; 5] = [11, 14, 18, 24, 32];

struct Map {
    entries: Vec<Entry>,
    names: Vec<String>,
    values: Vec<f64>,
    tones: Vec<Part>,
}

/// The cells a node is drawn on.
#[derive(Clone, Copy)]
struct Area {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let lines = source
        .lines
        .iter()
        .filter(|line| !line.trim_start().starts_with("classDef "));
    let map = read(tree(lines)?)?;
    let title = source.title.as_deref();
    for rows in ROWS {
        let mut page = Page::new();
        let top = page.title(title);
        let area = Area {
            x: 0,
            y: top,
            width: width.min(WIDEST),
            height: rows,
        };
        let roots: Vec<usize> = map.roots().collect();
        if map.fill(&mut page, &roots, area).is_some() {
            return page.within(width);
        }
    }
    map.list(title, width)
}

fn read(entries: Vec<Entry>) -> Option<Map> {
    let mut names = Vec::new();
    let mut values = Vec::new();
    for entry in &entries {
        let raw = entry
            .text
            .split_once(":::")
            .map_or(entry.text.as_str(), |(raw, _)| raw);
        // The value follows the quoted name after a colon or a comma.
        let end = raw.rfind(['"', '\'']).map_or(0, |end| end + 1);
        let (name, value) = match raw[end..].trim().strip_prefix([':', ',']) {
            Some(value) => (
                &raw[..end],
                Some(number(value).filter(|value| *value >= 0.0)?),
            ),
            None if raw[end..].trim().is_empty() => (raw, None),
            None => return None,
        };
        if value.is_some() != entry.children.is_empty() {
            return None;
        }
        names.push(line(name));
        values.push(value.unwrap_or(0.0));
    }
    let mut tones: Vec<Part> = Vec::new();
    let mut roots = 0;
    for entry in &entries {
        tones.push(entry.parent.map_or_else(
            || {
                roots += 1;
                series(roots - 1)
            },
            |parent| tones[parent],
        ));
    }
    // A child comes after its parent, so going backwards sums from the leaves up.
    for index in (0..entries.len()).rev() {
        if let Some(parent) = entries[index].parent {
            values[parent] += values[index];
        }
    }
    (!entries.is_empty()).then_some(Map {
        entries,
        names,
        values,
        tones,
    })
}

impl Map {
    fn roots(&self) -> impl Iterator<Item = usize> {
        let is_root = |index: &usize| self.entries[*index].parent.is_none();
        (0..self.entries.len()).filter(is_root)
    }

    /// Divide `area` among `nodes` by their values and draw them, or nothing when a
    /// name does not fit in its frame.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a share of the cells of an area"
    )]
    fn fill(&self, page: &mut Page, nodes: &[usize], area: Area) -> Option<()> {
        let mut nodes = nodes.to_vec();
        nodes.sort_by(|one, other| self.values[*other].total_cmp(&self.values[*one]));
        let sum = |nodes: &[usize]| nodes.iter().map(|node| self.values[*node]).sum::<f64>();
        let total = sum(&nodes);
        if total <= 0.0 {
            return None;
        }
        if let [node] = nodes[..] {
            return self.node(page, node, area);
        }
        // Halve the values as evenly as they go, along the longer side. A row is about
        // two columns high.
        let mut cut = 1;
        while cut + 1 < nodes.len() && sum(&nodes[..=cut]) <= total / 2.0 {
            cut += 1;
        }
        let share = sum(&nodes[..cut]) / total;
        let (first, second) = if area.width >= area.height * 2 {
            let width = (share * area.width as f64).round() as usize;
            let rest = area.width.checked_sub(width)?;
            let x = area.x + width;
            (
                Area { width, ..area },
                Area {
                    x,
                    width: rest,
                    ..area
                },
            )
        } else {
            let height = (share * area.height as f64).round() as usize;
            let rest = area.height.checked_sub(height)?;
            let y = area.y + height;
            (
                Area { height, ..area },
                Area {
                    y,
                    height: rest,
                    ..area
                },
            )
        };
        self.fill(page, &nodes[..cut], first)?;
        self.fill(page, &nodes[cut..], second)
    }

    fn node(&self, page: &mut Page, node: usize, area: Area) -> Option<()> {
        let Area {
            x,
            y,
            width,
            height,
        } = area;
        let (name, value) = (&self.names[node], said(self.values[node]));
        let tone = self.tones[node];
        let children = &self.entries[node].children;
        if children.is_empty() {
            let both = name.width() + 1 + value.width();
            let fits = |columns: usize| columns + 4 <= width;
            if height < 3 || !fits(name.width().max(value.width())) || (height == 3 && !fits(both))
            {
                return None;
            }
            page.frame(x, y, width, height, Part::Group);
            let end = page.put(x + 2, y + 1, name, tone);
            if height == 3 {
                page.put(end + 1, y + 1, &value, Part::Line);
            } else {
                page.put(x + 2, y + 2, &value, Part::Line);
            }
            return Some(());
        }
        let head = format!(" {name} {value} ");
        if height < 5 || head.width() + 4 > width {
            return None;
        }
        page.frame(x, y, width, height, Part::Line);
        page.bold(x + 2, y, &head, tone);
        let inside = Area {
            x: x + 1,
            y: y + 1,
            width: width - 2,
            height: height - 2,
        };
        self.fill(page, children, inside)
    }

    /// Every node on a row of its own, with a bar for each value.
    fn list(&self, title: Option<&str>, width: usize) -> Rows {
        let mut depths: Vec<usize> = Vec::new();
        for entry in &self.entries {
            depths.push(entry.parent.map_or(0, |parent| depths[parent] + 1));
        }
        let shown: Vec<String> = depths
            .iter()
            .zip(&self.names)
            .map(|(depth, name)| format!("{}{name}", "  ".repeat(*depth)))
            .collect();
        let names = widest(shown.iter().map(String::as_str));
        let digits = self.values.iter().map(|value| said(*value).len()).max()?;
        let room = width
            .checked_sub(names + digits + 3)
            .filter(|room| *room >= 8)?;
        let leaves = self.entries.iter().zip(&self.values);
        let most = leaves
            .filter(|(entry, _)| entry.children.is_empty())
            .map(|(_, value)| *value)
            .fold(0.0, f64::max);
        if most <= 0.0 {
            return None;
        }
        let mut page = Page::new();
        let top = page.title(title);
        for (index, name) in shown.iter().enumerate() {
            let (y, tone) = (top + index, self.tones[index]);
            let value = said(self.values[index]);
            if self.entries[index].children.is_empty() {
                page.put(0, y, name, Part::Text);
                #[allow(clippy::cast_precision_loss, reason = "a count of columns")]
                let cells = self.values[index] / most * room.min(40) as f64;
                let nth = self.entries[..index]
                    .iter()
                    .rev()
                    .take_while(|entry| entry.children.is_empty())
                    .count();
                let bars = match tone {
                    Part::Series(tone) => shaded(usize::from(tone), nth),
                    tone => tone,
                };
                let end = page.put(names + 2, y, &bar(cells), bars);
                page.put(end + 1, y, &value, Part::Line);
            } else {
                page.bold(0, y, name, tone);
                page.put(names + 2, y, &value, Part::Line);
            }
        }
        page.within(width)
    }
}
