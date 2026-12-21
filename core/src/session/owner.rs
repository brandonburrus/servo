//! The owner's desk: approvals to rerun a refused command and questions the
//! model asks during a call.
//!
//! The two planes share this registry so both resolve and clean up the same
//! way, while their identifiers, maps, and outcomes stay distinct. An answer
//! to a question can never resolve an approval, or the other way around.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{
    ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, CallId, Error, EventPayload,
    QuestionId, QuestionOutcome, QuestionReply, Result,
};
use tokio::sync::oneshot;

use crate::events::Emitter;

pub(crate) struct PendingApproval {
    /// Whether a narrow grant was offered, without which `allow_once` means
    /// nothing.
    offered: bool,
    answer: oneshot::Sender<ApprovalDecision>,
}

/// The requests a session is waiting on, shared with the handle that answers
/// them and with the dispatcher that creates per-call question hosts.
pub(crate) struct OwnerRequests {
    report: Mutex<ApprovalReport>,
    approvals: Mutex<HashMap<ApprovalId, PendingApproval>>,
    questions: Mutex<HashMap<QuestionId, PendingQuestion>>,
}

pub(crate) struct PendingQuestion {
    call_id: CallId,
    choices: Vec<String>,
    multiple: bool,
    allow_blank: bool,
    answer: oneshot::Sender<QuestionReply>,
    /// The outcome the owner resolved with, recorded before the waiter wakes so
    /// a waiter that disappears just after a resolution still records it.
    outcome: Arc<Mutex<Option<QuestionOutcome>>>,
}

/// A session nobody configured asks no one and refuses.
impl Default for OwnerRequests {
    fn default() -> Self {
        Self::new(ApprovalReport {
            asks: false,
            headless: ApprovalPolicy::Never,
        })
    }
}

impl OwnerRequests {
    pub(crate) fn new(report: ApprovalReport) -> Self {
        Self {
            report: Mutex::new(report),
            approvals: Mutex::default(),
            questions: Mutex::default(),
        }
    }

