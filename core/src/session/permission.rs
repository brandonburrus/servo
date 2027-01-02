//! Settling whether a line may run: the check, the question, and the refusal.
//!
//! What a line holds and what the rules say about it is decided in
//! [`crate::permissions`]. This is the part that needs a session: the owner's
//! desk, the hooks, and the log.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use servo_agent_plugin_sdk::{
    Allowance, AllowedBy, ApprovalBy, AskingAgent, AskingShell, AskingView,
    COMMAND_PERMISSION_KIND, CallId, CommandEffect, CommandPreview, CommittedPayload, Denial,
    FileAccess, FileRule, HookPayload, HookPoint, PathGlob, PermissionAccess, PermissionAnswer,
    PermissionCause, PermissionDecision, PermissionId, PermissionItem, PermissionKind,
    PermissionMode, PermissionVerdict,
};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

use super::Ids;
use super::owner::{Answer, Given, Nobody, OwnerRequests, Waiting};
use super::review::{Reviewed, Reviews};
use crate::background::JobPass;
use crate::child::Reach;
use crate::dispatch::{Caller, Dispatcher, Origin};
use crate::events::Emitter;
use crate::exec::ReadOnly;
use crate::hooks::{HookChain, Verdict};
use crate::keyed;
use crate::permissions::{
    Allowed, Examined, ModelOnlyPlace, Permissions, Policy, Surroundings, examine, examine_command,
    literal, sort_refused,
};
use crate::plugins::RedactionBoundary;
use crate::shell::CallClocks;
use crate::tree::Seat;

/// Says to a nested `servo run` that the session it was started from has
/// permissions to hand on, or no write access to its project, so that one which cannot be reached is a refusal and
/// not a run without any.
const PERMISSIONS_ENV: &str = "SERVO_PERMISSIONS";

/// How long an interrupted turn waits for the config entries behind an answer it was
/// given. Writing them takes milliseconds, unless another process holds the config.
const ENTRIES_GRACE: Duration = Duration::from_millis(500);

/// What a command's environment adds for the permissions it runs under: `pass` is
/// what names it to the session.
pub(crate) fn command_env(
    permissions: &Permissions,
    read_only: bool,
    pass: &[(String, String)],
) -> Vec<(String, String)> {
    let mut env = pass.to_vec();
    if read_only || permissions.in_use() {
        env.push((PERMISSIONS_ENV.to_owned(), "1".to_owned()));
    }
    env
}

/// What a line needs permission for, once it has been examined.
pub(crate) struct Asked<'a> {
    pub(crate) line: &'a str,
    pub(crate) call_id: Option<&'a CallId>,
    pub(crate) examined: Examined,
    /// The line already ran once, and allowing it runs it again.
    pub(crate) rerun: bool,
    /// Where it runs.
    pub(crate) around: Surroundings,
    pub(crate) subject: Subject,
    /// Followed since before it was examined, so an answer given in between is seen.
    pub(crate) answers: watch::Receiver<()>,
    /// The view of an MCP server that wants it run, and not the model.
    pub(crate) view: Option<AskingView>,
}

/// What is looked at again while a question waits, when the owner allows something
/// for longer than one line.
pub(crate) enum Subject {
    Line,
    /// A Servo command as it was invoked.
    Invoked(Vec<String>),
    /// Work that a command begins, as a permission entry names it.
    Start(Vec<String>),
    /// Something that only an answer to this very question settles.
    Once,
    /// The same, and only the owner can allow it. A hook can still refuse it.
    Owner,
    /// Files a sandbox kept a run from, and the ones it was already let past.
    Refused {
        denials: Vec<Denial>,
        approved: Vec<FileRule>,
    },
}

/// Where questions are put to an owner, and what they are recorded with.
#[derive(Clone)]
pub(crate) struct Desk {
    pub(crate) owner: Arc<OwnerRequests>,
    pub(crate) emitter: Emitter,
    pub(crate) redaction: RedactionBoundary,
    pub(crate) ids: Ids,
}

impl Desk {
    /// Whether somebody is there to answer.
    pub(crate) fn attended(&self) -> bool {
        self.owner.asks_now()
    }

    fn next_id(&self) -> PermissionId {
        PermissionId::new(self.ids.next("perm"))
    }

    pub(crate) fn next_grant_id(&self) -> servo_agent_plugin_sdk::GrantId {
        servo_agent_plugin_sdk::GrantId::new(self.ids.next("grant"))
    }

    fn record(
        &self,
        permission_id: &PermissionId,
        answer: &PermissionAnswer,
        by: ApprovalBy,
        reason: Option<&str>,
    ) {
        let answered = answer;
        let answer = match answered {
            PermissionAnswer::Once => PermissionDecision::Once,
            PermissionAnswer::Session(_) => PermissionDecision::Session,
            PermissionAnswer::Always(_) => PermissionDecision::Always,
            _ => PermissionDecision::Deny,
        };
        let told = reason.map(|reason| self.redaction.redact_text(reason));
        let keyed = match (answered, by, reason, &told) {
            (PermissionAnswer::Deny { keyed, .. }, ApprovalBy::User, Some(reason), Some(told)) => {
                keyed::moved(reason, told, keyed)
            }
            _ => Vec::new(),
        };
        self.emitter.commit(CommittedPayload::PermissionResolved {
            permission_id: permission_id.clone(),
            answer,
            by,
            reason: told,
            keyed,
        });
    }
}

