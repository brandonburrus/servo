//! A `mermaid` fence drawn as a diagram, or nothing when the drawing would say
//! less than its source does (ADR-0070, ADR-0137, ADR-0148).

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, PoisonError};

use unicode_width::UnicodeWidthStr;
use vt_mermaid::{Canvas, Error, GlyphSet, Paint};

mod guard;
pub(crate) mod kinds;
mod labels;
mod members;
mod numbered;
mod outline;
mod page;
mod read;
mod words;

use labels::Labels;
use members::Members;
use numbered::Notes;
pub(crate) use outline::{Part, Piece};

/// What the renderer draws in place of the rest of a label it cut.
const CUT: char = '⋯';

/// How many drawings are kept.
const KEPT: usize = 8;

/// One drawing asked for, and what came of it.
type Drawn = (String, u16, Option<Vec<Vec<Piece>>>);

/// The newest drawings, newest last. A reply still arriving lays its tail out
/// again for every delta, and laying one diagram out costs milliseconds.
static RECENT: Mutex<VecDeque<Drawn>> = Mutex::new(VecDeque::new());

/// The rows of `source` drawn in at most `width` columns, each as its pieces from
/// the left. They say what they are part of and not in which colour, so a drawing
/// that is kept outlives a change of theme.
///
/// `None` means the source is what to show: the diagram does not parse, is of a
/// kind that is not drawn, does not fit, or would lose a label.
pub(crate) fn draw(source: &str, width: usize) -> Option<Vec<Vec<Piece>>> {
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

/// `width` as the renderer takes it.
fn columns(width: usize) -> u16 {
    u16::try_from(width).unwrap_or(u16::MAX)
}

/// The text of each row of a drawing, as the renderer gives it.
fn text_of(canvas: &Canvas<Paint>) -> Vec<String> {
    canvas
        .lines(GlyphSet::Unicode)
        .map(|row| row.trim_end().to_owned())
        .collect()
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
        || vt_mermaid::render(&marked, width).is_ok_and(|canvas| {
            let rows = text_of(&canvas);
            runs.iter()
                .all(|run| rows.iter().any(|row| row.contains(run)))
        })
}

fn whole(source: &str, width: u16) -> Option<Vec<Vec<Piece>>> {
    if let Some(drawn) = kinds::draw(source, usize::from(width)) {
        return drawn;
    }
    let width = usize::from(width);
    let Some(guarded) = guard::guarded(source) else {
        return laid_out(source, width, None);
    };
    let mut rows = laid_out(&guarded, width, None)?;
    guard::restore(&mut rows);
    Some(rows)
}

/// The drawing that `vt-mermaid` makes of `source`, when it says all that the source
/// does. The texts that find no room beside their lines are listed under it.
fn laid_out(source: &str, width: usize, labels: Option<&Labels>) -> Option<Vec<Vec<Piece>>> {
    drawn(source, width, labels, None).or_else(|| numbered::draw(source, width, labels))
}

fn drawn(
    source: &str,
    width: usize,
    labels: Option<&Labels>,
    notes: Option<&Notes>,
) -> Option<Vec<Vec<Piece>>> {
    let columns = columns(width);
    let canvas = vt_mermaid::render(source, columns).ok()?;
    let text = text_of(&canvas);
    if text.iter().any(|row| row.contains(CUT)) || !keeps_its_ends(source, columns) {
        return None;
    }
    // The renderer drops a label it finds no room for without a mark, and only
    // this report says so. It does not cover sequence diagrams, gantt charts, git
    // graphs, or timelines, which cut a label with `CUT` instead.
    let lost = match vt_mermaid::measure(source, columns) {
        Ok(measures) => measures.violations,
        Err(Error::Unsupported { .. }) => Vec::new(),
        Err(_) => return None,
    };
    let under = match notes {
        Some(notes) => notes.rows(&text, &lost, width)?,
        None if lost.is_empty() => Vec::new(),
        None => return None,
    };
    let mut rows = outline::pieces(&canvas, labels, Members::of(source), &under)?;
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    (!rows.is_empty()).then_some(rows)
}

#[cfg(test)]
mod tests;
