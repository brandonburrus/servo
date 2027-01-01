//! What an agent's session is held to when somebody opens it directly.
//!
//! While the session that started it is open, an agent has that one's permissions.
//! Opened by itself it has permissions of its own, and these keep them from being
//! looser than what is chosen above it.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{
    Event, EventPayload, FileRule, PathGlob, PermissionMode, PermissionModeSource,
    PermissionVerdict, Result,
};

use super::inherit::{anchored, is_relative};
use super::policy::Policy;
use super::state::Remembered;
use crate::config::GuardedFile;
use crate::session::{checkout_of, copied_through};
use crate::store::folder_of;

/// The sessions above one that another session started, from their logs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lineage {
    /// The strictest mode chosen in one of them.
    mode: Option<PermissionMode>,
    /// Where each works, the one that nobody started last.
    folders: Vec<PathBuf>,
}

impl Lineage {
    /// Take in the log of the next session up.
    pub fn add(&mut self, events: &[Event]) {
        let started = events.iter().any(|event| {
            matches!(
                &event.payload,
                EventPayload::SessionCreated {
                    parent_id: Some(_),
                    ..
                }
            )
        });
        // An agent that began with a copy of the conversation above it was never in
        // the mode that copy names: it followed the session it was copied from.
        let copied = if started { copied_through(events) } else { 0 };
        let own = events
            .iter()
            .position(|event| event.seq().is_some_and(|seq| seq > copied))
            .map_or(&[][..], |first| &events[first..]);
        self.mode = self.mode.max(Remembered::from_events(own).mode());
        self.folders.extend(folder_of(events).map(PathBuf::from));
    }

    /// Where the session at the top works.
    #[must_use]
    pub fn top_folder(&self) -> Option<&Path> {
        self.folders.last().map(PathBuf::as_path)
    }
}

/// A [`Lineage`] as it bears on one session.
pub(crate) struct Held {
    mode: Option<PermissionMode>,
    /// The checkouts of the sessions above, less the one this session works in.
    checkouts: Vec<PathBuf>,
}

impl Held {
    pub(crate) fn of(lineage: &Lineage, here: &Path) -> Self {
        let mut checkouts: Vec<PathBuf> = Vec::new();
        for folder in &lineage.folders {
            let checkout = checkout_of(folder, folder);
            if checkout != here && !checkouts.contains(&checkout) {
                checkouts.push(checkout);
            }
        }
        Self {
            mode: lineage.mode,
            checkouts,
        }
    }

    pub(crate) fn mode(&self) -> Option<PermissionMode> {
        self.mode
    }

    /// Whether the entries of `policy` can be kept in every checkout above.
    pub(crate) fn check(&self, policy: &Policy) -> Result<()> {
        self.above(policy).map(drop)
    }

    /// Hold `policy`, which passed [`check`](Self::check), to the mode and the
    /// checkouts above.
    pub(crate) fn apply(&self, policy: &mut Policy) {
        if let Some(mode) = self.mode.filter(|mode| *mode > policy.mode) {
            policy.mode = mode;
            policy.mode_source = PermissionModeSource::Parent;
        }
        policy.files.extend(self.above(policy).unwrap_or_default());
    }

    /// The relative entries of `policy` that ask or refuse, as entries about each of
    /// the checkouts above alone.
    fn above(&self, policy: &Policy) -> Result<Vec<GuardedFile>> {
        let mut above = Vec::new();
        for checkout in &self.checkouts {
            for GuardedFile { rule, source } in &policy.files {
                let pattern = rule.pattern.as_str();
                if rule.verdict == PermissionVerdict::Allow || !is_relative(pattern) {
                    continue;
                }
                let pattern = PathGlob::parse(&anchored(checkout, pattern))?;
                above.push(GuardedFile {
                    rule: FileRule::new(pattern, rule.access, rule.verdict),
                    source: source.clone(),
                });
            }
        }
        Ok(above)
    }
}