/// What became of the question.
#[derive(Debug)]
pub(crate) enum Settled {
    Runs(Permitted),
    Refused(Refusal),
    /// The turn or the call went away while it waited, so whoever ends that answers for it.
    Cancelled,
}

/// What a line that may run is allowed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Permitted {
    /// The guarded files it may touch.
    pub(crate) approved: Vec<FileRule>,
    /// The commands on it, for a Servo command that is checked again when it is
    /// invoked.
    pub(crate) commands: Vec<Vec<Option<String>>>,
    /// The places on it a command only its own model line may use was named.
    pub(crate) model_only: Vec<ModelOnlyPlace>,
    /// It was let through because its `git` runs with settings that keep it from
    /// starting anything else.
    pub(crate) hardened_git: bool,
    /// Why it may run, for the record of its start.
    pub(crate) allowed: Option<Allowance>,
}

/// What the model is told when the owner said yes and that could not be written down.
const UNKEPT: &str = "Not run: the user's answer could not be saved.";

/// Why a line does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// What the model is told.
    pub(crate) reason: String,
    /// Nobody could be asked, which is what `--on-ask fail` ends a run for.
    pub(crate) unanswered: bool,
    /// The owner was asked and said no.
    pub(crate) by_owner: bool,
}

/// How a wait for the owner ended.
enum Answered {
    With(PermissionAnswer),
    /// Nobody was there, for as long as the owner wants that waited for.
    Unattended,
    /// What they allowed elsewhere covers it.
    Already,
    /// Whoever asked went away.
    Never,
}

/// Settles permission for one session's lines, wherever they come from: a
/// `bash` call before it starts, a call stopped at a guarded file, or a Servo
/// command a script reached.
#[derive(Clone)]
pub(crate) struct Gate {
    pub(crate) permissions: Arc<Permissions>,
    /// The session's own. An agent has nobody at it.
    pub(crate) desk: Desk,
    /// What the top session calls the agent this belongs to.
    pub(crate) agent: Option<AskingAgent>,
    /// The slot that agent works in.
    pub(crate) seat: Option<Seat>,
    pub(crate) hooks: HookChain,
    /// Whether the session has no write access to its project.
    pub(crate) read_only: ReadOnly,
    /// The one command that the model can run, when the session was started like that.
    pub(crate) only: Option<Arc<str>>,
    /// Which commands need no question.
    pub(crate) reach: Reach,
    pub(crate) reviews: Reviews,
}

