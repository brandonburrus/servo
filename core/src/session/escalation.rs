//! Asking to run a command again after the sandbox refused it, or after it ran
//! into a file the owner's entries guard.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, CallId, Capabilities,
    CommittedPayload, DEFAULT_WEB_PORT, Denial, ESCALATION_KIND, Escalation, FileAccess, FileRule,
    Grant, HostPort, MIN_UNPRIVILEGED_PORT, NetworkGrant,
};
use tokio_util::sync::CancellationToken;

mod unasked;

pub(crate) use unasked::tells_of_refusal;

use super::Session;
use super::owner::{Nobody, Waiting};
use super::permission::{Asked, Settled, Subject, file_access};
use crate::dispatch::CallScope;
use crate::permissions::{Examined, Refused, sort_refused};
use crate::shell::{CallClock, Outcome, OutputTap, Shell, ShellCall, ShellError};

/// The refusals named in a result, at most.
const NAMED_DENIALS: usize = 5;

pub(crate) use super::owner::OwnerRequests as Approvals;

/// Whether the headless `always` policy covers everything `offer` asks for.
///
/// Writes must stay inside the user's configured roots and hosts must be named
/// by the configured host rules. An empty scope covers nothing, and an open
/// network is never auto-granted.
fn headless_allows(report: &ApprovalReport, offer: &Capabilities) -> bool {
    if report.headless != ApprovalPolicy::Always || offer.is_empty() {
        return false;
    }
    if !offer
        .write
        .iter()
        .all(|path| write_within_roots(path, &report.roots))
    {
        return false;
    }
    match &offer.network {
        None => true,
        Some(NetworkGrant::Open) => false,
        Some(NetworkGrant::Hosts(hosts)) => {
            !hosts.is_empty()
                && hosts
                    .iter()
                    .all(|host| host_within_scope(host, &report.hosts))
        }
        Some(_) => false,
    }
}

fn write_within_roots(path: &str, roots: &[PathBuf]) -> bool {
    let Some(target) = resolve_for_scope(Path::new(path)) else {
        return false;
    };
    roots
        .iter()
        .any(|root| resolve_for_scope(root).is_some_and(|root| target.starts_with(root)))
}

/// Whether `grant` could let a command change the project of a session working in
/// `cwd`. An executor that enforces read-only offers no such grant and keeps denying
/// the write under one; this holds whatever executor is running.
fn reaches_project(grant: &Grant, cwd: &Path) -> bool {
    let Grant::Capabilities(Capabilities { write, .. }) = grant else {
        return true;
    };
    let Some(root) = resolve_for_scope(project_of(cwd)) else {
        return !write.is_empty();
    };
    write.iter().any(|path| {
        // Write access to a folder is also the right to replace what it holds, and a
        // linked worktree's history is in a `.git` outside its checkout.
        resolve_for_scope(Path::new(path)).is_none_or(|path| {
            path.starts_with(&root)
                || root.starts_with(&path)
                || path.components().any(|part| part.as_os_str() == ".git")
        })
    })
}

/// The top of the checkout that `cwd` is in, or `cwd`.
fn project_of(cwd: &Path) -> &Path {
    let mut above = cwd.ancestors();
    above.find(|dir| dir.join(".git").exists()).unwrap_or(cwd)
}

/// Whether `path` is in the project of a session working in `cwd`, its history included.
fn in_project(path: &str, cwd: &Path) -> bool {
    let root = resolve_for_scope(project_of(cwd));
    match (resolve_for_scope(Path::new(path)), root) {
        (Some(path), Some(root)) => {
            path.starts_with(root) || path.components().any(|part| part.as_os_str() == ".git")
        }
        _ => false,
    }
}

fn resolve_for_scope(path: &Path) -> Option<PathBuf> {
    let path = normalize_absolute(path)?;
    let mut probe = path.clone();
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        if let Ok(base) = std::fs::canonicalize(&probe) {
            let mut resolved = base;
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return Some(resolved);
        }
        let name = probe.file_name()?.to_os_string();
        tail.push(name);
        if !probe.pop() {
            return None;
        }
    }
}

fn normalize_absolute(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::RootDir => out.push(Path::new("/")),
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if out == Path::new("/") || !out.pop() {
                    return None;
                }
            }
            Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn host_within_scope(offered: &str, configured: &[String]) -> bool {
    let Some(offered) = HostPort::parse(offered) else {
        return false;
    };
    if offered.host.starts_with("*.") {
        return false;
    }
    let port = offered.port.unwrap_or(0);
    configured
        .iter()
        .filter_map(|rule| HostPort::parse(rule))
        .any(|rule| rule.matches(&offered.host, port))
}

