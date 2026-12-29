//! The agents among a session's jobs.
//!
//! An agent is a child session the host holds beside its processes, under the same
//! ids. It has no log and no record here: what the host and its handle say is all
//! this plugin knows of one, so nothing is listed when no plugin starts any.

use servo_agent_sdk::{
    AgentInfo, AgentState, BackgroundEntry, BackgroundEntryState, Error, Result, SessionOps,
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

/// Refuse to read a log when `id` names an agent, saying how to read one `instead`.
pub(crate) async fn refuse_log(session: &dyn SessionOps, id: &str, instead: &str) -> Result<()> {
    if session.agent(id).await?.is_some() {
        return Err(Error::Invalid(format!(
            "job {id} is an agent, which has a conversation and not a log; {instead}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
