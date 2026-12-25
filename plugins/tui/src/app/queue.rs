//! What the app does with the messages that wait for the session ([`crate::queue`]).

use servo_agent_sdk::{QueueId, QueuedInput, SessionHandle, UnsentInput, WatchFrom};

use super::{Conversation, Status};

impl Conversation {
    /// Show what waits in `session`, which its log does not say. One that cannot be watched
    /// has nothing to say of it.
    pub(crate) async fn read_queue(&mut self, session: &dyn SessionHandle) {
        if let Ok(watched) = session.watch(WatchFrom::Newest(1)).await {
            self.queue_changed(watched.moment.queue, watched.moment.unsent);
        }
    }

    /// The session says what waits in it, whoever sent it, and what was never sent.
    pub(super) fn queue_changed(&mut self, queue: Vec<QueuedInput>, unsent: Vec<UnsentInput>) {
        self.queue.listed(queue);
        self.queue.left_unsent(unsent);
        // A message can wait with no turn before it, as for the provider's key.
        if self.queue.owes() && !self.status.busy() {
            self.status = Status::Thinking;
        }
    }

    /// The message `id` will not be sent. A turn that was owed only for it is not any more.
    pub(super) fn withdrawn(&mut self, id: &QueueId) {
        self.queue.withdrawn(id);
        if self.turn.is_none() && !self.person_running() && !self.queue.owes() {
            self.status = Status::Idle;
        }
    }
}

#[cfg(test)]
mod tests;
