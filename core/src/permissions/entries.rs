//! Finding the entries that could be about a command.

use servo_agent_sdk::{CommandGlob, NAMES_IGNORE_CASE, PermissionVerdict};

use super::policy::Policy;
use crate::config::CommandRule;

/// The policy's command entries, with what each asks of a command's name.
///
/// Matching a glob against a whole command takes long enough that two hundred of
/// them would be most of the time a line is held up. Nearly all are about some
/// other command, which its name already says.
pub(super) struct Entries<'a> {
    entries: Vec<(&'a CommandRule, NameTest)>,
}

impl<'a> Entries<'a> {
    pub(super) fn new(policy: &'a Policy) -> Self {
        let entries = policy
            .commands
            .iter()
            .map(|rule| (rule, NameTest::of(&rule.glob)))
            .collect();
        Self { entries }
    }

    /// The entries with `verdict` that may match a command called `name`.
    pub(super) fn about<'b>(
        &'b self,
        name: &'b Name,
        verdict: PermissionVerdict,
    ) -> impl Iterator<Item = &'a CommandRule> + 'b {
        self.entries
            .iter()
            .filter(move |(rule, test)| rule.verdict == verdict && test.allows(name))
            .map(|(rule, _)| *rule)
    }
}

/// A command's name in the letters names are compared in.
pub(super) struct Name {
    whole: String,
    /// Where its last part starts.
    last: usize,
}

impl Name {
    pub(super) fn of(name: &str) -> Self {
        let whole: String = name.chars().map(fold).collect();
        let last = whole
            .rfind('/')
            .map(|slash| slash + 1)
            .filter(|last| *last < whole.len())
            .unwrap_or_default();
        Self { whole, last }
    }
}

/// What the name of a command a glob matches has to start with.
struct NameTest {
    start: String,
    /// The name ends there, at least as a word.
    ends: bool,
    names_path: bool,
}

impl NameTest {
    fn of(glob: &CommandGlob) -> Self {
        let first = glob.as_str().split(' ').next().unwrap_or_default();
        let fixed = first.split('*').next().unwrap_or_default();
        Self {
            start: fixed.chars().map(fold).collect(),
            ends: fixed.len() == first.len(),
            names_path: first.contains('/'),
        }
    }

    /// Whether the glob may match a command called `name`. A name can hold a space,
    /// which counts as the end of a word.
    fn allows(&self, name: &Name) -> bool {
        let shown = if self.names_path {
            name.whole.as_str()
        } else {
            &name.whole[name.last..]
        };
        shown
            .strip_prefix(self.start.as_str())
            .is_some_and(|rest| !self.ends || rest.chars().next().is_none_or(char::is_whitespace))
    }
}

fn fold(letter: char) -> char {
    if NAMES_IGNORE_CASE {
        letter.to_lowercase().next().unwrap_or(letter)
    } else {
        letter
    }
}

#[cfg(test)]
mod tests;
