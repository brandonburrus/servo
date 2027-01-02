//! What the owner's widgets show: a line in one of five places, and a few words beside the
//! model.
//!
//! A widget is a program that may have read something hostile, so a line always says at its
//! right end whose it is, and while Servo asks something it has neither colors nor buttons.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::protocol::{
    ShownWidget, WidgetPiece, WidgetPlace, WidgetPress, WidgetRow,
};

use crate::clicks::Press;
use crate::list::cells;
use crate::menu::Candidate;
use crate::palette_style::PaletteStyle;
use crate::view::clip;

/// The cells between a line and the name of its widget.
const GAP: usize = 2;

/// How the rows of widgets are drawn now.
#[derive(Clone, Copy)]
pub(crate) struct Look<'a> {
    pub(crate) palette: &'a Palette,
    /// The mark that turns.
    pub(crate) turning: &'static str,
    /// Servo asks something, and nothing else is to be looked at.
    pub(crate) quiet: bool,
    /// The slash commands there are, which are drawn as such.
    pub(crate) commands: &'a [Candidate],
}

/// A part of a row, and the button that it is.
pub(crate) type Part = (Span<'static>, Option<WidgetPress>);

/// `row` in the colors of `look`.
pub(crate) fn parts(row: &WidgetRow, look: Look<'_>) -> Vec<Part> {
    let mut parts = Vec::new();
    for piece in row {
        let role = match piece {
            WidgetPiece::Text { color, .. } | WidgetPiece::Bar { color, .. } => {
                color.map_or(Role::Prose, |color| color.role())
            }
            WidgetPiece::Spinner { color } => color.map_or(Role::Dim, |color| color.role()),
            _ => Role::Steer,
        };
        let role = if look.quiet { Role::Dim } else { role };
        let style = look.palette.style(role);
        match piece {
            WidgetPiece::Text { text, .. } => {
                let mut at = 0;
                for word in commands(text, look.commands).filter(|_| !look.quiet) {
                    let command = look.palette.style(Role::Accent);
                    parts.push((Span::styled(text[at..word.start].to_owned(), style), None));
                    parts.push((Span::styled(text[word.clone()].to_owned(), command), None));
                    at = word.end;
                }
                parts.push((Span::styled(text[at..].to_owned(), style), None));
            }
            WidgetPiece::Bar {
                permille, width, ..
            } => {
                let full = usize::from(*width) * usize::from(*permille).min(1000) / 1000;
                let rest = usize::from(*width) - full;
                let faint = look.palette.style(Role::Faint);
                parts.push((Span::styled("█".repeat(full), style), None));
                parts.push((Span::styled("░".repeat(rest), faint), None));
            }
            WidgetPiece::Spinner { .. } => {
                parts.push((Span::styled(look.turning, style), None));
            }
            WidgetPiece::Button { label, does } => {
                let style = match look.quiet {
                    true => style,
                    false => style.add_modifier(Modifier::UNDERLINED),
                };
                let does = (!look.quiet).then(|| does.clone());
                parts.push((Span::styled(label.clone(), style), does));
            }
            _ => {}
        }
    }
    parts.retain(|(span, _)| !span.content.is_empty());
    parts
}

/// Where the slash commands are that `text` names.
fn commands<'a>(
    text: &'a str,
    known: &'a [Candidate],
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/');
    text.match_indices('/').filter_map(move |(at, _)| {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| part(c) || matches!(c, '~' | '.')) {
            return None;
        }
        let name = text[at + 1..]
            .split(|c| !part(c))
            .next()
            .unwrap_or_default();
        let is_one = known.iter().any(|command| command.name == name);
        is_one.then(|| at..at + 1 + name.len())
    })
}

/// The first parts that fit in `room` cells, the last of them cut.
fn fitting(parts: Vec<Part>, room: usize) -> Vec<Part> {
    let mut left = room;
    let mut kept = Vec::new();
    for (mut span, does) in parts {
        let width = span.width();
        if width > left {
            if left > 0 {
                span.content = clip(span.content.as_ref(), left).into();
                kept.push((span, does));
            }
            break;
        }
        left -= width;
        kept.push((span, does));
    }
    kept
}