/// What a rerun runs in and is watched by, the same as the run before it.
#[derive(Clone, Copy)]
pub(super) struct Watch<'a> {
    pub(super) shell: &'a Shell,
    pub(super) cancel: &'a CancellationToken,
    pub(super) live: &'a dyn OutputTap,
    pub(super) clock: Option<&'a CallClock>,
    /// The name of the shell it runs in, when it has one.
    pub(super) named: Option<&'a str>,
    /// What the commands on its line are known by.
    pub(super) scope: Option<&'a CallScope>,
}

impl Watch<'_> {
    fn runs_again(&self) {
        if let Some(scope) = self.scope {
            scope.runs_again();
        }
    }
}

/// What became of a refused command.
pub(super) struct Escalated {
    pub(super) outcome: std::result::Result<Outcome, ShellError>,
    /// What the result says about the refusal, ahead of the output.
    pub(super) note: String,
    /// Whether the command ran a second time.
    pub(super) reran: bool,
}

impl Session {
    /// Deal with everything the sandbox refused `call`, which had run past the
    /// `ask` entries on `approved`. `None` when there is nothing to say about it.
    ///
    /// A guarded file comes first: it is the owner's own question, a command that
    /// hid the refusal and succeeded can still have met one, and the policy that
    /// answers a sandbox rerun with nobody there must never answer it. A second
    /// run can meet another one, so it is asked about in turn: each run takes the
    /// owner's word, and gets past at least one file more.
    pub(super) async fn answer_refusals(
        &self,
        call: ShellCall<'_>,
        approved: &[FileRule],
        mut outcome: Outcome,
        watch: Watch<'_>,
    ) -> Option<Escalated> {
        let around = self.surroundings(call.dir, watch.named.zip(call.named));
        let call_id = CallId::from(call.call_id);
        let mut approved = approved.to_vec();
        let mut said: Vec<String> = Vec::new();
        let mut reran = false;
        let noted = |said: Vec<String>, outcome, reran| {
            (!said.is_empty()).then(|| Escalated {
                outcome,
                note: said.join("\n"),
                reran,
            })
        };
        loop {
            let answers = self.permissions.follow_answers();
            let policy = self.permissions.policy();
            let files = file_access(&policy, &approved);
            let call = ShellCall {
                files: Some(&files),
                ..call
            };
            let refused = sort_refused(&outcome.denials, &policy, &around, &files);
            if refused.asks.is_empty() || watch.cancel.is_cancelled() {
                return match self
                    .escalate_rest(call, outcome.clone(), refused, watch)
                    .await
                {
                    Some(rest) => {
                        said.push(rest.note);
                        noted(said, rest.outcome, reran || rest.reran)
                    }
                    None => noted(said, Ok(outcome), reran),
                };
            }

            let denied = named(&outcome.denials);
            let settled = self
                .gate()
                .settle(
                    Asked {
                        line: call.command,
                        call_id: Some(&call_id),
                        examined: Examined {
                            items: refused.asks,
                            ..Examined::clear()
                        },
                        rerun: true,
                        around: around.clone(),
                        subject: Subject::Refused {
                            denials: outcome.denials.clone(),
                            approved: approved.clone(),
                        },
                        answers,
                        view: None,
                    },
                    watch.cancel,
                )
                .await;
            match settled {
                Settled::Runs(permitted) => approved.extend(permitted.approved),
                Settled::Refused(refusal) => {
                    said.push(format!("[sandbox denied: {denied}. {}.]", refusal.reason));
                    self.permissions.note_unanswered(refusal);
                    return noted(said, Ok(outcome), reran);
                }
                Settled::Cancelled => {
                    said.push(format!("[sandbox denied: {denied}. Not run again.]"));
                    return noted(said, Ok(outcome), reran);
                }
            }
            said.push(format!(
                "[sandbox denied: {denied}. The user allowed it, and this is the result of \
                 running the whole command again.]"
            ));
            reran = true;
            watch.runs_again();
            let files = file_access(&self.permissions.policy(), &approved);
            let call = ShellCall {
                files: Some(&files),
                ..call
            };
            let redaction = self.redaction.pass();
            let again = watch
                .shell
                .run_with_clock_and_redaction(
                    call,
                    watch.cancel,
                    Some(watch.live),
                    redaction.as_ref(),
                    watch.clock,
                )
                .await;
            match again {
                Ok(again) if !again.denials.is_empty() => outcome = again,
                done => return noted(said, done, reran),
            }
        }
    }

