//! Deciding whether a line may run, before any of it does.
//!
//! [`examine`] is the whole decision and touches no session: it reads the line,
//! finds every command and file in it, and holds each against a [`Policy`].
//! Reading it (`reader`, `walk`, `word`, `runs`, `builtins`) says only what the
//! line would run, and calls it unreadable where bash could run something else.
//! [`Permissions`] is what a session and everything it started share: the policy
//! as it stands, which the owner can change while a turn runs. Asking the owner,
//! recording the answer, and refusing are the session's
//! (`core/src/session/permission.rs`). The contract is `spec/tech/permissions.md`.

mod asking;
mod builtins;
pub(crate) mod charset;
mod covering;
mod disk;
mod entries;
mod examine;
mod explain;
mod files;
mod find;
#[cfg(feature = "fuzz")]
mod fuzz;
mod git;
mod harmful;
mod history;
mod inherit;
mod line;
mod lineage;
mod links;
mod listen;
mod literal;
mod old_bash;
mod options;
mod plain;
mod policy;
mod read_only;
mod reader;
mod refused;
mod runs;
mod scripts;
mod sites;
mod state;
mod suggest;
mod tools;
mod walk;
mod word;
mod written;

pub(crate) use covering::check_glob;
#[cfg(test)]
pub(crate) use examine::Unsettled;
pub(crate) use examine::{
    Examined, InShell, ModelOnlyPlace, Surroundings, ToReview, examine, examine_command,
    remembered_as,
};
pub(crate) use explain::check_permissions;
pub use explain::{ExplainedPart, Explanation, PermissionPlace, explain_permissions};
#[cfg(feature = "fuzz")]
pub use fuzz::LineCheck;
pub(crate) use git::hardened_git_env;
pub(crate) use history::{Before, Flag, History, Tried, Who};
pub use inherit::Inherited;
pub(crate) use inherit::METHOD_INHERIT;
#[cfg(test)]
pub(crate) use line::LineInput;
pub use lineage::Lineage;
pub(crate) use literal::literal;
pub(crate) use policy::{Allowed, Policy};
pub(crate) use refused::{Refused, is_closed, sort as sort_refused};
pub(crate) use sites::files_to_give;
pub use state::Permissions;
pub(crate) use state::Remembered;
pub(crate) use state::plain_error;
pub(crate) use written::holdable;

/// Whether `line` leaves a process behind that nothing keeps track of. Reading it can
/// take a while, so this belongs on a thread that may block.
pub(crate) fn leaves_a_process(line: &str, around: &Surroundings) -> bool {
    reader::read_line(line, around).leaves_a_process()
}

#[cfg(test)]
mod tests;