/// `row` in `room` cells, as a line of `widget` has it when it is one.
pub(crate) fn told(
    row: &WidgetRow,
    widget: Option<&str>,
    look: Look<'_>,
    room: usize,
) -> Vec<Span<'static>> {
    let parts = parts(row, look);
    let Some(widget) = widget else {
        let fit = fitting(parts, room);
        return fit.into_iter().map(|(span, _)| span).collect();
    };
    let mut spans = Vec::new();
    line(parts, widget, look.palette, room, |span, _, _| {
        spans.push(span)
    });
    let band = look.palette.style(Role::Band);
    for span in &mut spans {
        span.style = band.patch(span.style);
    }
    spans
}

/// What `row` says, without its colors.
pub(crate) fn plain(row: &WidgetRow) -> String {
    let texts = row.iter().map(|piece| match piece {
        WidgetPiece::Text { text, .. } => text.as_str(),
        WidgetPiece::Button { label, .. } => label,
        _ => " ",
    });
    texts.collect()
}

/// Say each part of a row of `width` cells, with where it starts and the button that it is,
/// `name` at its right end.
fn line(
    parts: Vec<Part>,
    name: &str,
    palette: &Palette,
    width: usize,
    mut say: impl FnMut(Span<'static>, usize, Option<WidgetPress>),
) {
    let inside = width.saturating_sub(2);
    // Whose it is stays, also when there is hardly room for more.
    let name = clip(name, inside);
    let gap = if name.is_empty() { 0 } else { GAP };
    let mut x = 1;
    say(Span::raw(" "), 0, None);
    for (span, does) in fitting(parts, inside.saturating_sub(cells(&name) + gap)) {
        let wide = span.width();
        say(span, x, does);
        x += wide;
    }
    let pad = (inside + 1).saturating_sub(x + cells(&name));
    say(Span::raw(" ".repeat(pad)), x, None);
    say(Span::styled(name, palette.style(Role::Dim)), x + pad, None);
    say(Span::raw(" "), width.saturating_sub(1), None);
}

/// The lines that are drawn, by where they stand, when all of them have `room` rows.
pub(crate) struct Lines<'a>(Vec<&'a ShownWidget>);

impl<'a> Lines<'a> {
    /// Those that were turned on last go first when there is too little room.
    pub(crate) fn within(widgets: &'a [ShownWidget], room: usize) -> Self {
        let mut left = room;
        let lines = widgets.iter().filter(|widget| !widget.line.is_empty());
        let fit = lines.take_while(|widget| {
            let fits = widget.line.len() <= left;
            left = left.saturating_sub(widget.line.len());
            fits
        });
        Self(fit.collect())
    }

    fn at(&self, place: WidgetPlace) -> impl Iterator<Item = &'a ShownWidget> {
        // A place of a later version is where most lines are.
        let known = |place| WidgetPlace::ALL.contains(&place);
        let or_usual = move |of| {
            if known(of) {
                of
            } else {
                WidgetPlace::AboveField
            }
        };
        let all = self.0.iter().copied();
        all.filter(move |widget| or_usual(widget.place) == place)
    }

    /// How many rows stand at `place`.
    pub(crate) fn rows(&self, place: WidgetPlace) -> u16 {
        self.at(place).map(|widget| widget.line.len() as u16).sum()
    }

    /// Draw those of `place` in `area`, and tell `press` what is a button.
    pub(crate) fn draw(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        place: WidgetPlace,
        look: Look<'_>,
        press: impl Fn(Rect, Press),
    ) {
        let band = look.palette.style(Role::Band);
        let rows = self.at(place).flat_map(|widget| {
            let rows = widget.line.iter().enumerate();
            rows.map(move |(at, row)| (widget, at, row))
        });
        for (y, (widget, at, row)) in (area.y..area.bottom()).zip(rows) {
            let row_area = Rect {
                y,
                height: 1,
                ..area
            };
            // The first row says whose all of them are.
            let name = if at == 0 { &widget.name } else { "" };
            let mut spans = Vec::new();
            let width = usize::from(area.width);
            line(
                parts(row, look),
                name,
                look.palette,
                width,
                |span, x, does| {
                    if let Some(does) = does {
                        let button = Rect {
                            x: area.x + x as u16,
                            width: span.width() as u16,
                            ..row_area
                        };
                        press(button, Press::Widget(widget.name.clone(), does));
                    }
                    spans.push(span);
                },
            );
            frame.render_widget(Paragraph::new(Line::from(spans)).style(band), row_area);
        }
    }
}

#[cfg(test)]
mod tests;
