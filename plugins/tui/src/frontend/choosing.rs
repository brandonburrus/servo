//! The `/sessions` screen over a session, and going to the one that a person picks there.
//!
//! What was written in a session and not sent is the session's: it is put away with it, and
//! is there again once the session is shown again. That is only so for as long as the
//! terminal is open.

use std::sync::Arc;

use servo_agent_sdk::{StoredSession, SwitchTo};

use super::command::{Job, Ran};
use super::{Attended, here};
use crate::app::App;
use crate::seen;
use crate::sessions::{Ask, Chosen, Screen};
use crate::surface::Shared;

impl Attended<'_> {
    /// Put the list of sessions up. Says whether there is one: a host that keeps every
    /// session in this process has nothing to list but what is stored.
    pub(super) fn show_sessions(&mut self) -> bool {
        self.dirty = true;
        if self.shared.library().is_none() {
            return false;
        }
        let project = self.session.cwd().or_else(|| here().ok());
        let screen = Screen::new(project.unwrap_or_default(), Some(self.session.id()));
        self.shared.app().sessions = Some(screen);
        true
    }

    /// Do what a key of the screen asked for.
    pub(super) fn ask_of_a_session(&mut self, ask: Ask) {
        self.dirty = true;
        let Ask::Open(chosen) = ask else {
            let library = self.shared.library();
            return self.choosing.ask(ask, library.as_ref());
        };
        if self.running.is_some() {
            let mut app = self.shared.app();
            if let Some(screen) = &mut app.sessions {
                screen.not_opened();
                screen.refuse("A command is still running here, so wait for it or stop it first");
            }
            return;
        }
        let line = format!("/sessions {}", chosen.id);
        self.begins(Job::command(line, "sessions".to_owned(), false), None);
        self.on_a_thread(Ran::died, move |shared, _| async move {
            let ((), saw) = seen::watch(go_to(&shared, chosen)).await;
            Ran::Finished {
                failure: None,
                saw,
                warned: false,
            }
        });
    }

    /// Put away what is written in the session on screen, which another one takes the place
    /// of because the person picked it from the list. After a command the field was empty,
    /// so what is in it was written for the session that the command opens.
    pub(super) fn keep_draft(&mut self) {
        let mut app = self.shared.app();
        if app.sessions.take().is_none() {
            return;
        }
        app.input.accept_dictation();
        if !app.input.is_empty() {
            let kept = std::mem::take(&mut app.input);
            drop(app);
            self.drafts.insert(self.session.id(), kept);
        }
    }

    /// Give the session that is on screen now what was written in it before, ahead of what
    /// has been written since.
    pub(super) fn bring_draft(&mut self) {
        let Some(mut kept) = self.drafts.remove(&self.session.id()) else {
            return;
        };
        let app = &mut *self.shared.app();
        std::mem::swap(&mut app.input, &mut kept);
        let hands = app.hands.clone();
        app.edit_with(hands);
        let since = kept.draft().text;
        if !since.trim().is_empty() {
            app.input.paste(&format!("\n{since}"));
        }
    }
}

/// Open the session that was picked. One that cannot be opened is no reason to leave the
/// list, so why is said there.
async fn go_to(shared: &Arc<Shared>, chosen: Chosen) {
    let settled = match &chosen.dir {
        Some(dir) => shared.settle_in(dir).await,
        None => Ok(()),
    };
    let opened = match settled {
        Ok(()) => {
            let stored = StoredSession::new(chosen.id.to_string());
            shared.open(SwitchTo::Stored(stored)).await
        }
        Err(error) => Err(error),
    };
    if let Err(error) = opened {
        let app: &mut App = &mut shared.app();
        if let Some(screen) = &mut app.sessions {
            screen.not_opened();
            screen.refuse(&crate::sessions::why(&error));
        }
    }
}
