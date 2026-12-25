//! What the app does with the messages that wait for the session ([`crate::queue`]).

use servo_agent_sdk::{QueueId, QueuedInput, SessionHandle, UnsentInput, WatchFrom, Withdrawal};

use super::{App, Block, Conversation, Status, accepted};
use crate::queue::Returned;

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

    /// Whether the session has not said yet what becomes of a line from here.
    pub(crate) fn is_undecided(&self) -> bool {
        self.queue.is_undecided(self.turn.as_ref())
    }

    /// Whether a turn runs or is still to come, as far as anything was heard of it.
    pub(crate) fn is_owed_a_turn(&self) -> bool {
        self.turn.is_some() || self.queue.owes()
    }

    /// The message `id` will not be sent. A turn that was owed only for it is not any more.
    pub(super) fn withdrawn(&mut self, id: &QueueId, why: Withdrawal) {
        let said = self.queue.withdrawn(id, why);
        // Of the others the reason is told next, on the line itself.
        if let Some(said) = said
            && matches!(why, Withdrawal::Taken | Withdrawal::Dropped)
        {
            self.take_off_the_echo(&said);
        }
        if self.turn.is_none() && !self.person_running() && !self.queue.owes() {
            self.status = Status::Idle;
        }
    }

    /// What the transcript says of a line that was sent as `returned` and that the session did
    /// not take. The command that sent it did run, and has nothing to show for it.
    fn take_back_the_echo(&mut self, returned: &Returned) {
        self.take_off_the_echo(&returned.says);
        let typed = &returned.line;
        if typed.is_command() {
            let echo = |block: &Block| match block {
                Block::User { text, .. } => *text == typed.draft.text,
                _ => false,
            };
            let at = self.blocks.iter().rposition(echo);
            self.unmark(at);
        }
    }

    /// Take the line off the transcript that `said` was sent as, if it is there. One that
    /// names skills went up as it was sent, and goes up again when it is.
    fn take_off_the_echo(&mut self, said: &str) {
        let echo = |block: &Block| match block {
            Block::User {
                text: line,
                marks,
                files,
                ..
            } => !marks.is_empty() && files.is_empty() && accepted(line, said),
            _ => false,
        };
        if let Some(at) = self.blocks.iter().rposition(echo) {
            self.remove_block(at);
        }
    }
}

impl App {
    /// Give back the lines that the session did not take, in the order they were sent, with
    /// what was held behind them, and say `why` once for all of them.
    pub(crate) fn come_back_together(&mut self, mut returned: Vec<Returned>, why: &str) {
        returned.sort_by_key(|returned| returned.ticket);
        // A command can send several turns, and is one line.
        returned.dedup_by(|next, line| line.line.is_command() && next.line == line.line);
        for returned in &returned {
            self.take_back_the_echo(returned);
        }
        let had_files = returned.iter().any(|returned| returned.had_files);
        self.give_back_because(returned.into_iter().map(|returned| returned.line), why);
        if had_files {
            self.warning(
                "The files that went with a message did not come back with it",
                "name them in the message with @ to send them again",
            );
        }
    }
}

#[cfg(test)]
mod tests;
