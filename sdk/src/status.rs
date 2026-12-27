//! What a plugin contributes to the live status row.

use crate::OwnerNeed;

/// A live status a frontend can show while the session is otherwise not saying
/// anything about the moment.
///
/// A status is polled cheaply while a surface draws, so [`status`](Self::status)
/// must be fast, in-process, and side-effect free: it never touches the keychain,
/// the network, a prompt, or files. It reports condition the plugin already holds
/// in memory, such as a blocked secret read or a background operation.
///
/// The first non-empty status in plugin priority then registration order wins.
/// Statuses take precedence over owner questions and the frontend's built-in
/// turn status, and a status that returns `None` is silent.
pub trait StatusContribution: Send + Sync {
    /// The status's name inside its plugin, e.g. `keychain`.
    fn id(&self) -> &str;

    /// What to show now, or `None` when there is nothing to report.
    ///
    /// A frontend draws a short label on one line. Return one short sentence
    /// without trailing punctuation or control characters; whitespace is
    /// trimmed and only the first line is shown.
    fn status(&self) -> Option<String>;

    /// What the plugin cannot go on without its owner for, or `None`, which is the
    /// default.
    ///
    /// The host tells the owner once, when this starts to answer, and again only after
    /// it has answered `None` in between. It is asked about once a second, so a wait that
    /// may end by itself is reported only once it has lasted a couple of seconds.
    fn needs_owner(&self) -> Option<OwnerNeed> {
        None
    }
}

#[cfg(test)]
mod tests;
