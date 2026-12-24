//! A `mermaid` fence drawn as a diagram, or nothing when the drawing would say
//! less than its source does (ADR-0070).

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, PoisonError};

use unicode_width::UnicodeWidthStr;
use vt_mermaid::{Error, GlyphSet};

/// What the renderer draws in place of the rest of a label it cut.
const CUT: char = '⋯';

/// How many drawings are kept.
const KEPT: usize = 8;

/// One drawing asked for, and what came of it.
type Drawn = (String, u16, Option<Vec<String>>);

/// The newest drawings, newest last. A reply still arriving lays its tail out
/// again for every delta, and laying one diagram out costs milliseconds.
static RECENT: Mutex<VecDeque<Drawn>> = Mutex::new(VecDeque::new());

/// The rows of `source` drawn in at most `width` columns.
///
/// `None` means the source is what to show: the diagram does not parse, is of a
/// kind that is not drawn, does not fit, or would lose a label.
pub(crate) fn draw(source: &str, width: usize) -> Option<Vec<String>> {
    let width = u16::try_from(width).unwrap_or(u16::MAX);
    let mut recent = RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, _, rows)) = recent
        .iter()
        .find(|(drawn, at, _)| *at == width && drawn == source)
    {
        return rows.clone();
    }
    // The source is a model's, so a panic in the renderer costs the drawing and
    // not the surface, which takes its terminal back on the next frame.
    let rows = catch_unwind(AssertUnwindSafe(|| whole(source, width))).unwrap_or(None);
    if recent.len() == KEPT {
        recent.pop_front();
    }
    recent.push_back((source.to_owned(), width, rows.clone()));
    rows
}

fn rows_of(source: &str, width: u16) -> Option<Vec<String>> {
    let canvas = vt_mermaid::render(source, width).ok()?;
    Some(
        canvas
            .lines(GlyphSet::Unicode)
            .map(|row| row.trim_end().to_owned())
            .collect(),
    )
}

/// Whether every text at the ends of a class diagram's relations is drawn.
///
/// The renderer leaves one out when it finds no room beside the line, with no
/// mark and nothing in `measure`. So the diagram is drawn again with each such
/// text as a run of a letter of its own, as wide as it was, and every run is
/// looked for.
fn keeps_its_ends(source: &str, width: u16) -> bool {
    let starts = |line: &str, word: &str| line.trim_start().starts_with(word);
    if !source.lines().any(|line| starts(line, "classDiagram")) {
        return true;
    }
    let mut runs: Vec<String> = Vec::new();
    let mut marked = String::new();
    for line in source.lines() {
        let relation = (line.contains("--") || line.contains(".."))
            && !["%%", "note", "class ", "click", "link", "callback"]
                .iter()
                .any(|word| starts(line, word));
        // The quoted texts before the colon are the ends'; the label follows it.
        let mut ends = relation;
        for (at, piece) in line.split('"').enumerate() {
            if at > 0 {
                marked.push('"');
            }
            if at % 2 == 0 {
                ends &= !piece.contains(':');
                marked.push_str(piece);
            } else if ends {
                // Private-use letters take one column and are in no label.
                let letter = u32::try_from(runs.len())
                    .ok()
                    .and_then(|n| char::from_u32(0xE000 + n))
                    .unwrap_or('\u{E000}');
                let run = letter.to_string().repeat(piece.width());
                marked.push_str(&run);
                runs.push(run);
            } else {
                marked.push_str(piece);
            }
        }
        marked.push('\n');
    }
    runs.is_empty()
        || rows_of(&marked, width).is_some_and(|rows| {
            runs.iter()
                .all(|run| rows.iter().any(|row| row.contains(run)))
        })
}

fn whole(source: &str, width: u16) -> Option<Vec<String>> {
    let mut rows = rows_of(source, width)?;
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    if rows.iter().any(|row| row.contains(CUT)) || !keeps_its_ends(source, width) {
        return None;
    }
    // The renderer drops a label it finds no room for without a mark, and only
    // this report says so. It does not cover sequence diagrams, gantt charts, git
    // graphs, or timelines, which cut a label with `CUT` instead.
    match vt_mermaid::measure(source, width) {
        Ok(measures) if !measures.violations.is_empty() => None,
        Ok(_) | Err(Error::Unsupported { .. }) => (!rows.is_empty()).then_some(rows),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests;
