//! The kinds of diagram that `vt-mermaid` does not draw.
//!
//! Each reads its source strictly: a line it does not know makes it `None`, and the
//! source is shown, because a drawing that leaves something out says so nowhere.

use super::read::Source;
use super::{Part, Piece};

mod c4;
mod journey;
mod kanban;
mod mindmap;
mod packet;
mod pie;
mod quadrant;
mod radar;
mod requirement;
mod sankey;
mod treemap;
mod xychart;

type Rows = Option<Vec<Vec<Piece>>>;

/// The drawing of `source` when its kind is one of these: `Some(None)` when it is and
/// cannot be drawn in `width` columns.
pub(super) fn draw(source: &str, width: usize) -> Option<Rows> {
    let source = Source::read(source)?;
    let draw = match source.kind.as_str() {
        "pie" => pie::draw,
        "mindmap" => mindmap::draw,
        "journey" => journey::draw,
        "requirementDiagram" => requirement::draw,
        "quadrantChart" => quadrant::draw,
        "sankey" | "sankey-beta" => sankey::draw,
        "xychart" | "xychart-beta" => xychart::draw,
        "packet" | "packet-beta" => packet::draw,
        "kanban" => kanban::draw,
        "radar" | "radar-beta" => radar::draw,
        "treemap" | "treemap-beta" => treemap::draw,
        "C4Context" | "C4Container" | "C4Component" | "C4Dynamic" | "C4Deployment" => c4::draw,
        _ => return None,
    };
    Some(draw(source, width))
}

/// The most steps that a bar is darker than the first one of its series.
pub(crate) const SHADES: u8 = 4;

/// The tone of the `row`th of the bars of a series that stand right under each other.
/// They get darker row by row and then lighter again, so no two neighbours are alike.
fn shaded(index: usize, row: usize) -> Part {
    let most = usize::from(SHADES);
    let turn = row % (2 * most);
    let step = u8::try_from(turn.min(2 * most - turn)).unwrap_or(0);
    match series(index) {
        Part::Series(index) => Part::Shaded(index, step),
        part => part,
    }
}

/// The tone of the `index`th of several things that are told apart by it.
fn series(index: usize) -> Part {
    Part::Series(u8::try_from(index % 6).unwrap_or(0))
}

#[cfg(test)]
mod tests;
