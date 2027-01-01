//! The agents and the workflow runs among a session's jobs.
//!
//! An agent is a child session the host holds beside its processes, under the same
//! ids. It has no log and no record here: what the host and its handle say is all
//! this plugin knows of one, so nothing is listed when no plugin starts any. A run of a
//! workflow is held the same way.

use servo_agent_plugin_sdk::{
    AgentInfo, AgentState, BackgroundEntry, BackgroundEntryState, BackgroundKind, Error, Result,
    SessionOps, SessionRef,
};

use crate::manager::Host;

/// The agents the session started, each with how it stands.
pub(crate) fn list(host: &Host) -> Vec<(BackgroundEntry, AgentState)> {
    host.background()
        .map(|background| background.entries())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| match entry.state {
            BackgroundEntryState::Agent(state) => Some((entry, state)),
            _ => None,
        })
        .collect()
}

/// The workflow runs of the session.
pub(crate) fn runs(host: &Host) -> Vec<BackgroundEntry> {
    let mut entries = host
        .background()
        .map(|background| background.entries())
        .unwrap_or_default();
    entries.retain(|entry| entry.kind == BackgroundKind::Workflow);
    entries
}

/// Whether `id` names a run of a workflow.
fn is_run(session: &(impl SessionRef + ?Sized), id: &str) -> bool {
    session.background().is_some_and(|background| {
        background
            .entries()
            .iter()
            .any(|entry| entry.kind == BackgroundKind::Workflow && entry.id == id)
    })
}

/// Stop agent `id` and everything it started, and say how it stands and what it left in its
/// worktree. Answers `None` when `id` names no agent.
pub(crate) async fn stop(
    session: &dyn SessionOps,
    id: &str,
) -> Result<Option<(AgentInfo, Vec<String>)>> {
    let Some(agent) = session.agent(id).await? else {
        return Ok(None);
    };
    let info = agent.stop().await?;
    let left = match info.state {
        AgentState::Stopped => agent.wait().await?.notes,
        _ => Vec::new(),
    };
    Ok(Some((info, left)))
}

/// Refuse to read a log when `id` names an agent or a run, saying how to read either
/// instead.
pub(crate) async fn refuse_log(
    session: &dyn SessionOps,
    id: &str,
    instead: &str,
    run_instead: &str,
) -> Result<()> {
    if session.agent(id).await?.is_some() {
        return Err(Error::Invalid(format!(
            "job {id} is an agent, which has a conversation and not a log; {instead}"
        )));
    }
    if is_run(session, id) {
        return Err(Error::Invalid(format!(
            "job {id} is a workflow, whose steps have their own output; {run_instead}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