    /// Who answers approvals.
    pub(crate) fn report(&self) -> ApprovalReport {
        *self.report.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Change who answers approvals, for the requests that come after.
    pub(crate) fn set_report(&self, report: ApprovalReport) {
        *self.report.lock().unwrap_or_else(PoisonError::into_inner) = report;
    }

    fn approvals(&self) -> MutexGuard<'_, HashMap<ApprovalId, PendingApproval>> {
        self.approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn questions(&self) -> MutexGuard<'_, HashMap<QuestionId, PendingQuestion>> {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Register one approval request and return the receiver its answer arrives
    /// on.
    pub(crate) fn wait_for(
        &self,
        id: ApprovalId,
        offered: bool,
    ) -> oneshot::Receiver<ApprovalDecision> {
        let (answer, receiver) = oneshot::channel();
        self.approvals()
            .insert(id, PendingApproval { offered, answer });
        receiver
    }

    /// Drop a pending approval after its waiter has stopped reading.
    pub(crate) fn forget_approval(&self, id: &ApprovalId) {
        self.approvals().remove(id);
    }

    /// Answer the approval named `id`, and only that one.
    pub(crate) fn resolve_approval(
        &self,
        id: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Result<()> {
        let mut pending = self.approvals();
        let Some(offered) = pending.get(id).map(|request| request.offered) else {
            return Err(Error::Invalid(format!("no approval {id} is pending")));
        };
        if decision == ApprovalDecision::AllowOnce && !offered {
            return Err(Error::Invalid(format!(
                "approval {id} offers no narrow grant"
            )));
        }
        if let Some(request) = pending.remove(id) {
            // The waiting turn may have just been cancelled.
            let _ = request.answer.send(decision);
        }
        Ok(())
    }

    /// Register one question and return both the receiver of its reply and the
    /// guard that commits its single resolution.
    ///
    /// `release` runs exactly once when the guard settles, releasing any clock
    /// pause the call took for this question.
    #[cfg(test)]
    pub(crate) fn begin_question(
        self: &Arc<Self>,
        id: QuestionId,
        call_id: CallId,
        emitter: Emitter,
        release: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(oneshot::Receiver<QuestionReply>, QuestionAttempt)> {
        self.begin_question_with_choices(id, call_id, Vec::new(), false, false, emitter, release)
    }

    /// Register a question whose answer is restricted to the offered choices.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_question_with_choices(
        self: &Arc<Self>,
        id: QuestionId,
        call_id: CallId,
        choices: Vec<String>,
        multiple: bool,
        allow_blank: bool,
        emitter: Emitter,
        release: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(oneshot::Receiver<QuestionReply>, QuestionAttempt)> {
        let (answer, receiver) = oneshot::channel();
        let outcome = Arc::new(Mutex::new(None));
        let mut pending = self.questions();
        if pending.contains_key(&id) {
            return Err(Error::Invalid(format!("question {id} is already pending")));
        }
        pending.insert(
            id.clone(),
            PendingQuestion {
                call_id,
                choices,
                multiple,
                allow_blank,
                answer,
                outcome: Arc::clone(&outcome),
            },
        );
        Ok((
            receiver,
            QuestionAttempt {
                requests: Arc::clone(self),
                question_id: id,
                emitter,
                outcome,
                requested: false,
                finished: false,
                release,
            },
        ))
    }

    /// Reply to the question named `id`, and only that one.
    pub(crate) fn resolve_question(&self, id: &QuestionId, reply: QuestionReply) -> Result<()> {
        let pending = {
            let mut pending = self.questions();
            let request = pending
                .get(id)
                .ok_or_else(|| Error::Invalid(format!("no question {id} is pending")))?;
            let outcome = match &reply {
                QuestionReply::Answered(answer) => {
                    if !request.choices.is_empty() {
                        return Err(Error::Invalid(
                            "a choice question takes chosen choices".to_owned(),
                        ));
                    }
                    if !request.allow_blank && answer.trim().is_empty() {
                        return Err(Error::Invalid(
                            "a question answer cannot be blank".to_owned(),
                        ));
                    }
                    QuestionOutcome::Answered
                }
                QuestionReply::AnsweredChoices { choices, context } => {
                    if request.choices.is_empty() {
                        return Err(Error::Invalid(
                            "a free-form question takes a free-form answer".to_owned(),
                        ));
                    }
                    if choices.is_empty() {
                        return Err(Error::Invalid(
                            "a choice answer needs at least one choice".to_owned(),
                        ));
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    for choice in choices {
                        if !request.choices.iter().any(|allowed| allowed == choice) {
                            return Err(Error::Invalid(format!(
                                "the answer names a choice that was not offered: {choice}"
                            )));
                        }
                        if !seen.insert(choice) {
                            return Err(Error::Invalid(
                                "a choice answer cannot repeat a choice".to_owned(),
                            ));
                        }
                    }
                    if !request.multiple && choices.len() != 1 {
                        return Err(Error::Invalid(
                            "a single-select question takes exactly one choice".to_owned(),
                        ));
                    }
                    if context
                        .as_deref()
                        .is_some_and(|context| context.trim().is_empty())
                    {
                        return Err(Error::Invalid(
                            "additional context cannot be blank".to_owned(),
                        ));
                    }
                    QuestionOutcome::Answered
                }
                QuestionReply::Declined => QuestionOutcome::Declined,
            };
            *request
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(outcome);
            pending
                .remove(id)
                .expect("the pending question was just found")
        };
        // The waiting call may have just been cancelled.
        let _ = pending.answer.send(reply);
        Ok(())
    }

    /// Close every question a finished call left pending.
    ///
    /// The caller still waiting sees the channel close and resolves it as
    /// cancelled; a question answered just before the call ended stays answered.
    pub(crate) fn cancel_questions_for_call(&self, call_id: &CallId) {
        self.questions()
            .retain(|_, pending| &pending.call_id != call_id);
    }

    /// Close every pending question, as when the session ends.
    pub(crate) fn cancel_all_questions(&self) {
        self.questions().clear();
    }

    /// Number of answers waiting to be read.
    #[cfg(test)]
    pub(crate) fn pending_questions(&self) -> usize {
        self.questions().len()
    }

    /// Number of approvals waiting to be read.
    #[cfg(test)]
    pub(crate) fn pending(
        self: &OwnerRequests,
    ) -> MutexGuard<'_, HashMap<ApprovalId, PendingApproval>> {
        self.approvals()
    }
}

/// One pending question's lifetime.
///
/// The guard removes the pending entry and commits exactly one
/// `question.resolved` outcome. Dropping it before the waiter finishes records
/// [`QuestionOutcome::Cancelled`], covering a disappeared waiter, turn
/// cancellation, and teardown.
pub(crate) struct QuestionAttempt {
    requests: Arc<OwnerRequests>,
    question_id: QuestionId,
    emitter: Emitter,
    outcome: Arc<Mutex<Option<QuestionOutcome>>>,
    requested: bool,
    finished: bool,
    release: Option<Box<dyn FnOnce() + Send>>,
}

impl QuestionAttempt {
    /// Mark that `question.requested` reached the log, so the outcome has a
    /// request to resolve.
    pub(crate) fn mark_requested(&mut self) {
        self.requested = true;
    }

    /// Commit the one outcome this question resolves with.
    pub(crate) fn finish(mut self, outcome: QuestionOutcome) {
        self.settle(outcome);
    }

    fn settle(&mut self, outcome: QuestionOutcome) {
        if self.finished {
            return;
        }
        self.finished = true;
        let outcome = {
            let mut pending = self.requests.questions();
            let outcome = self
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .unwrap_or(outcome);
            pending.remove(&self.question_id);
            outcome
        };
        if let Some(release) = self.release.take() {
            release();
        }
        if self.requested && self.emitter.failure().is_none() {
            self.emitter.commit(EventPayload::QuestionResolved {
                question_id: self.question_id.clone(),
                outcome,
            });
        }
    }
}

impl Drop for QuestionAttempt {
    fn drop(&mut self) {
        self.settle(QuestionOutcome::Cancelled);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use servo_agent_sdk::{ApprovalDecision, ApprovalId, CallId, Event, QuestionId, QuestionReply};

    use super::OwnerRequests;
    use crate::events::DiscardEvents;
    use crate::events::{Emitter, EventSink};

    #[derive(Clone, Default)]
    struct Recorded(std::sync::Arc<StdMutex<Vec<Event>>>);

    impl EventSink for Recorded {
        fn write(&self, event: Event) -> std::io::Result<()> {
            self.0.lock().expect("recorded").push(event);
            Ok(())
        }
    }

    #[test]
    fn a_question_id_cannot_resolve_an_approval() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let _receiver = requests.wait_for(ApprovalId::from("apr_1"), true);

        let refused = requests.resolve_question(
            &QuestionId::from("apr_1"),
            QuestionReply::Answered("yes".to_owned()),
        );

        assert!(refused.is_err());
        assert!(
            requests
                .resolve_approval(&ApprovalId::from("apr_1"), ApprovalDecision::Deny)
                .is_ok()
        );
    }

    #[test]
    fn an_approval_id_cannot_resolve_a_question() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let (_receiver, guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(std::sync::Arc::new(recorded)),
                None,
            )
            .expect("question registers");

        let refused =
            requests.resolve_approval(&ApprovalId::from("q_1"), ApprovalDecision::AllowOnce);

        assert!(refused.is_err());
        assert_eq!(requests.pending_questions(), 1);
        drop(guard);
    }

    #[test]
    fn an_answer_resolves_once_and_an_unknown_one_is_refused() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let (receiver, guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(std::sync::Arc::new(recorded)),
                None,
            )
            .expect("question registers");

        requests
            .resolve_question(&QuestionId::from("q_1"), QuestionReply::Declined)
            .expect("pending");
        assert_eq!(receiver.blocking_recv().unwrap(), QuestionReply::Declined);
        assert!(
            requests
                .resolve_question(&QuestionId::from("q_1"), QuestionReply::Declined)
                .is_err(),
            "already resolved"
        );
        assert!(
            requests
                .resolve_question(&QuestionId::from("q_2"), QuestionReply::Declined)
                .unwrap_err()
                .to_string()
                .contains("no question q_2 is pending")
        );
        assert_eq!(requests.pending_questions(), 0);
        drop(guard);
    }

    #[test]
    fn a_blank_answer_is_not_sent() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let (_receiver, guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(std::sync::Arc::new(DiscardEvents)),
                None,
            )
            .expect("question registers");

        assert!(
            requests
                .resolve_question(
                    &QuestionId::from("q_1"),
                    QuestionReply::Answered(" \n ".to_owned())
                )
                .is_err()
        );
        assert_eq!(requests.pending_questions(), 1);
        drop(guard);
    }