impl Gate {
    /// Read `line` and hold it against the policy, on a thread that may block.
    /// `None` when that broke down and no entry or mode could stand against it.
    pub(crate) async fn examine(
        &self,
        line: &str,
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Option<Examined> {
        if let Some(only) = &self.only
            && !is_only(line, only, &around)
        {
            let words = vec![Some(line.trim().to_owned())];
            let why = format!(
                "a rule of this session: it can run only `{only}`, as one line with every word \
                 written out, and at most one here-document with a quoted end after it, such as \
                 <<'END'"
            );
            let cause = PermissionCause::guard(why);
            let mut refused = Examined::clear();
            let item = PermissionItem::command(words, PermissionVerdict::Deny, cause);
            refused.items.push(item);
            return Some(refused);
        }
        let line = line.to_owned();
        let whole = Some(line.clone());
        let may_model_only = around
            .hosted
            .iter()
            .any(|(name, command)| command.has_model_only() && could_name(&line, name));
        self.examined(
            around,
            cancel,
            may_model_only,
            whole,
            move |policy, around| examine(&line, policy, around),
        )
        .await
        .map(|mut examined| {
            if self.only.is_some() {
                // The owner is asked when it is invoked, about what it was given.
                let mode =
                    |item: &PermissionItem| matches!(item.cause, PermissionCause::Mode { .. });
                examined.items.retain(|item| !mode(item));
                examined.review = None;
            }
            examined
        })
    }

    /// The same for a Servo command as it was invoked.
    async fn examine_command(
        &self,
        argv: &[String],
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Option<Examined> {
        let argv = argv.to_vec();
        self.examined(around, cancel, false, None, move |policy, around| {
            examine_command(&argv, policy, around)
        })
        .await
    }

    async fn examined(
        &self,
        mut around: Surroundings,
        cancel: &CancellationToken,
        may_model_only: bool,
        line: Option<String>,
        look: impl FnOnce(&Policy, &Surroundings) -> Examined + Send + 'static,
    ) -> Option<Examined> {
        around.offered = self.reach == Reach::Offered;
        let policy = self.permissions.policy();
        let may_run_unread = !policy.in_use() && !may_model_only;
        let read_only = policy.allowance(AllowedBy::ReadOnly);
        let hosted = Arc::clone(&around.hosted);
        let read = tokio::task::spawn_blocking(move || look(&policy, &around)).await;
        let mut examined = match read {
            Ok(examined) => examined,
            Err(_) if may_run_unread => return None,
            // A check that broke down has not said the line is fine.
            Err(_) => Examined {
                unreadable: Some("reading it failed".to_owned()),
                ..Examined::clear()
            },
        };
        show_previews(&mut examined, line.as_deref(), &hosted).await;
        if settle_hosted(&mut examined, &hosted, self.read_only.is_on(), cancel).await {
            examined.allow(read_only);
        }
        Some(examined)
    }

    /// Ask whoever can answer, unless the rules already did.
    pub(crate) async fn settle(&self, mut asked: Asked<'_>, cancel: &CancellationToken) -> Settled {
        match asked.examined.verdict() {
            PermissionVerdict::Allow => {
                let policy = self.permissions.policy();
                // A line with no command on it, such as an assignment, has none.
                let nothing = match policy.mode {
                    PermissionMode::All => AllowedBy::Mode,
                    _ => AllowedBy::ReadOnly,
                };
                let allowed = asked.examined.allowed;
                return Settled::Runs(Permitted {
                    approved: Vec::new(),
                    commands: asked.examined.commands,
                    model_only: asked.examined.model_only,
                    hardened_git: asked.examined.hardened_git,
                    allowed: allowed.or_else(|| Some(policy.allowance(nothing))),
                });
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
                        .desk
                        .redaction
                        .redact_text(&with_outcome(reason, asked.rerun)),
                    unanswered: false,
                    by_owner: false,
                });
            }
            _ => {}
        }
        if asked.examined.needs_review()
            && let Some(what) = asked.examined.review.take()
        {
            match self.review(&asked, &what, cancel).await {
                Reviewed::Runs(by) => {
                    return Settled::Runs(Permitted {
                        approved: approved(&asked.examined.items),
                        commands: asked.examined.commands.clone(),
                        model_only: asked.examined.model_only.clone(),
                        hardened_git: asked.examined.hardened_git,
                        allowed: Some(self.permissions.policy().allowance(by)),
                    });
                }
                Reviewed::Refused(refusal) => return Settled::Refused(refusal),
                Reviewed::Cancelled => return Settled::Cancelled,
                Reviewed::Ask(cause) => {
                    for item in &mut asked.examined.items {
                        item.cause = cause.clone();
                    }
                }
            }
        }

        let mut desk = self.desk.clone();
        let mut permission_id = desk.next_id();
        let mut requested = self.requested(&permission_id, &asked, None);
        let by_hook = self
            .ask_hooks(&permission_id, &asked, &requested, cancel)
            .await
            .filter(|answer| {
                let refuses = matches!(answer, PermissionAnswer::Deny { .. });
                refuses || !matches!(asked.subject, Subject::Owner)
            });
        // What no hook settles for an agent is for the owner of the session above it,
        // and belongs in that session's log.
        let mut for_agent = false;
        if by_hook.is_none()
            && self.agent.is_some()
            && let Some(above) = self.permissions.desk()
        {
            for_agent = true;
            permission_id = above.next_id();
            requested = self.requested(&permission_id, &asked, Some(&above.redaction));
            desk = above;
        }
        // Registered before the question is recorded: whoever reads the record
        // can answer it at once.
        let waiting = match &requested {
            CommittedPayload::PermissionRequested {
                items, unreadable, ..
            } if by_hook.is_none() && desk.attended() => Some(desk.owner.wait_for_permission(
                permission_id.clone(),
                items.clone(),
                unreadable.is_none(),
            )),
            _ => None,
        };
        desk.emitter.commit(requested);

        let (answered, by) = match (by_hook, waiting) {
            (Some(answer), _) => (Answered::With(answer), ApprovalBy::Hook),
            // A question the log could not take is never shown, so waiting for its
            // answer would hold the turn for good.
            (None, Some(waiting)) if desk.emitter.failure().is_none() => {
                // Taken back before the agent next asks the model. A job asks while
                // its agent goes on working.
                if let Some(seat) = self.seat.as_ref().filter(|_| asked.call_id.is_some()) {
                    seat.release();
                }
                let answered = self
                    .wait(&desk, &permission_id, waiting, &mut asked, cancel)
                    .await;
                (answered, ApprovalBy::User)
            }
            _ => (
                Answered::With(PermissionAnswer::deny(None)),
                ApprovalBy::Policy,
            ),
        };
        desk.owner.forget(Waiting::Permission(&permission_id));
        let by = match &answered {
            // What the owner wants done when they are not there, and not a no of theirs. So a
            // job may ask again, because somebody can be there by then.
            Answered::Unattended => ApprovalBy::Policy,
            _ => by,
        };
        let answer = match answered {
            Answered::With(answer) => {
                let reason = match &answer {
                    PermissionAnswer::Deny { reason, .. } => reason.as_deref(),
                    _ => None,
                };
                desk.record(&permission_id, &answer, by, reason);
                answer
            }
            Answered::Unattended => {
                let answer = PermissionAnswer::deny(Some(Nobody::WHY.to_owned()));
                desk.record(&permission_id, &answer, by, Some(Nobody::WHY));
                answer
            }
            Answered::Already => {
                let answer = PermissionAnswer::Session(Vec::new());
                desk.record(&permission_id, &answer, by, None);
                answer
            }
            Answered::Never => {
                let (by, reason) = if for_agent {
                    (ApprovalBy::Policy, Some("the agent stopped waiting"))
                } else {
                    (ApprovalBy::User, None)
                };
                desk.record(&permission_id, &PermissionAnswer::deny(None), by, reason);
                return Settled::Cancelled;
            }
        };
        // Nothing runs on an answer the log does not hold.
        let kept = self.keep(&answer) && desk.emitter.failure().is_none();
        if cancel.is_cancelled() {
            return Settled::Cancelled;
        }
        match answer {
            PermissionAnswer::Deny { reason, .. } => {
                Settled::Refused(self.refused(&asked, by, reason.as_deref()))
            }
            // For an agent it is the log of the session above that holds the answer, so the
            // agent's own turn may well go on.
            _ if !kept => Settled::Refused(Refusal {
                reason: UNKEPT.to_owned(),
                unanswered: false,
                by_owner: false,
            }),
            _ => Settled::Runs(Permitted {
                approved: approved(&asked.examined.items),
                commands: asked.examined.commands,
                model_only: asked.examined.model_only.clone(),
                hardened_git: asked.examined.hardened_git,
                // The record of the answer says which plugin's it was.
                allowed: (by == ApprovalBy::User)
                    .then(|| self.permissions.policy().allowance(AllowedBy::Owner)),
            }),
        }
    }