    /// Ask about what no entry guards, for a command that failed.
    async fn escalate_rest(
        &self,
        call: ShellCall<'_>,
        outcome: Outcome,
        refused: Refused,
        watch: Watch<'_>,
    ) -> Option<Escalated> {
        if outcome.status.success() {
            let note = self.unasked_note(&refused.others, &outcome.output, watch.shell)?;
            return Some(Escalated {
                outcome: Ok(outcome),
                note,
                reran: false,
            });
        }
        // The project is not up for a question while a plugin holds it.
        let held = self.held_note(&refused.others);
        let mut refused = refused;
        if held.is_some() {
            refused.others.retain(|denial| !self.is_held(denial));
            if refused.others.is_empty() && !refused.denied {
                return held.map(|note| Escalated {
                    outcome: Ok(outcome),
                    note,
                    reran: false,
                });
            }
        }
        let guarded = refused.denied;
        let hint = listen_hint(&outcome.denials, call.command);
        // With a refused file among them, running without the sandbox is not a
        // choice, so with no narrow grant either there is nothing to ask.
        if guarded && watch.shell.grant_for(&refused.others).is_none() {
            let denied = named(&outcome.denials);
            let mut note =
                format!("[sandbox denied: {denied}. Not rerun: permissions.files refuses it.]");
            if let Some(held) = held {
                note = format!("{note}\n{held}");
            }
            return Some(Escalated {
                outcome: Ok(outcome),
                note,
                reran: false,
            });
        }
        let mut escalated = self
            .escalate(call, outcome, &refused.others, guarded, watch)
            .await;
        // One that ran again needs no other way to run.
        if let Some(hint) = hint.filter(|_| !escalated.reran) {
            escalated.note.push('\n');
            escalated.note.push_str(&hint);
        }
        if let Some(held) = held.filter(|_| !escalated.reran) {
            escalated.note.push('\n');
            escalated.note.push_str(&held);
        }
        Some(escalated)
    }

    /// What the model is told of `denials` on a line that ended without an error, where the
    /// owner is never asked.
    fn unasked_note(&self, denials: &[Denial], output: &str, shell: &Shell) -> Option<String> {
        let met = unasked::worth_a_word(denials, output, shell.home());
        if met.is_empty() {
            return None;
        }
        if let Some(held) = self.held_note(&met) {
            return Some(held);
        }
        let denied = named(&met);
        // What `decide` goes by. With nobody to ask, running it again would only fail again.
        if !self.approvals.asks_about_sandbox() || self.place().is_read_only() {
            let refusal = refused_by(ApprovalBy::Policy);
            return Some(format!("[sandbox denied: {denied}. Not rerun: {refusal}.]"));
        }
        Some(format!(
            "[sandbox denied: {denied}. The user was not asked, because the line ended without \
             an error. Run that command by itself to ask them.]"
        ))
    }

    /// Whether `denial` is a write that is refused because a plugin holds the project.
    fn is_held(&self, denial: &Denial) -> bool {
        let writes = denial.operation.starts_with("file-write");
        let hold = &self.place().hold;
        writes && hold.is_on() && in_project(&denial.target, Path::new(self.cwd()))
    }

    /// What the model is told of `denials`, when one of them is such a write.
    fn held_note(&self, denials: &[Denial]) -> Option<String> {
        denials.iter().find(|denial| self.is_held(denial))?;
        self.place().hold.note(Path::new(self.cwd()))
    }

    /// Ask whether `call`, which `outcome` says was refused `denials`, should run
    /// again, and run it again if so. `guarded` says the refusals include a file
    /// nobody can allow.
    pub(super) async fn escalate(
        &self,
        call: ShellCall<'_>,
        outcome: Outcome,
        denials: &[Denial],
        guarded: bool,
        watch: Watch<'_>,
    ) -> Escalated {
        let offer = watch.shell.grant_for(denials);
        let detail = Escalation::new(outcome.status.code, outcome.denials.clone(), offer.clone())
            .with_guarded(guarded);
        // What a plugin holds the project for does not hold the owner.
        let owners = matches!(call.files, Some(FileAccess::Unrestricted));
        let read_only = self.place().read_only || (!owners && self.place().is_read_only());
        let asked = self.decide(call.call_id, detail, read_only, watch.cancel);
        let (decision, refusal) = asked.await;

        let denied = named(&outcome.denials);
        let grant = granted(decision, offer);
        // Nothing runs on an approval the log does not hold.
        let Some(grant) =
            grant.filter(|_| !watch.cancel.is_cancelled() && self.emitter.failure().is_none())
        else {
            return Escalated {
                outcome: Ok(outcome),
                note: format!("[sandbox denied: {denied}. Not rerun: {refusal}.]"),
                reran: false,
            };
        };
        let note = format!(
            "[sandbox denied: {denied}. This is the result of running the whole command a second \
             time with {}.]",
            described(&grant)
        );
        let call = ShellCall {
            grant: Some(&grant),
            ..call
        };
        let redaction = self.redaction.pass();
        watch.runs_again();
        Escalated {
            outcome: watch
                .shell
                .run_with_clock_and_redaction(
                    call,
                    watch.cancel,
                    Some(watch.live),
                    redaction.as_ref(),
                    watch.clock,
                )
                .await,
            note,
            reran: true,
        }
    }

