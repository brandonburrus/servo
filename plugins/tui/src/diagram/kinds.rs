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

/// The tone of the `index`th of several things that are told apart by it.
fn series(index: usize) -> Part {
    Part::Series(u8::try_from(index % 6).unwrap_or(0))
}

#[cfg(test)]
mod tests;
