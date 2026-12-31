//! The owner's desk: approvals to rerun a refused command, permission to run one
//! at all, and questions the model asks during a call.
//!
//! The planes share this registry so they resolve and clean up the same way,
//! while their identifiers, maps, and outcomes stay distinct. An answer to a
//! question can never resolve an approval or a permission, or the other way
//! around.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use servo_agent_sdk::{
    ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, CallId, CommittedPayload, Error,
    GrantDecision, GrantId, OnAsk, OwnerNeed, OwnerNews, PermissionAnswer, PermissionId,
    PermissionItem, PermissionPattern, QuestionId, QuestionOutcome, QuestionReply, QuestionRequest,
    Result, RunTerms, display_safe,
};
use tokio::sync::oneshot;

use crate::attention::Attention;
use crate::events::Emitter;
use crate::permissions::Allowed;

pub(in crate::session) mod asking;
pub(super) mod waiting;

use waiting::Watched;
pub(crate) use waiting::{Waited, Waiting};

/// Nobody was there to answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Nobody;

impl Nobody {
    /// Why a request is refused then, as the model is told.
    pub(crate) const WHY: &str = "nobody is there to answer";
}

/// What became of a request: what the owner said, or a refusal because they were not there.
pub(crate) type Answer<T> = std::result::Result<T, Nobody>;

pub(crate) struct PendingApproval {
    /// Whether a narrow grant was offered, without which `allow_once` means
    /// nothing.
    offered: bool,
    /// Whether running with no sandbox is on offer.
    unsandboxed: bool,
    answer: oneshot::Sender<Answer<ApprovalDecision>>,
}

impl PendingApproval {
    fn refuse(self) {
        let _ = self.answer.send(Err(Nobody));
    }
}

pub(crate) struct PendingPermission {
    /// What it asks about, as the owner is shown it.
    items: Vec<PermissionItem>,
    /// Whether the whole line could be read.
    readable: bool,
    answer: oneshot::Sender<Answer<Given>>,
}

impl PendingPermission {
    fn refuse(self) {
        let _ = self.answer.send(Err(Nobody));
    }

    /// Refuse what the owner could not be offered for question `id`: a glob for more
    /// than it asks about, of another kind, or where none can describe it.
    fn check(&self, id: &PermissionId, patterns: &[PermissionPattern], always: bool) -> Result<()> {
        let refused = |problem: String| Err(Error::Invalid(problem));
        let memorable = self.readable && self.items.iter().all(|item| item.suggested.is_some());
        if !memorable || patterns.is_empty() {
            return refused(format!(
                "permission {id} can only be refused or allowed once"
            ));
        }
        for pattern in patterns {
            Allowed::read(pattern)?;
        }
        if always && !self.items.iter().all(PermissionItem::can_be_always) {
            return refused(format!("an allow entry would not settle permission {id}"));
        }
        if patterns.len() > self.items.len() {
            return refused(format!(
                "there are more globs than permission {id} asks about"
            ));
        }
        for pattern in patterns {
            let asked =
                |item: &PermissionItem| item.kind == pattern.kind && item.access == pattern.access;
            if !self.items.iter().any(asked) {
                return refused(format!(
                    "permission {id} does not ask what the {} glob {:?} would allow",
                    pattern.kind.as_str(),
                    pattern.pattern
                ));
            }
        }
        Ok(())
    }
}

/// The one answer a permission question was given.
#[derive(Debug)]
pub(crate) struct Given {
    pub(crate) answer: PermissionAnswer,
    /// For an "always" whose entries are only being written now: says when they are in
    /// the config, and is dropped without a word when they are not going to be.
    pub(crate) entries: Option<oneshot::Receiver<()>>,
}

/// What the run at work says of questions, which goes before the user's config.
#[derive(Clone, Copy, Debug, Default)]
struct RunSays {
    on_ask: Option<OnAsk>,
    /// Whether it has answered already what a command wants past the sandbox.
    approves: bool,
    /// How long a question may wait, whoever is there.
    ask_timeout: Option<Duration>,
}

