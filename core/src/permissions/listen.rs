//! Asking the owner to let one job listen on a local port.
//!
//! The contract is `spec/tech/executors.md#listening-on-this-computer`.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use servo_agent_sdk::{
    ApprovalBy, CallId, CommittedPayload, DEFAULT_WEB_PORT, GrantDecision, GrantRequest,
    MAX_LISTEN_PORTS, MIN_UNPRIVILEGED_PORT, NetworkMode, SandboxPosture, Warning,
};
use tokio::net::TcpSocket;
use tokio_util::sync::CancellationToken;

use super::Permissions;
use crate::session::{Nobody, Waiting};

impl Permissions {
    /// Let one job listen on `ports`, asking the owner for those that no
    /// configuration or earlier answer already allows.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn grant_listen(
        &self,
        ports: &[u16],
        command: &str,
        call_id: Option<&CallId>,
        agent: Option<&servo_agent_sdk::AskingAgent>,
        posture: Option<&SandboxPosture>,
        cancel: &CancellationToken,
    ) -> servo_agent_sdk::Result<Vec<u16>> {
        if ports.is_empty() {
            return Ok(Vec::new());
        }
        let mut unique = Vec::with_capacity(ports.len());
        for port in ports {
            if unique.contains(port) {
                return Err(servo_agent_sdk::Error::Invalid(format!(
                    "port {port} was named twice"
                )));
            }
            if *port == 0 {
                return Err(servo_agent_sdk::Error::Invalid(
                    "a job may not listen on port 0".to_owned(),
                ));
            }
            if *port < MIN_UNPRIVILEGED_PORT {
                return Err(servo_agent_sdk::Error::Invalid(format!(
                    "port {port} is below {MIN_UNPRIVILEGED_PORT}, which a job may not listen on"
                )));
            }
            if *port == DEFAULT_WEB_PORT {
                return Err(servo_agent_sdk::Error::Invalid(format!(
                    "port {port} is Servo's own, which a job may not listen on"
                )));
            }
            unique.push(*port);
        }
        if unique.len() > MAX_LISTEN_PORTS {
            return Err(servo_agent_sdk::Error::Invalid(format!(
                "a job may listen on at most {MAX_LISTEN_PORTS} ports"
            )));
        }
        let sandboxed = posture.is_some_and(|posture| posture.sandboxed);
        let mode = posture.map_or(NetworkMode::Open, |posture| posture.network.mode);
        let enforced = sandboxed && mode != NetworkMode::Open;
        if sandboxed {
            check_free(&unique)?;
        }
        if !enforced {
            return Ok(unique);
        }

        let (config_listen, session_listen, project_listen, project_root, grants) = {
            let state = self.state();
            let project_listen = state
                .grants
                .as_ref()
                .zip(state.project.as_deref())
                .map_or_else(Vec::new, |(grants, root)| grants.listen(root));
            (
                posture
                    .map(|posture| posture.network.listen.clone())
                    .unwrap_or_default(),
                state.listen.clone(),
                project_listen,
                state.project.clone(),
                state.grants.clone(),
            )
        };
        let missing: Vec<u16> = unique
            .iter()
            .copied()
            .filter(|port| {
                !config_listen.contains(port)
                    && !session_listen.contains(port)
                    && !project_listen.contains(port)
            })
            .collect();
        if missing.is_empty() {
            return Ok(unique);
        }

        let desk = self.state().desk.clone().ok_or_else(|| {
            servo_agent_sdk::Error::Invalid(
                "this session cannot ask its owner to allow a local port".to_owned(),
            )
        })?;
        let grant_id = desk.next_grant_id();
        let redacted = desk.redaction.redact_text(command);
        let request = GrantRequest::listen(missing.clone(), redacted);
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
            return Err(servo_agent_sdk::Error::Invalid(
                "the session log could not record the question".to_owned(),
            ));
        }

        let decision = if let Some(mut receiver) = waiting.take() {
            let answer = {
                let request = Waiting::Grant(&grant_id);
                let waiting = desk.owner.wait(request, &mut receiver);
                tokio::pin!(waiting);
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => None,
                    answer = &mut waiting => Some(answer),
                }
            };
            desk.owner.forget_grant(&grant_id);
            match answer {
                None => {
                    desk.emitter.commit(CommittedPayload::GrantResolved {
                        grant_id: grant_id.clone(),
                        decision: GrantDecision::Deny,
                        by: ApprovalBy::User,
                    });
                    return Err(servo_agent_sdk::Error::Invalid(
                        "the question was interrupted".to_owned(),
                    ));
                }
                Some(Ok(Ok(decision))) => Some((decision, ApprovalBy::User)),
                Some(Ok(Err(Nobody))) => Some((GrantDecision::Deny, ApprovalBy::Policy)),
                Some(Err(_)) => Some((GrantDecision::Deny, ApprovalBy::Policy)),
            }
        } else {
            None
        };

        let (decision, by, unattended) = match decision {
            Some((GrantDecision::Deny, ApprovalBy::Policy)) => {
                (GrantDecision::Deny, ApprovalBy::Policy, true)
            }
            Some((decision, by)) => (decision, by, false),
            None => (GrantDecision::Deny, ApprovalBy::Policy, true),
        };
        if decision == GrantDecision::Deny && unattended {
            let reason = Nobody::WHY.to_owned();
            desk.emitter.commit(CommittedPayload::GrantResolved {
                grant_id: grant_id.clone(),
                decision: GrantDecision::Deny,
                by: ApprovalBy::Policy,
            });
            self.note_unanswered(crate::session::Refusal {
                reason: format!("nobody is there to answer: {reason}"),
                unanswered: true,
                by_owner: false,
            });
            return Err(servo_agent_sdk::Error::Invalid(format!(
                "the job could not listen on {}: {reason}",
                ports_text(&missing)
            )));
        }

        let mut resolved = decision;
        let mut warning: Option<Warning> = None;
        match decision {
            GrantDecision::Project => {
                let saved = grants
                    .as_ref()
                    .zip(project_root.as_deref())
                    .map(|(grants, root)| {
                        missing
                            .iter()
                            .try_for_each(|port| grants.add_listen(root, *port))
                    })
                    .unwrap_or_else(|| Err("project grants are unavailable".to_owned()));
                if let Err(problem) = saved {
                    let mut state = self.state();
                    for port in &missing {
                        if !state.listen.contains(port) {
                            state.listen.push(*port);
                        }
                    }
                    resolved = GrantDecision::Session;
                    warning = Some(Warning::new(
                        format!("the port grant could not be saved for this project: {problem}"),
                        "the grant holds for this session only; fix the grants file and try again",
                    ));
                }
            }
            GrantDecision::Session => {
                let mut state = self.state();
                for port in &missing {
                    if !state.listen.contains(port) {
                        state.listen.push(*port);
                    }
                }
            }
            _ => {}
        }
        desk.emitter.commit(CommittedPayload::GrantResolved {
            grant_id: grant_id.clone(),
            decision: resolved,
            by,
        });
        if let Some(warning) = warning {
            let message = desk.redaction.redact_text(&warning.message);
            let hint = desk.redaction.redact_text(&warning.hint);
            desk.emitter.commit(CommittedPayload::Warning {
                code: "grants".to_owned(),
                message,
                hint: Some(hint),
            });
        }
        if desk.emitter.failure().is_some() {
            return Err(servo_agent_sdk::Error::Invalid(
                "the session log could not record the answer".to_owned(),
            ));
        }
        if resolved == GrantDecision::Deny {
            return Err(servo_agent_sdk::Error::Invalid(format!(
                "the owner refused this job listening on {}",
                ports_text(&missing)
            )));
        }
        // The question can stand for hours, and something else may have the port by now.
        check_free(&unique)?;
        Ok(unique)
    }
}

fn ports_text(ports: &[u16]) -> String {
    match ports {
        [one] => format!("port {one}"),
        many => format!(
            "ports {}",
            many.iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Refuse `ports` when something else listens on one of them.
fn check_free(ports: &[u16]) -> servo_agent_sdk::Result<()> {
    for port in ports {
        if !port_is_free(*port).map_err(|error| {
            servo_agent_sdk::Error::Process(format!(
                "could not check whether port {port} is free: {error}"
            ))
        })? {
            return Err(servo_agent_sdk::Error::Invalid(format!(
                "port {port} is already in use"
            )));
        }
    }
    Ok(())
}

/// Whether nothing listens on `port` of this computer, over IPv4 or IPv6.
///
/// The address is only taken and never listened on, which a firewall could ask about.
fn port_is_free(port: u16) -> std::io::Result<bool> {
    let addresses = [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
    ];
    for address in addresses {
        match take(address) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AddrInUse => return Ok(false),
            // A computer can be without IPv6, and then nothing listens there.
            Err(_) if address.is_ipv6() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn take(address: SocketAddr) -> std::io::Result<()> {
    let socket = if address.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    // A connection that is closing does not keep a server from starting again.
    socket.set_reuseaddr(true)?;
    socket.bind(address)
}
