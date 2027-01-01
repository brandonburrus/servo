//! Session lifecycle hooks for background jobs.
//!
//! The host owns process supervision and stops its jobs when the session ends;
//! these hooks apply the configured log cap, reconcile the plugin's records with
//! the host, record a command that became a job, and report any job that cannot be
//! verified.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    RegisteredHook, Result, SessionCtx, SessionEndAnswer, SessionEndHook, SessionEndInput,
    SessionStartAnswer, SessionStartHook, SessionStartInput, ToolAfterAnswer, ToolAfterHook,
    ToolAfterInput, grouped, joined,
};

use crate::manager::{self, Host};
use crate::settings::Settings;

/// The plugin's hooks, sharing the settings read at registration.
pub(crate) fn all(settings: Settings) -> Vec<RegisteredHook> {
    vec![
        RegisteredHook::session_start(crate::ID, Arc::new(Start(Arc::new(settings)))),
        RegisteredHook::tool_after(crate::ID, Arc::new(Became)),
        RegisteredHook::session_end(crate::ID, Arc::new(End)),
    ]
}

struct Start(Arc<Settings>);

#[async_trait]
impl SessionStartHook for Start {
    async fn call(
        &self,
        _input: SessionStartInput,
        ctx: &SessionCtx,
    ) -> Result<SessionStartAnswer> {
        self.refresh(ctx).await;
        Ok(SessionStartAnswer::Continue)
    }
}

impl Start {
    async fn refresh(&self, ctx: &SessionCtx) {
        let Some(session) = ctx.session() else {
            return;
        };
        if let Some(background) = session.background() {
            background.set_log_cap(self.0.max_log_bytes);
        }
        let reported = session
            .background()
            .map(|background| {
                background
                    .unverified()
                    .into_iter()
                    .map(|entry| entry.id)
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        let host = Host::from_ctx(ctx);
        match manager::refresh(&host).await {
            Ok(records) => report_unverified(ctx, &records, true, &reported),
            Err(error) => {
                ctx.warn(
                    &ctx.redact(&format!("background jobs could not be reconciled: {error}")),
                    "fix access to the jobs directory, then run /jobs to check the listed records",
                );
            }
        }
    }
}

/// Records a command that reached the default time limit as the job it became, so that a
/// Servo that is killed leaves a record of it.
struct Became;

#[async_trait]
impl ToolAfterHook for Became {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        if input.output.job.is_some() {
            // The next command that reads the records tries again, and says what is wrong.
            let _ = manager::refresh(&Host::from_ctx(ctx)).await;
        }
        Ok(ToolAfterAnswer::Continue { patch: None })
    }
}

struct End;

#[async_trait]
impl SessionEndHook for End {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        self.stop(ctx).await;
        Ok(SessionEndAnswer::Continue)
    }
}

impl End {
    async fn stop(&self, ctx: &SessionCtx) {
        if !ctx.session_ending() {
            return;
        }
        let Some(session) = ctx.session() else {
            return;
        };
        if let Some(background) = session.background()
            && let Err(error) = background.stop_all().await
        {
            ctx.warn(
                &ctx.redact(&format!(
                    "some background jobs could not be stopped: {error}"
                )),
                "stop the remaining processes listed by /jobs yourself before closing",
            );
        }
        let host = Host::from_ctx(ctx);
        match manager::refresh(&host).await {
            Ok(records) => report_unverified(ctx, &records, false, &HashSet::new()),
            Err(error) => {
                ctx.warn(
                    &ctx.redact(&format!(
                        "background job records could not be updated: {error}"
                    )),
                    "fix access to the jobs directory, then run /jobs to refresh the records",
                );
            }
        }
    }
}

fn report_unverified(
    ctx: &SessionCtx,
    records: &[manager::Record],
    once: bool,
    skip: &HashSet<String>,
) {
    let mut unverified = Vec::new();
    for record in records {
        if skip.contains(&record.id) {
            continue;
        }
        let Some(reason) = &record.unverified else {
            continue;
        };
        if once {
            let already =
                ctx.with_state(|warned: &mut HashSet<String>| !warned.insert(record.id.clone()));
            if already {
                continue;
            }
        }
        unverified.push((&record.id, ctx.redact(reason)));
    }
    for (ids, reason) in grouped(unverified) {
        let (jobs, hint) = match ids.len() {
            1 => (
                "background job",
                "run /jobs to inspect it, then check whether its process is still running",
            ),
            _ => (
                "background jobs",
                "run /jobs to inspect them, then check whether their processes are still running",
            ),
        };
        ctx.warn(
            &format!("{jobs} {} could not be verified: {reason}", joined(&ids)),
            hint,
        );
    }
}

#[cfg(test)]
mod tests;
