//! What a line would come to in a session here, part by part, without one.
//!
//! The decision is [`examine`]'s, so this cannot say other than a session would.
//! What it adds is the parts a session never has to talk about: the commands
//! and redirections that are allowed, and what allows each.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_sdk::{
    Command, PathPlaces, PermissionAccess, PermissionCause, PermissionCheck, PermissionCheckPart,
    PermissionMode, PermissionModeSource, PermissionVerdict,
};
use tokio_util::sync::CancellationToken;

use super::links::{Links, plain};
use super::reader::read_line;
use super::{Allowed, Policy, Surroundings, examine};
use crate::config::PermissionsConfig;
use crate::session::{checkout_of, settle_hosted, spelled};

/// Where a line would run.
pub struct PermissionPlace {
    pub dir: PathBuf,
    pub home: Option<PathBuf>,
    /// Every folder outside the checkout that the line's commands could write.
    pub writable: Vec<PathBuf>,
    /// The `PATH` its commands are found on.
    pub path: Option<OsString>,
    /// Whether a sandbox would confine the line.
    pub confined: bool,
    /// Servo's own commands, which can say that they only touch the session.
    pub hosted: BTreeMap<String, Arc<dyn Command>>,
}

impl fmt::Debug for PermissionPlace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PermissionPlace")
            .field("dir", &self.dir)
            .field("confined", &self.confined)
            .field("hosted", &self.hosted.keys())
            .finish_non_exhaustive()
    }
}

/// What a line comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Explanation {
    /// The strictest thing said about any part of it.
    pub verdict: PermissionVerdict,
    /// Why the line could not be read, when it would be asked about for that.
    pub unreadable: Option<String>,
    pub mode: PermissionMode,
    /// The mode is `auto` and no entry decides the line, so the reviewer would.
    pub reviewed: bool,
    /// All it does is edit the project's own files, which needs no review where a
    /// checkpoint can take it back.
    pub plain_edit: bool,
    pub parts: Vec<ExplainedPart>,
}

/// One command of a line, or one file it names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExplainedPart {
    /// The command's words, with `...` for one known only when it runs.
    pub command: Option<String>,
    /// The file, absolute. Absent for a command.
    pub path: Option<String>,
    pub access: Option<PermissionAccess>,
    pub verdict: PermissionVerdict,
    /// The entry, the mode, or the rule that decided. Absent for a command that
    /// `manual` allows because it only reads or only touches the session.
    pub cause: Option<PermissionCause>,
}

/// Say what `config` would make of `line` at `place`, in `mode` when one is given.
///
/// It reads files to follow links and to find programs, and runs none of the
/// line. It does not know what an owner answered in a session.
pub async fn explain_permissions(
    line: &str,
    config: &PermissionsConfig,
    mode: Option<PermissionMode>,
    place: PermissionPlace,
) -> Explanation {
    let mut policy = Policy::of(config);
    if let Some(mode) = mode {
        policy.mode = mode;
        policy.mode_source = PermissionModeSource::Config("--mode".to_owned());
    }
    let checkout = checkout_of(&place.dir, &place.dir);
    let around = Surroundings {
        dir: place.dir,
        checkout: checkout.clone(),
        workspace: checkout,
        owners: None,
        home: place.home,
        writable: place.writable,
        path: place.path,
        confined: place.confined,
        hosted: Arc::new(place.hosted),
        shell: None,
    };
    explain(line, &policy, &around).await
}

/// Say what `policy` makes of `line` in a session, for whoever asks before it runs.
pub(crate) async fn check_permissions(
    line: &str,
    policy: Arc<Policy>,
    around: Surroundings,
) -> PermissionCheck {
    let found = explain(line, &policy, &around).await;
    let parts = found.parts.into_iter().map(|part| {
        let text = part.command.or(part.path).unwrap_or_default();
        PermissionCheckPart::new(text, part.access, part.verdict, part.cause)
    });
    PermissionCheck::new(found.verdict, parts.collect())
        .with_reviewed(found.reviewed)
        .with_unreadable(found.unreadable)
}

