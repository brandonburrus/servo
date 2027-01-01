//! What a person does with the messages that wait: opens one in the prompt, sends it again,
//! or drops them.
//!
//! The session is the only one that knows what waits, and another terminal can be faster, so
//! it is asked beside the loop for each message by its name. A message that it does not give
//! up is looked for in its list, which tells one that is gone from one that stays.

use std::future::Future;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Delivery, Error, Input, QueueId, Result, SessionHandle, TurnId, WatchFrom,
};
use tokio::time::Instant;

use super::placing::Outgoing;
use super::{Attended, QUIET};
use crate::app::editing::Ask;
use crate::calls::{Came, Kind};
use crate::queue::{End, Found, Ticket};

/// A key that was pressed for a message, and is not done yet. Another one meanwhile is let go.
pub(super) enum Pressed {
    /// It waits until then for the lines that show to be in the list of the session: the
    /// person means what they see.
    Waits(Box<Ask>, Instant),
    /// This message was asked for, which the session may have given up by now.
    Takes(Found),
}

/// Why the session did not do with a message what it was asked to.
pub(crate) enum Refusal {
    /// It does not wait any more.
    Gone,
    /// It is still where it was.
    Stays(Error),
}

/// What the session answered about messages that wait.
pub(crate) enum Answer {
    /// The message that a key opens, for this end.
    Opened {
        found: Found,
        end: End,
        taken: std::result::Result<Input, Refusal>,
    },
    /// The unsent message that is open and was changed.
    Taken {
        found: Found,
        taken: std::result::Result<Input, Refusal>,
    },
    /// The unsent message that was sent as it is.
    Sent {
        ticket: Ticket,
        found: Found,
        sent: std::result::Result<TurnId, Refusal>,
    },
    Dropped {
        dropped: Vec<Found>,
        refused: Vec<Refusal>,
    },
}

/// What `asked` of `session` about the message `id` came to.
async fn of<T>(
    session: &dyn SessionHandle,
    id: &QueueId,
    asked: impl Future<Output = Result<T>>,
) -> std::result::Result<T, Refusal> {
    let error = match asked.await {
        Ok(done) => return Ok(done),
        Err(error) => error,
    };
    let gone = session
        .watch(WatchFrom::Newest(1))
        .await
        .is_ok_and(|watched| {
            let queued = watched.moment.queue.iter().map(|waits| &waits.id);
            let unsent = watched.moment.unsent.iter().map(|left| &left.id);
            !queued.chain(unsent).any(|listed| listed == id)
        });
    Err(match gone {
        true => Refusal::Gone,
        false => Refusal::Stays(error),
    })
}

