//! Settling whether a line may run: the check, the question, and the refusal.
//!
//! What a line holds and what the rules say about it is decided in
//! [`crate::permissions`]. This is the part that needs a session: the owner's
//! desk, the hooks, and the log.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_sdk::{
    ApprovalBy, COMMAND_PERMISSION_KIND, CallId, CommandEffect, CommittedPayload, FileAccess,
    FileRule, HookPayload, HookPoint, PathGlob, PermissionAccess, PermissionAnswer,
    PermissionCause, PermissionDecision, PermissionId, PermissionItem, PermissionKind,
    PermissionVerdict,
};
use tokio_util::sync::CancellationToken;

use super::Ids;
use super::owner::OwnerRequests;
use crate::events::Emitter;
use crate::hooks::{HookChain, Verdict};
use crate::permissions::{Allowed, Examined, Permissions, Policy, Surroundings, examine};
use crate::plugins::RedactionBoundary;

/// What a line needs permission for, once it has been examined.
pub(crate) struct Asked<'a> {
    pub(crate) line: &'a str,
    pub(crate) call_id: Option<&'a CallId>,
    pub(crate) examined: Examined,
    /// The line already ran once, and allowing it runs it again.
    pub(crate) rerun: bool,
}

/// What became of the question.
#[derive(Debug)]
pub(crate) enum Settled {
    /// It runs. `approved` are the guarded files it was allowed to touch.
    Runs {
        approved: Vec<FileRule>,
    },
    Refused(Refusal),
    /// The turn or the call went away while it waited.
    Cancelled,
}

/// Why a line does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// What the model is told.
    pub(crate) reason: String,
    /// Nobody could be asked, which is what `--on-ask fail` ends a run for.
    pub(crate) unanswered: bool,
}

/// Settles permission for one session's lines, wherever they come from: a
/// `bash` call before it starts, a call stopped at a guarded file, or a Servo
/// command a script reached.
#[derive(Clone)]
pub(crate) struct Gate {
    pub(crate) permissions: Arc<Permissions>,
    pub(crate) owner: Arc<OwnerRequests>,
    pub(crate) emitter: Emitter,
    pub(crate) redaction: RedactionBoundary,
    pub(crate) hooks: HookChain,
    pub(crate) ids: Ids,
}

