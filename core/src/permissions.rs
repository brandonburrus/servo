//! Deciding whether a line may run, before any of it does.
//!
//! [`examine`] is the whole decision and touches no session: it reads the line,
//! finds every command and file in it, and holds each against a [`Policy`].
//! [`Permissions`] is what a session and everything it started share: the policy
//! as it stands, which the owner can change while a turn runs. Asking the owner,
//! recording the answer, and refusing are the session's
//! (`core/src/session/permission.rs`). The contract is `spec/tech/permissions.md`.

mod examine;
mod line;
mod policy;
mod state;

pub(crate) use examine::{Examined, Surroundings, examine};
pub(crate) use policy::{Allowed, Policy};
pub use state::Permissions;
pub(crate) use state::Remembered;

#[cfg(test)]
mod tests;
