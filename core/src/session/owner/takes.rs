//! Which answers fit a question, whichever surface they come from.

use std::collections::BTreeSet;

use servo_agent_plugin_sdk::{
    Error, QuestionOutcome, QuestionReply, QuestionRequest, Result, display_safe,
};

/// What a question takes for an answer.
#[derive(Clone, Debug)]
pub(crate) struct Takes {
    choices: Vec<String>,
    multiple: bool,
    allow_blank: bool,
    own_words: bool,
    /// Whether the answer is a secret.
    secret: bool,
    /// The ids of the answers of its review, when it has one.
    review: Option<Vec<String>>,
    /// Those that are asked together, when it is several.
    steps: Vec<Takes>,
}

impl Takes {
    pub(crate) fn of(asked: &QuestionRequest) -> Self {
        let steps = asked.steps.iter().cloned();
        let review = asked.page.as_ref().and_then(|page| page.review.as_ref());
        Self {
            choices: asked.choices.clone(),
            multiple: asked.multiple,
            allow_blank: asked.allow_blank,
            own_words: asked.own_words,
            secret: asked.look.secret,
            review: review.map(|it| it.answers.iter().map(|one| one.id.clone()).collect()),
            steps: steps.map(|step| Self::of(&step.alone())).collect(),
        }
    }

    /// `reply` with the choices as they were offered.
    pub(crate) fn as_offered(&self, reply: QuestionReply) -> QuestionReply {
        match reply {
            QuestionReply::AnsweredChoices { choices, context } => {
                let choices = choices.into_iter();
                QuestionReply::AnsweredChoices {
                    choices: choices.map(|it| offered(&self.choices, it)).collect(),
                    context,
                }
            }
            // One too many has nothing that it could fit, and is refused after this.
            QuestionReply::AnsweredSteps(answers) => {
                let answers = answers.into_iter().enumerate().map(|(at, answer)| {
                    let step = self.steps.get(at);
                    answer.map(|answer| match step {
                        Some(step) => step.as_offered(answer),
                        None => answer,
                    })
                });
                QuestionReply::AnsweredSteps(answers.collect())
            }
            other => other,
        }
    }

    /// What `reply` settles the question as.
    ///
    /// # Errors
    ///
    /// It does not fit what was asked.
    pub(crate) fn check(&self, reply: &QuestionReply) -> Result<QuestionOutcome> {
        let refused = |why: &str| Err(Error::Invalid(why.to_owned()));
        match reply {
            QuestionReply::Declined | QuestionReply::Unavailable => {
                return Ok(QuestionOutcome::Declined);
            }
            QuestionReply::Cancelled => return Ok(QuestionOutcome::Cancelled),
            _ => {}
        }
        let is_secret = matches!(reply, QuestionReply::Secret(_));
        if is_secret != self.secret {
            return refused(match self.secret {
                true => "a question for a secret takes a secret answer",
                false => "only a question for a secret takes a secret answer",
            });
        }
        let is_several = matches!(reply, QuestionReply::AnsweredSteps(_));
        if is_several == self.steps.is_empty() {
            return refused(match is_several {
                true => "one question takes one answer",
                false => "several questions take an answer for each",
            });
        }
        match reply {
            QuestionReply::Reviewed(reply) => {
                let Some(answers) = &self.review else {
                    return refused("the question has no review to answer");
                };
                match &reply.answer {
                    None => return Ok(QuestionOutcome::Declined),
                    Some(answer) if !answers.contains(answer) => {
                        return Err(Error::Invalid(format!(
                            "the answer was not offered: {answer}"
                        )));
                    }
                    Some(_) => {}
                }
            }
            QuestionReply::Secret(secret) => {
                if secret.expose_secret().trim().is_empty() {
                    return refused("a question answer cannot be blank");
                }
            }
            QuestionReply::Answered(answer) => {
                if !self.choices.is_empty() {
                    return refused("a choice question takes chosen choices");
                }
                if !self.allow_blank && answer.trim().is_empty() {
                    return refused("a question answer cannot be blank");
                }
            }
            QuestionReply::AnsweredChoices { choices, context } => {
                self.check_choices(choices, context.as_deref())?;
            }
            QuestionReply::AnsweredSteps(answers) => {
                if answers.len() != self.steps.len() {
                    return refused("several questions take an answer or nothing for each");
                }
                if answers.iter().all(Option::is_none) {
                    return refused("none of the questions has an answer");
                }
                for (step, answer) in self.steps.iter().zip(answers) {
                    let outcome = answer.as_ref().map(|answer| step.check(answer));
                    if outcome
                        .transpose()?
                        .is_some_and(|it| it != QuestionOutcome::Answered)
                    {
                        return refused("several questions are declined together");
                    }
                }
            }
            _ => return refused("the user returned an unknown reply"),
        }
        Ok(QuestionOutcome::Answered)
    }

    fn check_choices(&self, choices: &[String], context: Option<&str>) -> Result<()> {
        let refused = |why: &str| Err(Error::Invalid(why.to_owned()));
        if self.choices.is_empty() {
            return refused("a free-form question takes a free-form answer");
        }
        if choices.is_empty() && !(self.own_words && context.is_some()) {
            return refused("a choice answer needs at least one choice");
        }
        let mut seen = BTreeSet::new();
        for choice in choices {
            if !self.choices.contains(choice) {
                return Err(Error::Invalid(format!(
                    "the answer names a choice that was not offered: {choice}"
                )));
            }
            if !seen.insert(choice) {
                return refused("a choice answer cannot repeat a choice");
            }
        }
        if !self.multiple && choices.len() > 1 {
            return refused("a single-select question takes exactly one choice");
        }
        if context.is_some_and(|context| context.trim().is_empty()) {
            return refused("additional context cannot be blank");
        }
        Ok(())
    }
}

/// The offered choice `answered` names. A surface reads the choices without their
/// terminal and direction characters, so it answers with what it read.
fn offered(offered: &[String], answered: String) -> String {
    if offered.contains(&answered) {
        return answered;
    }
    offered
        .iter()
        .find(|choice| display_safe(choice) == answered)
        .cloned()
        .unwrap_or(answered)
}