async fn explain(line: &str, policy: &Policy, around: &Surroundings) -> Explanation {
    let mut examined = examine(line, policy, around);
    settle_hosted(
        &mut examined,
        &around.hosted,
        false,
        &CancellationToken::new(),
    )
    .await;

    let by_mode = || {
        let source = match &policy.mode_source {
            PermissionModeSource::Config(file) => Some(file.clone()),
            _ => None,
        };
        (policy.mode == PermissionMode::All).then(|| PermissionCause::mode(policy.mode, source))
    };
    let reading = read_line(line, around);
    let mut parts: Vec<ExplainedPart> = Vec::new();
    for command in &reading.commands {
        let words = command.argv();
        let stands = examined
            .items
            .iter()
            .find(|item| item.path.is_none() && item.words == words);
        let part = match stands {
            Some(item) => ExplainedPart {
                command: Some(spelled(&words)),
                path: None,
                access: None,
                verdict: item.verdict,
                cause: Some(item.cause.clone()),
            },
            None => ExplainedPart {
                command: Some(spelled(&words)),
                path: None,
                access: None,
                verdict: PermissionVerdict::Allow,
                cause: policy
                    .commands
                    .iter()
                    .find(|rule| {
                        rule.verdict == PermissionVerdict::Allow && rule.glob.covers(&words)
                    })
                    .map(|rule| PermissionCause::entry(rule.glob.as_str(), rule.source.clone()))
                    .or_else(|| {
                        let answers = policy.answers.iter();
                        let mut globs = answers.filter_map(|answer| match answer {
                            Allowed::Command(glob) => Some(glob),
                            _ => None,
                        });
                        let glob = globs.find(|glob| glob.covers(&words))?;
                        Some(PermissionCause::entry(glob.as_str(), None))
                    })
                    .or_else(by_mode),
            },
        };
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts.extend(
        examined
            .items
            .iter()
            .filter(|item| item.path.is_some())
            .map(|item| ExplainedPart {
                command: None,
                path: item.path.clone(),
                access: item.access,
                verdict: item.verdict,
                cause: Some(item.cause.clone()),
            }),
    );
    // What the line opens that nothing stands against.
    let links = Links::default();
    let places = PathPlaces::new(&around.checkout, around.home.as_deref(), &around.writable);
    for redirect in &reading.redirects {
        let Some(target) = redirect.target.known() else {
            continue;
        };
        for folder in redirect.places.iter().flatten() {
            let path = plain(&folder.join(target));
            let shown = path.display().to_string();
            let listed = parts.iter().any(|part| {
                part.path.as_deref() == Some(&shown) && part.access == Some(redirect.access)
            });
            let entry = policy
                .files
                .iter()
                .filter(|file| file.rule.verdict == PermissionVerdict::Allow)
                .filter(|file| file.rule.access == redirect.access)
                .find(|file| {
                    file.rule.pattern.resolve(&places).is_ok_and(|matcher| {
                        matcher.is_match(&path) || matcher.is_match(&links.follow(&path))
                    })
                })
                .map(|file| {
                    PermissionCause::entry(file.rule.pattern.as_str(), file.source.clone())
                });
            if let Some(cause) = entry.or_else(by_mode)
                && !listed
            {
                parts.push(ExplainedPart {
                    command: None,
                    path: Some(shown),
                    access: Some(redirect.access),
                    verdict: PermissionVerdict::Allow,
                    cause: Some(cause),
                });
            }
        }
    }
    Explanation {
        verdict: examined.verdict(),
        reviewed: examined.needs_review(),
        plain_edit: examined
            .review
            .as_ref()
            .is_some_and(|review| review.edits.is_some()),
        unreadable: examined.unreadable,
        mode: policy.mode,
        parts,
    }
}

#[cfg(test)]
mod tests;