/// The requests a session is waiting on, shared with the handle that answers
/// them and with the dispatcher that creates per-call question hosts.
pub(crate) struct OwnerRequests {
    report: Mutex<ApprovalReport>,
    run: Mutex<RunSays>,
    approvals: Mutex<HashMap<ApprovalId, PendingApproval>>,
    permissions: Mutex<HashMap<PermissionId, PendingPermission>>,
    grants: Mutex<HashMap<GrantId, PendingGrant>>,
    questions: Mutex<HashMap<QuestionId, PendingQuestion>>,
    /// The questions whose end is not in the log yet. `None` once the session ends.
    unsettled: Mutex<Option<Vec<Weak<QuestionRecord>>>>,
    /// How the owner is told that one waits, and the ones they were told of.
    attention: OnceLock<Attention>,
    told: Mutex<HashSet<String>>,
    /// Whether the owner is gone, so that whatever is asked is refused. Read with the lock
    /// of the map a request is put into, after that: it is refused by whoever put it there,
    /// or by [`nobody_answers`](Self::nobody_answers), which reads the map after this is set.
    nobody: AtomicBool,
    /// Says who is there, for a session whose terminals come and go.
    watched: OnceLock<Watched>,
    /// How long questions have waited.
    waited: Arc<Waited>,
}

pub(crate) struct PendingQuestion {
    call_id: CallId,
    choices: Vec<String>,
    multiple: bool,
    allow_blank: bool,
    own_words: bool,
    /// The ids of the answers of its review, when it has one.
    review: Option<Vec<String>>,
    /// Whether the answer is a secret.
    secret: bool,
    answer: oneshot::Sender<Answer<QuestionReply>>,
    /// The outcome the owner resolved with, recorded before the waiter wakes so
    /// a waiter that disappears just after a resolution still records it.
    outcome: Arc<Mutex<Option<QuestionOutcome>>>,
}

pub(crate) struct PendingGrant {
    answer: oneshot::Sender<Answer<GrantDecision>>,
}

impl PendingGrant {
    fn refuse(self) {
        let _ = self.answer.send(Err(Nobody));
    }
}

impl PendingQuestion {
    fn refuse(self) {
        *self.outcome.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(QuestionOutcome::Declined);
        let _ = self.answer.send(Err(Nobody));
    }
}

/// A session nobody configured asks no one and refuses.
impl Default for OwnerRequests {
    fn default() -> Self {
        Self::new(ApprovalReport::new(ApprovalPolicy::Never))
    }
}

impl OwnerRequests {
    pub(crate) fn new(report: ApprovalReport) -> Self {
        Self {
            report: Mutex::new(report),
            run: Mutex::default(),
            approvals: Mutex::default(),
            permissions: Mutex::default(),
            grants: Mutex::default(),
            questions: Mutex::default(),
            unsettled: Mutex::new(Some(Vec::new())),
            attention: OnceLock::new(),
            told: Mutex::default(),
            nobody: AtomicBool::new(false),
            watched: OnceLock::new(),
            waited: Arc::default(),
        }
    }

    /// Refuse what waits for the owner and whatever else they are asked, as they would have,
    /// until this is taken back.
    pub(crate) fn nobody_answers(&self, nobody: bool) {
        self.nobody.store(nobody, Ordering::SeqCst);
        if !nobody {
            return;
        }
        for (_, request) in self.approvals().drain() {
            request.refuse();
        }
        for (_, request) in self.permissions().drain() {
            request.refuse();
        }
        for (_, request) in self.grants().drain() {
            request.refuse();
        }
        for (_, request) in self.questions().drain() {
            request.refuse();
        }
    }

    fn unanswered(&self) -> bool {
        self.nobody.load(Ordering::SeqCst)
    }

