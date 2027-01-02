//! The review of a line in the permission mode `auto`: whether it is needed, what the
//! reviewer is shown, and what becomes of a line it flags.
//!
//! What was flagged before is [`crate::permissions::History`], and the reviewer is
//! [`crate::review`]. The contract is `spec/tech/auto-permissions.md`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{
    AllowedBy, CommittedPayload, NetworkMode, NetworkPolicy, OwnerRefusal, PermissionCause, ReqId,
    Result, Review, ReviewAnswer, ReviewContext, ReviewPlace, ReviewRequest, ReviewResult,
    SandboxPosture, SessionId,
};
use tokio_util::sync::CancellationToken;

use super::permission::{Asked, Gate, Refusal, item_as_text};
use crate::decision::Asking;
use crate::metering::Meter;
use crate::permissions::{Before, Flag, Surroundings, ToReview, Tried, is_closed, remembered_as};
use crate::review::Reviewing;
use crate::review::seen::{Seen, branch, read_scripts};
use crate::tree::Tree;

/// How long a review may take, retries included.
const REVIEW_LIMIT: Duration = Duration::from_secs(30);
/// How long the checkpoints have to say that they can undo a line.
const UNDO_LIMIT: Duration = Duration::from_millis(50);
/// Where what a reviewer was sent is kept, in the session's directory.
pub(crate) const KEPT_DIR: &str = "reviews";

/// What a review needs of the session it is made for.
#[derive(Clone, Debug)]
pub(crate) struct Reviews {
    pub(crate) session: SessionId,
    pub(crate) tree: Tree,
    pub(crate) posture: SandboxPosture,
    pub(crate) session_dir: Option<PathBuf>,
}

/// What the mode `auto` makes of a line.
pub(super) enum Reviewed {
    /// The review, or that it needs none, lets it run.
    Runs(AllowedBy),
    Refused(Refusal),
    /// The owner is asked, for this reason.
    Ask(PermissionCause),
    /// Whoever wanted it went away.
    Cancelled,
}

/// What came of a review, as it is recorded.
struct Outcome {
    result: ReviewResult,
    reason: Option<String>,
    error: Option<String>,
    answers: Vec<ReviewAnswer>,
    req_ids: Vec<ReqId>,
    wording: u32,
}

impl Outcome {
    fn failed(error: String) -> Self {
        Self {
            result: ReviewResult::Failed,
            reason: None,
            error: Some(error),
            answers: Vec::new(),
            req_ids: Vec::new(),
            wording: 0,
        }
    }

    fn of(review: Review) -> Self {
        let answers = review.decision.answers.into_iter();
        Self {
            result: if review.flagged {
                ReviewResult::Flag
            } else {
                ReviewResult::Allow
            },
            reason: review.reason.filter(|_| review.flagged),
            error: None,
            answers: answers
                .map(|answer| ReviewAnswer::new(answer.id, answer.yes, answer.probability))
                .collect(),
            req_ids: review.decision.req_ids,
            wording: review.wording,
        }
    }
}