    /// Wait for the owner's answer, or for one they give to something else that
    /// covers this too.
    async fn wait(
        &self,
        desk: &Desk,
        permission_id: &PermissionId,
        mut waiting: oneshot::Receiver<Answer<Given>>,
        asked: &mut Asked<'_>,
        cancel: &CancellationToken,
    ) -> Answered {
        let otherwise = {
            let request = Waiting::Permission(permission_id);
            let mut answer = std::pin::pin!(desk.owner.wait(request, &mut waiting));
            loop {
                tokio::select! {
                    biased;
                    given = &mut answer => {
                        return match given {
                            Ok(given) => as_given(given, cancel).await,
                            Err(_) => Answered::With(PermissionAnswer::deny(None)),
                        };
                    }
                    () = cancel.cancelled() => break Answered::Never,
                    Ok(()) = asked.answers.changed() => {}
                }
                if self.now_allowed(asked, cancel).await {
                    break Answered::Already;
                }
            }
        };
        // Nobody can answer from here on. Whoever did before that was told that it
        // counts, so it does, whatever else would have settled the question by now.
        desk.owner.forget(Waiting::Permission(permission_id));
        match waiting.try_recv() {
            Ok(given) => as_given(given, cancel).await,
            Err(_) => otherwise,
        }
    }

    /// Whether what the owner allowed since `asked` was examined settles it.
    async fn now_allowed(&self, asked: &mut Asked<'_>, cancel: &CancellationToken) -> bool {
        let around = asked.around.clone();
        let examined = match &asked.subject {
            Subject::Line => self.examine(asked.line, around, cancel).await,
            Subject::Invoked(argv) => self.examine_command(argv, around, cancel).await,
            Subject::Once | Subject::Owner => return false,
            Subject::Start(argv) => {
                return self.permissions.policy().start(argv) == PermissionVerdict::Allow;
            }
            Subject::Refused { denials, approved } => {
                let policy = self.permissions.policy();
                let files = file_access(&policy, approved);
                let refused = sort_refused(denials, &policy, &around, &files);
                return refused.asks.is_empty() && !refused.denied;
            }
        };
        match examined {
            Some(examined) if examined.verdict() == PermissionVerdict::Allow => {
                asked.examined.hardened_git = examined.hardened_git;
                true
            }
            _ => false,
        }
    }

