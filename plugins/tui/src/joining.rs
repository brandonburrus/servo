//! Showing a session that exists already.
//!
//! A surface joins it at one moment: with the newest page of its log, what is under way
//! that the log does not hold yet, and its events from there on. What came before that page
//! is loaded as the person scrolls up to it ([`App::older_wanted`]), but for the part that
//! what is on screen cannot do without ([`App::older_needed`]).

use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    EventStream, Machine, Result, SessionHandle, Warning, WatchFrom, Watched,
};

use crate::agents::now_ms;
use crate::app::{App, PAGE};
use crate::frontend::asked;
use crate::history::History;
use crate::pictures;

/// `session` as it is now, on an app of its own, and its events from there.
pub(crate) async fn join(
    session: &dyn SessionHandle,
    named: Option<&str>,
    warnings: &[Warning],
    machine: Option<Arc<Machine>>,
) -> Result<(App, EventStream)> {
    let Watched { moment, events, .. } = session.watch(WatchFrom::Newest(PAGE)).await?;
    let mut app = App::new(asked(session, named), History::at(None));
    app.machine = machine;
    // The pictures that were sent there are files there.
    if app.machine.is_none() {
        app.folder = pictures::folder(session.dir(), &session.id());
    }
    // Asked after the moment, so an event that comes says what became of any of them since.
    let agents = session.agents().await.unwrap_or_default();
    app.joins(moment, agents, warnings);
    while let Some((before, limit)) = app.older_needed() {
        app.older_asked(before);
        let page = session.history(before, limit).await;
        app.older_came(before, page.ok());
    }
    app.is_busy(session.activity().busy);
    let logged = app.canonical.session().map(|info| info.cwd.clone());
    match session
        .cwd()
        .map(|dir| dir.display().to_string())
        .or(logged)
    {
        Some(cwd) => app.opened(&cwd),
        None => app.rooted(),
    }
    app.effort = session.reasoning().effort;
    if let Ok(report) = session.permissions().await {
        app.permitted(&report);
    }
    Ok((app, events))
}

/// How long ago `at` was, in milliseconds since the Unix epoch.
pub(crate) fn ago(at: i64) -> Option<Duration> {
    let now = i64::try_from(now_ms()).ok()?;
    Some(Duration::from_millis(
        u64::try_from(now - at).unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests;
