//! Questions that Servo has for the owner, one at a time.

use std::sync::Arc;

use servo_agent_plugin_sdk::{QuestionReply, QuestionRequest};

use crate::track::{Answer, Question, Track};

/// Something to ask.
#[derive(Clone, Debug)]
pub(crate) struct Ask {
    /// What stays the same for as long as the question does.
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) text: String,
    /// What is not as usual about it.
    pub(crate) warning: Option<String>,
    /// A first choice that only shows something, and what it shows.
    pub(crate) shows: Option<(String, String)>,
    pub(crate) choices: Vec<String>,
}

impl Track {
    /// What the owner says to `ask`, once they have. It is put to them at the first call, and
    /// has to be asked at each look for as long as it is a question.
    pub(crate) fn ask(self: &Arc<Self>, number: u64, ask: Ask) -> Option<Answer> {
        let mut state = self.state();
        if let Some(up) = &mut state.question {
            if up.number == number && up.key == ask.key {
                up.current = true;
                let answer = up.answer?;
                state.question = None;
                return Some(answer);
            }
            if up.number != number {
                // One at a time. This one's turn comes at a later look.
                return None;
            }
            up.task.abort();
            state.question = None;
        }
        let key = ask.key.clone();
        let track = Arc::clone(self);
        let asked = key.clone();
        let task = tokio::spawn(async move {
            let answer = track.put(ask).await;
            {
                let mut state = track.state();
                let up = state.question.as_mut();
                let Some(up) = up.filter(|up| up.number == number && up.key == asked) else {
                    return;
                };
                up.answer = Some(answer);
            }
            track.hurry();
        });
        state.question = Some(Question {
            number,
            key,
            task: task.abort_handle(),
            answer: None,
            current: true,
        });
        None
    }

    /// Keep the question about `number` for the next look, when this one does not get to it.
    pub(crate) fn keep_question(&self, number: u64) {
        let mut state = self.state();
        if let Some(up) = state.question.as_mut().filter(|up| up.number == number) {
            up.current = true;
        }
    }

    /// Take back a question that nobody asks any more.
    pub(crate) fn drop_old_question(&self) {
        let mut state = self.state();
        if let Some(old) = state.question.take_if(|up| !up.current) {
            old.task.abort();
            // Another may have waited for it.
            state.due = true;
            drop(state);
            self.wake.notify_one();
        }
    }

    /// Put `ask` to the owner, and wait for what they say.
    pub(crate) async fn put(&self, ask: Ask) -> Answer {
        let Some(session) = self.ctx.session() else {
            return Answer::Nobody;
        };
        let mut choices = ask.choices.clone();
        let shows = ask.shows.as_ref();
        if let Some((label, _)) = shows {
            choices.insert(0, label.clone());
        }
        let mut text = ask.text.clone();
        loop {
            let request = QuestionRequest::new(text.clone())
                .with_title(ask.title.clone())
                .with_choices(choices.clone(), false)
                .with_warning(ask.warning.clone())
                .with_only_choices();
            let chosen = match session.ask_owner(request).await {
                Ok(Some(QuestionReply::AnsweredChoices { choices, .. })) => choices,
                Ok(None) | Err(_) => return Answer::Nobody,
                Ok(Some(_)) => return Answer::Declined,
            };
            let at = chosen
                .first()
                .and_then(|chosen| choices.iter().position(|choice| choice == chosen));
            match (at, shows) {
                (None, _) => return Answer::Declined,
                (Some(0), Some((_, listing))) => {
                    text = format!("{}\n\n{listing}", ask.text);
                }
                (Some(at), Some(_)) => return Answer::Chose(at - 1),
                (Some(at), None) => return Answer::Chose(at),
            }
        }
    }
}

#[cfg(test)]
mod tests;
