//! What a plugin gives a conversation to begin with.

use std::sync::Arc;

use async_trait::async_trait;

use crate::session::SessionOps;

/// Text that the model reads at the start of a conversation.
///
/// Register one with [`Registry::opening_text`](crate::Registry::opening_text). The host asks
/// for it before the first message is recorded. It asks again only when the conversation had
/// the text and lost it, to a compaction for example. Neither a resume nor a text that
/// changed meanwhile adds it twice.
///
/// It is recorded as a `hook.context`, in the same role as what a configured hook adds, which
/// allows nothing. The model reads that it is not a message from the user, so the text itself
/// says how far to go by it.
#[async_trait]
pub trait OpeningText: Send + Sync + 'static {
    /// What the text is known by in the log and to the model, such as `memory`: letters,
    /// digits, and dashes. No two in one session share it.
    fn name(&self) -> &str;

    /// The text for `session`, or `None` when there is nothing to say.
    async fn text(&self, session: Arc<dyn SessionOps>) -> Option<String>;
}