    /// The question as the log holds it, with everything in it redacted. `above` is
    /// what redacts the log of the session an agent's question goes to.
    fn requested(
        &self,
        permission_id: &PermissionId,
        asked: &Asked<'_>,
        above: Option<&RedactionBoundary>,
    ) -> CommittedPayload {
        let mut line = asked.line.to_owned();
        let mut items = asked.examined.items.clone();
        let mut unreadable = asked.examined.unreadable.clone();
        // Where a link leads, since whoever made it also chose its name.
        let dir = &asked.around.dir;
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        let dir = dir.display().to_string();
        let mut agent = self
            .agent
            .clone()
            .filter(|_| above.is_some())
            .map(|agent| agent.in_dir(dir.clone()));
        let mut shell = asked
            .around
            .shell
            .as_ref()
            .map(|shell| AskingShell::new(&shell.name, dir, shell.changed.clone()));
        let mut view = asked.view.clone();
        for redaction in std::iter::once(&self.desk.redaction).chain(above) {
            let scrub = |text: &mut String| *text = redaction.redact_text(text);
            let shown = redaction.redact_text(&line);
            items = items
                .into_iter()
                .map(|item| redacted_item(redaction, item, &line, &shown))
                .collect();
            line = shown;
            unreadable.iter_mut().for_each(scrub);
            if let Some(agent) = &mut agent {
                scrub(&mut agent.label);
                agent.dir.iter_mut().for_each(scrub);
            }
            if let Some(shell) = &mut shell {
                scrub(&mut shell.dir);
                shell.changed.iter_mut().for_each(scrub);
            }
            if let Some(view) = &mut view {
                scrub(&mut view.title);
                scrub(&mut view.server);
            }
        }
        CommittedPayload::PermissionRequested {
            permission_id: permission_id.clone(),
            // The calls of an agent mean nothing in the log of the session above it.
            call_id: asked.call_id.filter(|_| above.is_none()).cloned(),
            line,
            items,
            unreadable,
            rerun: asked.rerun,
            agent,
            shell,
            view,
        }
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
            (ApprovalBy::User, None) => format!("the user refused {what}"),
            (ApprovalBy::User, Some(reason)) => format!("the user refused {what}: {reason}"),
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
                // Somebody could have come for one that waited, which has a reason.
                let nobody = match reason {
                    Some(_) => "nobody is there to give it",
                    None => "nobody can give it in this session",
                };
                format!("{what} needs the user's permission{cause}, and {nobody}")
            }
        };
        Refusal {
            reason: self
                .desk
                .redaction
                .redact_text(&with_outcome(said, asked.rerun)),
            unanswered: by == ApprovalBy::Policy,
            by_owner: by == ApprovalBy::User,
        }
    }
}

async fn as_given(given: Answer<Given>, cancel: &CancellationToken) -> Answered {
    match given {
        Ok(given) => Answered::With(as_written(given, cancel).await),
        Err(Nobody) => Answered::Unattended,
    }
}

/// `given` as it is recorded: "always" only once its entries are in the config, and for
/// the session when they cannot be, or when the turn is cancelled and they take long.
async fn as_written(given: Given, cancel: &CancellationToken) -> PermissionAnswer {
    match given {
        Given {
            answer: PermissionAnswer::Always(patterns),
            entries: Some(entries),
        } => {
            let too_long = async {
                cancel.cancelled().await;
                tokio::time::sleep(ENTRIES_GRACE).await;
            };
            let written = tokio::select! {
                biased;
                written = entries => written.is_ok(),
                () = too_long => false,
            };
            if written {
                PermissionAnswer::Always(patterns)
            } else {
                PermissionAnswer::Session(patterns)
            }
        }
        given => given.answer,
    }
}

fn redacted_item(
    redaction: &RedactionBoundary,
    mut item: PermissionItem,
    raw: &str,
    shown: &str,
) -> PermissionItem {
    let scrub = |text: &mut String| *text = redaction.redact_text(text);
    // A secret can span words, and each would then be shown as nothing special.
    let joined = spelled(&item.words);
    item.words.iter_mut().flatten().for_each(scrub);
    if redaction.redact_text(&joined) != spelled(&item.words) {
        item.words.iter_mut().skip(1).for_each(|word| *word = None);
    }
    item.path.iter_mut().for_each(scrub);
    // A glob with a part taken out would match nothing.
    item.suggested = item
        .suggested
        .filter(|glob| redaction.redact_text(glob) == *glob);
    match &mut item.cause {
        PermissionCause::Entry { entry, .. } => scrub(entry),
        PermissionCause::Start {
            question,
            about,
            workflow,
            ..
        } => {
            scrub(question);
            about.iter_mut().for_each(scrub);
            let parts = workflow.iter_mut();
            parts.for_each(|parts| parts.texts().for_each(scrub));
        }
        _ => {}
    }
    // Redaction can move what follows it, so the position is found again in
    // the line as it is shown, or dropped when it is not there.
    let moved = item.start.zip(item.end).and_then(|(start, end)| {
        let lead = redaction.redact_text(raw.get(..start)?);
        let part = redaction.redact_text(raw.get(start..end)?);
        shown
            .strip_prefix(lead.as_str())?
            .starts_with(part.as_str())
            .then(|| (lead.len(), lead.len() + part.len()))
    });
    item.start = moved.map(|(start, _)| start);
    item.end = moved.map(|(_, end)| end);
    item
}

/// What a Servo command is held against when it is invoked, for a dispatcher
/// that answers a script no line of the session showed.
#[derive(Clone)]
pub(crate) struct Checkpoint {
    pub(crate) gate: Gate,
    /// Where the session runs. The directory is the caller's.
    pub(crate) around: Surroundings,
    pub(crate) clocks: Arc<CallClocks>,
    /// Whether a run is at work that gets no network.
    pub(crate) offline: Arc<AtomicBool>,
    /// What the session's programs run in, for the one that reads a file for a command.
    pub(crate) confinement: crate::dispatch::Confinement,
}

