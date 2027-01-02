//! Selecting text with the mouse, which copies it when the button is let go.
//!
//! The terminal hands the mouse to Servo, so its own selection needs a key held. A press is
//! only a click once it is let go where it went down: until then it may begin a selection.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};

use crate::app::{Action, App, Copying, Front};
use crate::clicks::Press;
use crate::view::Hit;
use crate::view::selected::{Place, Selected};

/// What is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// From one place in the conversation to another, in either order.
    Rows { from: Place, to: Place },
    /// From one cell of the screen to another.
    Cells { from: (u16, u16), to: (u16, u16) },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    /// The button is down, and the mouse is there.
    Held((u16, u16)),
    /// It was let go, and the next draw reads the words.
    LetGo,
    /// The words were read and go to the clipboard next.
    Read(String),
    Copied(String),
}

/// What the mouse selects, or selected last.
#[derive(Debug)]
pub(crate) struct Selection {
    pub(crate) chosen: Chosen,
    stage: Stage,
    /// What was in front as it began.
    front: Front,
    /// The row that the view was on while it followed the conversation.
    followed: Option<usize>,
}

impl Selection {
    /// Where the mouse is while the button is down.
    pub(crate) fn pointer(&self) -> Option<(u16, u16)> {
        match self.stage {
            Stage::Held(at) => Some(at),
            _ => None,
        }
    }

    pub(crate) fn is_let_go(&self) -> bool {
        self.stage == Stage::LetGo
    }

    /// Whether the conversation stands still under it.
    pub(crate) fn holds(&self) -> bool {
        matches!(self.stage, Stage::Held(_) | Stage::LetGo)
            && matches!(self.chosen, Chosen::Rows { .. })
    }
}

/// The button went down, and nothing came of it yet.
#[derive(Clone, Debug)]
pub(crate) struct Pressed {
    event: MouseEvent,
    front: Front,
    /// What a click there takes.
    press: Option<Press>,
    hit: Option<Hit>,
    place: Option<Place>,
}

