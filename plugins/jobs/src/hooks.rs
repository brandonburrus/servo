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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use servo_agent_sdk::{
        BackgroundProcesses, BackgroundState, BackgroundStatus, ChildSpec, Error, EventStream,
        ModelInfo, Result, SessionHandle, SessionId, SessionSnapshot, SessionState, Spawned,
        TurnId, TurnOutcome,
    };

    use super::*;
    use crate::manager;
    use crate::manager::tests::FakeBackground;

    struct StubSession {
        dir: PathBuf,
        background: Arc<dyn BackgroundProcesses>,
    }

    #[async_trait]
    impl SessionHandle for StubSession {
        fn id(&self) -> SessionId {
            SessionId::from("sess_1")
        }

        fn depth(&self) -> u8 {
            0
        }

        fn dir(&self) -> Option<PathBuf> {
            Some(self.dir.clone())
        }

        fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
            Some(Arc::clone(&self.background))
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Invalid("not here".to_owned()))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Invalid("not here".to_owned()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Invalid("not here".to_owned()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Invalid("not here".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Invalid("no turn".to_owned()))
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Invalid("not here".to_owned()))
        }
    }

    type Warnings = Arc<Mutex<Vec<(String, String)>>>;

    fn context(session: &Path, fake: &Arc<FakeBackground>, ending: bool) -> (SessionCtx, Warnings) {
        let state = SessionState::new();
        let warnings: Warnings = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let sink = Arc::clone(&warnings);
        state.set_warner(Arc::new(move |plugin, message| {
            sink.lock()
                .unwrap()
                .push((plugin.to_owned(), message.to_owned()));
        }));
        state.set_redactor(Some(Arc::new(|text: &str| {
            text.replace("secret", "[redacted]")
                .replace("guard", "check")
        })));
        state.set_session_dir(Some(session.to_path_buf()));
        state.set_session_handle(Some(Arc::new(StubSession {
            dir: session.to_path_buf(),
            background: Arc::clone(fake) as Arc<dyn BackgroundProcesses>,
        })));
        state.set_ending(ending);
        let ctx = state.ctx(&SessionId::from("sess_1"), session, "jobs");
        (ctx, warnings)
    }

    fn running(id: &str, unverified: Option<&str>) -> BackgroundStatus {
        BackgroundStatus {
            state: BackgroundState::Running,
            truncated: false,
            log: PathBuf::from(format!("/tmp/{id}.log")),
            started_at_ms: 100,
            ended_at_ms: None,
            unverified: unverified.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn start_applies_the_cap_reconciles_and_warns_once_for_unverified_jobs() {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("session");
        let fake = Arc::new(FakeBackground::new(&session));
        let host = Host::new(
            Some(session.join("plugins").join("jobs")),
            Some(session.clone()),
            Some(Arc::clone(&fake) as Arc<dyn BackgroundProcesses>),
        );
        let work = temp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        manager::start(&host, &["echo".to_owned()], None, &work, 10)
            .await
            .unwrap();
        manager::start(&host, &["echo".to_owned()], None, &work, 10)
            .await
            .unwrap();

        fake.put(running("j1", Some("host reason")));
        fake.jobs.lock().unwrap().remove("j2");

        let (ctx, warnings) = context(&session, &fake, false);
        let start = Start(Arc::new(Settings {
            max_log_bytes: 4096,
        }));
        start.refresh(&ctx).await;
        start.refresh(&ctx).await;

        assert_eq!(
            fake.log_cap.load(std::sync::atomic::Ordering::Relaxed),
            4096
        );
        let records = manager::list(&host).await.unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].record.unverified.as_deref(), Some("host reason"));
        assert!(
            records[1]
                .record
                .unverified
                .as_deref()
                .unwrap()
                .contains("guard remains")
        );

        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].0, "jobs");
        assert!(warnings[0].1.contains("`j2`"), "{warnings:?}");
        assert!(warnings[0].1.contains("check remains"), "{warnings:?}");
        assert!(!warnings.iter().any(|(_, text)| text.contains("j1")));
    }

    #[tokio::test]
    async fn end_only_stops_and_reports_when_the_session_is_ending() {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("session");
        let fake = Arc::new(FakeBackground::new(&session));
        let host = Host::new(
            Some(session.join("plugins").join("jobs")),
            Some(session.clone()),
            Some(Arc::clone(&fake) as Arc<dyn BackgroundProcesses>),
        );
        let work = temp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        manager::start(&host, &["echo".to_owned()], None, &work, 10)
            .await
            .unwrap();

        let ending = End;
        let (reload, _) = context(&session, &fake, false);
        ending.stop(&reload).await;
        assert_eq!(fake.stopped.load(std::sync::atomic::Ordering::Relaxed), 0);

        let (ctx, warnings) = context(&session, &fake, true);
        ending.stop(&ctx).await;
        assert_eq!(fake.stopped.load(std::sync::atomic::Ordering::Relaxed), 1);
        let listed = manager::list(&host).await.unwrap();
        assert_eq!(listed[0].record.status, manager::JobStatus::Killed);
        assert!(warnings.lock().unwrap().is_empty());

        let temp2 = tempfile::tempdir().unwrap();
        let session2 = temp2.path().join("session");
        let fake2 = Arc::new(FakeBackground::new(&session2));
        let host2 = Host::new(
            Some(session2.join("plugins").join("jobs")),
            Some(session2.clone()),
            Some(Arc::clone(&fake2) as Arc<dyn BackgroundProcesses>),
        );
        manager::start(&host2, &["echo".to_owned()], None, &work, 10)
            .await
            .unwrap();
        fake2.jobs.lock().unwrap().remove("j1");
        fake2
            .stop_all_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let (ctx2, warnings) = context(&session2, &fake2, true);
        ending.stop(&ctx2).await;
        let warnings = warnings.lock().unwrap();
        assert!(
            warnings
                .iter()
                .any(|(_, text)| text.contains("[redacted] stop failed")),
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|(_, text)| text.contains("check remains")),
            "{warnings:?}"
        );
    }
}
