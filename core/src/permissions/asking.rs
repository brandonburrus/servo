//! Asking the owner for one thing outside a session's sandbox, and keeping the answer.

use servo_agent_sdk::{
    ApprovalBy, AskingAgent, CallId, CommittedPayload, Error, GrantDecision, GrantRequest, Result,
    Warning,
};
use tokio_util::sync::CancellationToken;

use super::Permissions;
use crate::session::{Nobody, Waiting};

/// How the owner answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answered {
    /// For as long as this says, which is never `Deny`.
    Allowed(GrantDecision),
    Refused,
    /// Nobody is there to answer.
    Nobody,
}

impl Permissions {
    /// Ask the owner for `request`, wait for the answer, and keep it for as long as it says.
    pub(super) async fn ask_owner(
        &self,
        request: GrantRequest,
        call_id: Option<&CallId>,
        agent: Option<&AskingAgent>,
        cancel: &CancellationToken,
    ) -> Result<Answered> {
        let invalid = |problem: &str| Error::Invalid(problem.to_owned());
        let desk = self.look().desk.clone();
        let desk = desk.ok_or_else(|| {
            invalid(match request {
                GrantRequest::Listen { .. } => {
                    "this session cannot ask the user to allow a local port"
                }
                _ => "this session cannot ask the user about the browser",
            })
        })?;
        let request = request.redacted(|text| desk.redaction.redact_text(text));
        let grant_id = desk.next_grant_id();
        let attended = desk.attended();
        let mut waiting = attended.then(|| desk.owner.wait_for_grant(grant_id.clone()));
        desk.emitter.commit(CommittedPayload::GrantRequested {
            grant_id: grant_id.clone(),
            call_id: call_id.cloned(),
            request: request.clone(),
            agent: agent.cloned(),
        });
        if desk.emitter.failure().is_some() {
            desk.owner.forget_grant(&grant_id);
            return Err(invalid("the session log could not record the question"));
        }
        let resolve = |decision, by| {
            desk.emitter.commit(CommittedPayload::GrantResolved {
                grant_id: grant_id.clone(),
                decision,
                by,
            });
        };

        let answer = match waiting.take() {
            None => None,
            Some(mut receiver) => {
                let answer = {
                    let waiting = desk.owner.wait(Waiting::Grant(&grant_id), &mut receiver);
                    tokio::pin!(waiting);
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => None,
                        answer = &mut waiting => Some(answer),
                    }
                };
                desk.owner.forget_grant(&grant_id);
                let Some(answer) = answer else {
                    resolve(GrantDecision::Deny, ApprovalBy::User);
                    return Err(invalid("the question was interrupted"));
                };
                answer.ok().and_then(std::result::Result::ok)
            }
        };
        let Some(decision) = answer else {
            resolve(GrantDecision::Deny, ApprovalBy::Policy);
            self.note_unanswered(crate::session::Refusal {
                reason: format!("nobody is there to answer: {}", Nobody::WHY),
                unanswered: true,
                by_owner: false,
            });
            return Ok(Answered::Nobody);
        };

        let (decision, warning) = self.keep(&request, decision).await;
        resolve(decision, ApprovalBy::User);
        if let Some(warning) = warning {
            desk.emitter.commit(CommittedPayload::Warning {
                code: "grants".to_owned(),
                message: desk.redaction.redact_text(&warning.message),
                hint: Some(desk.redaction.redact_text(&warning.hint)),
            });
        }
        if desk.emitter.failure().is_some() {
            return Err(invalid("the session log could not record the answer"));
        }
        Ok(match decision {
            GrantDecision::Deny => Answered::Refused,
            allowed => Answered::Allowed(allowed),
        })
    }

    /// Keep an answer, and say for how long it could be kept. A project's that cannot be saved
    /// holds for the session, with a warning.
    async fn keep(
        &self,
        request: &GrantRequest,
        decision: GrantDecision,
    ) -> (GrantDecision, Option<Warning>) {
        let is_offered = request.choices().contains(&decision);
        match decision {
            GrantDecision::Session if is_offered => {
                self.change().chose.granted.add(request);
                (decision, None)
            }
            GrantDecision::Project if is_offered => match self.save(request).await {
                Ok(()) => (decision, None),
                Err(problem) => {
                    self.change().chose.granted.add(request);
                    let what = match request {
                        GrantRequest::Listen { .. } => "port",
                        _ => "site",
                    };
                    let warning = Warning::new(
                        format!("the {what} grant could not be saved for this project: {problem}"),
                        "the grant holds for this session only; fix the grants file and try again",
                    );
                    (GrantDecision::Session, Some(warning))
                }
            },
            // Nothing is kept of what is asked each time.
            GrantDecision::Once | GrantDecision::Session | GrantDecision::Project => {
                (GrantDecision::Once, None)
            }
            // `Deny`, and what a later version may add, which this one does not know.
            _ => (GrantDecision::Deny, None),
        }
    }

    /// Save a grant for the project, which can wait for another Servo that saves one.
    async fn save(&self, request: &GrantRequest) -> std::result::Result<(), String> {
        let Some((grants, root)) = self.project_grants() else {
            return Err("project grants are unavailable".to_owned());
        };
        let request = request.clone();
        let saving = tokio::task::spawn_blocking(move || match &request {
            GrantRequest::Listen { ports, .. } => ports
                .iter()
                .try_for_each(|port| grants.add_listen(&root, *port)),
            GrantRequest::Site { site, .. } => grants.add_site(&root, site),
            _ => Ok(()),
        });
        saving
            .await
            .unwrap_or_else(|error| Err(format!("saving it broke down: {error}")))
    }
}