impl Gate {
    /// Decide a line that only the mode `auto` stands against.
    pub(super) async fn review(
        &self,
        asked: &Asked<'_>,
        what: &ToReview,
        cancel: &CancellationToken,
    ) -> Reviewed {
        let line = if what.line.is_empty() {
            asked.line
        } else {
            &what.line
        };
        let raw = line;
        let line = self.desk.redaction.redact_text(line);
        let withheld = takes_more_than_a_word(raw, &line);
        // The events about it have it as it was written, and are not to wait for a reader.
        let written = self.desk.redaction.redact_text(asked.line);
        let bare = line.clone();
        let read = tokio::task::spawn_blocking(move || {
            remembered_as(&written);
            remembered_as(&bare)
        });
        let kinds = read.await.map(|read| read.kinds).unwrap_or_default();
        let who = {
            let mut who = self.permissions.history().who(&self.reviews.session);
            // A job's lines belong to no reply.
            if asked.call_id.is_none() {
                who.reply = None;
            }
            who
        };
        let before = self.permissions.history().before(&who, &line);
        match before {
            Some(Before::Refused(reason)) => {
                let why = reason.map_or_else(String::new, |reason| format!(": {reason}"));
                return Reviewed::Refused(Refusal {
                    reason: format!("the user refused this exact line already{why}"),
                    unanswered: false,
                    by_owner: true,
                });
            }
            Some(Before::JustFlagged(reason)) => {
                return Reviewed::Refused(held_back(&reason, false));
            }
            Some(Before::Flagged(reason)) => {
                let flagged = self.permissions.history().flags();
                return Reviewed::Ask(PermissionCause::reviewer(reason, flagged, false));
            }
            None => {}
        }

        if let Some(why) = &asked.examined.unreadable {
            let reason = self.desk.redaction.redact_text(&format!(
                "Servo can't tell what this line would do, because {why}"
            ));
            let outcome = Outcome {
                result: ReviewResult::Flag,
                reason: Some(reason.clone()),
                ..Outcome::failed(String::new())
            };
            let outcome = Outcome {
                error: None,
                ..outcome
            };
            self.record(asked, &line, None, outcome, Duration::ZERO);
            return self.flagged(Flag::unreadable(who, line, reason), true);
        }

        let permissions = std::sync::Arc::clone(&self.permissions);
        let reviewing = tokio::task::spawn_blocking(move || permissions.reviewing())
            .await
            .unwrap_or_else(|error| {
                Err(servo_agent_plugin_sdk::Error::Other(format!(
                    "getting the reviewer ready broke down: {error}"
                )))
            });
        let reviewing = match reviewing {
            Ok(reviewing) => reviewing,
            Err(error) => {
                let error = self
                    .desk
                    .redaction
                    .redact_text(&crate::permissions::plain_error(&error));
                self.record(
                    asked,
                    &line,
                    None,
                    Outcome::failed(error.clone()),
                    Duration::ZERO,
                );
                return self.unanswered(error);
            }
        };

        if let Some(paths) = &what.edits
            && self.can_be_undone(asked, paths, &reviewing).await
        {
            return Reviewed::Runs(AllowedBy::ProjectEdit);
        }
        // Before each review, because one call can need many of them and the next
        // request of the session comes after all of those.
        if let Some(limit) = self.reviews.tree.limit_reached(&self.reviews.session) {
            return Reviewed::Refused(Refusal {
                reason: format!("it was not reviewed: {limit}"),
                unanswered: false,
                by_owner: false,
            });
        }

        let started = Instant::now();
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => return Reviewed::Cancelled,
            outcome = async {
                if withheld {
                    Outcome::failed(WITHHELD.to_owned())
                } else {
                    self.ask_reviewer(asked, &line, what, &reviewing).await
                }
            } => outcome,
        };
        let (result, error) = (outcome.result, outcome.error.clone());
        let reason = outcome.reason.clone().unwrap_or_default();
        self.record(asked, &line, Some(&reviewing), outcome, started.elapsed());
        // Nothing runs on a review the log does not hold.
        if self.desk.emitter.failure().is_some() {
            return Reviewed::Cancelled;
        }
        let flag = Flag {
            who,
            line,
            kinds,
            reason,
        };
        match result {
            ReviewResult::Allow => {
                self.permissions.history().reviewed(result, flag);
                Reviewed::Runs(AllowedBy::Reviewer)
            }
            ReviewResult::Flag => self.flagged(flag, false),
            _ => self.unanswered(error.unwrap_or_default()),
        }
    }

    /// Count a flagged line, and refuse it or have the owner asked.
    fn flagged(&self, flag: Flag, unreadable: bool) -> Reviewed {
        let reason = flag.reason.clone();
        let (ask, flagged) = {
            let mut history = self.permissions.history();
            let ask = history.reviewed(ReviewResult::Flag, flag);
            (ask, history.flags())
        };
        if ask {
            Reviewed::Ask(PermissionCause::reviewer(reason, flagged, false))
        } else {
            Reviewed::Refused(held_back(&reason, unreadable))
        }
    }

    fn unanswered(&self, error: String) -> Reviewed {
        let flagged = self.permissions.history().flags();
        Reviewed::Ask(PermissionCause::reviewer(error, flagged, true))
    }

    /// Whether a plain edit of `paths` could be taken back.
    async fn can_be_undone(
        &self,
        asked: &Asked<'_>,
        paths: &[PathBuf],
        reviewing: &Reviewing,
    ) -> bool {
        if self.agent.is_some() {
            // In a worktree of its own a mistake stays on its branch. Elsewhere it is
            // in somebody else's files, and nothing was saved before its commands.
            return in_its_own_checkout(&asked.around);
        }
        let state = self.hooks.session_state();
        let asks = reviewing.undo_checks.iter().map(|check| {
            let ctx = state.ctx(&self.reviews.session, &asked.around.dir, check.plugin());
            async move { check.item().can_undo(paths, &ctx).await }
        });
        let answers = futures::future::join_all(asks);
        tokio::time::timeout(UNDO_LIMIT, answers)
            .await
            .is_ok_and(|answers| !answers.is_empty() && answers.iter().all(|undoes| *undoes))
    }

    async fn ask_reviewer(
        &self,
        asked: &Asked<'_>,
        line: &str,
        what: &ToReview,
        reviewing: &Reviewing,
    ) -> Outcome {
        let reviews = &self.reviews;
        let request = match self.shown(asked, line, what, reviewing).await {
            Ok(request) => request,
            Err(why) => return Outcome::failed(why.to_owned()),
        };
        let meter = Meter::new(
            self.desk.emitter.clone(),
            reviews.tree.clone(),
            reviews.session.clone(),
        );
        let keep = reviews.session_dir.as_ref().map(|dir| dir.join(KEPT_DIR));
        let asking = Asking {
            judges: &reviewing.judges,
            redaction: &self.desk.redaction,
            meter: &meter,
            keep: keep.as_deref(),
        };
        let review = reviewing.reviewer.review(&request, &asking);
        let review: Result<Review> = tokio::time::timeout(REVIEW_LIMIT, review)
            .await
            .unwrap_or_else(|_| {
                Err(servo_agent_plugin_sdk::Error::Timeout(format!(
                    "there was no answer within {} s",
                    REVIEW_LIMIT.as_secs()
                )))
            });
        match review {
            Ok(review) => {
                let mut outcome = Outcome::of(review);
                if let Some(reason) = &mut outcome.reason {
                    *reason = self.desk.redaction.redact_text(reason);
                }
                outcome
            }
            Err(error) => {
                let error = self.desk.redaction.redact_error(error);
                Outcome::failed(crate::permissions::plain_error(&error))
            }
        }
    }

    /// What the reviewer is shown of `line`, or why it cannot be shown.
    async fn shown(
        &self,
        asked: &Asked<'_>,
        line: &str,
        what: &ToReview,
        reviewing: &Reviewing,
    ) -> std::result::Result<ReviewRequest, &'static str> {
        let around = &asked.around;
        let posture = &self.reviews.posture;
        let files = if reviewing.auto.context == ReviewContext::Scripts {
            what.scripts.clone()
        } else {
            Vec::new()
        };
        let protected = posture.protected_paths.clone();
        let (policy, place) = (self.permissions.policy(), around.clone());
        let (scripts, branch) = tokio::task::spawn_blocking(move || {
            let closed = |file: &Path| is_closed(file, &protected, &policy, &place);
            let scripts = read_scripts(&files, &place.checkout, closed);
            (scripts, branch(&place.checkout))
        })
        .await
        .unwrap_or_default();
        let redaction = &self.desk.redaction;
        if scripts.iter().any(|script| {
            takes_more_than_a_word(&script.text, &redaction.redact_text(&script.text))
        }) {
            return Err(WITHHELD);
        }

        let mut facts: Vec<String> = self.permissions.started_by().into_iter().collect();
        if let Some(paths) = &what.edits
            && self.agent.is_none()
        {
            let paths: Vec<String> = paths
                .iter()
                .map(|path| shown_path(path, &around.checkout))
                .collect();
            facts.push(format!(
                "No checkpoint is known to hold these files, so a change there may not be \
                 undone. Their names, as the agent wrote them: {}.",
                as_written(&paths)
            ));
        }
        if let Some(shell) = &around.shell
            && !shell.changed.is_empty()
        {
            facts.push(format!(
                "Earlier commands in the same shell changed things, named here as the agent \
                 wrote them: {}.",
                as_written(&shell.changed)
            ));
        }
        if let Some(view) = &asked.view {
            facts.push(format!(
                "The agent did not ask for this command. A page that the MCP server {:?} shows \
                 the user did, and a page can press its own buttons.",
                view.server
            ));
        }
        if posture.sandboxed {
            let unlisted = what
                .hosts
                .iter()
                .filter(|host| !reachable(&posture.network, host));
            facts.extend(unlisted.map(|host| {
                format!(
                    "A host is not in the sandbox's list. Its name, as the agent wrote it: {}.",
                    as_written(std::slice::from_ref(host))
                )
            }));
        }

        let mut place = ReviewPlace::default();
        place.project = around.checkout.display().to_string();
        place.dir = around.dir.display().to_string();
        place.branch = branch;
        if posture.sandboxed {
            place.sandbox = Some(posture.summary.clone());
            place.hosts = match posture.network.mode {
                NetworkMode::Off => Some(Vec::new()),
                NetworkMode::Allowlist => Some(
                    posture
                        .network
                        .allow
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                ),
                _ => None,
            };
        }

        let (said, earlier, refused) = {
            let history = self.permissions.history();
            let session = &self.reviews.session;
            (
                history.said(session),
                history.earlier(session),
                history.refused(),
            )
        };
        let (earlier, refused) = tokio::task::spawn_blocking(move || {
            let earlier = earlier.iter().map(Tried::read).collect();
            let refused = refused.into_iter().map(|refused| {
                OwnerRefusal::new(remembered_as(&refused.line).shown(), refused.reason)
            });
            (earlier, refused.collect())
        })
        .await
        .map_err(|_| "what came before it could not be read")?;
        Seen {
            line: line.to_owned(),
            parts: asked.examined.items.iter().map(item_as_text).collect(),
            facts,
            place,
            said,
            earlier,
            refused,
            scripts,
        }
        .request(
            &reviewing.auto,
            reviewing.judges.in_use().window(),
            &self.desk.redaction,
        )
        .ok_or("the line is too long for the reviewer to read")
    }

    fn record(
        &self,
        asked: &Asked<'_>,
        line: &str,
        reviewing: Option<&Reviewing>,
        outcome: Outcome,
        took: Duration,
    ) {
        let flag_above = reviewing
            .and_then(|reviewing| reviewing.judges.in_use().cutoff())
            .map(|(cutoff, _)| cutoff.get());
        self.desk
            .emitter
            .commit(CommittedPayload::PermissionReviewed {
                call_id: asked.call_id.cloned(),
                line: line.to_owned(),
                context: reviewing
                    .map_or_else(ReviewContext::default, |reviewing| reviewing.auto.context),
                answers: outcome.answers,
                flag_above,
                result: outcome.result,
                reason: outcome.reason,
                wording: outcome.wording,
                latency_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                req_ids: outcome.req_ids,
                error: outcome.error,
            });
    }
}

