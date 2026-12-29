//! Diagrams with more text beside their lines than there is room for: each such text is
//! a number on its line, and the texts are listed under the drawing.
//!
//! The renderer drops a text that it finds no room for. A number nearly always finds
//! some, and the lines are shorter and cross less without the texts on them. The title of
//! a frame in a sequence diagram becomes one only when the frame is too narrow for it.

use unicode_width::UnicodeWidthStr;

use super::page::{Page, wrapped};
use super::read::{Source, line};
use super::{Labels, Piece, guard};

/// The columns up to which a text stays on its line, since a number is no shorter.
const SHORT: usize = 4;

/// How the renderer says that a line's text is not in the drawing.
const NO_ROOM: &str = " label found no room";

/// The texts that numbers stand for, in the order of their numbers from 1.
pub(super) struct Notes {
    texts: Vec<Note>,
    /// The source with its numbers, which the names of nodes are read from.
    source: String,
}

struct Note {
    text: String,
    /// The line of the source that it is on.
    line: String,
}

/// The drawing of `source` with a number in place of each longer text beside a line.
pub(super) fn draw(source: &str, width: usize, labels: Option<&Labels>) -> Option<Vec<Vec<Piece>>> {
    let notes = Notes::take(source, width)?;
    super::drawn(&notes.source, width, labels, Some(&notes))
}

impl Notes {
    /// Take the texts out of `source`. `None` when it has none to take.
    fn take(source: &str, width: usize) -> Option<Self> {
        let kind = Source::read(source)?.kind;
        let mut whole = Vec::new();
        let labels_of: fn(&str) -> Vec<(usize, usize)> = match kind.as_str() {
            "stateDiagram" | "stateDiagram-v2" => |line| after_colon(line, &["-->"]),
            "classDiagram" | "classDiagram-v2" | "erDiagram" => {
                |line| after_colon(line, &["--", ".."])
            }
            "flowchart" | "flowchart-elk" | "graph" | "block" | "block-beta" => on_links,
            "sequenceDiagram" => {
                let canvas = vt_mermaid::render(source, super::columns(width)).ok()?;
                whole = super::text_of(&canvas);
                |line| {
                    let title = guard::frame(line);
                    title.map_or_else(Vec::new, |(at, title)| vec![(at, at + title.len())])
                }
            }
            _ => return None,
        };
        let mut notes = Self {
            texts: Vec::new(),
            source: String::new(),
        };
        for written in source.lines() {
            let mut done = 0;
            for (from, to) in labels_of(written) {
                let text = line(&written[from..to]);
                let title = format!("[{text}]");
                if text.width() <= SHORT || whole.iter().any(|row| row.contains(&title)) {
                    continue;
                }
                notes.texts.push(Note {
                    text,
                    line: written.to_owned(),
                });
                notes.source.push_str(&written[done..from]);
                // Quotes keep the brackets from being read as a node, where quotes are read.
                let quote = match kind.get(..5) {
                    Some("state" | "class" | "seque") => "",
                    _ => "\"",
                };
                let number = number(notes.texts.len());
                notes.source.push_str(&format!("{quote}{number}{quote}"));
                done = to;
            }
            notes.source.push_str(&written[done..]);
            notes.source.push('\n');
        }
        (!notes.texts.is_empty()).then_some(notes)
    }

    /// The rows under a drawing with the rows `drawn`. A number that is not in it, which
    /// `violations` then says, is listed with the nodes that its line joins.
    ///
    /// `None` when the drawing lacks anything else.
    pub(super) fn rows(
        &self,
        drawn: &[String],
        violations: &[String],
        width: usize,
    ) -> Option<Vec<String>> {
        // Both are in the order of the source, so the first goes with the first.
        let mut lost = violations.iter();
        let mut rows = vec![String::new()];
        let columns = number(self.texts.len()).width();
        for (at, note) in self.texts.iter().enumerate() {
            let number = number(at + 1);
            let text = if drawn.iter().any(|row| row.contains(&number)) {
                note.text.clone()
            } else {
                let edge = lost.next()?.strip_suffix(NO_ROOM)?;
                let (from, to) = edge.splitn(3, ' ').nth(2)?.split_once(" → ")?;
                if !(note.line.contains(from) && note.line.contains(to)) {
                    return None;
                }
                let (from, to) = (self.name(from, drawn)?, self.name(to, drawn)?);
                format!("{from} → {to}: {}", note.text)
            };
            let room = width.checked_sub(columns + 1).filter(|room| *room > 8)?;
            let text = wrapped(&text, room);
            for (row, text) in text.iter().enumerate() {
                let number = if row == 0 { number.as_str() } else { "" };
                rows.push(format!("{number:>columns$} {text}"));
            }
        }
        lost.next().is_none().then_some(rows)
    }

