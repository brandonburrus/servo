//! What a running command has been seen to do, which is what lines waiting behind it go
//! on.
//!
//! `SlashCommand::run` answers `Ok` for a command that refused as well as for one that did
//! what was asked, so `Ok` alone sends nothing that waits. The command has to be seen to
//! have done its work: by what it asked of the surface, or, for one that only says a word
//! about it, by [`done`], which a plugin's command reaches as `FrontendServices::done`.
//!
//! Printing counts, and so does showing a page, unless the command also asked something,
//! before or after: what goes with a question is as often what it would do, or what it
//! kept, as what it did.

use std::cell::Cell;
use std::future::Future;
use std::sync::Arc;

use servo_agent_plugin_sdk::SessionHandle;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Seen {
    done: bool,
    printed: bool,
    asked: bool,
    refused: bool,
    floated: bool,
}

impl Seen {
    pub(crate) fn did_its_work(self) -> bool {
        !self.refused && (self.done || (self.printed && !self.asked))
    }

    /// Whether it floated a box, whose answer says how it went.
    pub(crate) fn waits_for_an_answer(self) -> bool {
        self.floated && !self.refused
    }
}

tokio::task_local! {
    static SEEN: Cell<Seen>;
    /// The session the command acts on.
    static ACTS_ON: Arc<dyn SessionHandle>;
}

/// Run `command`, which acts on `session`.
pub(crate) async fn acting_on<T>(
    session: Arc<dyn SessionHandle>,
    command: impl Future<Output = T>,
) -> T {
    ACTS_ON.scope(session, command).await
}

/// The session the running command acts on, for a screen it opened that asks the session
/// something itself.
pub(crate) fn acts_on() -> Option<Arc<dyn SessionHandle>> {
    ACTS_ON.try_with(Arc::clone).ok()
}

/// Run `command`, and say what it was seen to do.
pub(crate) async fn watch<T>(command: impl Future<Output = T>) -> (T, Seen) {
    SEEN.scope(Cell::default(), async {
        let out = command.await;
        (out, SEEN.with(Cell::get))
    })
    .await
}

/// Outside [`watch`] there is nobody to tell.
fn note(change: impl FnOnce(&mut Seen)) {
    let _ = SEEN.try_with(|seen| {
        let mut now = seen.get();
        change(&mut now);
        seen.set(now);
    });
}

/// The command did what it was for.
pub(crate) fn done() {
    note(|seen| seen.done = true);
}

/// The command did not do what was asked of it.
pub(crate) fn refused() {
    note(|seen| seen.refused = true);
}

/// The command printed something, or showed a page that was read and closed.
pub(crate) fn printed() {
    note(|seen| seen.printed = true);
}

pub(crate) fn asked() {
    note(|seen| seen.asked = true);
}

pub(crate) fn floated() {
    note(|seen| seen.floated = true);
}

#[cfg(test)]
mod tests;
