//! What a click does: what a key already does at the place that was clicked.
//!
//! A draw says what it put where, and a click looks that up. It selects a row, or is the
//! key that takes the row when that is selected already, so that everything a key waits for
//! or is refused holds for a click as well.

use std::cell::RefCell;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use servo_agent_plugin_sdk::protocol::WidgetPress;

/// Where the last draw put what takes a click.
///
/// A draw has only a shared hold of what it draws, so this changes through one.
#[derive(Debug)]
pub(crate) struct Clicks<T>(RefCell<Vec<(Rect, T)>>);

impl<T> Default for Clicks<T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<T: Clone> Clicks<T> {
    /// Forget the last draw.
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// Say what `other` says, over anything that was there before.
    pub(crate) fn take(&self, other: Self) {
        self.0.borrow_mut().extend(other.0.into_inner());
    }

    /// Say that `what` is drawn in `area`, over anything that was there before.
    pub(crate) fn add(&self, area: Rect, what: T) {
        self.0.borrow_mut().push((area, what));
    }

    /// Say that `what` is drawn on one row of `area`, counted from its top. A row under the
    /// end of it is not on screen.
    pub(crate) fn add_row(&self, area: Rect, row: usize, what: T) {
        if row < usize::from(area.height) {
            let area = Rect {
                y: area.y + row as u16,
                height: 1,
                ..area
            };
            self.add(area, what);
        }
    }

    /// What is at a cell of the screen, and how many columns into it that is.
    pub(crate) fn at(&self, x: u16, y: u16) -> Option<(T, u16)> {
        let (area, what) = self.spot(x, y)?;
        Some((what, x - area.x))
    }

    /// The same with all of the place it has.
    pub(crate) fn spot(&self, x: u16, y: u16) -> Option<(Rect, T)> {
        let spots = self.0.borrow();
        let on = |(area, _): &&(Rect, T)| area.contains(Position { x, y });
        spots.iter().rev().find(on).cloned()
    }
}

/// What a click came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Clicked {
    /// Nothing there takes one.
    Missed,
    /// It moved something.
    Moved,
    /// It is what this key is.
    Key(KeyEvent),
}

impl Clicked {
    /// The key that a screen has fixed.
    pub(crate) fn code(code: KeyCode) -> Self {
        Self::Key(KeyEvent::from(code))
    }

    /// The key when there is one: a binding can be taken away.
    pub(crate) fn key(key: Option<crate::keymap::Key>) -> Self {
        key.map_or(Self::Missed, |key| Self::Key(key.event()))
    }
}

/// What the main view and its rows have for a click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    /// A key that is taught there.
    Key(KeyEvent),
    /// A choice of the question in the place of the prompt.
    Choice(usize),
    /// The title of one of the questions that are asked together.
    Step(usize),
    /// What is written beside those choices.
    Beside,
    /// A row of the list over the prompt, or in its place.
    Row(usize),
    /// The part of the prompt that starts at this byte and has this many.
    Text(usize, usize),
    /// A message that waits to be sent.
    Waiting(crate::keymap::KeyAction),
    /// A button of the widget of that name.
    Widget(String, WidgetPress),
    /// Something that lies over the rest of the view.
    Over,
}

/// What a part of a screen is to a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Zone {
    /// A row the cursor can be on, by its place in the list.
    Row(usize),
    /// What is in the row under the cursor, which the key that opens it goes into.
    Inside,
    /// A row of what is in there, by its place.
    Within(usize),
    /// One of the views.
    Tab(usize),
    /// A part of the path to where the person is, from the first.
    Path(usize),
    /// The line that says how to look for something.
    Find,
}