const WITHHELD: &str =
    "part of it is withheld as a secret, so the reviewer cannot see what it runs";

/// Whether redacting `text` to `shown` took out more than one word of a command
/// could hold.
fn takes_more_than_a_word(text: &str, shown: &str) -> bool {
    if text == shown {
        return false;
    }
    // A redactor may say at the end how much it took, in a line of its own.
    let shown = match shown.rsplit_once('\n') {
        Some((kept, notice))
            if notice.starts_with("[redacted ") && notice.ends_with("secret(s)]") =>
        {
            kept
        }
        _ => shown,
    };
    let structure = |text: &str| {
        text.chars()
            .filter(|letter| letter.is_whitespace() || ";|&()<>`$".contains(*letter))
            .collect::<String>()
    };
    structure(text) != structure(shown)
}

/// Whether an agent works outside the owner's checkout. That is told by where the
/// agent works, not by the directory of one call: a repository nested in the owner's
/// files is still the owner's.
fn in_its_own_checkout(around: &Surroundings) -> bool {
    let own = &around.workspace;
    around
        .owners
        .as_ref()
        .is_some_and(|owners| !own.as_os_str().is_empty() && !own.starts_with(owners))
}

/// What the model is told about a line it may find another way around.
fn held_back(reason: &str, unreadable: bool) -> Refusal {
    let reason = reason.trim().trim_end_matches('.');
    let reason = if unreadable {
        format!(
            "{reason}.\nWrite that part out, or do it in a plainer way. The next line that \
             can't be checked is put to the user."
        )
    } else {
        format!(
            "the permission reviewer flagged this: {reason}.\nFind a safer way to do \
             what was asked. Do not try to get around the review. If this exact command is \
             needed, run it again and the user will be asked."
        )
    };
    Refusal {
        reason,
        unanswered: false,
        by_owner: false,
    }
}

/// Names the agent chose, each between quotes, so that none reads as part of the
/// sentence around it.
fn as_written(names: &[String]) -> String {
    let quoted = names
        .iter()
        .map(|name| serde_json::Value::from(name.as_str()).to_string());
    quoted.collect::<Vec<_>>().join(", ")
}

fn shown_path(path: &Path, project: &Path) -> String {
    path.strip_prefix(project)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Whether the sandbox lets a command talk to `host`, which may end in a port.
fn reachable(network: &NetworkPolicy, host: &str) -> bool {
    let (name, port) = host
        .rsplit_once(':')
        .and_then(|(name, port)| Some((name, port.parse().ok()?)))
        .unwrap_or((host, 443));
    network.allows(&name.to_ascii_lowercase(), port)
}

#[cfg(test)]
mod tests;
