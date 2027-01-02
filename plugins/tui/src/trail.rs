//! The path on the top edge of a page: what it is, and what the person went into from there.
//!
//! It is the only place that names them. The row under the cursor is no part of it, since the
//! list shows that one and the details are headed by it. Once a row is opened and the list is
//! gone, it is.

use std::ops::Range;

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use servo_agent_plugin_sdk::palette::{Palette, Role};

use crate::list::{cells, fit, naming, seam};
use crate::palette_style::PaletteStyle;

/// What stands between two parts.
const APART: &str = " › ";

/// The cells of an edge that the path never has: the corners, a space on each side of what it
/// says, and a cell of the line.
pub(crate) const EDGES: usize = 5;

/// The least that a part is cut down to for the sake of the others.
const SHORT: usize = 12;

/// A part of the path.
#[derive(Clone, Debug)]
pub(crate) struct Part {
    pub(crate) text: String,
    /// The tone that it has wherever it is named.
    pub(crate) tone: Option<Role>,
    /// Whether it gives way first when there is no room for them all.
    pub(crate) gives: bool,
    /// The workflow that it begins with the name of, which has its own color.
    pub(crate) workflow: Option<String>,
}

impl Part {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: None,
            gives: false,
            workflow: None,
        }
    }

    /// One that can be long, and is in full elsewhere.
    pub(crate) fn long(text: impl Into<String>) -> Self {
        Self {
            gives: true,
            ..Self::new(text)
        }
    }
}

/// A path as it is drawn.
pub(crate) struct Trail {
    pub(crate) spans: Vec<Span<'static>>,
    /// The cells that each part has, as far as there was room, and whether it is there in full.
    parts: Vec<(Range<usize>, bool)>,
    /// How many parts there are, those with no room included.
    count: usize,
}

impl Trail {
    /// Whether the part `at` is there in full, so that nothing below has to say it again.
    pub(crate) fn says(&self, at: usize) -> bool {
        self.parts.get(at).is_some_and(|(_, whole)| *whole)
    }

    /// Whether the last part is there in full.
    pub(crate) fn says_last(&self) -> bool {
        self.parts.len() == self.count && self.says(self.count - 1)
    }

    /// Where each part is on an edge that begins at the left of `area`.
    pub(crate) fn places(&self, area: Rect) -> impl Iterator<Item = Rect> + '_ {
        self.parts.iter().map(move |(cells, _)| {
            let place = Rect {
                x: area.x + 2 + cells.start as u16,
                width: cells.len() as u16,
                height: 1,
                ..area
            };
            place.intersection(area)
        })
    }
}

/// `parts` in at most `room` cells.
pub(crate) fn trail(mut parts: Vec<Part>, room: usize, palette: &Palette) -> Trail {
    let between = cells(APART) * parts.len().saturating_sub(1);
    let mut was = Vec::with_capacity(parts.len());
    for at in 0..parts.len() {
        let taken: usize = parts.iter().map(|part| cells(&part.text)).sum();
        let over = (taken + between).saturating_sub(room);
        let part = &mut parts[at];
        was.push(cells(&part.text));
        if over > 0 && part.gives {
            let kept = cells(&part.text).saturating_sub(over).max(SHORT);
            part.text = fit(&part.text, kept);
        }
    }
    let count = parts.len();
    let mut trail = Trail {
        spans: Vec::new(),
        parts: Vec::with_capacity(count),
        count,
    };
    let mut used = 0;
    for (at, part) in parts.into_iter().enumerate() {
        if at > 0 {
            if used + cells(APART) >= room {
                break;
            }
            trail
                .spans
                .push(Span::styled(APART, palette.style(Role::Faint)));
            used += cells(APART);
        }
        let text = fit(&part.text, room.saturating_sub(used));
        let plain = match at + 1 == count {
            true => Role::Prose,
            false => Role::Dim,
        };
        let style = palette.style(part.tone.unwrap_or(plain));
        let wide = cells(&text);
        trail.parts.push((used..used + wide, wide == was[at]));
        used += wide;
        let workflow = part.workflow.as_deref();
        trail.spans.extend(naming(&text, workflow, style, palette));
    }
    trail
}

/// The top edge of a page: `trail`, `facts` about where that leads, and `behind` at the other
/// end. With no room for them, `behind` goes first and then the facts.
pub(crate) fn top(
    width: usize,
    trail: &Trail,
    facts: Vec<Span<'static>>,
    behind: Vec<Span<'static>>,
    palette: &Palette,
) -> Line<'static> {
    let wide = |spans: &[Span<'_>]| spans.iter().map(Span::width).sum::<usize>();
    let mut ahead = vec![Span::raw(" ")];
    ahead.extend(trail.spans.iter().cloned());
    if wide(&ahead) + wide(&facts) + 3 <= width {
        ahead.extend(facts);
    }
    ahead.push(Span::raw(" "));
    let behind = match wide(&ahead) + wide(&behind) + 4 <= width {
        true => behind,
        false => Vec::new(),
    };
    seam('╭', '╮', ahead, behind, width, palette)
}

#[cfg(test)]
mod tests;
