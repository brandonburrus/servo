//! Reaching the machine of the session again after the connection to it was lost.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::FutureExt as _;
use servo_agent_plugin_sdk::{Error, Reconnected, Result};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::Attended;
use super::command::{Fell, Refused};
use super::permission::Chosen;
use crate::app::App;
use crate::cut_off::CutOff;
use crate::leaving::Parting;

/// A try that is on its way, which ends when this is dropped.
#[derive(Default)]
pub(super) struct Reaching(Option<JoinHandle<Result<Reconnected>>>);

impl Drop for Reaching {
    fn drop(&mut self) {
        if let Some(tries) = &self.0 {
            tries.abort();
        }
    }
}

impl App {
    /// Whether `key` is the `Enter` that hurries the next try. A line for the terminal itself,
    /// such as `/detach`, still goes, and any other stays where it was typed.
    fn hurries(&self, key: &KeyEvent) -> bool {
        self.cut_off.is_some()
            && key.code == KeyCode::Enter
            && key.kind == KeyEventKind::Press
            && key.modifiers == KeyModifiers::NONE
            && self.shown().is_none()
            && !self.input.text().starts_with('/')
    }
}

impl Attended<'_> {
    /// Whether the session on screen was cut off and is not back yet. The machine can be reached
    /// again a while before that.
    pub(super) fn is_cut_off(&self) -> bool {
        self.shared.app().cut_off.is_some() || self.is_lost()
    }

    /// Whether the machine cannot be reached as far as is known.
    fn is_lost(&self) -> bool {
        let control = self.caps.control.as_ref();
        control.is_some_and(|control| control.is_cut_off())
    }

    /// Go on with reaching the machine, and show the session again once it is there. Says
    /// whether there is any use in that.
    pub(super) fn reaches(&mut self) -> bool {
        let Some(control) = self.caps.control.clone() else {
            return false;
        };
        let now = Instant::now().into_std();
        let said = {
            let mut app = self.shared.app();
            let name = app.machine.as_ref().map(|it| it.name.clone());
            let lost = app
                .cut_off
                .get_or_insert_with(|| CutOff::new(name.unwrap_or_default(), now));
            if lost.begins(now) {
                let id = self.session.id();
                let tries = async move { control.reconnect(&id, false).await };
                self.reaching.0 = Some(tokio::spawn(tries));
            }
            lost.says(now)
        };
        // Drawn when the seconds change, which no event says.
        if self.said_of_it.as_ref() != Some(&said) {
            self.said_of_it = Some(said);
            self.dirty = true;
        }
        let Some(tries) = &mut self.reaching.0 else {
            return true;
        };
        let Some(came) = tries.now_or_never() else {
            return true;
        };
        self.reaching.0 = None;
        self.reached(came.unwrap_or_else(|died| Err(Error::Other(died.to_string()))))
    }

    /// Take in what a try came to.
    fn reached(&mut self, came: Result<Reconnected>) -> bool {
        self.dirty = true;
        match came {
            Ok(Reconnected::Opened(opened)) => {
                self.said_of_it = None;
                // One that had nothing in it was started anew, for the person as it was.
                if opened.session.id() != self.session.id() {
                    self.chosen = Some(Chosen::of(self.shared.app().mode));
                }
                // It is the same session to them, so nothing is said of one that was left.
                self.open(opened.session, Some(Vec::new()), None);
            }
            Ok(Reconnected::Asks) => {
                if let Some(lost) = &mut self.shared.app().cut_off {
                    lost.asks();
                }
            }
            Ok(_) => {
                if let Some(lost) = &mut self.shared.app().cut_off {
                    lost.waits(Instant::now().into_std());
                }
            }
            Err(error) => {
                let back = {
                    let app = self.shared.app();
                    let back = app.machine.as_ref();
                    back.map(|machine| machine.comes_back(&self.session.id()))
                };
                self.fell = Some(Fell::now(Refused {
                    problem: error.to_string(),
                    hint: crate::error_hint::hint(&error, &back.unwrap_or_default()),
                }));
                return false;
            }
        }
        true
    }

    /// Whether to try again because the session was lost once more before it was on screen.
    pub(super) fn is_lost_again(&mut self) -> bool {
        let again = self.is_lost();
        match &mut self.shared.app().cut_off {
            Some(lost) if again => {
                lost.waits(Instant::now().into_std());
                true
            }
            _ => false,
        }
    }

    /// Try now if `key` asks for that. Says whether it did.
    pub(super) async fn hurried_by(&mut self, key: &KeyEvent) -> bool {
        let asks = {
            let mut app = self.shared.app();
            if !app.hurries(key) {
                return false;
            }
            // What it comes to would be put up over a command that is still at work. The loop
            // tries by itself once that has ended.
            let lost = app.cut_off.as_mut().filter(|_| self.running.is_none());
            lost.is_some_and(|lost| lost.hurries(Instant::now().into_std()))
        };
        self.dirty = true;
        let Some(control) = self.caps.control.clone().filter(|_| asks) else {
            return true;
        };
        let id = self.session.id();
        let shared = Arc::clone(&self.shared);
        let came = match shared.lent(control.reconnect(&id, true)).await {
            Ok(came) => came,
            Err(problem) => Err(Error::Other(problem)),
        };
        self.gives_up = !self.reached(came);
        true
    }

    /// Leave a session that cannot be asked anything. It goes on.
    pub(super) fn parts_cut_off(&mut self) {
        let mut app = self.shared.app();
        if app.cut_off.is_some() && std::mem::take(&mut app.leave) {
            app.parts(Parting::Detached);
        }
    }
}
