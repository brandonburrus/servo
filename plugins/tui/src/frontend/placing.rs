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
    EndReason, Error, EventStream, Input, Machine, Opened, Placed, Result, SessionControl,
    SessionHandle, SessionSurfaces,
};

use super::command::{Job, Ran, Refused};
use super::{Attended, Beside, SEND_AGAIN, STEER_AGAIN, apply_presentation, ended_as};
use crate::app::{App, Block, ERROR_ABOVE, NoteKind};
use crate::calls::{Came, Kind};
use crate::files::Asking;
use crate::held::{Line, Work};
use crate::history::History;
use crate::joining::join;
use crate::queue::Ticket;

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
    /// Words for the turn that runs.
    Steer(Input),
    /// A message that waited, once more, which `line` is shown for.
    Again { input: Input, line: Line },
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
            Self::Prompt(input)
            | Self::Steer(input)
            | Self::Again { input, .. }
            | Self::Skills { input, .. } => input.text.clone(),
            Self::Turns { line, .. } => line.clone(),
            Self::Shell(command) => format!("!{command}"),
        }
    }

    pub(super) fn work(&self) -> Work {
        match self {
            Self::Shell(_) => Work::Shell,
            Self::Prompt(_)
            | Self::Steer(_)
            | Self::Again { .. }
            | Self::Turns { .. }
            | Self::Skills { .. } => Work::Turn,
        }
    }

    /// The message it is, but for the ones that a command made.
    pub(super) fn input(&mut self) -> Option<&mut Input> {
        match self {
            Self::Prompt(input)
            | Self::Steer(input)
            | Self::Again { input, .. }
            | Self::Skills { input, .. } => Some(input),
            Self::Shell(_) | Self::Turns { .. } => None,
        }
    }

    /// The words that are shown nowhere yet, to be kept when they will not be sent.
    pub(super) fn unsaid(&self) -> Option<&str> {
        match self {
            Self::Prompt(input) | Self::Steer(input) | Self::Again { input, .. } => {
                Some(&input.text)
            }
            Self::Shell(_) | Self::Turns { .. } | Self::Skills { .. } => None,
        }
    }

    /// Whether the person can have it back in the prompt. A message that waited goes to its
    /// place in the queue, where they can open it again.
    pub(super) fn comes_back(&self) -> bool {
        !matches!(self, Self::Again { .. })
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
        machine: Option<Arc<Machine>>,
    ) -> Result<Self> {
        let (mut app, stream) = join(&**session, None, &[], machine).await?;
        let workspace = app.workspace.clone();
        apply_presentation(&mut app, surfaces, &workspace);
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
                let machine = self.shared.app().machine.clone();
                let gone = machine.map_or_else(
                    || GONE.to_owned(),
                    |machine| format!("come back to it once {} can be reached", machine.name),
                );
                self.fell = Some(Refused {
                    problem: error.to_string(),
                    hint: crate::error_hint::hint(&error, &gone),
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
        let machine = self.shared.app().machine.clone();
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
                let read = Next::read(&session, surfaces.as_deref(), machine).await;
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
        let own = self.shared.app().take_own();
        // One that moved goes on as this one.
        let left = (!moved).then(|| self.left_behind(&own)).flatten();
        app.blocks.extend(own);
        if let Some(left) = left {
            app.feedback(left);
        }
        Beside::of(&*next).show(&mut app);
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

    /// What to say of the session on screen when another takes its place, and it goes on
    /// without this surface. `own` is what the command that opened the other one said.
    fn left_behind(&self, own: &[Block]) -> Option<String> {
        let (activity, standing) = (self.session.activity(), self.session.standing());
        // One that was never used ends as it is left, and nothing of it is kept.
        let stays = activity.surfaces.is_some() && !activity.ended;
        if !stays || (!standing.used && standing.empty) {
            return None;
        }
        super::refresh_background(&self.shared, &**self.session);
        let id = self.session.id();
        let names = |block: &Block| match block {
            Block::Note { text, .. } => text.contains(id.as_str()),
            _ => false,
        };
        let going = self.going(self.at_work());
        let title = self.session.title();
        going.left(title.as_deref(), standing.empty, own.iter().any(names))
    }

    /// Put `app` up for `next`, and put away the session it takes the place of: that one goes
    /// on where it can, and is closed where it cannot.
    pub(super) fn shows(
        &mut self,
        next: Arc<dyn SessionHandle>,
        mut app: App,
        stream: EventStream,
    ) {
        // What the session on screen says of the others is not heard any more.
        self.give_back_refused();
        // The clipboard was read for this session, and `Enter` pressed in it.
        self.shared.app().stop_reading();
        // The theme is the person's and the process's, not the workspace's: a `/theme`
        // typed in this session is still in force in the one that replaces it.
        app.palette = self.shared.app().palette.clone();
        // Installed before the app goes up, which takes its completion list from
        // whatever is installed.
        if let Some(surfaces) = self.caps.surfaces.as_deref() {
            self.contributed.put_up(&*self.shared, surfaces, &next);
        }
        self.keep_draft();
        let old = std::mem::replace(self.session, next);
        let logged = self.shared.app().logged_end();
        {
            // Read again rather than loaded new, for the app that takes it over: a prompt
            // typed into this session and not yet written to the file is recall the person
            // keeps, and a fresh `History::load()` would drop it.
            let mut shown = self.shared.app();
            let history = std::mem::replace(&mut shown.history, History::at(None));
            shown.history = history.carried();
        }
        self.shared.replace(app);
        self.bring_draft();
        self.go_to_place();
        self.reads(stream);
        // What the other session was asked is no answer of this one.
        self.files = Asking::default();
        self.keep_taken();
        self.stopped = false;
        self.monitor.put_away();
        // Closed once the replacement is up, so nothing running is lost to a switch that
        // served nothing, and the way it ended: a `/new` typed after a turn failed is not
        // that session completing, and its `session.end` hooks are told what happened. A
        // switch that served something is not undone by failing to close what it left.
        let left = Arc::clone(&old);
        let ended = async move { ended_as(&*left, logged).await };
        let sessions = Arc::clone(&self.caps.sessions);
        match old.activity().surfaces {
            Some(_) => self
                .monitor
                .calls
                .leave(old, sessions, EndReason::Completed),
            None => self.monitor.calls.close(old, sessions, ended),
        }
    }

    /// Send `outgoing` to the session on screen, which is where it belongs.
    pub(super) fn send_now(&mut self, outgoing: Outgoing) {
        self.dirty = true;
        // The session took more since, so it did not go with that command.
        self.fell = None;
        match outgoing {
            Outgoing::Prompt(input) => {
                let ticket = self.shared.app().sent(&input);
                self.starts(ticket, input);
            }
            Outgoing::Steer(input) => {
                let ticket = self.shared.app().handing(&input.text);
                self.call(Kind::Ask, |session| async move {
                    let taken = session.steer(input).await;
                    Came::Steered { ticket, taken }
                });
            }
            Outgoing::Again { input, line } => {
                let ticket = self.shared.app().sent_again(line, &input);
                self.starts(ticket, input);
            }
            Outgoing::Shell(command) => self.call(Kind::Shell, |session| async move {
                Came::Shell(session.run_shell(&command).await.map(drop))
            }),
            Outgoing::Turns { turns, line } => {
                // Only one has a place: each goes ahead of the one before it.
                let front = std::mem::take(&mut self.shared.app().front) && turns.len() == 1;
                let keyed = self.shared.app().keyed(&line);
                for turn in turns {
                    let input = Input::new(turn)
                        .with_front(front)
                        .typed_as(&*line)
                        .with_keyed(keyed.clone());
                    let ticket = self.shared.app().sent_by_command(&line, &input);
                    if !self.starts(ticket, input) {
                        break;
                    }
                }
            }
            Outgoing::Skills { input, steer: true } => {
                let ticket = self.shared.app().handing(&input.text);
                let steered = self
                    .monitor
                    .steer(&self.shared, self.session, ticket, input);
                if let Err(error) = steered {
                    self.refuse(ticket, &error, STEER_AGAIN);
                }
            }
            Outgoing::Skills { input, .. } => {
                let ticket = self.shared.app().sent_by_command(&input.text, &input);
                self.starts(ticket, input);
            }
        }
    }

    /// Start a turn on `input`. Says whether it was handed to the session.
    pub(super) fn starts(&mut self, ticket: Ticket, input: Input) -> bool {
        match self.monitor.send(&self.shared, self.session, ticket, input) {
            Ok(()) => {
                self.monitor.watch(Arc::clone(self.session));
                true
            }
            Err(error) => {
                self.refuse(ticket, &error, SEND_AGAIN);
                false
            }
        }
    }
}
