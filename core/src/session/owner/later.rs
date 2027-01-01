//! Questions that wait while the model goes on with its work.
//!
//! No call waits for one, so nothing that ends does: a call, a turn, an interrupt, or the
//! session, which has it again once it is resumed. It ends with an answer, a refusal, or the
//! model taking it back.

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::{
    CommittedPayload, Error, Event, EventPayload, LateAnswer, QuestionId, QuestionOutcome,
    QuestionReply, QuestionRequest, Result,
};
use tokio_util::task::AbortOnDropHandle;

use super::waiting::Waiting;
use super::{Nobody, OwnerRequests, Takes};
use crate::agents::{Mail, Said};
use crate::events::Emitter;
use crate::plugins::RedactionBoundary;

/// How many can wait.
pub(crate) const MOST_WAITING: usize = 3;

/// Where one is recorded, and how what the owner says reaches the model.
#[derive(Clone)]
pub(crate) struct LaterDesk {
    pub(crate) emitter: Emitter,
    pub(crate) mail: Mail,
    pub(crate) redaction: Option<RedactionBoundary>,
}

/// One that waits.
struct Later {
    request: QuestionRequest,
    takes: Takes,
    desk: LaterDesk,
    /// Refuses it when nobody comes for as long as it may wait.
    _watch: AbortOnDropHandle<()>,
}

#[derive(Default)]
pub(super) struct Held {
    waiting: HashMap<QuestionId, Later>,
    /// How many the model took back since the owner last said something. They count as
    /// waiting, or it could go on asking.
    taken_back: usize,
    /// What became of those that no longer wait.
    ended: HashMap<QuestionId, QuestionOutcome>,
    /// The session is over.
    is_closed: bool,
}

/// What became of a question that waited.
enum Settled {
    By(QuestionReply),
    Nobody,
}

/// What the log says of them, for a session that is resumed.
#[derive(Clone, Debug, Default)]
pub(crate) struct LaterLog {
    waiting: Vec<(QuestionId, QuestionRequest)>,
    /// What the model has not been told.
    owed: Vec<Said>,
    taken_back: usize,
    ended: HashMap<QuestionId, QuestionOutcome>,
}

impl LaterLog {
    pub(crate) fn read(events: &[Event]) -> Self {
        let mut log = Self::default();
        for event in events {
            log.apply(&event.payload);
        }
        log
    }

    fn apply(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::UserMessage { .. } => self.taken_back = 0,
            EventPayload::QuestionAnswered { question_id, .. } => {
                self.owed.retain(|said| said.question_id != *question_id);
            }
            EventPayload::QuestionResolved {
                question_id,
                outcome,
                said,
            } => {
                if *outcome == QuestionOutcome::Answered {
                    self.taken_back = 0;
                }
                let at = self.waiting.iter().position(|(id, _)| id == question_id);
                let Some(at) = at else {
                    return;
                };
                self.waiting.remove(at);
                self.ended.insert(question_id.clone(), *outcome);
                self.taken_back += usize::from(*outcome == QuestionOutcome::Withdrawn);
                self.owed.extend(said.as_deref().map(|said| Said {
                    question_id: question_id.clone(),
                    said: said.clone(),
                    // The owner opened the session again, and says what comes next.
                    wakes: false,
                }));
            }
            _ => {
                let asked = QuestionRequest::recorded(payload);
                self.waiting.extend(asked.filter(|(_, asked)| asked.later));
            }
        }
    }
}

/// `request` in full, as the reviewer reads what the model asked.
fn words(request: &QuestionRequest) -> String {
    if request.steps.is_empty() {
        return request.question.clone();
    }
    let steps = request.steps.iter();
    let steps = steps.map(|step| format!("[{}]\n{}", step.title, step.question));
    steps.collect::<Vec<_>>().join("\n\n")
}

fn late_answer(id: &QuestionId, request: &QuestionRequest, settled: &Settled) -> LateAnswer {
    let asked = &request.question;
    let answer = match settled {
        Settled::By(reply) => crate::ask_user::answer_of(request, reply),
        Settled::Nobody => None,
    };
    let content = match (settled, &answer) {
        (_, Some(answer)) => {
            format!("The user answered your question {id}, \"{asked}\":\n\n{answer}")
        }
        (Settled::Nobody, None) => format!(
            "Your question {id}, \"{asked}\", has no answer: {}.",
            Nobody::WHY
        ),
        (Settled::By(_), None) => {
            format!("The user declined to answer your question {id}, \"{asked}\".")
        }
    };
    let title = match request.steps.is_empty() {
        true => request.title.clone(),
        false => Some(asked.clone()),
    };
    let said = LateAnswer::new(content, words(request), title, answer);
    match settled {
        Settled::Nobody => said.unattended(),
        Settled::By(_) => said,
    }
}

impl OwnerRequests {
    fn later(&self) -> MutexGuard<'_, Held> {
        self.later.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether one waits for the owner.
    pub(crate) fn has_waiting(&self) -> bool {
        !self.later().waiting.is_empty()
    }

    /// The owner said something, so what the model took back before no longer counts.
    pub(crate) fn owner_spoke(&self) {
        self.later().taken_back = 0;
    }

