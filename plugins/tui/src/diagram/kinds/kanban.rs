//! A kanban board as columns of cards, or one column under the other when they do not
//! fit side by side.

use super::super::page::{Page, wrapped};
use super::super::read::{Source, line, split, tree};
use super::{Part, Rows, series};

/// The columns of a board's column, and the fewest a card can be read in.
const WIDEST: usize = 26;
const NARROWEST: usize = 14;
const GAP: usize = 3;

struct Card {
    text: String,
    /// The ticket and who has it.
    about: Vec<String>,
    priority: Option<String>,
}

pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let entries = tree(&with_details(&source.lines))?;
    let mut columns: Vec<(String, Vec<Card>)> = Vec::new();
    for entry in &entries {
        if entry.parent.is_none() {
            columns.push((name_of(&entry.text), Vec::new()));
        } else {
            columns.last_mut()?.1.push(card(&entry.text)?);
        }
    }
    let count = columns.len();
    if count == 0 {
        return None;
    }

    let each = ((width + GAP) / count).saturating_sub(GAP).min(WIDEST);
    let side_by_side = each >= NARROWEST;
    let each = if side_by_side {
        each
    } else {
        width.min(WIDEST * 2)
    };
    if each < NARROWEST {
        return None;
    }
    let mut page = Page::new();
    let top = page.title(source.title.as_deref());
    let heads: Vec<Vec<String>> = columns
        .iter()
        .map(|(name, cards)| wrapped(&format!("{name} {}", cards.len()), each))
        .collect();
    let head = heads.iter().map(Vec::len).max()?;
    let mut next = top;
    for (index, ((_, cards), name)) in columns.iter().zip(&heads).enumerate() {
        let tone = series(index);
        let (x, mut y) = if side_by_side {
            (index * (each + GAP), top + head - name.len())
        } else {
            (0, next)
        };
        for row in name {
            page.bold(x, y, row, tone);
            y += 1;
        }
        page.put(x, y, &"━".repeat(each), tone);
        y += 1;
        for card in cards {
            y += draw_card(&mut page, x, y, each, card);
        }
        next = y + 1;
    }
    page.within(width)
}

/// Draw a card, and return the rows it takes.
fn draw_card(page: &mut Page, x: usize, y: usize, width: usize, card: &Card) -> usize {
    let inner = width - 4;
    let mut rows: Vec<(String, Part)> = Vec::new();
    rows.extend(
        wrapped(&card.text, inner)
            .into_iter()
            .map(|row| (row, Part::Text)),
    );
    if !card.about.is_empty() {
        let about = wrapped(&card.about.join(" · "), inner);
        rows.extend(about.into_iter().map(|row| (row, Part::Line)));
    }
    if let Some(priority) = &card.priority {
        let tone = match priority.to_lowercase() {
            high if high.contains("high") => Part::Critical,
            low if low.contains("low") => Part::Terminal,
            _ => Part::Decision,
        };
        rows.extend(wrapped(priority, inner).into_iter().map(|row| (row, tone)));
    }
    let height = rows.len() + 2;
    page.frame(x, y, width, height, Part::Group);
    for (row, (text, part)) in (y + 1..).zip(rows) {
        page.put(x + 2, row, &text, part);
    }
    height
}

/// The lines, with the details of a card on the line of the card.
fn with_details(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        match out.last_mut() {
            Some(card) if card.contains("@{") && !card.ends_with('}') => {
                if !card.ends_with(['{', ',']) {
                    card.push(',');
                }
                card.push_str(line.trim());
            }
            _ => out.push(line.clone()),
        }
    }
    out
}

/// The text of `id[Text]` or of `Text`.
fn name_of(raw: &str) -> String {
    match raw.split_once('[') {
        Some((id, rest)) if !id.contains(' ') => {
            line(rest.trim_end().strip_suffix(']').unwrap_or(rest))
        }
        _ => line(raw),
    }
}

fn card(raw: &str) -> Option<Card> {
    let (text, details) = raw.split_once("@{").unwrap_or((raw, ""));
    let (mut about, mut priority) = (Vec::new(), None);
    let mut name = name_of(text.trim());
    let details = details.trim().trim_end_matches('}');
    for detail in split(details, ',')
        .into_iter()
        .filter(|detail| !detail.is_empty())
    {
        let (key, value) = detail.split_once(':')?;
        match key.trim() {
            "priority" => priority = Some(line(value)),
            "ticket" | "assigned" => about.push(line(value)),
            "label" => name = line(value),
            _ => {}
        }
    }
    Some(Card {
        text: name,
        about,
        priority,
    })
}
