use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::Warning;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{BackgroundProcesses, BackgroundState, BackgroundStatus, SessionId};

use super::*;
use crate::manager;
use crate::manager::tests::FakeBackground;
use crate::stubs::StubSession;

type Warnings = Arc<Mutex<Vec<(String, Warning)>>>;

fn context(session: &Path, fake: &Arc<FakeBackground>, ending: bool) -> (SessionCtx, Warnings) {
    let state = SessionState::new();
    let warnings: Warnings = Arc::new(Mutex::new(Vec::<(String, Warning)>::new()));
    let sink = Arc::clone(&warnings);
    state.set_warner(Arc::new(move |plugin, warning| {
        sink.lock().unwrap().push((plugin.to_owned(), warning));
    }));
    state.set_redactor(Some(Arc::new(|text: &str| {
        text.replace("secret", "[redacted]")
            .replace("guard", "check")
    })));
    state.set_session_dir(Some(session.to_path_buf()));
    state.set_session_handle(Some(Arc::new(StubSession {
        dir: session.to_path_buf(),
        background: Arc::clone(fake),
    })));
    state.set_ending(ending);
    let ctx = state.ctx(&SessionId::from("sess_1"), session, "jobs");
    (ctx, warnings)
}

fn running(id: &str, unverified: Option<&str>) -> BackgroundStatus {
    BackgroundStatus::new(
        BackgroundState::Running,
        PathBuf::from(format!("/tmp/{id}.log")),
        100,
    )
    .with_unverified(unverified.map(str::to_owned))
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
    manager::start(
        &host,
        &["echo".to_owned()],
        None,
        &work,
        crate::manager::Asked::default(),
        10,
    )
    .await
    .unwrap();
    manager::start(
        &host,
        &["echo".to_owned()],
        None,
        &work,
        crate::manager::Asked::default(),
        10,
    )
    .await
    .unwrap();

    fake.put(running("1", Some("host reason")));
    fake.jobs.lock().unwrap().remove("2");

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
    assert!(warnings[0].1.message.contains("2"), "{warnings:?}");
    assert!(
        warnings[0].1.message.contains("check remains"),
        "{warnings:?}"
    );
    assert!(
        !warnings
            .iter()
            .any(|(_, warning)| warning.message.contains("1"))
    );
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
    manager::start(
        &host,
        &["echo".to_owned()],
        None,
        &work,
        crate::manager::Asked::default(),
        10,
    )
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
    manager::start(
        &host2,
        &["echo".to_owned()],
        None,
        &work,
        crate::manager::Asked::default(),
        10,
    )
    .await
    .unwrap();
    fake2.jobs.lock().unwrap().remove("1");
    fake2
        .stop_all_fails
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (ctx2, warnings) = context(&session2, &fake2, true);
    ending.stop(&ctx2).await;
    let warnings = warnings.lock().unwrap();
    assert!(
        warnings
            .iter()
            .any(|(_, warning)| warning.message.contains("[redacted] stop failed")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|(_, warning)| warning.message.contains("check remains")),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn a_call_that_became_a_job_is_recorded_at_once() {
    let temp = tempfile::tempdir().unwrap();
    let session = temp.path().join("session");
    let fake = Arc::new(FakeBackground::new(&session));
    let (ctx, warnings) = context(&session, &fake, false);
    fake.put_call("Run the tests", "make test");
    let record = session.join("plugins/jobs/1.json");
    let output = servo_agent_plugin_sdk::BashOutput::new(
        servo_agent_plugin_sdk::CallId::from("call_1"),
        None,
        None,
        false,
        false,
        120_000,
        String::new(),
        false,
        None,
        0,
        0,
        false,
    );

    let call = |output| Became.call(ToolAfterInput::new(output), &ctx);
    call(output.clone()).await.unwrap();
    assert!(!record.exists(), "it is no job");
    call(output.with_job(Some("1".to_owned()))).await.unwrap();
    assert!(record.exists());
    assert!(warnings.lock().unwrap().is_empty());
}