    /// Ask `request` as `id` without waiting for the answer. `requested` is its record.
    pub(crate) fn ask_later(
        self: &Arc<Self>,
        id: QuestionId,
        request: QuestionRequest,
        requested: CommittedPayload,
        desk: LaterDesk,
    ) -> Result<()> {
        let mut held = self.later();
        if held.is_closed {
            return Err(Error::Invalid("the session is over".to_owned()));
        }
        if held.waiting.len() + held.taken_back >= MOST_WAITING {
            return Err(Error::Invalid(format!(
                "{MOST_WAITING} questions wait for the user already. Go on without the answer, \
                 or ask without --later."
            )));
        }
        if self.unanswered() {
            return Err(Error::Invalid(Nobody::WHY.to_owned()));
        }
        // With the lock held, so that nobody answers it before the log has it.
        desk.emitter.commit(requested);
        if desk.emitter.failure().is_some() {
            return Err(Error::Invalid(
                "the session log cannot record a question".to_owned(),
            ));
        }
        self.put(&mut held, id, request, desk);
        Ok(())
    }

    /// Go on with what a session that was resumed still has.
    pub(crate) fn take_up(self: &Arc<Self>, log: LaterLog, desk: &LaterDesk) {
        let mut held = self.later();
        held.taken_back = log.taken_back;
        held.ended = log.ended;
        for (id, request) in log.waiting {
            self.put(&mut held, id, request, desk.clone());
        }
        drop(held);
        for said in log.owed {
            drop(desk.mail.say(said));
        }
    }

    fn put(
        self: &Arc<Self>,
        held: &mut Held,
        id: QuestionId,
        request: QuestionRequest,
        desk: LaterDesk,
    ) {
        let later = Later {
            takes: Takes::of(&request),
            request,
            desk,
            _watch: self.watch(id.clone()),
        };
        held.waiting.insert(id, later);
    }

    /// Refuse the question `id` when nobody comes for as long as it may wait.
    fn watch(self: &Arc<Self>, id: QuestionId) -> AbortOnDropHandle<()> {
        let owner = Arc::clone(self);
        AbortOnDropHandle::new(tokio::spawn(async move {
            let request = Waiting::Question(&id);
            let mut patience = owner.patience.subscribe();
            // A run that has no question wait has none of those from before it wait either.
            while !owner.never_waits() {
                tokio::select! {
                    biased;
                    _ = patience.changed() => {}
                    () = owner.patience_ends(request) => break,
                }
            }
            owner.refuse(request);
        }))
    }

    /// Give the question `id` the owner's `reply`. `None` when none waits by that name.
    pub(super) fn resolve_later(
        &self,
        id: &QuestionId,
        reply: QuestionReply,
    ) -> Option<Result<()>> {
        let mut held = self.later();
        let later = held.waiting.get(id)?;
        let reply = later.takes.as_offered(reply);
        // It has no call that could be stopped, so there is nothing to cancel.
        let outcome = match reply {
            QuestionReply::Cancelled => {
                return Some(Err(Error::Invalid(format!(
                    "question {id} waits for no command"
                ))));
            }
            _ => match later.takes.check(&reply) {
                Ok(outcome) => outcome,
                Err(error) => return Some(Err(error)),
            },
        };
        // A surface that has no way to ask says nothing for the owner.
        let settled = match reply {
            QuestionReply::Unavailable => Settled::Nobody,
            reply => Settled::By(reply),
        };
        Some(held.settle(id, outcome, &settled))
    }

    /// Refuse the question `id`, if it waits, because nobody is there.
    pub(super) fn refuse_later(&self, id: &QuestionId) {
        let mut held = self.later();
        if held.waiting.contains_key(id) {
            // A log that fails says so elsewhere.
            let _ = held.settle(id, QuestionOutcome::Declined, &Settled::Nobody);
        }
    }

    /// Take the question `id` back, or say what became of it. `None` when none waited by
    /// that name.
    pub(crate) fn take_back(&self, id: &QuestionId) -> Option<QuestionOutcome> {
        let mut held = self.later();
        let Some(later) = held.waiting.remove(id) else {
            return held.ended.get(id).copied();
        };
        let outcome = QuestionOutcome::Withdrawn;
        held.taken_back += 1;
        held.ended.insert(id.clone(), outcome);
        later
            .desk
            .emitter
            .commit(CommittedPayload::QuestionResolved {
                question_id: id.clone(),
                outcome,
                said: None,
            });
        Some(outcome)
    }

    /// Take no other and answer none any more, because the session ends. The log keeps
    /// those that wait open, for whoever resumes it.
    pub(super) fn close_later(&self) {
        let mut held = self.later();
        held.is_closed = true;
        held.waiting.clear();
    }
}

impl Held {
    /// Record how the question `id` ended, and leave it for the model. The lock is held
    /// until the log has it, so that nobody takes back what has an answer.
    fn settle(
        &mut self,
        id: &QuestionId,
        outcome: QuestionOutcome,
        settled: &Settled,
    ) -> Result<()> {
        let gone = || Error::Invalid(format!("no question {id} is pending"));
        let later = self.waiting.remove(id).ok_or_else(gone)?;
        let mut said = late_answer(id, &later.request, settled);
        if let Some(pass) = later
            .desk
            .redaction
            .as_ref()
            .and_then(RedactionBoundary::pass)
        {
            pass.text(&mut said.content);
            if let Some(answer) = &mut said.answer {
                pass.text(answer);
            }
        }
        later
            .desk
            .emitter
            .commit(CommittedPayload::QuestionResolved {
                question_id: id.clone(),
                outcome,
                said: Some(Box::new(said.clone())),
            });
        if later.desk.emitter.failure().is_some() {
            return Err(Error::Other(
                "the session log cannot record the answer".to_owned(),
            ));
        }
        if matches!(settled, Settled::By(_)) {
            self.taken_back = 0;
        }
        self.ended.insert(id.clone(), outcome);
        // Only an answer is worth a turn of its own.
        let wakes = outcome == QuestionOutcome::Answered;
        drop(later.desk.mail.say(Said {
            question_id: id.clone(),
            said,
            wakes,
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