impl Checkpoint {
    /// Whether `argv`, which reads `stdin`, may run for `caller`, or what it is told instead.
    ///
    /// The owner is asked only for a caller that is still running. One that
    /// outlived its call cannot use a later call's permission, and nobody is
    /// waiting on it.
    pub(crate) async fn admit(
        &self,
        caller: &Caller,
        (argv, stdin): (&[String], &[u8]),
        dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let live = caller.is_live();
        if let Some(name) = argv.first()
            && let Some(command) = self.around.hosted.get(name)
        {
            let is_the_owners = live && caller.origin == Origin::Owner;
            if command.has_network() && !is_the_owners && self.offline.load(Ordering::SeqCst) {
                return Err(format!(
                    "`{name}` can use the network, which this run does not get because a \
                     stranger can have a say in it"
                ));
            }
            // The command list stays as it is while a plugin holds the project, so one that
            // does not keep to that is refused here.
            if !is_the_owners
                && !command.honors_read_only()
                && let Some(note) = self.gate.read_only.hold.note(&self.around.workspace)
            {
                return Err(format!("`{name}` can change the project. {note}"));
            }
            let words: Vec<Option<String>> = argv[1..].iter().cloned().map(Some).collect();
            if command.model_only(&words) {
                caller
                    .take_model_only(name, &argv[1..], stdin)
                    .map_err(|reason| self.gate.desk.redaction.redact_text(&reason))?;
            }
        }
        let is_the_owners = live && caller.origin == Origin::Owner;
        let around = || Surroundings {
            dir: dir.to_path_buf(),
            checkout: checkout_of(dir, &self.around.checkout),
            ..self.around.clone()
        };
        if self.gate.only.is_some() && !is_the_owners {
            return self
                .admit_only(caller, (argv, stdin), around(), cancel)
                .await;
        }
        if !is_the_owners
            && let Some((name, words)) = argv.split_first()
            && let Some(command) = self.around.hosted.get(name)
            && command.always_asks(words)
        {
            if !live {
                return Err("the command that started it is over".to_owned());
            }
            // No answer opens what a rule closes.
            let answers = self.gate.permissions.follow_answers();
            let examined = self.gate.examine_command(argv, around(), cancel).await;
            if let Some(examined) = examined
                && examined.verdict() == PermissionVerdict::Deny
            {
                return self
                    .settled(caller, argv, (examined, answers), around(), cancel)
                    .await;
            }
            return self
                .ask_about(caller, command.as_ref(), (argv, stdin), around(), cancel)
                .await;
        }
        if live && (is_the_owners || caller.has_settled(argv)) {
            return Ok(());
        }
        let around = around();
        let answers = self.gate.permissions.follow_answers();
        let examined = self
            .gate
            .examine_command(argv, around.clone(), cancel)
            .await;
        let Some(examined) = examined else {
            return Ok(());
        };
        if examined.verdict() == PermissionVerdict::Ask && !live {
            return Err(self.gate.desk.redaction.redact_text(&format!(
                "`{}` needs the user's permission, and the command that started it is over",
                argv.join(" ")
            )));
        }
        if examined.verdict() == PermissionVerdict::Ask && caller.refused.load(Ordering::SeqCst) {
            return Err(REFUSED_ALREADY.to_owned());
        }
        self.settled(caller, argv, (examined, answers), around, cancel)
            .await
    }

    /// What becomes of `argv` once it is `examined`.
    async fn settled(
        &self,
        caller: &Caller,
        argv: &[String],
        (examined, answers): (Examined, watch::Receiver<()>),
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        // The call is not using its time while the owner decides.
        let _pause = caller
            .call_id
            .as_ref()
            .and_then(|call_id| self.clocks.clock(call_id))
            .and_then(|clock| clock.pause());
        let line = shown(argv);
        let settled = self
            .gate
            .settle(
                Asked {
                    line: &line,
                    call_id: caller.call_id.as_ref(),
                    examined,
                    rerun: false,
                    around,
                    subject: Subject::Invoked(argv.to_vec()),
                    answers,
                    view: None,
                },
                cancel,
            )
            .await;
        match settled {
            Settled::Runs(_) => Ok(()),
            Settled::Refused(refusal) => {
                let told = not_run(&refusal.reason);
                // A turn can be interrupted, but a job would go on asking and
                // hold the terminal for as long as it runs.
                if caller.origin == Origin::Job && refusal.by_owner {
                    caller.refused.store(true, Ordering::SeqCst);
                }
                self.gate.permissions.note_unanswered(refusal);
                Err(told)
            }
            Settled::Cancelled => Err("the call was interrupted".to_owned()),
        }
    }
}

