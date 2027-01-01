//! What a log, or the start of one, leaves open: requests that nobody answered, plugin
//! commands that did not finish, and commands of a person that did not either.
//!
//! A resume, a fork, and a surface that joins all have to know, and each kind of request is
//! listed here only. A process that is gone answers none of them, so whoever goes on from
//! such a log closes them first.

use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, CallId, CommittedPayload, Escalation, Event,
    EventPayload, GrantDecision, GrantId, InvocationId, PermissionDecision, PermissionId,
    QuestionId, QuestionOutcome,
};

/// A question that a session put to somebody and waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnerRequest {
    /// Whether a command may go past what the sandbox refused it.
    Approval(ApprovalId),
    /// A question of the model or of a command.
    Question(QuestionId),
    /// Whether a line may run.
    Permission(PermissionId),
    /// Whether a command may use a file, a host, or the browser.
    Grant(GrantId),
    /// A form of an MCP server.
    Elicitation {
        server: String,
        request_id: String,
        mode: String,
    },
}

impl OwnerRequest {
    /// The request that `payload` makes, if it makes one.
    #[must_use]
    pub fn asked(payload: &EventPayload) -> Option<Self> {
        Some(match payload {
            EventPayload::ApprovalRequested { approval_id, .. } => {
                Self::Approval(approval_id.clone())
            }
            EventPayload::QuestionRequested { question_id, .. } => {
                Self::Question(question_id.clone())
            }
            EventPayload::PermissionRequested { permission_id, .. } => {
                Self::Permission(permission_id.clone())
            }
            EventPayload::GrantRequested { grant_id, .. } => Self::Grant(grant_id.clone()),
            EventPayload::McpElicitationRequested {
                server,
                request_id,
                mode,
                ..
            } => Self::Elicitation {
                server: server.clone(),
                request_id: request_id.clone(),
                mode: mode.clone(),
            },
            _ => return None,
        })
    }

    /// Whether `payload` answers it.
    #[must_use]
    pub fn is_answered_by(&self, payload: &EventPayload) -> bool {
        match (self, payload) {
            (Self::Approval(id), EventPayload::ApprovalResolved { approval_id, .. }) => {
                id == approval_id
            }
            (Self::Question(id), EventPayload::QuestionResolved { question_id, .. }) => {
                id == question_id
            }
            (Self::Permission(id), EventPayload::PermissionResolved { permission_id, .. }) => {
                id == permission_id
            }
            (Self::Grant(id), EventPayload::GrantResolved { grant_id, .. }) => id == grant_id,
            (
                Self::Elicitation {
                    server, request_id, ..
                },
                EventPayload::McpElicitationResolved {
                    server: by,
                    request_id: id,
                    ..
                },
            ) => server == by && request_id == id,
            _ => false,
        }
    }

    /// The answer of nobody: it granted nothing and said nothing, for the reason `why`.
    fn unanswered(self, why: &str) -> CommittedPayload {
        match self {
            Self::Approval(approval_id) => CommittedPayload::ApprovalResolved {
                approval_id,
                decision: ApprovalDecision::Deny,
                by: ApprovalBy::Policy,
            },
            Self::Question(question_id) => CommittedPayload::QuestionResolved {
                question_id,
                outcome: QuestionOutcome::Cancelled,
                said: None,
            },
            Self::Permission(permission_id) => CommittedPayload::PermissionResolved {
                permission_id,
                answer: PermissionDecision::Deny,
                by: ApprovalBy::Policy,
                reason: Some(why.to_owned()),
                keyed: Vec::new(),
            },
            Self::Grant(grant_id) => CommittedPayload::GrantResolved {
                grant_id,
                decision: GrantDecision::Deny,
                by: ApprovalBy::Policy,
            },
            Self::Elicitation {
                server,
                request_id,
                mode,
            } => CommittedPayload::McpElicitationResolved {
                server,
                request_id,
                mode,
                action: "cancel".to_owned(),
                source: "cancel".to_owned(),
                reason: Some("cancelled".to_owned()),
            },
        }
    }
}

/// Whether `asked` is a question that waits while the model works.
fn waits_on(asked: &EventPayload) -> bool {
    matches!(asked, EventPayload::QuestionRequested { later: true, .. })
}

/// What the events of a log leave open.
#[derive(Default)]
pub(crate) struct Unsettled<'a> {
    /// In the order they were made, each with the record that made it.
    pub(crate) requests: Vec<(OwnerRequest, &'a EventPayload)>,
    /// The plugin commands that did not finish, with the call that hosts each.
    pub(crate) invocations: Vec<(&'a InvocationId, Option<&'a CallId>)>,
    /// The commands of a person that did not finish.
    pub(crate) shells: Vec<(&'a CallId, &'a str)>,
}

impl<'a> Unsettled<'a> {
    pub(crate) fn in_log(events: &'a [Event]) -> Self {
        let mut open = Self::default();
        for event in events {
            open.apply(&event.payload);
        }
        open
    }

    fn apply(&mut self, payload: &'a EventPayload) {
        if let Some(request) = OwnerRequest::asked(payload) {
            self.requests.push((request, payload));
            return;
        }
        match payload {
            EventPayload::CommandInvoked {
                invocation_id,
                call_id,
                ..
            } => self.invocations.push((invocation_id, call_id.as_ref())),
            EventPayload::CommandFinished { invocation_id, .. } => {
                self.invocations.retain(|(id, _)| *id != invocation_id);
            }
            EventPayload::ShellStarted {
                shell_id, command, ..
            } => self.shells.push((shell_id, command)),
            EventPayload::ShellFinished { shell_id, .. } => {
                self.shells.retain(|(id, _)| *id != shell_id);
            }
            _ => self
                .requests
                .retain(|(request, _)| !request.is_answered_by(payload)),
        }
    }

    /// Whether `call` was hosting a plugin command, which alone can wait on a session below.
    pub(crate) fn hosts(&self, call: &CallId) -> bool {
        self.invocations.iter().any(|(_, by)| *by == Some(call))
    }

    /// What `call` asked to go past the sandbox for, while that waits for an answer.
    pub(crate) fn approval_for(&self, call: &CallId) -> Option<&'a Escalation> {
        self.requests
            .iter()
            .rev()
            .find_map(|(_, record)| match record {
                EventPayload::ApprovalRequested {
                    call_id, detail, ..
                } if call_id == call => Some(detail),
                _ => None,
            })
    }

    /// Whether `call` waits for the answer to a question.
    pub(crate) fn asks(&self, call: &CallId) -> bool {
        self.requests.iter().any(|(_, record)| {
            matches!(
                record,
                EventPayload::QuestionRequested { call_id, later: false, .. } if call_id == call
            )
        })
    }

    /// What closes the commands and requests, for the reason `why`. The records about what a
    /// person ran, which come after these, are not in it. To `keep_later` leaves the questions
    /// open that no call waits for: whoever goes on with the session can still answer them.
    pub(crate) fn closing(&self, why: &str, keep_later: bool) -> Vec<CommittedPayload> {
        let commands = self.invocations.iter().map(|(id, _)| {
            // The same exit code a live stop earns: it did not finish on its own.
            CommittedPayload::CommandFinished {
                invocation_id: (*id).clone(),
                exit_code: 1,
                duration_ms: 0,
            }
        });
        let requests = self.requests.iter();
        let requests = requests.filter(|(_, record)| !keep_later || !waits_on(record));
        commands
            .chain(requests.map(|(request, _)| request.clone().unanswered(why)))
            .collect()
    }
}

#[cfg(test)]
mod tests;
