//! Leaving a session that has nothing to do, so that it goes on in another version of Servo.

use std::time::Duration;

use crossterm::event::Event as Input;
use tokio::time::Instant;

use super::{Attended, Why};
use crate::app::{App, Front};

/// How long the person has done nothing in the terminal by then, and had to read that the
/// session moves.
const QUIET: Duration = Duration::from_secs(5);

/// Whether the session is to move, and since when the person has done nothing.
pub(super) struct MovingOn {
    wanted: bool,
    quiet: Instant,
}

impl Default for MovingOn {
    fn default() -> Self {
        Self {
            wanted: false,
            quiet: Instant::now(),
        }
    }
}

impl MovingOn {
    /// The host says whether the session is to move.
    pub(super) fn told(&mut self, wanted: bool) {
        if wanted && !self.wanted {
            self.quiet = Instant::now();
        }
        self.wanted = wanted;
    }

    /// Something came from the terminal.
    pub(super) fn sees(&mut self, event: Option<Input>) -> Option<Input> {
        self.quiet = Instant::now();
        event
    }

    fn is_due(&self) -> bool {
        self.wanted && self.quiet.elapsed() >= QUIET
    }
}

/// Whether nothing would be lost of what the terminal alone has: a line that is being written
/// or waits, a page that is open, or the place where the person reads.
fn is_untouched(app: &App) -> bool {
    app.drawn() == Front::Prompt
        && app.follow
        && !app.browses()
        && app.input.is_empty()
        && !app.waiting.takes()
        && app.plugin_status.is_none()
}

impl Attended<'_> {
    /// Leave the session if it is to move, and nobody and nothing needs it where it is.
    pub(super) fn moves_on(&mut self) -> Option<Why> {
        if !self.moving_on.is_due() || !self.is_alone_and_empty() {
            return None;
        }
        self.caps.control.as_ref()?.move_on(&self.session.id());
        Some(Why::MovesOn)
    }

    /// Whether the session is stored with nothing going on in it, only this terminal shows it,
    /// and that has nothing of its own.
    fn is_alone_and_empty(&self) -> bool {
        let standing = self.session.standing();
        standing.used
            && standing.empty
            && self.session.activity().surfaces == Some(1)
            && self.running.is_none()
            && self.leaving.is_none()
            && self.shown.refused.is_none()
            && !self.reading.is_waiting()
            && !self.listening.is_on()
            && self.at_rest()
            && is_untouched(&self.shared.app())
    }
}