    /// Put one request about the call `call_id` to whoever decides, and record
    /// the request and the answer. Also gives who said no, as a result tells it.
    pub(super) async fn decide(
        &self,
        call_id: &str,
        detail: Escalation,
        read_only: bool,
        cancel: &CancellationToken,
    ) -> (ApprovalDecision, &'static str) {
        let offer = detail.grant.clone();
        let guarded = detail.guarded;
        let approval_id = ApprovalId::new(self.mint("apr"));
        let report = self.approvals.report();
        let detail = self.redacted(detail);
        let mut verdict = crate::hooks::Verdict::Continue;
        if self
            .hooks
            .has(servo_agent_plugin_sdk::HookPoint::PermissionRequest)
        {
            let mut payload =
                self.hook_payload(servo_agent_plugin_sdk::HookPoint::PermissionRequest);
            payload.approval_id = Some(approval_id.to_string());
            payload.call_id = Some(call_id.to_owned());
            payload.kind = Some(ESCALATION_KIND.to_owned());
            payload.detail = serde_json::to_value(&detail).ok();
            payload.offer = offer
                .as_ref()
                .and_then(|offer| serde_json::to_value(offer).ok());
            verdict = self.hooks.observe(payload, Some(cancel)).await;
        }
        let decided_by_hook = match verdict {
            crate::hooks::Verdict::Allow { .. } if offer.is_some() => {
                Some((ApprovalDecision::AllowOnce, ApprovalBy::Hook))
            }
            crate::hooks::Verdict::Deny { .. } | crate::hooks::Verdict::Block { .. } => {
                Some((ApprovalDecision::Deny, ApprovalBy::Hook))
            }
            _ => None,
        };
        // With no offer, all that is left to allow is running unsandboxed, which a
        // read-only session never does.
        let can_ask = self.approvals.asks_about_sandbox() && !(read_only && offer.is_none());
        // Registered before the request is recorded: whoever reads the record
        // can answer it at once. A hook decision is already made, so there is
        // no owner question to register.
        let answer = (decided_by_hook.is_none() && can_ask).then(|| {
            self.approvals
                .wait_for(approval_id.clone(), offer.is_some(), !guarded)
        });
        self.emitter.commit(CommittedPayload::ApprovalRequested {
            approval_id: approval_id.clone(),
            call_id: CallId::from(call_id),
            detail,
        });
        // A request the log could not take is never shown, so nobody will
        // answer it: waiting would hold the turn for good.
        let unrecorded = self.emitter.failure().is_some();
        let mut nobody = false;
        let (decision, by) = if let Some(decided) = decided_by_hook {
            decided
        } else {
            match answer.filter(|_| !unrecorded) {
                Some(answer) => {
                    let request = Waiting::Approval(&approval_id);
                    let waiting = self
                        .approvals
                        .wait_unless_cancelled(request, answer, cancel);
                    let decision = waiting.await.and_then(Result::ok);
                    nobody = decision == Some(Err(Nobody));
                    match decision {
                        Some(Ok(decision)) => (decision, ApprovalBy::User),
                        // What the owner wants done when they are not there, and not a no of
                        // theirs.
                        Some(Err(Nobody)) => (ApprovalDecision::Deny, ApprovalBy::Policy),
                        None => (ApprovalDecision::Deny, ApprovalBy::User),
                    }
                }
                None => {
                    let allowed = offer
                        .as_ref()
                        .is_some_and(|offer| headless_allows(&report, offer));
                    let decision = if allowed {
                        ApprovalDecision::AllowOnce
                    } else {
                        ApprovalDecision::Deny
                    };
                    (decision, ApprovalBy::Policy)
                }
            }
        };
        // The one check for every answer: a hook's, a person's, or the policy's.
        let undoes_read_only = read_only
            && granted(decision, offer)
                .is_some_and(|grant| reaches_project(&grant, Path::new(self.cwd())));
        let (decision, by) = if undoes_read_only {
            (ApprovalDecision::Deny, ApprovalBy::Policy)
        } else {
            (decision, by)
        };
        self.approvals.forget(Waiting::Approval(&approval_id));
        self.emitter.commit(CommittedPayload::ApprovalResolved {
            approval_id,
            decision,
            by,
        });
        let refusal = if nobody { UNATTENDED } else { refused_by(by) };
        (decision, refusal)
    }