impl Gate {
    /// Read `line` and hold it against the policy, on a thread that may block.
    /// `None` when nothing could be refused or asked about.
    pub(crate) async fn examine(
        &self,
        line: &str,
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Option<Examined> {
        let policy = self.permissions.policy();
        if !policy.in_use() {
            return None;
        }
        let hosted = Arc::clone(&around.hosted);
        let read = {
            let line = line.to_owned();
            let policy = Arc::clone(&policy);
            tokio::task::spawn_blocking(move || examine(&line, &policy, &around)).await
        };
        let mut examined = match read {
            Ok(examined) => examined,
            // A check that broke down has not said the line is fine.
            Err(_) => Examined {
                unreadable: Some("reading it failed".to_owned()),
                ..Examined::clear()
            },
        };
        settle_hosted(&mut examined, &hosted, cancel).await;
        Some(examined)
    }

    /// Ask whoever can answer, unless the rules already did.
    pub(crate) async fn settle(&self, asked: Asked<'_>, cancel: &CancellationToken) -> Settled {
        match asked.examined.verdict() {
            PermissionVerdict::Allow => {
                return Settled::Runs {
                    approved: Vec::new(),
                };
            }
            PermissionVerdict::Deny => {
                let reason = asked
                    .examined
                    .items
                    .iter()
                    .find(|item| item.verdict == PermissionVerdict::Deny)
                    .map_or_else(
                        || "it is not allowed".to_owned(),
                        |item| format!("{} is refused by {}", named(item), because(&item.cause)),
                    );
                return Settled::Refused(Refusal {
                    reason: self
                        .redaction
                        .redact_text(&with_outcome(reason, asked.rerun)),
                    unanswered: false,
                });
            }
            _ => {}
        }

        let permission_id = PermissionId::new(self.ids.next("perm"));
        let requested = self.requested(&permission_id, &asked);
        let by_hook = self
            .ask_hooks(&permission_id, &asked, &requested, cancel)
            .await;
        let asks = self.owner.report().asks;
        let memorable = asked.examined.unreadable.is_none()
            && asked
                .examined
                .items
                .iter()
                .all(|item| item.suggested.is_some());
        // Registered before the question is recorded: whoever reads the record
        // can answer it at once.
        let waiting = (by_hook.is_none() && asks).then(|| {
            self.owner.wait_for_permission(
                permission_id.clone(),
                memorable,
                memorable
                    && asked
                        .examined
                        .items
                        .iter()
                        .all(PermissionItem::can_be_always),
            )
        });
        self.emitter.commit(requested);

        let mut cancelled = false;
        let (answer, by) = match (by_hook, waiting) {
            (Some(answer), _) => (answer, ApprovalBy::Hook),
            // A question the log could not take is never shown, so waiting for its
            // answer would hold the turn for good.
            (None, Some(waiting)) if self.emitter.failure().is_none() => {
                let answer = tokio::select! {
                    biased;
                    () = cancel.cancelled() => {
                        cancelled = true;
                        None
                    }
                    answer = waiting => answer.ok(),
                };
                (
                    answer.unwrap_or(PermissionAnswer::deny(None)),
                    ApprovalBy::User,
                )
            }
            _ => (PermissionAnswer::deny(None), ApprovalBy::Policy),
        };
        self.owner.forget_permission(&permission_id);
        self.record(&permission_id, &answer, by);
        if cancelled {
            return Settled::Cancelled;
        }
        // Nothing runs on an answer the log does not hold.
        let kept = self.keep(&answer) && self.emitter.failure().is_none();
        match answer {
            PermissionAnswer::Deny { reason, .. } => {
                Settled::Refused(self.refused(&asked, by, reason.as_deref()))
            }
            _ if !kept => Settled::Cancelled,
            _ => Settled::Runs {
                approved: approved(&asked.examined.items),
            },
        }
    }

    /// The question as the log holds it, with everything in it redacted.
    fn requested(&self, permission_id: &PermissionId, asked: &Asked<'_>) -> CommittedPayload {
        let line = self.redaction.redact_text(asked.line);
        let items = asked
            .examined
            .items
            .iter()
            .cloned()
            .map(|item| self.redacted_item(item, asked.line, &line))
            .collect();
        CommittedPayload::PermissionRequested {
            permission_id: permission_id.clone(),
            call_id: asked.call_id.cloned(),
            line,
            items,
            unreadable: asked.examined.unreadable.clone(),
            rerun: asked.rerun,
        }
    }

    fn redacted_item(&self, mut item: PermissionItem, raw: &str, shown: &str) -> PermissionItem {
        let scrub = |text: &mut String| *text = self.redaction.redact_text(text);
        item.words.iter_mut().flatten().for_each(scrub);
        item.path.iter_mut().for_each(scrub);
        item.suggested.iter_mut().for_each(scrub);
        // Redaction can move what follows it, so the position is found again in
        // the line as it is shown, or dropped when it is not there.
        let moved = item.start.zip(item.end).and_then(|(start, end)| {
            let lead = self.redaction.redact_text(raw.get(..start)?);
            let part = self.redaction.redact_text(raw.get(start..end)?);
            shown
                .strip_prefix(lead.as_str())?
                .starts_with(part.as_str())
                .then(|| (lead.len(), lead.len() + part.len()))
        });
        item.start = moved.map(|(start, _)| start);
        item.end = moved.map(|(_, end)| end);
        item
    }

    /// What a `permission_request` handler says, when one says anything.
    async fn ask_hooks(
        &self,
        permission_id: &PermissionId,
        asked: &Asked<'_>,
        requested: &CommittedPayload,
        cancel: &CancellationToken,
    ) -> Option<PermissionAnswer> {
        if !self.hooks.has(HookPoint::PermissionRequest) {
            return None;
        }
        let mut payload = HookPayload::new(HookPoint::PermissionRequest);
        payload.approval_id = Some(permission_id.to_string());
        payload.call_id = asked.call_id.map(ToString::to_string);
        payload.kind = Some(COMMAND_PERMISSION_KIND.to_owned());
        payload.detail = serde_json::to_value(requested).ok();
        match self.hooks.observe(payload, Some(cancel)).await {
            Verdict::Allow { .. } => Some(PermissionAnswer::Once),
            Verdict::Deny { reason, .. } | Verdict::Block { reason, .. } => {
                Some(PermissionAnswer::deny(Some(reason)))
            }
            _ => None,
        }
    }

    fn record(&self, permission_id: &PermissionId, answer: &PermissionAnswer, by: ApprovalBy) {
        let (answer, reason) = match answer {
            PermissionAnswer::Deny { reason, .. } => (PermissionDecision::Deny, reason.as_deref()),
            PermissionAnswer::Once => (PermissionDecision::Once, None),
            PermissionAnswer::Session(_) => (PermissionDecision::Session, None),
            PermissionAnswer::Always(_) => (PermissionDecision::Always, None),
            _ => (PermissionDecision::Deny, None),
        };
        self.emitter.commit(CommittedPayload::PermissionResolved {
            permission_id: permission_id.clone(),
            answer,
            by,
            reason: reason.map(|reason| self.redaction.redact_text(reason)),
        });
    }

    /// Hold on to an answer that outlasts the line, and say whether that worked.
    fn keep(&self, answer: &PermissionAnswer) -> bool {
        match answer {
            PermissionAnswer::Session(patterns) => self.permissions.remember(patterns).is_ok(),
            PermissionAnswer::Always(patterns) => self.permissions.add_entries(patterns).is_ok(),
            _ => true,
        }
    }

    fn refused(&self, asked: &Asked<'_>, by: ApprovalBy, reason: Option<&str>) -> Refusal {
        let what = asked.examined.unreadable.as_ref().map_or_else(
            || {
                asked
                    .examined
                    .items
                    .first()
                    .map_or_else(|| "this line".to_owned(), named)
            },
            |why| format!("this line, which could not be read ({why}),"),
        );
        let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
        let said = match (by, reason) {
            (ApprovalBy::User, None) => format!("the owner refused {what}"),
            (ApprovalBy::User, Some(reason)) => format!("the owner refused {what}: {reason}"),
            (ApprovalBy::Hook, reason) => {
                format!(
                    "a hook refused {what}: {}",
                    reason.unwrap_or("no reason given")
                )
            }
            _ => {
                let cause = asked
                    .examined
                    .items
                    .first()
                    .map(|item| format!(" ({})", because(&item.cause)))
                    .unwrap_or_default();
                format!(
                    "{what} needs the owner's permission{cause}, and nobody can give it in this \
                     session"
                )
            }
        };
        Refusal {
            reason: self.redaction.redact_text(&with_outcome(said, asked.rerun)),
            unanswered: by == ApprovalBy::Policy,
        }
    }
}

/// The files an answer let a line touch.
fn approved(items: &[PermissionItem]) -> Vec<FileRule> {
    items
        .iter()
        .filter_map(|item| {
            Some(FileRule::new(
                PathGlob::literal(Path::new(item.path.as_deref()?)),
                item.access?,
                PermissionVerdict::Allow,
            ))
        })
        .collect()
}

/// How the sandbox holds file rules around a run: past the `ask` rules on what
/// this line was allowed and what the session was, and no others.
pub(crate) fn file_access(policy: &Policy, approved: &[FileRule]) -> FileAccess {
    let remembered = policy.answers.iter().filter_map(|answer| match answer {
        Allowed::File(glob, access) => Some(FileRule::new(
            glob.clone(),
            *access,
            PermissionVerdict::Allow,
        )),
        Allowed::Command(_) => None,
    });
    FileAccess::enforced(approved.iter().cloned().chain(remembered).collect())
}

/// Let the commands this session hosts say whether they only touch it, for the
/// ones nothing else settled.
async fn settle_hosted(
    examined: &mut Examined,
    hosted: &std::collections::BTreeMap<String, Arc<dyn servo_agent_sdk::Command>>,
    cancel: &CancellationToken,
) {
    let mut harmless = Vec::new();
    for unsettled in std::mem::take(&mut examined.unsettled) {
        let Some(command) = hosted.get(&unsettled.name) else {
            continue;
        };
        let effect = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            effect = command.effect(&unsettled.argv) => effect,
        };
        if effect == CommandEffect::Session {
            harmless.push(unsettled.item);
        }
    }
    let mut index = 0;
    examined.items.retain(|_| {
        index += 1;
        !harmless.contains(&(index - 1))
    });
}

