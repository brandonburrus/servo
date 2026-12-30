//! Asking the owner one question and waiting for what becomes of it.

use std::sync::Arc;

use servo_agent_sdk::{
    CallId, CommittedPayload, QuestionId, QuestionOutcome, QuestionReply, QuestionRequest,
};

use super::super::Ids;
use super::waiting::Waiting;
use super::{Nobody, OwnerRequests};
use crate::events::Emitter;

/// The outcome of one owner question.
pub(crate) enum Asked {
    Answered(QuestionReply),
    Declined,
    /// Nobody was there to answer.
    Unattended,
    Cancelled(String),
}

/// Put `request` to the owner at `owner`, and record both it and its end through `emitter`.
/// Dropping the future takes the question back.
pub(crate) async fn ask(
    owner: &Arc<OwnerRequests>,
    emitter: &Emitter,
    ids: &Ids,
    call_id: &CallId,
    request: QuestionRequest,
) -> Asked {
    let question_id = QuestionId::new(ids.next("q"));
    let (mut receiver, attempt) = match owner.begin_question_with_choices(
        question_id.clone(),
        call_id.clone(),
        &request,
        emitter.clone(),
        None,
    ) {
        Ok(pair) => pair,
        Err(error) => {
            return Asked::Cancelled(format!("the question could not be recorded: {error}"));
        }
    };
    if emitter.failure().is_some() {
        return Asked::Cancelled("the session log cannot record a question".to_owned());
    }
    let requested = attempt.request(CommittedPayload::QuestionRequested {
        question_id: question_id.clone(),
        call_id: call_id.clone(),
        question: request.question,
        title: request.title,
        choices: request.choices,
        multiple: request.multiple,
        allow_blank: request.allow_blank,
        own_words: request.own_words,
        look: request.look,
        page: request.page,
        agent: None,
    });
    if !requested {
        return Asked::Cancelled("the session log cannot record a question".to_owned());
    }
    let request = Waiting::Question(&question_id);
    match owner.wait(request, &mut receiver).await {
        Ok(Ok(reply @ (QuestionReply::Answered(_) | QuestionReply::AnsweredChoices { .. }))) => {
            attempt.finish(QuestionOutcome::Answered);
            Asked::Answered(reply)
        }
        Ok(Err(Nobody) | Ok(QuestionReply::Unavailable)) => {
            attempt.finish(QuestionOutcome::Declined);
            Asked::Unattended
        }
        Ok(Ok(QuestionReply::Cancelled)) | Err(_) => {
            attempt.finish(QuestionOutcome::Cancelled);
            Asked::Cancelled("the question was cancelled".to_owned())
        }
        // A reply kind this build does not know answers nothing that was asked, so it is
        // a decline rather than an accept.
        Ok(Ok(_)) => {
            attempt.finish(QuestionOutcome::Declined);
            Asked::Declined
        }
    }
}
