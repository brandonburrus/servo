//! A user journey as a list of steps, each with its score as five dots.

use super::super::page::{Page, widest};
use super::super::read::{MOST, Source, line, number, word};
use super::{Part, Rows};

enum Row {
    Section(String),
    Step {
        name: String,
        score: usize,
        who: String,
    },
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a score is held between 0 and 5"
)]
pub(super) fn draw(mut source: Source, width: usize) -> Rows {
    source.take_title();
    let mut rows = Vec::new();
    for entry in &source.lines {
        if let ("section", name) = word(entry) {
            rows.push(Row::Section(line(name)));
            continue;
        }
        let mut fields = entry.splitn(3, ':');
        let name = line(fields.next()?);
        let score = number(fields.next()?)?.clamp(0.0, 5.0).round() as usize;
        let who: Vec<&str> = fields
            .next()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .collect();
        rows.push(Row::Step {
            name,
            score,
            who: who.join(", "),
        });
    }
    if rows.is_empty() || rows.len() > MOST {
        return None;
    }

    let names = widest(rows.iter().map(|row| match row {
        Row::Step { name, .. } => name.as_str(),
        Row::Section(_) => "",
    }));
    let mut page = Page::new();
    let top = page.title(source.title.as_deref());
    for (y, row) in (top..).zip(&rows) {
        match row {
            Row::Section(name) => {
                page.bold(0, y, name, Part::GroupTitle);
            }
            Row::Step { name, score, who } => {
                let tone = match score {
                    0 | 1 => Part::Critical,
                    2 | 3 => Part::Decision,
                    _ => Part::Terminal,
                };
                page.put(2, y, name, Part::Text);
                let x = page.put(names + 4, y, &"● ".repeat(*score), tone);
                let x = page.put(x, y, &"○ ".repeat(5 - score), Part::Group);
                let x = page.put(x + 1, y, &score.to_string(), tone);
                page.put(x + 3, y, who, Part::Line);
            }
        }
    }
    page.within(width)
}
