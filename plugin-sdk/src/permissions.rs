//! Permission entries as the host, a surface, and an executor share them.
//!
//! The matchers live here because three places have to agree on them: the check
//! that runs before a command, the box that shows whether an edited glob still
//! covers it, and the sandbox that guards the same files while it runs. The
//! contract is `spec/tech/permissions.md`.

mod command_glob;
mod path_glob;

use crate::protocol::{PermissionAccess, PermissionVerdict};

pub use command_glob::CommandGlob;
pub use path_glob::{PathGlob, PathMatcher, PathPlaces};

/// The argument a tool call gives to ask for more than its sandbox lets it do.
pub const ASKED_FOR: &str = "asked_for";
/// The setting that names a model to review commands.
pub const CHOSEN_BY_PERMISSIONS: &str = "model.permissions";
/// What [`ReviewerReport::chosen_by`] says when no setting named the reviewer.
pub const CHOSEN_BY_SERVO: &str = "Servo";

/// Whether names on this system's usual file system ignore case, so that `RM`
/// runs `rm`. A case-sensitive volume is then held to rules a little stricter
/// than it needs, never looser.
pub const NAMES_IGNORE_CASE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// `letter` in the form command names are compared in where case is ignored.
/// The fold is the full one, as a file system that ignores case makes it, so one
/// letter can come to several.
fn folded_case(letter: char) -> impl Iterator<Item = char> {
    letter
        .to_lowercase()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
}

/// `name` as two names are compared where the file system ignores case, and as
/// written where it does not.
#[must_use]
pub fn folded_name(name: &str) -> String {
    if NAMES_IGNORE_CASE {
        name.chars().flat_map(folded_case).collect()
    } else {
        name.to_owned()
    }
}

/// What one entry says about one kind of access to the files its glob names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileRule {
    pub pattern: PathGlob,
    pub access: PermissionAccess,
    pub verdict: PermissionVerdict,
}

impl FileRule {
    #[must_use]
    pub fn new(pattern: PathGlob, access: PermissionAccess, verdict: PermissionVerdict) -> Self {
        Self {
            pattern,
            access,
            verdict,
        }
    }
}

/// How the file rules an executor was built with apply to one spawn.
///
/// It is not part of a [`Grant`](crate::Grant), because a grant ends the
/// command's whole process group with its shell, and allowing a file must not
/// change how a command that leaves a server running behaves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileAccess {
    /// Every file rule holds, except `ask` rules on the files the owner allowed.
    /// Each entry of `approved` has the verdict [`PermissionVerdict::Allow`]. A
    /// `deny` rule holds whatever is listed.
    #[non_exhaustive]
    Enforced { approved: Vec<FileRule> },
    /// No file rule applies. Only a command the owner typed runs this way.
    Unrestricted,
}

impl FileAccess {
    /// The rules hold, apart from `ask` rules on `approved`.
    #[must_use]
    pub fn enforced(approved: Vec<FileRule>) -> Self {
        Self::Enforced { approved }
    }
}

impl Default for FileAccess {
    fn default() -> Self {
        Self::enforced(Vec::new())
    }
}

#[cfg(test)]
mod tests;
