//! What a session is held to because other sessions wrote to it, until its owner writes.
//!
//! Only what narrows is taken, so a message can never have a session do more than it could
//! before. The contract is `spec/tech/session-messages.md`.

use std::path::Path;

use servo_agent_plugin_sdk::{
    Error, FileRule, NetworkMode, NetworkPolicy, PathGlob, PermissionAccess, PermissionEntry,
    PermissionKind, PermissionMode, PermissionModeSource, PermissionVerdict, Result,
    SandboxPosture, SessionLimits,
};

use super::inherit::{anchored, is_relative};
use super::policy::{Allowed, Policy};
use crate::config::{CommandRule, GuardedFile};

/// The limits of the sessions that wrote to this one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Written(Vec<SessionLimits>);

impl Written {
    pub(super) fn add(&mut self, limits: SessionLimits) {
        if !self.0.contains(&limits) {
            self.0.push(limits);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The strictest mode among them.
    pub(super) fn mode(&self) -> Option<PermissionMode> {
        self.0.iter().map(|limits| limits.mode).max()
    }

    /// Whether one of them comes from a session without a network.
    pub(super) fn is_offline(&self) -> bool {
        self.0.iter().any(|limits| limits.offline)
    }

    /// Hold `policy` of a session that works in `here` to all of them.
    pub(super) fn apply(&self, policy: &mut Policy, here: Option<&Path>) {
        for limits in &self.0 {
            if limits.mode > policy.mode {
                policy.mode = limits.mode;
                policy.mode_source = PermissionModeSource::Sender;
            }
            policy.read_only_commands &= limits.read_only_commands;
            // Each was read when the limits were taken in, or the message was refused.
            let Ok(entries) = Entries::of(limits, here) else {
                continue;
            };
            for rule in entries.commands {
                if !policy.commands.contains(&rule) {
                    policy.commands.push(rule);
                }
            }
            for file in entries.files {
                if !policy.files.contains(&file) {
                    policy.files.push(file);
                }
            }
        }
    }
}

/// Whether all of `limits` can be read in a session that works in `here`.
pub(super) fn check(limits: &SessionLimits, here: Option<&Path>) -> Result<()> {
    Entries::of(limits, here).map(drop)
}

/// The entries of one session that wrote, as they hold here.
#[derive(Default)]
struct Entries {
    commands: Vec<CommandRule>,
    files: Vec<GuardedFile>,
}

impl Entries {
    fn of(limits: &SessionLimits, here: Option<&Path>) -> Result<Self> {
        let mut entries = Self::default();
        let is_elsewhere = here != Some(limits.checkout.as_path());
        for entry in &limits.entries {
            if entry.verdict == PermissionVerdict::Allow {
                continue;
            }
            let mut pattern = entry.pattern.clone();
            // It was written about the files of that checkout.
            if is_elsewhere && pattern.kind == PermissionKind::File && is_relative(&pattern.pattern)
            {
                pattern.pattern = anchored(&limits.checkout, &pattern.pattern);
            }
            match Allowed::read(&pattern)? {
                Allowed::Command(glob) => entries.commands.push(CommandRule {
                    glob,
                    verdict: entry.verdict,
                    source: entry.source.clone(),
                    from_project: true,
                }),
                Allowed::File(pattern, access) => entries.files.push(GuardedFile {
                    rule: FileRule::new(pattern, access, entry.verdict),
                    source: entry.source.clone(),
                }),
            }
        }
        for closed in &limits.closed {
            let path = closed.display().to_string();
            if closed.to_str().is_none() || path.contains(['*', '?', '[', ']', '{', '}', '\\']) {
                return Err(Error::Invalid(format!(
                    "{path} is not a path that a rule can name"
                )));
            }
            for pattern in [path.clone(), format!("{path}/**")] {
                for access in [PermissionAccess::Read, PermissionAccess::Write] {
                    let pattern = PathGlob::parse(&pattern)?;
                    entries.files.push(GuardedFile {
                        rule: FileRule::new(pattern, access, PermissionVerdict::Deny),
                        source: None,
                    });
                }
            }
        }
        Ok(entries)
    }
}

/// The entries of `policy` that another session can be held to.
pub(super) fn narrowing(policy: &Policy) -> Vec<PermissionEntry> {
    let mut entries = policy.entries();
    entries.retain(|entry| entry.verdict != PermissionVerdict::Allow);
    entries
}

/// `limits` as a session with `own` confinement can hold them, or nothing when it cannot.
///
/// A sandbox is not put around a session that has none. Where it reaches hosts that the other
/// may not, it goes without a network, since nothing here holds it to two lists at once.
pub(crate) fn holdable(
    mut limits: SessionLimits,
    own: Option<&SandboxPosture>,
    denied: Option<&[std::path::PathBuf]>,
) -> Option<SessionLimits> {
    let own = own.filter(|posture| posture.sandboxed);
    if !limits.sandboxed {
        limits.closed.clear();
        limits.network = None;
        return (!limits.offline || own.is_some()).then_some(limits);
    }
    let own = own?;
    // What is closed here already needs no entry.
    let denied = denied?;
    limits
        .closed
        .retain(|path| !denied.iter().any(|closed| path.starts_with(closed)));
    if let Some(theirs) = &limits.network
        && !is_within(&own.network, theirs)
    {
        limits.offline = true;
    }
    Some(limits)
}

/// Whether what `own` lets through is let through by `theirs` too.
fn is_within(own: &NetworkPolicy, theirs: &NetworkPolicy) -> bool {
    let denies = theirs.deny.iter().all(|host| own.deny.contains(host));
    let connects = own.connect.iter().all(|port| theirs.connect.contains(port));
    let modes = match (own.mode, theirs.mode) {
        (NetworkMode::Off, _) | (_, NetworkMode::Open) => true,
        (NetworkMode::Allowlist, NetworkMode::Allowlist) => {
            own.allow.iter().all(|host| theirs.allow.contains(host))
        }
        _ => false,
    };
    connects && modes && (denies || own.mode == NetworkMode::Off)
}

#[cfg(test)]
mod tests;
