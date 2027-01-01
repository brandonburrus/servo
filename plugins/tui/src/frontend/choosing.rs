//! The `/sessions` screen over a session, and going to the one that a person picks there.
//!
//! What was written in a session and not sent is the session's: it is put away with it, and
//! is there again once the session is shown again. That is only so for as long as the
//! terminal is open.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    FrontendServices, NoticeKind, SessionHandle, StoredSession, SwitchTo,
};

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
        put_up(&self.shared, &**self.session);
        true
    }

    /// Do what a key of the screen asked for.
    pub(super) fn ask_of_a_session(&mut self, ask: Ask) {
        self.dirty = true;
        let chosen = match ask {
            Ask::Open(chosen) => chosen,
            Ask::Go(place) => {
                let starts = crate::agents::start::offered(&self.shared);
                let mut app = self.shared.app();
                app.sessions = None;
                return place.go(&mut app, starts);
            }
            ask => return self.choosing.ask(ask, &self.shared),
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
        let doing = format!("Opening {}", chosen.title);
        self.begins(
            Job::command(line, "sessions".to_owned(), doing, false),
            None,
        );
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
    /// of because the person picked it from the list. Its comments on changes are kept
    /// whatever took its place. After a command the field was empty,
    /// so what is in it was written for the session that the command opens.
    pub(super) fn keep_draft(&mut self) {
        let mut app = self.shared.app();
        app.close_diff();
        let comments = std::mem::take(&mut app.comments);
        self.shared
            .drafts()
            .keep_comments(&self.session.id(), comments);
        if app.sessions.take().is_none() {
            return;
        }
        let kept = std::mem::take(&mut app.input);
        self.shared.drafts().keep(&self.session.id(), kept);
    }

    /// Go to what a search found in the session that is on screen now, when that is why it
    /// was opened.
    pub(super) fn go_to_place(&mut self) {
        if let Some(place) = self.shared.places().take(&self.session.id()) {
            let starts = crate::agents::start::offered(&self.shared);
            place.go(&mut self.shared.app(), starts);
        }
    }

    /// Give the session that is on screen now what was written in it before, ahead of what
    /// has been written since.
    pub(super) fn bring_draft(&mut self) {
        let comments = self.shared.drafts().take_comments(&self.session.id());
        if !comments.is_empty() {
            self.shared.app().comments = comments;
        }
        let Some(mut kept) = self.shared.drafts().take(&self.session.id()) else {
            return;
        };
        let app = &mut *self.shared.app();
        std::mem::swap(&mut app.input, &mut kept);
        let hands = app.hands.clone();
        app.edit_with(hands);
        app.input.append(kept.draft());
    }
}

/// The folder of `session`, or the one that the terminal is in. On another machine that is none.
pub(super) fn works_in(shared: &Shared, session: &dyn SessionHandle) -> Option<PathBuf> {
    let is_here = shared.app().machine.is_none();
    session.cwd().or_else(|| here().ok().filter(|_| is_here))
}

/// Put the list of sessions up over `session`.
pub(crate) fn put_up(shared: &Shared, session: &dyn SessionHandle) {
    let project = works_in(shared, session);
    let (project, drafts) = (project.unwrap_or_default(), shared.drafts());
    let app = &mut *shared.app();
    let screen = Screen::new(app, project, Some(session.id()), drafts);
    app.sessions = Some(screen);
}

/// Open the session that was picked. One that cannot be opened is no reason to leave the
/// list, so why is said there.
async fn go_to(shared: &Arc<Shared>, chosen: Chosen) {
    shared.places().set(&chosen.id, chosen.place);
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
    if opened.is_ok() && chosen.archived {
        shared.notice(
            NoticeKind::Feedback,
            "This session is not archived any more",
        );
    }
    if let Err(error) = opened {
        shared.places().set(&chosen.id, None);
        let app: &mut App = &mut shared.app();
        if let Some(screen) = &mut app.sessions {
            screen.not_opened();
            screen.refuse(&crate::sessions::why(&error));
        }
    }
}
