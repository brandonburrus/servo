use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    ApprovalDecision, FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand,
};

/// `/sandbox`: what confines this session's commands right now.
pub(super) struct Sandbox;

#[async_trait]
impl SlashCommand for Sandbox {
    fn name(&self) -> &str {
        "sandbox"
    }

    fn summary(&self) -> &str {
        "Show what confines this session's commands"
    }

    fn details(&self) -> &str {
        "Reports how commands are contained.\n\n\
         - The executor, whether commands are sandboxed, and the network policy\n\
         - The writable and protected paths\n\
         - Whether hosted plugin commands run outside containment\n\
         - Read-only, with no arguments"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let Some(posture) = session.sandbox() else {
            services.done();
            services.notice(
                NoticeKind::Feedback,
                "This session has no sandbox posture to report.",
            );
            return Ok(());
        };
        // The posture is read once, at startup; what was granted since is in
        // the log.
        let granted = match session.snapshot().await {
            Ok(snapshot) => snapshot
                .approvals
                .iter()
                .filter(|record| {
                    record
                        .resolution
                        .is_some_and(|(decision, _)| decision != ApprovalDecision::Deny)
                })
                .count(),
            Err(_) => 0,
        };
        services.print(&posture_markdown(&posture, granted));
        Ok(())
    }
}

/// The posture as a human-readable block, shared by `/sandbox` and tests.
fn posture_markdown(posture: &servo_agent_sdk::SandboxPosture, granted: usize) -> String {
    let mut text = String::from("| | |\n| - | - |\n");
    let _ = writeln!(text, "| Executor | `{}` |", posture.executor);
    let _ = writeln!(
        text,
        "| Containment | {} |",
        if posture.sandboxed {
            posture.summary.as_str()
        } else {
            "none"
        }
    );
    let unavailable = if posture.available {
        ""
    } else {
        " (unavailable)"
    };
    let _ = writeln!(
        text,
        "| Network | `{}`{} |",
        posture.network.mode.as_str(),
        unavailable
    );
    let allow = posture.network.effective_allow();
    if !allow.is_empty() {
        let _ = writeln!(
            text,
            "| Allow | {} |",
            allow
                .iter()
                .map(|host| format!("`{host}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !posture.network.deny.is_empty() {
        let _ = writeln!(
            text,
            "| Deny | {} |",
            posture
                .network
                .deny
                .iter()
                .map(|host| format!("`{host}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !posture.writable_paths.is_empty() {
        let _ = writeln!(
            text,
            "| Writable | {} |",
            posture
                .writable_paths
                .iter()
                .map(|path| format!("`{}`", path.display()))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !posture.protected_paths.is_empty() {
        let _ = writeln!(
            text,
            "| Protected | {} |",
            posture
                .protected_paths
                .iter()
                .map(|path| format!("`{}`", path.display()))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if granted > 0 {
        let _ = writeln!(
            text,
            "| Escalations granted | {granted} (see `/permissions`) |"
        );
    }
    if let Some(broker) = &posture.egress_broker {
        let _ = writeln!(text, "| Egress broker | `{broker}` |");
    }
    let _ = writeln!(
        text,
        "| Hosted commands outside containment | {} |",
        if posture.hosted_boundary_outside_containment {
            "yes"
        } else {
            "no"
        }
    );
    text
}

#[cfg(test)]
mod tests;
