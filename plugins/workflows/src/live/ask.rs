//! A step that is a question to the owner.

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::{WorkflowNews, workflow_title};
use servo_agent_plugin_sdk::{QuestionReply, QuestionRequest};

use super::{Live, Worker};
use crate::file::Kind;
use crate::run::Ended;
use crate::show;
use crate::task;
use crate::value::Value;

/// Why a question has no answer that its owner did not want to give.
pub(crate) const CLOSED: &str = "the user closed the question without an answer";

/// How much of a question stands in the conversation, in characters.
const LINE: usize = 300;

impl Live {
    pub(super) async fn ask(self: &Arc<Self>, work: usize, worker: &Worker) {
        let Some(session) = self.session() else {
            return;
        };
        let (question, choices, step) = {
            let held = self.held();
            let Kind::Ask { choices, .. } = &held.run.step(work).kind else {
                return;
            };
            let pieces = held.run.pieces(work);
            let question = (task::plain(&pieces), task::asking(&pieces));
            (question, choices.clone(), held.run.name(work))
        };
        let (question, asks) = question;
        let question = session.redact_text(&question);
        let asks = asks.map(|asks| session.redact_text(&asks));
        if let Some(told) = self.held().stored.steps.get_mut(&work) {
            told.task = Some(question.clone());
        }
        // The question box has all of it, and the conversation only a line.
        let line = question.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = show::brief(&line, LINE);
        self.log(&WorkflowNews::question(
            &self.name,
            self.number,
            &step,
            &line,
        ));
        let request = QuestionRequest::new(&question)
            .about_workflow(&workflow_title(&self.name))
            .with_asks(asks)
            .with_markdown()
            .with_choices(choices.clone(), false);
        let reply = tokio::select! {
            () = worker.cancel.cancelled() => return,
            reply = session.ask_owner(request) => reply,
        };
        let failed = |why: &str| Ended::Failed(why.to_owned());
        let ended = match reply {
            Ok(Some(QuestionReply::AnsweredChoices {
                choices: chosen,
                context,
            })) => match chosen.into_iter().find(|it| choices.contains(it)) {
                Some(answer) => {
                    let comment = context.unwrap_or_default().trim().to_owned();
                    self.log(&WorkflowNews::answered(
                        &self.name,
                        self.number,
                        &step,
                        &line,
                        &answer,
                        &session.redact_text(&comment),
                    ));
                    Ended::Finished(BTreeMap::from([
                        ("answer".to_owned(), Value::Choice(answer)),
                        ("comment".to_owned(), Value::Text(comment)),
                    ]))
                }
                None => failed("the answer was none of its choices"),
            },
            Ok(Some(QuestionReply::Unavailable) | None) => failed("nobody was there to answer it"),
            Ok(Some(_)) => failed(CLOSED),
            Err(error) => failed(error.message()),
        };
        self.ended(work, ended, None);
    }
}