impl Attended<'_> {
    /// Do what the person decided about messages that wait.
    pub(super) fn decide(&mut self, ask: Ask) {
        self.dirty = true;
        match ask {
            Ask::Edit(_) | Ask::Clear => {
                if self.shown.pressed.is_none() {
                    self.shown.pressed =
                        Some(Pressed::Waits(Box::new(ask), Instant::now() + QUIET));
                    self.follow_queue();
                }
            }
            // It was this session's already, so nobody is asked where that belongs.
            Ask::PutBack {
                input,
                line,
                mentions,
            } => self.send_with(
                Outgoing::Again {
                    input: *input,
                    line,
                },
                mentions,
            ),
            Ask::Send(found) => {
                let ticket = self.shared.app().sent_after_all(&found);
                self.call(Kind::Ask, |session| async move {
                    let sent = of(&*session, &found.id, session.send_unsent(&found.id)).await;
                    Came::Queue(Box::new(Answer::Sent {
                        ticket,
                        found,
                        sent,
                    }))
                });
                self.monitor.watch(Arc::clone(self.session));
            }
            // A second `Enter` finds it taken already.
            Ask::Take(found) if !matches!(self.shown.pressed, Some(Pressed::Takes(_))) => {
                self.shown.pressed = Some(Pressed::Takes(found.clone()));
                self.call(Kind::Ask, |session| async move {
                    let taken = of(&*session, &found.id, session.take_queued(&found.id)).await;
                    Came::Queue(Box::new(Answer::Taken { found, taken }))
                });
            }
            Ask::Take(_) => {}
            Ask::Drop(found) => self.drops(vec![found]),
        }
    }

    /// Do what a key was pressed for, once every line that shows is in the session's list or
    /// had the time to be.
    pub(super) fn follow_queue(&mut self) {
        let Some(Pressed::Waits(_, until)) = &self.shown.pressed else {
            return;
        };
        if self.shared.app().queue.expects() && Instant::now() < *until {
            return;
        }
        let Some(Pressed::Waits(ask, _)) = self.shown.pressed.take() else {
            return;
        };
        self.dirty = true;
        match *ask {
            Ask::Edit(end) => self.edits(end),
            _ => {
                let found = self.shared.app().droppable();
                match found.is_empty() {
                    true => self.not_yet(),
                    false => self.drops(found),
                }
            }
        }
    }

    fn edits(&mut self, end: End) {
        let found = self.shared.app().next_to_open(end);
        let Some(found) = found else {
            return self.not_yet();
        };
        let back = self.shared.app().put_back(true);
        if let Some(back) = back {
            self.decide(back);
        }
        if found.unsent {
            return self.shared.app().open_left(found);
        }
        self.shown.pressed = Some(Pressed::Takes(found.clone()));
        self.call(Kind::Ask, |session| async move {
            let taken = of(&*session, &found.id, session.take_queued(&found.id)).await;
            Came::Queue(Box::new(Answer::Opened { found, end, taken }))
        });
    }

    /// Let go of the key that is not done yet, for there is no prompt any more to open its
    /// message in. The words of one that was asked for are kept to be recalled: the session
    /// may not have it any more, and what it answers comes too late.
    pub(super) fn keep_taken(&mut self) {
        if let Some(Pressed::Takes(found)) = self.shown.pressed.take() {
            self.shared.app().recall(&found.typed().text);
        }
    }

    /// Nothing was found for a key. That is only news when a line shows.
    fn not_yet(&self) {
        let mut app = self.shared.app();
        if app.queue.expects() && app.open_message().is_none() {
            app.feedback("The session has not taken that message yet");
        }
    }

    fn drops(&mut self, found: Vec<Found>) {
        self.call(Kind::Ask, |session| async move {
            let (mut dropped, mut refused) = (Vec::new(), Vec::new());
            for found in found {
                match of(&*session, &found.id, session.drop_queued(&found.id)).await {
                    Ok(()) => dropped.push(found),
                    Err(refusal) => refused.push(refusal),
                }
            }
            Came::Queue(Box::new(Answer::Dropped { dropped, refused }))
        });
    }

    /// Take in what the session answered, which is the one on screen if it is `shown`.
    pub(super) fn decided(&mut self, answer: Answer, shown: bool) {
        self.dirty = true;
        if !shown {
            // A message that was taken from it is nowhere else.
            if let Answer::Opened {
                taken: Ok(input), ..
            }
            | Answer::Taken {
                taken: Ok(input), ..
            } = answer
            {
                let mut app = self.shared.app();
                app.has_no_place(&input.text, Some("another session is open"));
            }
            return;
        }
        match answer {
            Answer::Opened { found, end, taken } => {
                self.shown.pressed = None;
                let mut app = self.shared.app();
                match taken {
                    Ok(input) => app.open_queued(&found, input, end),
                    Err(Refusal::Gone) => app.gone(),
                    Err(Refusal::Stays(_)) if found.files > 0 => app.feedback(
                        "That message stays in the queue: its files cannot be brought into the prompt",
                    ),
                    Err(Refusal::Stays(error)) => app.warning(
                        format!("That message stays in the queue: {error}"),
                        "press the key again to try once more",
                    ),
                }
            }
            Answer::Taken { found, taken } => {
                self.shown.pressed = None;
                let mut app = self.shared.app();
                match taken {
                    Ok(input) => self.shown.enter_again = app.taken_to_send(input),
                    Err(Refusal::Gone) => {
                        app.put_back(true);
                        app.gone();
                    }
                    Err(Refusal::Stays(error)) => {
                        let why = match found.files {
                            0 => error.to_string(),
                            _ => "its files cannot be read here".to_owned(),
                        };
                        app.warning(
                            format!("The changed message was not sent: {why}"),
                            "undo the change to send it as it was, or send it empty to drop it",
                        );
                    }
                }
            }
            Answer::Sent {
                ticket,
                found,
                sent,
            } => {
                let mut app = self.shared.app();
                let error = match sent {
                    Ok(turn) => {
                        app.answered(ticket, &Delivery::Queued(turn));
                        return;
                    }
                    Err(refusal) => refusal,
                };
                app.queue.taken_back(ticket);
                match error {
                    // It waits where it did, and the dock says so.
                    Refusal::Stays(_) if self.shown.stopped => {}
                    Refusal::Gone => {
                        app.recall(&found.typed().text);
                        app.gone();
                    }
                    Refusal::Stays(error) if found.files > 0 && app.open_message().is_none() => {
                        app.offer_to_drop(found, error.to_string());
                    }
                    Refusal::Stays(error) => {
                        let hint = crate::error_hint::hint(
                            &error,
                            "the message is still there; check the session is running, then send it again",
                        );
                        app.report(error.to_string(), hint);
                    }
                }
            }
            Answer::Dropped { dropped, refused } => {
                let mut app = self.shared.app();
                let none = dropped.is_empty();
                if !none {
                    let texts = dropped.iter().map(|found| found.typed().text);
                    app.dropped(&texts.collect::<Vec<_>>());
                }
                let stays = refused.into_iter().find_map(|refusal| match refusal {
                    Refusal::Stays(error) => Some(error),
                    Refusal::Gone => None,
                });
                match stays {
                    Some(error) => app.report(
                        format!("a message could not be dropped: {error}"),
                        "it still waits; check the session is running, then try again",
                    ),
                    None if none => app.gone(),
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