    /// The copy of `detail` the log keeps.
    fn redacted(&self, mut detail: Escalation) -> Escalation {
        let Some(pass) = self.redaction.pass() else {
            return detail;
        };
        for denial in &mut detail.denials {
            pass.text(&mut denial.target);
        }
        if let Some(grant) = &mut detail.grant {
            for path in &mut grant.write {
                pass.text(path);
            }
            if let Some(NetworkGrant::Hosts(hosts)) = &mut grant.network {
                for host in hosts {
                    pass.text(host);
                }
            }
        }
        detail
    }
}

/// What `decision` lets a command run with, given what was offered.
fn granted(decision: ApprovalDecision, offer: Option<Capabilities>) -> Option<Grant> {
    match (decision, offer) {
        (ApprovalDecision::AllowUnsandboxed, _) => Some(Grant::Unsandboxed),
        (ApprovalDecision::AllowOnce, Some(offer)) => Some(Grant::Capabilities(offer)),
        _ => None,
    }
}

/// Why there was a no with nobody there, as a result tells it. It ends in [`Nobody::WHY`].
const UNATTENDED: &str = "refused, because nobody is there to answer";

/// Who said no, as a result tells it.
fn refused_by(by: ApprovalBy) -> &'static str {
    match by {
        ApprovalBy::User => "refused by the user",
        ApprovalBy::Policy => "refused by policy",
        ApprovalBy::Hook => "refused by hook",
        _ => "refused by an unknown approver",
    }
}

fn named(denials: &[Denial]) -> String {
    let mut names: Vec<String> = denials
        .iter()
        .take(NAMED_DENIALS)
        .map(|denial| format!("{} {}", denial.operation, denial.target))
        .collect();
    if denials.len() > NAMED_DENIALS {
        names.push(format!("and {} more", denials.len() - NAMED_DENIALS));
    }
    names.join(", ")
}

/// How to start `command` as a job that may listen, when the sandbox refused it a port that
/// a job can have. A test that takes any free port asks for port 0, which no job can name.
fn listen_hint(denials: &[Denial], command: &str) -> Option<String> {
    let port = denials
        .iter()
        .filter(|denial| {
            matches!(
                denial.operation.as_str(),
                "network-bind" | "network-inbound"
            )
        })
        .filter_map(|denial| denial.target.rsplit(':').next()?.parse::<u16>().ok())
        .find(|port| *port >= MIN_UNPRIVILEGED_PORT && *port != DEFAULT_WEB_PORT)?;
    Some(format!(
        "Hint: job start --port {port} -- {}",
        as_job_argv(command)
    ))
}

/// `command` as the words after `job start --`, which no shell reads: as it is when it is
/// plain words, and handed to `bash` when it is anything more.
fn as_job_argv(command: &str) -> String {
    let command = command.trim();
    if command.chars().any(char::is_control) {
        return "<command>".to_owned();
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || " _-./:@%+,".contains(c);
    if command.chars().all(plain) {
        return command.to_owned();
    }
    format!("bash -c '{}'", command.replace('\'', r"'\''"))
}

fn described(grant: &Grant) -> String {
    let Grant::Capabilities(Capabilities { write, network, .. }) = grant else {
        return "no sandbox".to_owned();
    };
    let mut parts = Vec::new();
    if !write.is_empty() {
        parts.push(format!("write access to {}", write.join(", ")));
    }
    match network {
        Some(NetworkGrant::Open) => parts.push("network access".to_owned()),
        Some(NetworkGrant::Hosts(hosts)) => {
            parts.push(format!("network access to {}", hosts.join(", ")));
        }
        Some(_) => parts.push("an unknown kind of network access".to_owned()),
        None => {}
    }
    parts.join(" and ")
}

#[cfg(test)]
mod tests;
