//! Session lifecycle hooks for background jobs.
//!
//! The host owns process supervision and stops its jobs when the session ends;
//! these hooks apply the configured log cap, reconcile the plugin's records with
//! the host, and report any job that cannot be verified.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{Hook, HookEvent, HookOutcome, HookPoint, Result, SessionCtx};

use crate::manager::{self, Host};
use crate::settings::Settings;

/// The plugin's hooks, sharing the settings read at registration.
pub(crate) fn all(settings: Settings) -> Vec<Arc<dyn Hook>> {
    vec![Arc::new(Start(Arc::new(settings))), Arc::new(End)]
}

struct Start(Arc<Settings>);

#[async_trait]
impl Hook for Start {
    fn point(&self) -> HookPoint {
        HookPoint::SessionStart
    }

    async fn call(&self, _event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        self.refresh(ctx).await;
        Ok(HookOutcome::Continue)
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
                ctx.warn(&ctx.redact(&format!("background jobs could not be reconciled: {error}")));
            }
        }
    }
}

struct End;

#[async_trait]
impl Hook for End {
    fn point(&self) -> HookPoint {
        HookPoint::SessionEnd
    }

    async fn call(&self, _event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        self.stop(ctx).await;
        Ok(HookOutcome::Continue)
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
            ctx.warn(&ctx.redact(&format!(
                "some background jobs could not be stopped: {error}"
            )));
        }
        let host = Host::from_ctx(ctx);
        match manager::refresh(&host).await {
            Ok(records) => report_unverified(ctx, &records, false, &HashSet::new()),
            Err(error) => {
                ctx.warn(&ctx.redact(&format!(
                    "background job records could not be updated: {error}"
                )));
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
        let reason = ctx.redact(reason);
        ctx.warn(&format!(
            "background job `{}` could not be verified: {reason}",
            record.id
        ));
    }
}

#[cfg(test)]
mod tests;