impl Checkpoint {
    /// [`admit`](Self::admit) in a session that has one command: the owner is asked about each
    /// call that does more than read, whatever the rules and the mode say.
    async fn admit_only(
        &self,
        caller: &Caller,
        (argv, stdin): (&[String], &[u8]),
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let redact = |text: &str| self.gate.desk.redaction.redact_text(text);
        let command = argv
            .split_first()
            .filter(|(name, _)| self.gate.only.as_deref() == Some(name.as_str()))
            .and_then(|(name, words)| Some((self.around.hosted.get(name)?, words)));
        let Some((command, words)) = command else {
            return Err(redact(&format!(
                "this session cannot run `{}`",
                shown(argv)
            )));
        };
        let is_on_the_line = caller.origin == Origin::Model && caller.has_settled(argv);
        if !caller.is_live() || !is_on_the_line {
            return Err("it can only run from the model's own command line".to_owned());
        }
        let effect = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err("the call was interrupted".to_owned()),
            effect = command.effect(words) => effect,
        };
        if effect == CommandEffect::Session {
            return Ok(());
        }
        self.ask_about(caller, command.as_ref(), (argv, stdin), around, cancel)
            .await
    }

    /// Ask the owner about this one call, with what it was given in view, whatever the rules
    /// and the mode say.
    async fn ask_about(
        &self,
        caller: &Caller,
        command: &dyn servo_agent_plugin_sdk::Command,
        (argv, stdin): (&[String], &[u8]),
        around: Surroundings,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let redact = |text: &str| self.gate.desk.redaction.redact_text(text);
        if caller.refused.load(Ordering::SeqCst) {
            return Err(REFUSED_ALREADY.to_owned());
        }
        let line = shown(argv);
        let words = argv.get(1..).unwrap_or_default();
        let preview = command.preview(words, stdin).await;
        let preview = preview.map_err(|error| redact(&error.to_string()))?;
        let preview = preview.unwrap_or_else(|| {
            let given = String::from_utf8_lossy(stdin);
            let about = std::iter::once(line.as_str()).chain(given.lines());
            CommandPreview::new("Run it?", about.map(str::to_owned).collect())
        });
        let _pause = caller
            .call_id
            .as_ref()
            .and_then(|call_id| self.clocks.clock(call_id))
            .and_then(|clock| clock.pause());
        let words = argv.iter().cloned().map(Some).collect();
        let cause = PermissionCause::start(preview.question, preview.about);
        let mut examined = Examined::clear();
        examined.items.push(PermissionItem::command(
            words,
            PermissionVerdict::Ask,
            cause,
        ));
        let asked = Asked {
            line: &line,
            call_id: caller.call_id.as_ref(),
            examined,
            rerun: false,
            around,
            subject: Subject::Owner,
            answers: self.gate.permissions.follow_answers(),
            view: None,
        };
        match self.gate.settle(asked, cancel).await {
            Settled::Runs(_) => Ok(()),
            Settled::Refused(refusal) => {
                let told = not_run(&refusal.reason);
                if caller.origin == Origin::Job && refusal.by_owner {
                    caller.refused.store(true, Ordering::SeqCst);
                }
                self.gate.permissions.note_unanswered(refusal);
                Err(told)
            }
            Settled::Cancelled => Err("the call was interrupted".to_owned()),
        }
    }
}

/// What a job reads that asks for something after a refusal.
const REFUSED_ALREADY: &str = "the user refused this job already, so it is not asked for again";

/// Whether `line` is the command `only` of this session, written out and nothing else.
fn is_only(line: &str, only: &str, around: &Surroundings) -> bool {
    around.hosted.contains_key(only)
        && literal(line).is_some_and(|words| words.first().is_some_and(|name| name == only))
}

/// Gives a background job what a `bash` call gets: a token of its own, and the
/// guarded files its call was allowed to touch.
pub(crate) struct JobPasses {
    pub(crate) permissions: Arc<Permissions>,
    /// Whether the session has no write access to its project.
    pub(crate) read_only: ReadOnly,
    pub(crate) dispatcher: Weak<Dispatcher>,
}

impl crate::background::Passes for JobPasses {
    fn web_ports(&self) -> Vec<u16> {
        servo_agent_plugin_sdk::web_ports(self.permissions.servo_home().as_deref())
    }

    fn by_model(&self, call: &CallId) -> bool {
        // The owner's `!` call has an id too, so it is the origin that decides.
        self.dispatcher
            .upgrade()
            .and_then(|dispatcher| dispatcher.running_call(call))
            .is_some_and(|call| call.origin == Origin::Model)
    }

    fn issue(&self, origin: Option<&CallId>) -> JobPass {
        let dispatcher = self.dispatcher.upgrade();
        let call = origin
            .zip(dispatcher.as_ref())
            .and_then(|(origin, dispatcher)| dispatcher.running_call(origin));
        // What the owner typed is theirs, and so is a job it starts.
        let owners = call
            .as_ref()
            .is_some_and(|call| call.origin == Origin::Owner);
        let approved = call
            .as_ref()
            .map(|call| Arc::clone(&call.approved))
            .unwrap_or_default();
        let files = if owners {
            FileAccess::Unrestricted
        } else {
            file_access(&self.permissions.policy(), &approved)
        };
        let pass = dispatcher.map(|dispatcher| {
            let mut caller = Caller::new(
                if owners { Origin::Owner } else { Origin::Job },
                None,
                CancellationToken::new(),
            );
            if let Some(call) = call {
                caller.settled = call.settled;
            }
            caller.approved = approved;
            dispatcher.issue(caller)
        });
        let env = if owners {
            pass.as_ref()
                .map(|pass| pass.env.clone())
                .unwrap_or_default()
        } else {
            command_env(
                &self.permissions,
                self.read_only.is_on(),
                pass.as_ref().map_or(&[], |pass| &pass.env),
            )
        };
        JobPass { files, env, pass }
    }
}