/// The root of the checkout that holds `dir`, or `workspace` outside one.
pub(crate) fn checkout_of(dir: &Path, workspace: &Path) -> PathBuf {
    dir.ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(workspace)
        .to_path_buf()
}

/// An item as a sentence names it.
fn named(item: &PermissionItem) -> String {
    match item.kind {
        PermissionKind::File => format!(
            "{} {}",
            match item.access {
                Some(PermissionAccess::Read) => "reading",
                _ => "writing",
            },
            item.path.as_deref().unwrap_or("a file")
        ),
        _ => {
            let words: Vec<&str> = item
                .words
                .iter()
                .map(|word| word.as_deref().unwrap_or("..."))
                .collect();
            format!("`{}`", words.join(" "))
        }
    }
}

/// Why an item was decided the way it was, as a sentence says it.
fn because(cause: &PermissionCause) -> String {
    match cause {
        PermissionCause::Entry { entry, source, .. } => match source {
            Some(source) => format!("the entry \"{entry}\" in {source}"),
            None => format!("the entry \"{entry}\""),
        },
        PermissionCause::Mode { mode, .. } => format!("permission mode {}", mode.as_str()),
        PermissionCause::Guard { reason, .. } => reason.clone(),
        _ => "a permission rule".to_owned(),
    }
}

fn with_outcome(reason: String, rerun: bool) -> String {
    if rerun {
        format!("{reason}. It was not run again")
    } else {
        format!("{reason}. Nothing on the line ran")
    }
}

#[cfg(test)]
mod tests;