    #[test]
    fn a_free_form_question_refuses_a_choice_reply() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let (_receiver, guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(std::sync::Arc::new(DiscardEvents)),
                None,
            )
            .expect("question registers");

        assert!(
            requests
                .resolve_question(
                    &QuestionId::from("q_1"),
                    QuestionReply::AnsweredChoices {
                        choices: vec!["Yes".to_owned()],
                        context: None,
                    }
                )
                .is_err()
        );
        assert_eq!(requests.pending_questions(), 1);
        drop(guard);
    }

    #[test]
    fn a_choice_question_takes_only_offered_choices_and_respects_multiple() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let (receiver, guard) = requests
            .begin_question_with_choices(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                vec!["Lint".to_owned(), "Tests".to_owned()],
                false,
                false,
                Emitter::new(std::sync::Arc::new(recorded.clone())),
                None,
            )
            .expect("question registers");

        assert!(
            requests
                .resolve_question(
                    &QuestionId::from("q_1"),
                    QuestionReply::Answered("Tests".to_owned())
                )
                .is_err(),
            "a choice question refuses free-form text"
        );
        for (choices, context) in [
            (vec![], None),
            (vec!["Other".to_owned()], None),
            (vec!["Lint".to_owned(), "Tests".to_owned()], None),
            (vec!["Tests".to_owned(), "Tests".to_owned()], None),
            (vec!["Tests".to_owned()], Some("  ".to_owned())),
        ] {
            assert!(
                requests
                    .resolve_question(
                        &QuestionId::from("q_1"),
                        QuestionReply::AnsweredChoices { choices, context }
                    )
                    .is_err(),
                "invalid choice reply"
            );
        }
        let reply = QuestionReply::AnsweredChoices {
            choices: vec!["Tests".to_owned()],
            context: Some("keep both".to_owned()),
        };
        requests
            .resolve_question(&QuestionId::from("q_1"), reply.clone())
            .expect("one offered choice with context");
        assert_eq!(receiver.blocking_recv().unwrap(), reply);
        drop(guard);

        let (receiver, guard) = requests
            .begin_question_with_choices(
                QuestionId::from("q_2"),
                CallId::from("call_1"),
                vec!["Lint".to_owned(), "Tests".to_owned()],
                true,
                false,
                Emitter::new(std::sync::Arc::new(recorded)),
                None,
            )
            .expect("question registers");
        let reply = QuestionReply::AnsweredChoices {
            choices: vec!["Lint".to_owned(), "Tests".to_owned()],
            context: None,
        };
        requests
            .resolve_question(&QuestionId::from("q_2"), reply.clone())
            .expect("both choices");
        assert_eq!(receiver.blocking_recv().unwrap(), reply);
        drop(guard);
    }

    #[test]
    fn a_multi_choice_question_requires_a_unique_nonempty_selection() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let (receiver, guard) = requests
            .begin_question_with_choices(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                vec!["Lint".to_owned(), "Tests".to_owned()],
                true,
                false,
                Emitter::new(std::sync::Arc::new(recorded)),
                None,
            )
            .expect("question registers");

        for choices in [
            vec![],
            vec!["Lint".to_owned(), "Lint".to_owned()],
            vec!["Other".to_owned()],
        ] {
            assert!(
                requests
                    .resolve_question(
                        &QuestionId::from("q_1"),
                        QuestionReply::AnsweredChoices {
                            choices,
                            context: None,
                        }
                    )
                    .is_err(),
                "invalid multi-select reply"
            );
        }
        let reply = QuestionReply::AnsweredChoices {
            choices: vec!["Tests".to_owned()],
            context: Some("only once".to_owned()),
        };
        requests
            .resolve_question(&QuestionId::from("q_1"), reply.clone())
            .expect("one choice is valid for multi-select");
        assert_eq!(receiver.blocking_recv().unwrap(), reply);
        drop(guard);
    }

    #[test]
    fn a_duplicate_pending_question_id_is_refused_without_losing_the_first() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let (first_receiver, first_guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(std::sync::Arc::new(recorded.clone())),
                None,
            )
            .expect("first question registers");

        let refused = requests.begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_2"),
            Emitter::new(std::sync::Arc::new(recorded)),
            None,
        );
        assert!(refused.is_err());
        let message = refused.err().expect("refused").to_string();
        assert!(
            message.contains("question q_1 is already pending"),
            "{message}"
        );
        assert_eq!(requests.pending_questions(), 1);

        requests
            .resolve_question(
                &QuestionId::from("q_1"),
                QuestionReply::Answered("first".to_owned()),
            )
            .expect("original waiter remains pending");
        assert_eq!(
            first_receiver.blocking_recv().unwrap(),
            QuestionReply::Answered("first".to_owned())
        );
        drop(first_guard);
        assert_eq!(requests.pending_questions(), 0);
    }

    #[test]
    fn an_answer_resolved_before_the_guard_settles_is_not_overwritten_by_cancellation() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let requests = Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let releases = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&releases);
        let (receiver, mut guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(Arc::new(recorded.clone())),
                Some(Box::new(move || {
                    counter.fetch_add(1, Ordering::SeqCst);
                })),
            )
            .expect("question registers");
        guard.mark_requested();

        requests
            .resolve_question(
                &QuestionId::from("q_1"),
                QuestionReply::Answered("done".to_owned()),
            )
            .expect("resolve");
        // The waiter is dropped without reading the reply after resolution.
        drop(receiver);
        drop(guard);

        assert_eq!(releases.load(Ordering::SeqCst), 1);
        assert_eq!(requests.pending_questions(), 0);
        let events = recorded.0.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0].payload,
            servo_agent_sdk::EventPayload::QuestionResolved {
                outcome: servo_agent_sdk::QuestionOutcome::Answered,
                ..
            }
        ));
    }

    #[test]
    fn cancelling_a_call_removes_only_that_calls_unanswered_questions() {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let call = CallId::from("call_1");
        let other = CallId::from("call_2");
        let (first_receiver, mut first) = requests
            .begin_question(
                QuestionId::from("q_1"),
                call.clone(),
                Emitter::new(std::sync::Arc::new(recorded.clone())),
                None,
            )
            .expect("first registers");
        let (_answered_receiver, mut answered) = requests
            .begin_question(
                QuestionId::from("q_2"),
                call.clone(),
                Emitter::new(std::sync::Arc::new(recorded.clone())),
                None,
            )
            .expect("second registers");
        let (_other_receiver, mut other_guard) = requests
            .begin_question(
                QuestionId::from("q_3"),
                other,
                Emitter::new(std::sync::Arc::new(recorded)),
                None,
            )
            .expect("other registers");
        first.mark_requested();
        answered.mark_requested();
        other_guard.mark_requested();

        requests
            .resolve_question(&QuestionId::from("q_2"), QuestionReply::Declined)
            .expect("answered before the call ended");
        answered.finish(servo_agent_sdk::QuestionOutcome::Cancelled);

        requests.cancel_questions_for_call(&call);

        assert!(first_receiver.blocking_recv().is_err());
        first.finish(servo_agent_sdk::QuestionOutcome::Answered);
        assert_eq!(
            requests.pending_questions(),
            1,
            "other call remains pending"
        );
        drop(other_guard);
    }

    #[test]
    fn dropping_a_question_cancels_it_and_releases_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let requests = Arc::new(OwnerRequests::default());
        let recorded = Recorded::default();
        let releases = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&releases);
        let (_receiver, mut guard) = requests
            .begin_question(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                Emitter::new(Arc::new(recorded.clone())),
                Some(Box::new(move || {
                    counter.fetch_add(1, Ordering::SeqCst);
                })),
            )
            .expect("question registers");
        guard.mark_requested();

        drop(guard);

        assert_eq!(releases.load(Ordering::SeqCst), 1);
        assert_eq!(requests.pending_questions(), 0);
        let events = recorded.0.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0].payload,
            servo_agent_sdk::EventPayload::QuestionResolved {
                outcome: servo_agent_sdk::QuestionOutcome::Cancelled,
                ..
            }
        ));
    }
}
