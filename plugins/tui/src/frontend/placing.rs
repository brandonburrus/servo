//! Putting a session where it belongs, and putting another one up, beside the loop.
//!
//! The first thing sent to a session asks the manager where the session belongs, which can
//! make a worktree, and a session is read and laid out before it is shown. Both take the
//! place of a command ([`Running`](super::command::Running)) until they are over, so one of
//! the three goes on at a time and the lines sent meanwhile wait.
//!
//! What was being sent is kept with the work ([`Outgoing`]) and goes to whichever session
//! is on screen after it.

use std::sync::Arc;

use servo_agent_sdk::{
    Error, EventStream, Input, Opened, PermissionReport, Placed, Result, SessionControl,
    SessionHandle, SessionSurfaces,
};

use super::command::{Job, Ran, Refused};
use super::{Attended, apply_presentation, asked, beside, drain, ended_as, failed};
use crate::app::{App, Block, ERROR_ABOVE, NoteKind};
use crate::calls::{Came, Kind};
use crate::files::Asking;
use crate::held::Work;
use crate::history::History;

/// What the surface says while the manager settles where a session belongs.
pub(super) const PLACING: &str = "Preparing the session";

/// What the surface says while a session is read before it is shown.
pub(super) const OPENING: &str = "Opening the session";

/// What to do about a session that is gone before it is known where it belongs.
const GONE: &str = "run servo again";

/// Something to send, once the session is where it belongs.
#[derive(Debug)]
pub(super) enum Outgoing {
    /// A prompt that was typed, and where it names files.
    Prompt(Input),
    /// A command for the person's shell. One that ran before the session was moved would
    /// leave its output in a session that the prompt after it is not sent to.
    Shell(String),
    /// The turns that a command asked to send.
    Turns { turns: Vec<String>, line: String },
    /// A prompt that names skills, which is shown already.
    Skills { input: Input, steer: bool },
}

impl Outgoing {
    /// The line as the person typed it.
    pub(super) fn typed(&self) -> String {
        match self {
            Self::Prompt(input) | Self::Skills { input, .. } => input.text.clone(),
            Self::Turns { line, .. } => line.clone(),
            Self::Shell(command) => format!("!{command}"),
        }
    }

    pub(super) fn work(&self) -> Work {
        match self {
            Self::Shell(_) => Work::Shell,
            Self::Prompt(_) | Self::Turns { .. } | Self::Skills { .. } => Work::Turn,
        }
    }
}

/// A session that is ready to be shown.
pub(crate) struct Next {
    app: App,
    /// What it says from where its log had got to.
    stream: EventStream,
    /// Whether it took the mode that was chosen while it was on its way.
    carried: Result<()>,
}

impl Next {
    /// Read `session` and lay out what it holds. This takes as long as its log is, and the
    /// settings of its workspace are read from files.
    async fn read(
        session: &Arc<dyn SessionHandle>,
        surfaces: Option<&dyn SessionSurfaces>,
    ) -> Result<Self> {
        let model = asked(&**session, None);
        let mut stream = session.subscribe(Some(0)).await?;
        let mut app = App::new(model, History::at(None));
        app.replay(drain(&mut stream), &[]);
        // A session that has run no turn has no log to say where it works, and one
        // made in a new worktree does not work where the surface was started.
        let cwd = app
            .canonical
            .session()
            .map(|info| info.cwd.clone())
            .or_else(|| session.cwd().map(|dir| dir.display().to_string()));
        match &cwd {
            Some(cwd) => app.opened(cwd),
            None => app.rooted(),
        }
        apply_presentation(&mut app, surfaces, cwd.as_deref());
        app.effort = session.reasoning().effort;
        let permissions: Result<PermissionReport> = session.permissions().await;
        if let Ok(report) = permissions {
            app.permitted(&report);
        }
        Ok(Self {
            app,
            stream,
            carried: Ok(()),
        })
    }
}

