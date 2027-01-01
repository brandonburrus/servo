//! The parts that a screen with a list and the details of its row beside it is drawn from,
//! as `/diff` and `/cost` are.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::Clear;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{Result, SpendingReport};

use crate::app::plain;
pub(crate) use crate::changed::draw::{Drawn, Spans, bold, wrapped};
use crate::clicks::Zone;
use crate::list::{self, cells, fit};
use crate::palette_style::PaletteStyle;
use crate::picker;

/// The narrowest and shortest the screen is drawn.
pub(crate) const MIN_WIDTH: u16 = 24;
pub(crate) const MIN_HEIGHT: u16 = 8;

/// The width from which the details are beside the list.
pub(crate) const BESIDE: usize = 110;

/// The cells of the list with details beside it, at the most.
pub(crate) const LIST: usize = 46;

/// The height from which there is room for rows that only set things apart.
pub(crate) const ROOMY: u16 = 18;

pub(crate) const DOT: &str = " \u{b7} ";

/// What the screen shows of the session behind it.
pub(crate) struct Around<'a> {
    /// Whether a turn is running.
    pub(crate) running: bool,
    /// What waits for an answer.
    pub(crate) asks: Option<&'a str>,
}

/// Clear `area` for a screen of this kind, or say that it is too small for one.
pub(crate) fn cleared(frame: &mut Frame<'_>, area: Rect, palette: &Palette) -> bool {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return false;
    }
    frame.render_widget(Clear, area);
    // Clearing puts back the terminal's own background, which would leave a hole
    // in a page the theme paints.
    frame.buffer_mut().set_style(area, palette.page_style());
    true
}

/// The place in `places` that the cursor is on: `at`, and `first` when that is gone.
pub(crate) fn picked_of<T: Clone + PartialEq>(places: &[T], at: &T, first: T) -> T {
    match places.contains(at) {
        true => at.clone(),
        false => first,
    }
}

/// Whether a notch of the wheel moves a list whose cursor is on `picked`: it stops at
/// the ends.
pub(crate) fn wheels<T: PartialEq>(places: &[T], picked: &T, down: bool) -> bool {
    let end = match down {
        true => places.last(),
        false => places.first(),
    };
    end.is_some_and(|end| end != picked)
}

/// Keep what a question about spending answered. Says whether that is something new.
pub(crate) fn spent(
    kept: &mut Option<std::result::Result<Option<SpendingReport>, String>>,
    answer: Result<Option<SpendingReport>>,
) -> bool {
    let answer = match answer {
        Ok(report) => Ok(report),
        // What is shown was right when it was asked for, and the next answer may be.
        Err(_) if matches!(kept, Some(Ok(Some(_)))) => return false,
        Err(error) => Err(plain(&error.to_string())),
    };
    let answer = Some(answer);
    let new = *kept != answer;
    *kept = answer;
    new
}

pub(crate) fn left_edge(picked: bool, palette: &Palette) -> Span<'static> {
    let role = match picked {
        true => Role::Prose,
        false => Role::Dim,
    };
    Span::styled("│", palette.style(role))
}

/// `one` for one of them, and `many` for any other number, with the number in front.
pub(crate) fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {many}"),
    }
}

/// `left` against the edge and `right` against the other end of `width` cells.
pub(crate) fn sides(mut left: Spans, right: Spans, width: usize) -> Spans {
    let used: usize = left.iter().chain(&right).map(Span::width).sum();
    left.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    left.extend(right);
    left
}

pub(crate) fn row_of(
    mark: Span<'static>,
    name: &str,
    right: Spans,
    on: bool,
    width: usize,
    palette: &Palette,
) -> Drawn {
    let held: usize = right.iter().map(Span::width).sum();
    let name = list::mid(name, width.saturating_sub(held + 3));
    let left = vec![
        mark,
        Span::raw(" "),
        Span::styled(name, palette.style(Role::Prose)),
    ];
    Drawn {
        spans: sides(left, right, width),
        fill: match on {
            true => palette.style(Role::Selected),
            false => Style::new(),
        },
        picked: on,
        zones: Vec::new(),
    }
}

/// Where the person is, the last part being the row under the cursor. A click on another part
/// goes back there.
pub(crate) fn trail(parts: Vec<String>, palette: &Palette) -> Drawn {
    let last = parts.len() - 1;
    let mut row = Drawn::blank();
    let mut at = 0;
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            row.spans
                .push(Span::styled(" › ", palette.style(Role::Faint)));
            at += 3;
        }
        let style = match index == last {
            true => bold(palette.style(Role::Prose)),
            false => palette.style(Role::Dim),
        };
        let end = at + cells(&part);
        if index < last {
            row.zones.push((at..end, Zone::Path(index)));
        }
        at = end;
        row.spans.push(Span::styled(part, style));
    }
    row
}

/// The views by their names, with the one that is shown marked.
pub(crate) fn tabs<'a>(
    names: impl IntoIterator<Item = (&'a str, bool)>,
    palette: &Palette,
) -> Drawn {
    let mut row = Drawn::blank();
    let mut at = 0;
    for (index, (name, shown)) in names.into_iter().enumerate() {
        if index > 0 {
            row.spans.push(Span::raw("  "));
            at += 2;
        }
        let style = match shown {
            true => bold(palette.style(Role::Prose)).add_modifier(Modifier::UNDERLINED),
            false => palette.style(Role::Dim),
        };
        let end = at + cells(name);
        row.zones.push((at..end, Zone::Tab(index)));
        at = end;
        row.spans.push(Span::styled(name.to_owned(), style));
    }
    row
}

/// A row over the list that says `text`, and `then` what to do about it.
pub(crate) fn news(text: &str, role: Role, then: &str, room: usize, palette: &Palette) -> Drawn {
    let then = format!("  {then}");
    let text = fit(text, room.saturating_sub(cells(&then)));
    Drawn::plain(vec![
        Span::styled(text, palette.style(role)),
        Span::styled(then, palette.style(Role::Dim)),
    ])
}

/// The row that says a question waits behind the screen, which holds every key.
pub(crate) fn asked(asks: &str, room: usize, palette: &Palette) -> Drawn {
    let said = format!("? Servo asks: {asks}");
    news(
        &said,
        Role::Warn,
        "Close this screen to answer",
        room,
        palette,
    )
}

/// `said` over as many rows as it takes.
pub(crate) fn text(said: &str, role: Role, width: usize, palette: &Palette) -> Vec<Drawn> {
    wrapped(said, width)
        .into_iter()
        .map(|row| Drawn::plain(vec![Span::styled(row, palette.style(role))]))
        .collect()
}

/// `rows` from about `first` on, `room` of them, where that begins, and which those are
/// when they are not all.
pub(crate) fn window(
    rows: Vec<Drawn>,
    first: usize,
    room: usize,
) -> (Vec<Drawn>, usize, Option<String>) {
    let total = rows.len();
    let first = first.min(total.saturating_sub(room));
    let mut shown: Vec<Drawn> = rows.into_iter().skip(first).take(room).collect();
    let range = picker::range(first, first + shown.len().max(1) - 1, total);
    shown.resize_with(room, Drawn::blank);
    (shown, first, range)
}
