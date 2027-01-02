//! What the mouse is over, when a click there would do something.
//!
//! The terminal reports each cell the mouse goes to. That only notes where it is: what is
//! under it is looked up on the next tick, which asks for a frame when that is another
//! thing than before. So following the mouse costs no draws, and what moves under a mouse
//! that stands still is found too.

use crossterm::event::{MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Color;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::protocol::WidgetPress;

use super::modal::Shown;
use super::{App, Front};
use crate::clicks::Press;
use crate::palette_style::PaletteStyle;
use crate::view::{Hit, Hits};

/// What a click would take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Under {
    /// A place outside the conversation.
    Place(Rect),
    /// Something in the conversation, by what it is, since its rows may move.
    Hit(Hit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hover {
    pub(crate) under: Under,
    /// What a click does, when nothing there says so.
    pub(crate) does: Option<&'static str>,
}

impl Hover {
    fn place(area: Rect, does: Option<&'static str>) -> Self {
        Self {
            under: Under::Place(area),
            does,
        }
    }

    /// Light it up in the band that a message has. What has a ground of its own keeps it.
    pub(crate) fn paint(self, frame: &mut Frame<'_>, hits: &Hits, palette: &Palette) {
        let areas = match self.under {
            Under::Place(area) => vec![area],
            Under::Hit(hit) => hits.areas(hit),
        };
        let page = palette.page_style().bg.unwrap_or(Color::Reset);
        let band = palette.style(Role::Band);
        let buffer = frame.buffer_mut();
        for area in areas {
            for at in area.intersection(buffer.area).positions() {
                let cell = &mut buffer[at];
                if cell.bg == page || cell.bg == Color::Reset {
                    cell.set_style(band);
                }
            }
        }
    }
}

impl App {
    /// Take in where the mouse went.
    pub(super) fn points(&mut self, event: &MouseEvent) {
        if matches!(event.kind, MouseEventKind::Moved) {
            self.pointer = Some((event.column, event.row));
        }
    }

    /// Look at what is under the mouse now. Says whether that is another thing than before.
    pub(crate) fn hovers(&mut self) -> bool {
        let hover = self.pointer.and_then(|(x, y)| self.hover_at(x, y));
        std::mem::replace(&mut self.hover, hover) != hover
    }

    /// Whether a page lies over the conversation.
    pub(crate) fn covers_the_conversation(&self) -> bool {
        match self.front() {
            Front::Diff | Front::Cost | Front::Usage | Front::Agents | Front::Sessions => true,
            Front::Modal if self.handing_off().is_some_and(|it| !it.lists()) => false,
            Front::Modal => !matches!(self.shown(), Some(Shown::List { .. } | Shown::Ask { .. })),
            _ => false,
        }
    }

    pub(super) fn hover_at(&self, x: u16, y: u16) -> Option<Hover> {
        if self.modal_seen() == Some(false) {
            return None;
        }
        let front = self.front();
        let covered = self.covers_the_conversation();
        if let Some((area, press)) = self.clicks.spot(x, y) {
            return match press {
                Press::Key(_) => Some(Hover::place(area, None)),
                _ if covered => None,
                Press::Row(_) if matches!(front, Front::Modal | Front::Prompt) => {
                    Some(Hover::place(area, Some("Choose")))
                }
                Press::Choice(_) => Some(Hover::place(area, Some("Select"))),
                Press::Step(_) => Some(Hover::place(area, Some("Go there"))),
                Press::Waiting(_) if front == Front::Prompt => {
                    Some(Hover::place(area, Some("Edit")))
                }
                Press::Widget(_, does) if front == Front::Prompt => {
                    let does = match does {
                        WidgetPress::Fill { .. } => "Fill in",
                        _ => "Press",
                    };
                    Some(Hover::place(area, Some(does)))
                }
                Press::Row(_)
                | Press::Widget(..)
                | Press::Waiting(_)
                | Press::Beside
                | Press::Text(..)
                | Press::Over => None,
            };
        }
        let hit = self.hits.at(x, y).filter(|_| !covered)?;
        let does = match hit {
            Hit::Item(item) if self.opens(item) => match self.is_open(item) {
                true => "Close",
                false => "Open",
            },
            Hit::Item(_) | Hit::Words(_) => return None,
            Hit::Code { block, tag } if self.picture_at(block, tag).is_some() => "Open",
            Hit::Code { .. } => "Copy",
            Hit::Message(_) => "Go there",
            Hit::Newest => "Follow",
        };
        Some(Hover {
            under: Under::Hit(hit),
            does: Some(does),
        })
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyModifiers, MouseButton};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Modifier;
    use servo_agent_plugin_sdk::{TranscriptVerbosity, TurnReason};

    use super::*;
    use crate::app::Action;
    use crate::app::log::{Log, opened};

    const CODE: &str = "fn cents(total: f64) -> i64 {\n    total as i64\n}\n";

    fn reader() -> App {
        let mut log = Log::default();
        log.turn("round it")
            .reply(None, "", &["a"])
            .call("a", 0)
            .reply(
                None,
                &format!("Like this:\n\n```rust\n{CODE}```\n\nDone."),
                &[],
            )
            .turn_ends("round it", TurnReason::Completed);
        let mut app = opened(log.from(1), TranscriptVerbosity::Condensed);
        drawn(&mut app);
        app
    }

    fn drawn(app: &mut App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        let mut settled = crate::view::Settled::default();
        terminal
            .draw(|frame| settled = crate::view::draw(frame, &crate::view::View::from(&*app)))
            .unwrap();
        app.settle(settled);
        terminal.backend().buffer().clone()
    }

    fn row(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    /// The first cell of `words`.
    fn place(buffer: &Buffer, words: &str) -> (u16, u16) {
        (0..buffer.area.height)
            .find_map(|y| {
                let row = row(buffer, y);
                let at = row.find(words)?;
                Some((row[..at].chars().count() as u16, y))
            })
            .unwrap_or_else(|| panic!("{words} is not there"))
    }

    fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> Option<Action> {
        app.mouse(&MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn a_move_asks_for_a_frame_only_when_it_is_over_another_thing() {
        let mut app = reader();
        let (x, y) = place(&drawn(&mut app), "Done.");
        for at in [(x, y), (x + 1, y)] {
            assert!(mouse(&mut app, MouseEventKind::Moved, at).is_none());
            assert!(!app.hovers(), "nothing there takes a click");
        }
        let work = place(&drawn(&mut app), "Doing a");
        assert!(mouse(&mut app, MouseEventKind::Moved, work).is_none());
        assert!(app.hovers());
        mouse(&mut app, MouseEventKind::Moved, (work.0 + 1, work.1));
        assert!(!app.hovers(), "it is over the same thing");
        app.looks_away();
        assert!(app.hovers(), "it is in another window");
        assert_eq!(app.hover, None);
    }

    #[test]
    fn what_a_click_opens_lights_up_and_says_so() {
        let mut app = reader();
        let before = drawn(&mut app);
        let (x, y) = place(&before, "Doing a");
        assert!(!row(&before, 29).contains("Click"));
        mouse(&mut app, MouseEventKind::Moved, (x, y));
        app.hovers();
        let after = drawn(&mut app);
        assert_ne!(after[(x, y)].bg, before[(x, y)].bg);
        let (hint, _) = place(&after, "Click Open");
        assert!(hint > 20, "it is with the keys at the right");
        let action = mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (x, y));
        assert!(matches!(action, Some(Action::None)));
        drawn(&mut app);
        assert!(app.hovers(), "the click does another thing now");
        place(&drawn(&mut app), "Click Close");
    }

    #[test]
    fn only_the_thought_of_a_reply_lights_up() {
        let mut log = Log::default();
        log.turn("round it")
            .reply(Some(3_000), "It is rounded.\n\nDone.", &[])
            .turn_ends("round it", TurnReason::Completed);
        let mut app = opened(log.from(1), TranscriptVerbosity::Full);
        let before = drawn(&mut app);
        let words = place(&before, "Done.");
        mouse(&mut app, MouseEventKind::Moved, words);
        assert!(!app.hovers());
        let thought = place(&before, "Thought for");
        mouse(&mut app, MouseEventKind::Moved, thought);
        assert!(app.hovers());
        let after = drawn(&mut app);
        assert_ne!(after[thought].bg, before[thought].bg);
        assert_eq!(after[words].bg, before[words].bg);
        let gap = (thought.0, thought.1 + 1);
        assert_eq!(after[gap].bg, before[gap].bg);
    }

    #[test]
    fn a_click_on_the_language_copies_the_snippet() {
        let mut app = reader();
        let buffer = drawn(&mut app);
        let at = place(&buffer, " rust ");
        let label = &buffer[(at.0 + 1, at.1)];
        assert!(
            !label.modifier.contains(Modifier::RAPID_BLINK),
            "the mark is not drawn"
        );
        assert_eq!(label.underline_color, Color::Reset);
        mouse(&mut app, MouseEventKind::Moved, at);
        app.hovers();
        place(&drawn(&mut app), "Click Copy");
        match mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at) {
            Some(Action::Copy(copying)) => assert_eq!(copying.text, CODE),
            other => panic!("it copies: {other:?}"),
        }
    }

    #[test]
    fn a_key_that_is_taught_lights_up_without_a_second_hint() {
        let mut app = reader();
        let at = place(&drawn(&mut app), "Browse");
        mouse(&mut app, MouseEventKind::Moved, at);
        assert!(app.hovers());
        let after = drawn(&mut app);
        assert!(!row(&after, at.1).contains("Click"));
        assert_ne!(after[at].bg, after[(at.0, at.1 - 1)].bg);
    }
}
