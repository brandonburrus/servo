//! What was written in a session and not sent, which is there again whenever the session is
//! shown, open or in a preview. It is kept for as long as the terminal is open.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::SessionId;

use crate::diff::Comments;
use crate::input::{Draft, Input};

/// Under no session is the task of a new one.
#[derive(Clone, Default)]
pub(crate) struct Drafts(Arc<Mutex<HashMap<Option<SessionId>, Input>>>, Kept);

/// The comments of `/diff`.
type Kept = Arc<Mutex<HashMap<SessionId, Comments>>>;

impl Drafts {
    /// Keep what `input` holds as what was written in the session `id`.
    pub(crate) fn keep(&self, id: &SessionId, input: Input) {
        self.keep_at(Some(id.clone()), input);
    }

    pub(crate) fn take(&self, id: &SessionId) -> Option<Input> {
        self.kept().remove(&Some(id.clone()))
    }

    /// Put a message that the session `id` did not take ahead of what was written since.
    pub(crate) fn give_back(&self, id: &SessionId, draft: Draft) {
        let mut input = self.take(id).unwrap_or_default();
        input.restore_ahead(draft);
        self.keep(id, input);
    }

    /// Keep the comments that were written in the session `id` and not sent.
    pub(crate) fn keep_comments(&self, id: &SessionId, comments: Comments) {
        if !comments.is_empty() {
            self.comments().insert(id.clone(), comments);
        }
    }

    pub(crate) fn take_comments(&self, id: &SessionId) -> Comments {
        self.comments().remove(id).unwrap_or_default()
    }

    fn comments(&self) -> MutexGuard<'_, HashMap<SessionId, Comments>> {
        self.1.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep what was written for a session that there is not yet.
    pub(super) fn keep_new(&self, input: Input) {
        self.keep_at(None, input);
    }

    pub(super) fn take_new(&self) -> Input {
        self.kept().remove(&None).unwrap_or_default()
    }

    /// Put the task of a session that did not start ahead of what was written since.
    pub(super) fn give_back_new(&self, draft: Draft) {
        let mut input = self.take_new();
        input.restore_ahead(draft);
        self.keep_new(input);
    }

    fn keep_at(&self, of: Option<SessionId>, mut input: Input) {
        input.accept_dictation();
        let mut kept = self.kept();
        match input.is_empty() {
            true => kept.remove(&of),
            false => kept.insert(of, input),
        };
    }

    fn kept(&self) -> MutexGuard<'_, HashMap<Option<SessionId>, Input>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