    /// Who answers approvals.
    pub(crate) fn report(&self) -> ApprovalReport {
        self.report
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Change who answers approvals, for the requests that come after.
    pub(crate) fn set_report(&self, report: ApprovalReport) {
        *self.report.lock().unwrap_or_else(PoisonError::into_inner) = report;
    }

    /// Have what `terms` say of questions go before the user's config. Terms that say
    /// nothing give that its say back.
    pub(crate) fn hold_to(&self, terms: &RunTerms) {
        *self.run.lock().unwrap_or_else(PoisonError::into_inner) = RunSays {
            on_ask: terms.on_ask,
            approves: terms.approve.is_some(),
            ask_timeout: terms.ask_timeout_ms.map(Duration::from_millis),
        };
    }

    fn run_says(&self) -> RunSays {
        *self.run.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the run at work has no question wait for anybody.
    pub(crate) fn never_waits(&self) -> bool {
        !matches!(self.run_says().on_ask, None | Some(OnAsk::Wait))
    }

    /// Whether a command that wants past the sandbox waits for somebody to allow it.
    pub(crate) fn asks_about_sandbox(&self) -> bool {
        self.asks_now() && !self.run_says().approves
    }

    /// Whether a question that is asked now waits for somebody to answer it.
    pub(crate) fn asks_now(&self) -> bool {
        self.report().asks && !self.never_waits()
    }

    /// Have the owner told through `attention` that something waits for them.
    pub(crate) fn tell_through(&self, attention: Attention) {
        let _ = self.attention.set(attention);
    }

    /// Tell the owner that the question `id` waits for them, once.
    pub(crate) fn waits(&self, id: &impl fmt::Display, need: OwnerNeed) {
        if self.unanswered() {
            return;
        }
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        if !told.insert(id.to_string()) {
            return;
        }
        if let Some(attention) = self.attention.get() {
            attention.needs_you(need);
        }
    }

    /// Tell the owner something that waits for no answer.
    pub(crate) fn news(&self, news: OwnerNews) {
        if let Some(attention) = self.attention.get() {
            attention.news(news);
        }
    }

    fn approvals(&self) -> MutexGuard<'_, HashMap<ApprovalId, PendingApproval>> {
        self.approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn grants(&self) -> MutexGuard<'_, HashMap<GrantId, PendingGrant>> {
        self.grants.lock().unwrap_or_else(PoisonError::into_inner)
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
        unsandboxed: bool,
    ) -> oneshot::Receiver<Answer<ApprovalDecision>> {
        let (answer, receiver) = oneshot::channel();
        let request = PendingApproval {
            offered,
            unsandboxed,
            answer,
        };
        let mut pending = self.approvals();
        if self.unanswered() {
            request.refuse();
        } else {
            pending.insert(id, request);
        }
        receiver
    }

    /// Answer the approval named `id`, and only that one.
    pub(crate) fn resolve_approval(
        &self,
        id: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Result<()> {
        let mut pending = self.approvals();
        let Some((offered, unsandboxed)) = pending
            .get(id)
            .map(|request| (request.offered, request.unsandboxed))
        else {
            return Err(Error::Invalid(format!("no approval {id} is pending")));
        };
        if decision == ApprovalDecision::AllowUnsandboxed && !unsandboxed {
            return Err(Error::Invalid(format!(
                "approval {id} is about a guarded file, which running without the sandbox \
                 would touch"
            )));
        }
        if decision == ApprovalDecision::AllowOnce && !offered {
            return Err(Error::Invalid(format!(
                "approval {id} offers no narrow grant"
            )));
        }
        if let Some(request) = pending.remove(id) {
            // The waiting turn may have just been cancelled.
            let _ = request.answer.send(Ok(decision));
        }
        Ok(())
    }

    fn permissions(&self) -> MutexGuard<'_, HashMap<PermissionId, PendingPermission>> {
        self.permissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Register one permission question and return the receiver its answer
    /// arrives on.
    pub(crate) fn wait_for_permission(
        &self,
        id: PermissionId,
        items: Vec<PermissionItem>,
        readable: bool,
    ) -> oneshot::Receiver<Answer<Given>> {
        let (answer, receiver) = oneshot::channel();
        let request = PendingPermission {
            items,
            readable,
            answer,
        };
        let mut pending = self.permissions();
        if self.unanswered() {
            request.refuse();
        } else {
            pending.insert(id, request);
        }
        receiver
    }

    /// Answer the permission question named `id`, and only that one.
    pub(crate) fn resolve_permission(
        &self,
        id: &PermissionId,
        answer: PermissionAnswer,
    ) -> Result<()> {
        self.give(id, answer, None)
    }

    /// Item `at` of what permission question `id` asks about.
    pub(crate) fn permission_item(&self, id: &PermissionId, at: usize) -> Result<PermissionItem> {
        let pending = self.permissions();
        let request = pending
            .get(id)
            .ok_or_else(|| Error::Invalid(format!("no permission {id} is pending")))?;
        request.items.get(at).cloned().ok_or_else(|| {
            Error::Invalid(format!(
                "permission {id} asks about {} things, and none is number {at} from 0",
                request.items.len()
            ))
        })
    }

    /// Answer it with "always" before the entries for `patterns` are in the config, so
    /// that nobody writes one for a question that has another answer. `entries` says
    /// when they are.
    pub(crate) fn resolve_permission_always(
        &self,
        id: &PermissionId,
        patterns: Vec<PermissionPattern>,
        entries: oneshot::Receiver<()>,
    ) -> Result<()> {
        self.give(id, PermissionAnswer::Always(patterns), Some(entries))
    }

    /// Give question `id` its answer. The first one it can take is the only one: every
    /// check is made in the same hold of the lock that takes the question away, which a
    /// turn that stops asking does too.
    fn give(
        &self,
        id: &PermissionId,
        answer: PermissionAnswer,
        entries: Option<oneshot::Receiver<()>>,
    ) -> Result<()> {
        let gone = || Error::Invalid(format!("no permission {id} is pending"));
        let mut pending = self.permissions();
        let request = pending.get(id).ok_or_else(gone)?;
        match &answer {
            PermissionAnswer::Session(patterns) => request.check(id, patterns, false)?,
            PermissionAnswer::Always(patterns) => request.check(id, patterns, true)?,
            _ => {}
        }
        let request = pending.remove(id).ok_or_else(gone)?;
        // Whoever asked may have gone without closing the question, and then nothing
        // comes of the answer.
        request
            .answer
            .send(Ok(Given { answer, entries }))
            .map_err(|_| gone())
    }

    /// Register one grant request and return the receiver its answer arrives on.
    pub(crate) fn wait_for_grant(&self, id: GrantId) -> oneshot::Receiver<Answer<GrantDecision>> {
        let (answer, receiver) = oneshot::channel();
        let request = PendingGrant { answer };
        let mut pending = self.grants();
        if self.unanswered() {
            request.refuse();
        } else {
            pending.insert(id, request);
        }
        receiver
    }

    /// Answer the grant request named `id`, and only that one.
    pub(crate) fn resolve_grant(&self, id: &GrantId, decision: GrantDecision) -> Result<()> {
        let mut pending = self.grants();
        let Some(request) = pending.remove(id) else {
            return Err(Error::Invalid(format!("no grant {id} is pending")));
        };
        let _ = request.answer.send(Ok(decision));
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
    ) -> Result<(oneshot::Receiver<Answer<QuestionReply>>, QuestionAttempt)> {
        let asked = QuestionRequest::new("question");
        self.begin_question_with_choices(id, call_id, &asked, emitter, release)
    }

    /// Register a question whose answer has to fit what `asked` offers.
    pub(crate) fn begin_question_with_choices(
        self: &Arc<Self>,
        id: QuestionId,
        call_id: CallId,
        asked: &QuestionRequest,
        emitter: Emitter,
        release: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(oneshot::Receiver<Answer<QuestionReply>>, QuestionAttempt)> {
        if self.never_waits() {
            return Err(Error::Invalid(
                "nobody is there to answer a question during this run".to_owned(),
            ));
        }
        let (answer, receiver) = oneshot::channel();
        let outcome = Arc::new(Mutex::new(None));
        // Held until the question is among them, so that an end sees it or it is refused.
        let mut unsettled = self.unsettled();
        let Some(unsettled) = unsettled.as_mut() else {
            return Err(Error::Invalid("the session is over".to_owned()));
        };
        let mut pending = self.questions();
        if pending.contains_key(&id) {
            return Err(Error::Invalid(format!("question {id} is already pending")));
        }
        let request = PendingQuestion {
            call_id,
            choices: asked.choices.clone(),
            multiple: asked.multiple,
            allow_blank: asked.allow_blank,
            own_words: asked.own_words,
            review: asked.page.as_ref().and_then(|page| {
                let review = page.review.as_ref()?;
                Some(review.answers.iter().map(|it| it.id.clone()).collect())
            }),
            secret: asked.look.secret,
            answer,
            outcome: Arc::clone(&outcome),
        };
        if self.unanswered() {
            request.refuse();
        } else {
            pending.insert(id.clone(), request);
        }
        let record = Arc::new(QuestionRecord {
            question_id: id,
            emitter,
            outcome,
            written: Mutex::default(),
        });
        unsettled.retain(|record| record.strong_count() > 0);
        unsettled.push(Arc::downgrade(&record));
        Ok((
            receiver,
            QuestionAttempt {
                requests: Arc::clone(self),
                record,
                release,
            },
        ))
    }

    /// Reply to the question named `id`, and only that one.
    pub(crate) fn resolve_question(&self, id: &QuestionId, reply: QuestionReply) -> Result<()> {
        let (pending, reply) = {
            let mut pending = self.questions();
            let request = pending
                .get(id)
                .ok_or_else(|| Error::Invalid(format!("no question {id} is pending")))?;
            let reply = match reply {
                QuestionReply::AnsweredChoices { choices, context } => {
                    QuestionReply::AnsweredChoices {
                        choices: choices
                            .into_iter()
                            .map(|choice| as_offered(&request.choices, choice))
                            .collect(),
                        context,
                    }
                }
                other => other,
            };
            let refuses = matches!(
                reply,
                QuestionReply::Declined | QuestionReply::Unavailable | QuestionReply::Cancelled
            );
            let is_secret = matches!(reply, QuestionReply::Secret(_));
            if !refuses && is_secret != request.secret {
                return Err(Error::Invalid(
                    match request.secret {
                        true => "a question for a secret takes a secret answer",
                        false => "only a question for a secret takes a secret answer",
                    }
                    .to_owned(),
                ));
            }
            let outcome = match &reply {
                QuestionReply::Secret(secret) => {
                    if secret.expose_secret().trim().is_empty() {
                        return Err(Error::Invalid(
                            "a question answer cannot be blank".to_owned(),
                        ));
                    }
                    QuestionOutcome::Answered
                }
                QuestionReply::Reviewed(reply) => {
                    let answers = request.review.as_ref().ok_or_else(|| {
                        Error::Invalid("the question has no review to answer".to_owned())
                    })?;
                    match &reply.answer {
                        None => QuestionOutcome::Declined,
                        Some(answer) if answers.contains(answer) => QuestionOutcome::Answered,
                        Some(answer) => {
                            return Err(Error::Invalid(format!(
                                "the answer was not offered: {answer}"
                            )));
                        }
                    }
                }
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
                    let in_words = choices.is_empty() && request.own_words && context.is_some();
                    if choices.is_empty() && !in_words {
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
                    if !request.multiple && choices.len() > 1 {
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
                QuestionReply::Declined | QuestionReply::Unavailable => QuestionOutcome::Declined,
                QuestionReply::Cancelled => QuestionOutcome::Cancelled,
                _ => {
                    return Err(Error::Invalid(
                        "the user returned an unknown reply".to_owned(),
                    ));
                }
            };
            *request
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(outcome);
            let request = pending
                .remove(id)
                .expect("the pending question was just found");
            (request, reply)
        };
        // The waiting call may have just been cancelled.
        let _ = pending.answer.send(Ok(reply));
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

    fn unsettled(&self) -> MutexGuard<'_, Option<Vec<Weak<QuestionRecord>>>> {
        self.unsettled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Close every pending question because the session ends, and take no other.
    ///
    /// Each one's end is in the log when this returns. Whoever waits for the answer hears
    /// of it later, on a task of its own, and the log can be closed by then.
    pub(crate) fn cancel_all_questions(&self) {
        let unsettled = self.unsettled().take().unwrap_or_default();
        self.questions().clear();
        for record in unsettled.iter().filter_map(Weak::upgrade) {
            record.settle(QuestionOutcome::Cancelled);
        }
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

/// The offered choice `answered` names. A surface reads the choices without their
/// terminal and direction characters, so it answers with what it read.
fn as_offered(offered: &[String], answered: String) -> String {
    if offered.contains(&answered) {
        return answered;
    }
    offered
        .iter()
        .find(|choice| display_safe(choice) == answered)
        .cloned()
        .unwrap_or(answered)
}

/// One pending question's lifetime.
///
/// The guard removes the pending entry and commits exactly one
/// `question.resolved` outcome. Dropping it before the waiter finishes records
/// [`QuestionOutcome::Cancelled`], covering a disappeared waiter, turn
/// cancellation, and teardown.
pub(crate) struct QuestionAttempt {
    requests: Arc<OwnerRequests>,
    record: Arc<QuestionRecord>,
    release: Option<Box<dyn FnOnce() + Send>>,
}

impl QuestionAttempt {
    /// Commit `requested`, the `question.requested` that the outcome resolves. `false` when
    /// the log does not have it, or the session ended first.
    #[must_use]
    pub(crate) fn request(&self, requested: CommittedPayload) -> bool {
        self.record.request(requested)
    }

    /// Commit the one outcome this question resolves with.
    pub(crate) fn finish(mut self, outcome: QuestionOutcome) {
        self.settle(outcome);
    }

    fn settle(&mut self, outcome: QuestionOutcome) {
        self.requests.questions().remove(&self.record.question_id);
        if let Some(release) = self.release.take() {
            release();
        }
        self.record.settle(outcome);
    }
}

/// What the log has of one question. The session's end writes the outcome when whoever
/// waits for the answer has not yet.
struct QuestionRecord {
    question_id: QuestionId,
    emitter: Emitter,
    outcome: Arc<Mutex<Option<QuestionOutcome>>>,
    written: Mutex<Written>,
}

#[derive(Default)]
struct Written {
    requested: bool,
    ended: bool,
}

impl QuestionRecord {
    fn written(&self) -> MutexGuard<'_, Written> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock is held until it is written, so that an end that comes now resolves it.
    fn request(&self, requested: CommittedPayload) -> bool {
        let mut written = self.written();
        if written.ended {
            return false;
        }
        self.emitter.commit(requested);
        written.requested = self.emitter.failure().is_none();
        written.requested
    }

    /// The first outcome counts. The lock is held until it is written, so whoever comes
    /// second goes on only once the log has it.
    fn settle(&self, outcome: QuestionOutcome) {
        let mut written = self.written();
        if std::mem::replace(&mut written.ended, true) {
            return;
        }
        let outcome = self
            .outcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or(outcome);
        if written.requested && self.emitter.failure().is_none() {
            self.emitter.commit(CommittedPayload::QuestionResolved {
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
mod tests;