    /// What the drawing calls the node `id`.
    fn name(&self, id: &str, drawn: &[String]) -> Option<String> {
        let given = self.source.match_indices(id).find_map(|(at, _)| {
            let before = self.source[..at].chars().next_back();
            if before.is_some_and(|glyph| glyph.is_alphanumeric() || glyph == '_') {
                return None;
            }
            let after = &self.source[at + id.len()..];
            let bracket = after.starts_with(['[', '(', '{']);
            let label = after.trim_start_matches(['[', '(', '{', '/', '\\', '|']);
            // An entity's attributes and a class's members are on lines of their own.
            let end = label.find([']', ')', '}', '\n'])?;
            let label = line(label[..end].trim_end_matches(['/', '\\', '|']));
            (bracket && !label.is_empty()).then_some(label)
        });
        let given = given.or_else(|| {
            let quoted = self.source.split_once(&format!("\" as {id}\n"))?.0;
            Some(line(quoted.rsplit_once('"')?.1))
        });
        given.or_else(|| {
            let shown = drawn.iter().any(|row| row.contains(id));
            shown.then(|| id.to_owned())
        })
    }
}

/// The rows of `texts` as cells of a drawing.
pub(super) fn cells(texts: &[String]) -> impl Iterator<Item = Vec<super::outline::Cell>> + '_ {
    texts.iter().map(|text| {
        let mut page = Page::new();
        page.put(0, 0, text, super::Part::Text);
        page.into_row()
    })
}

fn number(number: usize) -> String {
    format!("({number})")
}

/// Whether a line of a source is about the look, or a comment.
fn is_aside(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    first.starts_with("%%")
        || [
            "accDescr",
            "accDescr:",
            "accTitle:",
            "callback",
            "class",
            "classDef",
            "click",
            "direction",
            "link",
            "linkStyle",
            "note",
            "style",
            "subgraph",
        ]
        .contains(&first)
}

/// The text after the colon of a line with one of `arrows` before it.
fn after_colon(line: &str, arrows: &[&str]) -> Vec<(usize, usize)> {
    if is_aside(line) {
        return Vec::new();
    }
    let mut quoted = false;
    let mut before = '\0';
    for (at, glyph) in line.char_indices() {
        quoted ^= glyph == '"';
        // `:::` gives a class.
        let single = glyph == ':' && before != ':' && !line[at + 1..].starts_with(':');
        before = glyph;
        if quoted || !single {
            continue;
        }
        if !arrows.iter().any(|arrow| line[..at].contains(arrow)) {
            return Vec::new();
        }
        let from = line.len() - line[at + 1..].trim_start().len();
        let to = line.trim_end().len();
        return if from < to {
            vec![(from, to)]
        } else {
            Vec::new()
        };
    }
    Vec::new()
}

/// The texts on the links of a flowchart's line: `-->|text|` and `-- text -->`.
fn on_links(line: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    if is_aside(line) {
        return found;
    }
    let mut depth = 0_usize;
    let mut at = 0;
    while let Some(glyph) = line[at..].chars().next() {
        let next = at + glyph.len_utf8();
        match glyph {
            '"' => {
                at = line[next..]
                    .find('"')
                    .map_or(line.len(), |end| next + end + 1)
            }
            '[' | '(' | '{' => {
                depth += 1;
                at = next;
            }
            ']' | ')' | '}' => {
                depth = depth.saturating_sub(1);
                at = next;
            }
            '|' if depth == 0 => {
                let Some(end) = end_of(line, next, "|") else {
                    return found;
                };
                found.push((next, end));
                at = end + 1;
            }
            '-' | '=' if depth == 0 => {
                let run = line[at..]
                    .find(|glyph| !matches!(glyph, '-' | '=' | '.'))
                    .map_or(line.len(), |run| at + run);
                let closes = match &line[at..run] {
                    "--" => "--",
                    "==" => "==",
                    "-." => ".-",
                    _ => "",
                };
                let opens = !closes.is_empty() && line[run..].starts_with([' ', '"']);
                at = run;
                if let Some(end) = end_of(line, run, closes).filter(|_| opens) {
                    let text = &line[run..end];
                    let from = run + text.len() - text.trim_start().len();
                    found.push((from, from + text.trim().len()));
                    // The rest of the link, which opens no other.
                    let rest = |glyph: char| !matches!(glyph, '-' | '=' | '.' | '>');
                    at = line[end..].find(rest).map_or(line.len(), |rest| end + rest);
                }
            }
            _ => at = next,
        }
    }
    found
}

/// Where `close` is after `from`, outside of quotes.
fn end_of(line: &str, from: usize, close: &str) -> Option<usize> {
    let mut quoted = false;
    line[from..].char_indices().find_map(|(at, glyph)| {
        quoted ^= glyph == '"';
        (!quoted && line[from + at..].starts_with(close)).then_some(from + at)
    })
}
