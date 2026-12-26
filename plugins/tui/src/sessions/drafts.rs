//! What was written in a session and not sent, which is there again whenever the session is
//! shown, open or in a preview. It is kept for as long as the terminal is open.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::SessionId;

use crate::diff::Comments;
use crate::input::{Draft, Input};

#[derive(Clone, Default)]
pub(crate) struct Drafts(Arc<Mutex<HashMap<SessionId, Input>>>, Kept);

/// The comments of `/diff`.
type Kept = Arc<Mutex<HashMap<SessionId, Comments>>>;

impl Drafts {
    /// Keep what `input` holds as what was written in the session `id`.
    pub(crate) fn keep(&self, id: &SessionId, mut input: Input) {
        input.accept_dictation();
        let mut kept = self.kept();
        match input.is_empty() {
            true => kept.remove(id),
            false => kept.insert(id.clone(), input),
        };
    }

    pub(crate) fn take(&self, id: &SessionId) -> Option<Input> {
        self.kept().remove(id)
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

    fn kept(&self) -> MutexGuard<'_, HashMap<SessionId, Input>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
