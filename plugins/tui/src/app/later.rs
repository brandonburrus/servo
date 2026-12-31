//! The questions that wait while the model goes on with its work.
//!
//! None of them comes up by itself: a line above the prompt field says that it waits, and
//! the person opens it. Closing it keeps it, with whatever was typed into it.

use super::*;

impl Conversation {
    /// Keep a question that waits. One that is known already, as when the log is read again,
    /// stays as it is.
    pub(super) fn waits_for_later(&mut self, asked: WaitingQuestion) {
        let is_known = |question: &Question| question.id == asked.id;
        if !self.later.iter().any(|it| is_known(it))
            && !self.question.as_ref().is_some_and(is_known)
        {
            self.later.push_back(Box::new(asked.into()));
        }
    }

    /// The line about the questions that wait. `None` when there is none.
    pub(crate) fn waiting_line(&self) -> Option<String> {
        match self.later.len() {
            0 => None,
            1 => Some(format!("{} waits for your answer", self.later[0].name())),
            count => Some(format!("{count} questions wait for you")),
        }
    }

    /// Put the question that is open back among those that wait, behind the others.
    pub(super) fn close_later(&mut self) {
        if let Some(question) = self.question.take_if(|it| it.later) {
            self.later.push_back(Box::new(question));
        }
        self.show_next_question();
    }
}

impl App {
    /// Open the question that has waited longest, over whatever is in the prompt field.
    pub(super) fn open_later(&mut self) {
        if self.question.is_some() || self.approval.is_some() {
            return;
        }
        if let Some(mut question) = self.later.pop_front() {
            question.standing = Standing::opened();
            self.question = Some(*question);
        }
    }
}