impl App {
    /// Take what the mouse did: a selection, a click, or a turn of the wheel. `None` when it
    /// changed nothing.
    pub(crate) fn mouse_selects(&mut self, event: &MouseEvent) -> Option<Action> {
        let at = (event.column, event.row);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) if event.modifiers.is_empty() => {
                // What has not been drawn yet is not what was pressed.
                self.pressed = (self.modal_seen() != Some(false)).then(|| Pressed {
                    event: *event,
                    front: self.front(),
                    press: self.clicks.at(at.0, at.1).map(|(press, _)| press),
                    hit: self.hits.at(at.0, at.1),
                    place: self.place_at(at),
                });
                self.unselects().then_some(Action::None)
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(selection) = &mut self.selection
                    && let Stage::Held(pointer) = &mut selection.stage
                {
                    *pointer = at;
                    if let Chosen::Cells { to, .. } = &mut selection.chosen {
                        *to = at;
                    }
                    return Some(Action::None);
                }
                self.begins_selecting(at).then_some(Action::None)
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let pressed = self.pressed.take();
                if let Some(selection) = &mut self.selection
                    && let Stage::Held(_) = selection.stage
                {
                    // The draw before this one may not have had the last cell.
                    if let Chosen::Rows { to, .. } = &mut selection.chosen
                        && let Some(place) = self.hits.place(at.0, at.1)
                    {
                        *to = place;
                    }
                    selection.stage = Stage::LetGo;
                    return Some(Action::None);
                }
                let click = self.click_of(pressed?)?;
                self.mouse(&click)
            }
            _ => {
                let done = self.mouse(event);
                // The cells of a page that scrolls are other words now.
                let moves = done.is_some() && !matches!(event.kind, MouseEventKind::Moved);
                let on_cells = |selection: &super::selecting::Selection| {
                    matches!(selection.chosen, Chosen::Cells { .. })
                };
                if moves && self.selection.as_ref().is_some_and(on_cells) {
                    self.unselects();
                }
                done
            }
        }
    }

    /// The place in the conversation at a cell, when nothing lies over it.
    fn place_at(&self, (x, y): (u16, u16)) -> Option<Place> {
        let area = self.hits.area();
        let inside = area.contains((x, y).into());
        let free = inside && !self.covers_the_conversation() && self.clicks.at(x, y).is_none();
        free.then(|| self.hits.place(x, y)).flatten()
    }

    /// Begin a selection where the button went down, once the mouse is far enough from there.
    fn begins_selecting(&mut self, at: (u16, u16)) -> bool {
        let Some(pressed) = &self.pressed else {
            return false;
        };
        let from = (pressed.event.column, pressed.event.row);
        // A hand that shakes still clicks.
        let takes_a_click = pressed.press.is_some() || matches!(pressed.hit, Some(Hit::Item(_)));
        let least = if takes_a_click { 2 } else { 1 };
        if at.0.abs_diff(from.0) < least && at.1 == from.1 {
            return false;
        }
        let front = pressed.front;
        if front != self.front() {
            self.pressed = None;
            return false;
        }
        let chosen = match pressed.place {
            Some(from) => Chosen::Rows { from, to: from },
            None => Chosen::Cells { from, to: at },
        };
        let mut followed = None;
        if matches!(chosen, Chosen::Rows { .. }) && self.follow && !self.past_end {
            followed = Some(self.scroll);
            self.follow = false;
        }
        self.selection = Some(Selection {
            chosen,
            stage: Stage::Held(at),
            front,
            followed,
        });
        self.pointer = None;
        self.hover = None;
        true
    }

    /// The click that a press came to, where what was pressed is now. What arrived since may
    /// have moved it, or taken it away.
    fn click_of(&self, pressed: Pressed) -> Option<MouseEvent> {
        let mut event = pressed.event;
        if pressed.front != self.front() {
            return None;
        }
        let here = self.clicks.at(event.column, event.row);
        if here.map(|(press, _)| press) == pressed.press
            && self.hits.at(event.column, event.row) == pressed.hit
        {
            return Some(event);
        }
        if pressed.press.is_some() {
            return None;
        }
        event.row = self.hits.areas(pressed.hit?).first()?.y;
        Some(event)
    }

    /// Put the selection away. Says whether there was one.
    pub(crate) fn unselects(&mut self) -> bool {
        let Some(selection) = self.selection.take() else {
            return false;
        };
        if matches!(selection.stage, Stage::Held(_) | Stage::LetGo) {
            self.follows_again(selection.followed);
        }
        true
    }

    /// Follow the conversation again, unless the view was moved meanwhile.
    fn follows_again(&mut self, followed: Option<usize>) {
        if followed == Some(self.scroll) && !self.browses() {
            self.resume();
        }
    }

    /// Take a key while something is selected: the one that interrupts copies it once more, as
    /// it does in other programs, and any other only puts it away.
    pub(crate) fn key_on_selection(&mut self, key: &KeyEvent) -> Option<Action> {
        if key.kind == KeyEventKind::Release || matches!(key.code, KeyCode::Modifier(_)) {
            return None;
        }
        let interrupts = self.interrupts(&crossterm::event::Event::Key(*key));
        let selection = self.selection.as_ref()?;
        let words = match &selection.stage {
            Stage::Read(words) | Stage::Copied(words) => Some(words.clone()),
            // The button is down still, and Esc is the way out of that.
            Stage::Held(_) | Stage::LetGo => None,
        };
        let ends = words.is_none() && (interrupts || key.code == KeyCode::Esc);
        self.unselects();
        self.pressed = None;
        match words.filter(|_| interrupts) {
            Some(words) => Some(copies(words)),
            None => ends.then_some(Action::None),
        }
    }

    /// What the draw says of the selection.
    pub(crate) fn settles_selection(&mut self, selected: Option<Selected>) {
        let front = self.front();
        let Some(selection) = &mut self.selection else {
            return;
        };
        if selection.front != front {
            self.unselects();
            return;
        }
        // A draw that did not have the place of it is not asked again.
        let Selected { to: now, text, .. } = selected.unwrap_or_default();
        if let (Chosen::Rows { to, .. }, Some(now)) = (&mut selection.chosen, now) {
            *to = now;
        }
        if selection.stage != Stage::LetGo {
            return;
        }
        let followed = selection.followed.take();
        match text.filter(|text| !text.trim().is_empty()) {
            Some(text) => selection.stage = Stage::Read(text),
            None => self.selection = None,
        }
        self.follows_again(followed);
    }

    /// Copy what was selected, once it was read.
    pub(crate) fn copies_selection(&mut self) -> Option<Action> {
        let selection = self.selection.as_mut()?;
        let Stage::Read(words) = &selection.stage else {
            return None;
        };
        let words = words.clone();
        selection.stage = Stage::Copied(words.clone());
        Some(copies(words))
    }

    /// Move the conversation while the mouse is held over or under it. Says whether it did.
    pub(crate) fn scrolls_selecting(&mut self) -> bool {
        let Some(selection) = self.selection.as_ref().filter(|it| it.holds()) else {
            return false;
        };
        let Some((_, y)) = selection.pointer() else {
            return false;
        };
        let area = self.hits.area();
        match (y <= area.y, y >= area.bottom()) {
            (true, _) => self.scroll_by(true, 1),
            (_, true) => self.scroll_by(false, 1),
            _ => false,
        }
    }

    /// Say what came of a copy, and the first time a selection was, how to have the mouse
    /// back.
    pub(crate) fn says_copied(&mut self, said: String, of_selection: bool) {
        let explains = of_selection && self.tips.is_new("drag");
        self.say(match explains {
            true => format!(
                "{said}. {}",
                terminals_own(std::env::var("TERM_PROGRAM").ok())
            ),
            false => said,
        });
    }
}

/// What a selection is called where it says how the copy went.
pub(crate) const SELECTION: &str = "the selection";

fn copies(text: String) -> Action {
    Action::Copy(Copying {
        text,
        what: SELECTION,
    })
}

/// How the terminal `program` is given the mouse for a moment.
fn terminals_own(program: Option<String>) -> String {
    let key = match program.as_deref() {
        Some("iTerm.app") => "Option",
        Some("Apple_Terminal") => "Fn",
        _ => "Shift",
    };
    format!("Hold {key} to click or select without Servo")
}

#[cfg(test)]
mod tests;