/// An invocation as a line would write it, for the owner to read.
pub(crate) fn shown(argv: &[String]) -> String {
    let plain = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c))
    };
    argv.iter()
        .map(|word| {
            if plain(word) {
                word.clone()
            } else {
                format!("'{}'", word.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
pub(crate) async fn settle_hosted(
    examined: &mut Examined,
    hosted: &std::collections::BTreeMap<String, Arc<dyn servo_agent_plugin_sdk::Command>>,
    read_only: bool,
    cancel: &CancellationToken,
) -> bool {
    let mut harmless = Vec::new();
    let git_reads = std::mem::take(&mut examined.git_reads);
    let mut only_session = true;
    for unsettled in std::mem::take(&mut examined.unsettled) {
        let Some(command) = hosted.get(&unsettled.name) else {
            only_session = false;
            continue;
        };
        let effect = tokio::select! {
            biased;
            () = cancel.cancelled() => return false,
            effect = command.effect(&unsettled.argv) => effect,
        };
        match effect {
            CommandEffect::Session => harmless.push(unsettled.item),
            // It refuses by itself, and says better than a question could why.
            CommandEffect::Writes if read_only && command.honors_read_only() => {
                harmless.push(unsettled.item);
            }
            _ => only_session = false,
        }
    }
    if only_session && !git_reads.is_empty() {
        harmless.extend(git_reads);
        examined.hardened_git = true;
    }
    let mut index = 0;
    examined.items.retain(|_| {
        index += 1;
        !harmless.contains(&(index - 1))
    });
    !harmless.is_empty()
}

/// Have the owner read what a command says of itself in place of its line, where only the mode
/// has them asked and the command [wants that](servo_agent_plugin_sdk::Command::shows_preview).
///
/// The preview takes the place of `line`, so there can be nothing else on that: whatever it
/// has beside this command would run on an answer about the command alone. `line` is `None`
/// for a command that is checked by itself.
async fn show_previews(
    examined: &mut Examined,
    line: Option<&str>,
    hosted: &std::collections::BTreeMap<String, Arc<dyn servo_agent_plugin_sdk::Command>>,
) {
    let ([unsettled], [item], [_], None) = (
        examined.unsettled.as_slice(),
        examined.items.as_mut_slice(),
        examined.commands.as_slice(),
        &examined.unreadable,
    ) else {
        return;
    };
    let shown = hosted.get(&unsettled.name);
    let Some(command) = shown.filter(|command| command.shows_preview()) else {
        return;
    };
    let is_whole = line.is_none_or(|line| {
        let span = item.start.zip(item.end);
        span.and_then(|(start, end)| line.get(start..end))
            .is_some_and(|written| {
                written == line.trim() && written.starts_with(unsettled.name.as_str())
            })
    });
    let is_manual = matches!(
        item.cause,
        PermissionCause::Mode {
            mode: PermissionMode::Manual,
            ..
        }
    );
    if is_whole
        && is_manual
        && let Ok(Some(preview)) = command.preview(&unsettled.argv, &[]).await
    {
        item.cause = PermissionCause::start(preview.question, preview.about);
    }
}

/// The root of the checkout that holds `dir`, or `workspace` outside one.
pub(crate) fn checkout_of(dir: &Path, workspace: &Path) -> PathBuf {
    dir.ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(workspace)
        .to_path_buf()
}

/// Whether `line` could name `name` at all, as a cheap necessary condition before
/// reading a line only for a model-only command. A spelling this misses leaves no
/// place, so the invocation is refused rather than allowed.
fn could_name(line: &str, name: &str) -> bool {
    let mut chars = line.chars();
    name.chars()
        .all(|wanted| chars.any(|found| found == wanted))
}

/// One part of a line, as a reviewer reads it.
pub(super) fn item_as_text(item: &PermissionItem) -> String {
    match item.kind {
        PermissionKind::File => named(item),
        _ => spelled(&item.words),
    }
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
        _ => format!("`{}`", spelled(&item.words)),
    }
}

/// Words as a sentence shows them.
pub(crate) fn spelled(words: &[Option<String>]) -> String {
    let words: Vec<&str> = words
        .iter()
        .map(|word| word.as_deref().unwrap_or("..."))
        .collect();
    words.join(" ")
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
        PermissionCause::Start { .. } => "the user starts it, or allows it to start".to_owned(),
        PermissionCause::Reviewer {
            reason,
            failed: true,
            ..
        } => format!("the permission reviewer could not check it: {reason}"),
        PermissionCause::Reviewer { reason, .. } => {
            format!("the permission reviewer flagged it: {reason}")
        }
        _ => "a permission rule".to_owned(),
    }
}

/// `reason`, which only says what became of the line when it ran before it was refused.
fn with_outcome(reason: String, rerun: bool) -> String {
    match rerun {
        true => format!("{reason}. It was not run again"),
        false => reason,
    }
}

/// What the model reads of a command that was refused before it ran, and `why`.
pub(crate) fn not_run(why: &str) -> String {
    let why = why.trim_end();
    let end = match why.ends_with(['.', '!', '?']) {
        true => "",
        false => ".",
    };
    format!("Not run: {why}{end}")
}

#[cfg(test)]
pub(super) mod tests;