impl Attended<'_> {
    /// Send `outgoing`, asking the manager first where the session belongs when it is the
    /// first thing this session is sent. Whatever is sent goes through here: one that
    /// skipped it would leave the next to ask, and that could move the session out from
    /// under the turn already sent.
    pub(super) fn send_placed(&mut self, outgoing: Outgoing) {
        self.dirty = true;
        if self.shared.app().placed {
            return self.send_now(outgoing);
        }
        let Some(control) = self.caps.control.clone() else {
            self.shared.app().placed = true;
            return self.send_now(outgoing);
        };
        self.places(control, Some(outgoing));
    }

    /// Go to the session that took the place of this one, when that is why it says no more:
    /// another surface can have sent it its first message. Says whether that is looked at.
    /// It is also how a session that is lost is told from one that has ended.
    pub(super) fn follows(&mut self) -> bool {
        if self.followed {
            return false;
        }
        let Some(control) = self.caps.control.clone() else {
            return false;
        };
        self.followed = true;
        self.dirty = true;
        // Still why the session went, if it went nowhere.
        let fell = self.fell.take();
        self.places(control, None);
        self.fell = fell;
        true
    }

    fn places(&mut self, control: Arc<dyn SessionControl>, outgoing: Option<Outgoing>) {
        // What was said before this stays with the session that is left.
        self.shared.app().begin_placing();
        self.begins(Job::Place(outgoing), None);
        self.on_a_thread(
            |died| Ran::Placed(Err(Error::Other(died))),
            |_, session| async move { Ran::Placed(control.before_first_send(&session).await) },
        );
    }

    /// Take in where the session belongs, and send what waited for that, unless the person
    /// took it back.
    pub(super) fn is_placed(&mut self, outgoing: Option<Outgoing>, placed: Result<Placed>) {
        let (opened, note) = match placed {
            Err(error) => {
                let hint = crate::error_hint::hint(
                    &error,
                    "nothing was sent; press Enter to try placing the session again",
                );
                // For when the session is gone, and nobody can try that.
                self.fell = Some(Refused {
                    problem: error.to_string(),
                    hint: crate::error_hint::hint(&error, GONE),
                });
                let mut app = self.shared.app();
                let Some(outgoing) = outgoing else {
                    return app.report(error.to_string(), hint);
                };
                return app.unsent(outgoing.typed(), error.to_string(), hint);
            }
            Ok(Placed::Moved { opened, note }) => (Some(opened), Some(note)),
            Ok(Placed::Kept { note }) => (None, note),
            Ok(_) => (None, None),
        };
        let Some(Opened {
            session, warnings, ..
        }) = opened
        else {
            let mut app = self.shared.app();
            app.placed = true;
            if let Some(note) = note {
                app.feedback(note);
            }
            drop(app);
            return outgoing.map_or((), |outgoing| self.send_now(outgoing));
        };
        // Said, as `/new` says what the manager had to say about opening a session.
        let note = note.map(|text| Block::Note {
            kind: NoteKind::Feedback,
            text,
        });
        let warnings = warnings.into_iter().map(|warning| Block::Warning {
            message: warning.message,
            hint: warning.hint,
        });
        let said = note.into_iter().chain(warnings).collect();
        self.open(session, Some(said), outgoing);
    }

    /// Put `next` up in place of the session on screen, and send `outgoing` to it. What is
    /// `said` in it is what a move says, or else what the command that opened it did.
    pub(super) fn open(
        &mut self,
        next: Arc<dyn SessionHandle>,
        said: Option<Vec<Block>>,
        outgoing: Option<Outgoing>,
    ) {
        let surfaces = self.caps.surfaces.clone();
        let session = Arc::clone(&next);
        let chosen = self.chosen.take();
        let modes = Arc::clone(&self.monitor.modes);
        self.begins(
            Job::Open {
                next,
                said,
                outgoing,
            },
            None,
        );
        self.on_a_thread(
            |died| Ran::Read(Err(Error::Other(died))),
            |_, _| async move {
                let carried = match chosen {
                    Some(chosen) => {
                        // After the presses that are still on their way.
                        let _turn = modes.lock().await;
                        chosen.carry(&*session).await
                    }
                    None => Ok(()),
                };
                let read = Next::read(&session, surfaces.as_deref()).await;
                Ran::Read(read.map(|next| Box::new(Next { carried, ..next })))
            },
        );
    }

    /// Show the session that was read, and send it what waited for that. A move has placed
    /// it, and so is it not asked about again.
    pub(super) fn is_read(
        &mut self,
        next: Arc<dyn SessionHandle>,
        said: Option<Vec<Block>>,
        outgoing: Option<Outgoing>,
        read: Result<Box<Next>>,
    ) -> Result<()> {
        let Next {
            mut app,
            stream,
            carried,
        } = match read {
            Ok(read) => *read,
            Err(error) => {
                // Whoever leaves closes it with the rest.
                self.shared.keep_unshown(next);
                if let Some(outgoing) = outgoing {
                    self.shared.app().stays_unsent(outgoing.typed());
                }
                return Err(error);
            }
        };
        // Chosen since that session was asked for its own, and what is sent to it must not
        // run in another.
        if self.chosen.is_some() {
            self.open(next, said, outgoing);
            return Ok(());
        }
        let moved = said.is_some();
        // Taken off the old session now that nothing can keep the new one from the screen.
        app.blocks.extend(said.into_iter().flatten());
        app.blocks.extend(self.shared.app().take_own());
        let (jobs, agents) = beside(&*next);
        app.set_background_jobs(jobs);
        app.set_live_agents(agents);
        app.placed |= moved;
        self.shows(next, app, stream);
        // A move shows a fresh app, which never saw the line: show it there, as the app it
        // came from did.
        if let Some(Outgoing::Skills { input, .. }) = &outgoing {
            self.shared.app().echoed(input);
        }
        if let Err(error) = carried {
            let mut app = self.shared.app();
            super::permission::mode_refused(&mut app, &error);
            match outgoing {
                Some(outgoing) => app.taken_back(outgoing.typed(), ERROR_ABOVE),
                None => app.give_back_because(None, ERROR_ABOVE),
            }
        } else if let Some(outgoing) = outgoing {
            self.send_placed(outgoing);
        }
        Ok(())
    }

    /// Put `app` up for `next`, and close the session it takes the place of.
    fn shows(&mut self, next: Arc<dyn SessionHandle>, mut app: App, stream: EventStream) {
        // The theme is the person's and the process's, not the workspace's: a `/theme`
        // typed in this session is still in force in the one that replaces it.
        app.palette = self.shared.app().palette.clone();
        // Installed before the app goes up, which takes its completion list from
        // whatever is installed.
        if let Some(surfaces) = self.caps.surfaces.as_deref() {
            self.contributed.put_up(&*self.shared, surfaces, &next);
        }
        let old = std::mem::replace(self.session, next);
        let logged = self
            .shared
            .app()
            .canonical
            .turns()
            .last()
            .and_then(|turn| turn.reason);
        {
            // Read again rather than loaded new, for the app that takes it over: a prompt
            // typed into this session and not yet written to the file is recall the person
            // keeps, and a fresh `History::load()` would drop it.
            let mut shown = self.shared.app();
            let history = std::mem::replace(&mut shown.history, History::at(None));
            shown.history = history.carried();
        }
        self.shared.replace(app);
        self.reads(stream);
        // What the other session was asked is no answer of this one.
        self.files = Asking::default();
        self.monitor.put_away();
        // Closed once the replacement is up, so nothing running is lost to a switch that
        // served nothing, and the way it ended: a `/new` typed after a turn failed is not
        // that session completing, and its `session.end` hooks are told what happened. A
        // switch that served something is not undone by failing to close what it left.
        let left = Arc::clone(&old);
        let ended = async move { ended_as(&*left, logged).await };
        let sessions = Arc::clone(&self.caps.sessions);
        self.monitor.calls.close(old, sessions, ended);
    }

    /// Send `outgoing` to the session on screen, which is where it belongs.
    fn send_now(&mut self, outgoing: Outgoing) {
        self.dirty = true;
        // The session took more since, so it did not go with that command.
        self.fell = None;
        match outgoing {
            Outgoing::Prompt(input) => {
                self.shared.app().sent(input.text.clone());
                self.starts(input);
            }
            Outgoing::Shell(command) => self.call(Kind::Shell, |session| async move {
                Came::Shell(session.run_shell(&command).await.map(drop))
            }),
            Outgoing::Turns { turns, line } => {
                for turn in turns {
                    self.shared.app().sent_by_command(line.clone());
                    if !self.starts(Input::new(turn)) {
                        break;
                    }
                }
            }
            Outgoing::Skills { input, steer: true } => {
                self.shared.app().handing();
                self.monitor.steer(&self.shared, self.session, input);
            }
            Outgoing::Skills { input, .. } => {
                self.shared.app().sent_by_command(input.text.clone());
                self.starts(input);
            }
        }
    }

    /// Start a turn on `input`. Says whether it was handed to the session.
    fn starts(&mut self, input: Input) -> bool {
        match self.monitor.send(self.session, input) {
            Ok(()) => {
                self.monitor.watch(Arc::clone(self.session));
                true
            }
            Err(error) => {
                failed(
                    &self.shared,
                    &error,
                    "check the session is still running, then send it again",
                );
                false
            }
        }
    }
}
