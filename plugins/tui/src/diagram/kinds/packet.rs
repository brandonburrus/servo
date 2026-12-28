//! A packet diagram: the bits of a row side by side, with the first and the last bit
//! of each field over it.

use unicode_width::UnicodeWidthStr;

use super::super::page::{Page, widest};
use super::super::read::{MOST, Source, line};
use super::{Part, Rows, series};

/// The most bits a packet has.
const BITS: usize = 4096;

struct Field {
    first: usize,
    last: usize,
    name: String,
}

pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let fields = read(&source.lines)?;
    // Half as many bits to a row still say the same.
    [32, 16, 8]
        .into_iter()
        .find(|bits| bits * 2 < width)
        .and_then(|bits| {
            // As wide as it takes for the names to stand in their fields.
            (2..=4)
                .filter(|each| bits * each < width)
                .map(|each| sheet(&fields, source.title.as_deref(), bits, each))
                .min_by_key(|(_, noted)| *noted)
        })?
        .0
        .within(width)
}

fn read(lines: &[String]) -> Option<Vec<Field>> {
    let mut fields: Vec<Field> = Vec::new();
    for entry in lines {
        let (bits, name) = entry.split_once(':')?;
        let next = fields.last().map_or(0, |field| field.last + 1);
        let bits = bits.trim();
        let (first, last) = if let Some(count) = bits.strip_prefix('+') {
            (
                next,
                next + count.trim().parse::<usize>().ok()?.checked_sub(1)?,
            )
        } else {
            let (first, last) = bits.split_once('-').unwrap_or((bits, bits));
            (first.trim().parse().ok()?, last.trim().parse().ok()?)
        };
        // Mermaid refuses a field that does not follow the one before it, too.
        if first != next || last < first || last >= BITS || fields.len() >= MOST {
            return None;
        }
        fields.push(Field {
            first,
            last,
            name: line(name),
        });
    }
    (!fields.is_empty()).then_some(fields)
}

/// The packet with `bits` in a row and `each` columns to a bit, and how many of its
/// fields are too narrow for their name, which are listed under it.
fn sheet(fields: &[Field], title: Option<&str>, bits: usize, each: usize) -> (Page, usize) {
    let mut page = Page::new();
    let top = page.title(title);
    let mut noted: Vec<(String, &Field, Part)> = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let tone = series(index);
        let rows = field.first / bits..=field.last / bits;
        // The part of a field on each of its rows, as its first and last bit.
        let parts: Vec<(usize, usize, usize)> = rows
            .map(|row| {
                let first = field.first.max(row * bits);
                (row, first, field.last.min((row + 1) * bits - 1))
            })
            .collect();
        let inner = |(_, first, last): &(usize, usize, usize)| (last - first + 1) * each - 1;
        let numbers = |(_, first, last): &(usize, usize, usize)| {
            let first_digits = first.to_string().len();
            first_digits
                + if first == last {
                    0
                } else {
                    1 + last.to_string().len()
                }
        };
        let most = parts.iter().map(inner).max().unwrap_or(0);
        let says_bits = parts.iter().all(|part| numbers(part) <= inner(part));
        let name = if field.name.width() <= most && says_bits {
            field.name.clone()
        } else {
            let letter = letters(noted.len());
            noted.push((letter.clone(), field, tone));
            letter
        };
        for part in &parts {
            let (row, first, last) = *part;
            let (x, y, inner) = (first % bits * each, top + row * 4, inner(part));
            let across = "─".repeat(inner);
            let is_first = first % bits == 0;
            for (row, start, end) in [(y + 1, "╭", "╮"), (y + 3, "╰", "╯")] {
                let joint = if row == y + 1 { "┬" } else { "┴" };
                let start = if is_first { start } else { joint };
                page.put(x, row, &format!("{start}{across}{end}"), Part::Group);
            }
            page.put(x, y + 2, "│", Part::Group);
            page.put(x + inner + 1, y + 2, "│", Part::Group);
            if numbers(part) <= inner {
                page.put(x + 1, y, &first.to_string(), Part::Line);
                let end = last.to_string();
                if first != last {
                    page.put(x + 1 + inner - end.len(), y, &end, Part::Line);
                }
            }
            if name.width() <= inner {
                page.centred(x + 1, y + 2, inner, &name, tone);
            }
        }
    }

    let rows = fields.last().map_or(0, |field| field.last / bits + 1);
    let bits_of = |field: &Field| {
        if field.first == field.last {
            field.first.to_string()
        } else {
            format!("{}-{}", field.first, field.last)
        }
    };
    let columns = widest(noted.iter().map(|(letter, _, _)| letter.as_str()));
    let places: Vec<String> = noted.iter().map(|(_, field, _)| bits_of(field)).collect();
    let digits = widest(places.iter().map(String::as_str));
    let start = top + rows * 4 + 1;
    for (y, ((letter, field, tone), place)) in (start..).zip(noted.iter().zip(&places)) {
        page.put(0, y, letter, *tone);
        page.put(columns + 2, y, place, Part::Line);
        page.put(columns + digits + 4, y, &field.name, Part::Text);
    }
    (page, noted.len())
}

/// `a` to `z`, then `A` to `Z`, then numbers: a field of one bit has room for one.
fn letters(index: usize) -> String {
    let all = ('a'..='z').chain('A'..='Z');
    all.map(String::from)
        .nth(index)
        .unwrap_or_else(|| (index + 1).to_string())
}
