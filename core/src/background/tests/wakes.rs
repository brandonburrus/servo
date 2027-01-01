//! What a wake tells, and what it leaves out.

use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::BackgroundKill;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;

use super::*;

type Events = UnboundedReceiver<BackgroundWakeEvent>;

/// Jobs that end when the test says so, under a listener.
struct Held {
    bg: Arc<Background>,
    ends: Vec<Option<oneshot::Sender<ExitStatus>>>,
    events: Events,
    _root: tempfile::TempDir,
}

impl Held {
    async fn start(ids: &[&str]) -> Self {
        let root = dir();
        let work = workdir(root.path());
        let mut ends = Vec::new();
        let mut plans = Vec::new();
        for _ in ids {
            let (tx, rx) = oneshot::channel();
            ends.push(Some(tx));
            plans.push(SpawnPlan::pending(rx));
        }
        let bg = background(Arc::new(FakeExecutor::pushing(plans)), root.path());
        let (listener, events) = watched();
        bg.set_wake_listener(Some(listener));
        for id in ids {
            bg.start(id, &argv(&["/bin/sleep", "1"]), &work)
                .await
                .unwrap();
        }
        Self {
            bg,
            ends,
            events,
            _root: root,
        }
    }

    async fn end(&mut self, index: usize, id: &str) {
        self.ends[index].take().unwrap().send(exit_of(0)).unwrap();
        self.bg
            .wait(id, Some(Duration::from_secs(2)))
            .await
            .unwrap();
    }

    async fn wake(&self, id: &str) {
        self.bg
            .wake(BackgroundWake::Job(id.to_owned()))
            .await
            .unwrap();
    }
}

fn told(events: &mut Events) -> Vec<Vec<String>> {
    let mut all = Vec::new();
    while let Ok(event) = events.try_recv() {
        all.push(event.jobs.into_iter().map(|(id, _)| id).collect());
    }
    all
}

/// Let every wake that can fire do so.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn one_job_under_two_wakes_of_the_same_words_is_told_once() {
    let mut held = Held::start(&["alpha"]).await;
    held.wake("alpha").await;
    held.wake("alpha").await;
    held.end(0, "alpha").await;
    settle().await;
    assert_eq!(told(&mut held.events), [["alpha"]]);
    assert!(!held.bg.has_pending_wake());
}

#[tokio::test]
async fn a_wake_leaves_out_what_an_earlier_one_told() {
    let mut held = Held::start(&["alpha", "beta"]).await;
    held.wake("alpha").await;
    held.bg.wake(BackgroundWake::All).await.unwrap();
    held.end(0, "alpha").await;
    settle().await;
    assert_eq!(told(&mut held.events), [["alpha"]]);
    held.end(1, "beta").await;
    settle().await;
    assert_eq!(told(&mut held.events), [["beta"]]);
}

#[tokio::test]
async fn two_wakes_for_the_first_to_end_start_one_turn() {
    let mut held = Held::start(&["alpha", "beta"]).await;
    held.bg.wake(BackgroundWake::Any).await.unwrap();
    held.bg.wake(BackgroundWake::Any).await.unwrap();
    held.end(0, "alpha").await;
    settle().await;
    assert_eq!(told(&mut held.events), [["alpha"]]);
    assert!(!held.bg.has_pending_wake());
}

#[tokio::test]
async fn an_end_that_a_wake_of_an_ended_job_reports_is_not_told_again() {
    let mut held = Held::start(&["alpha", "beta"]).await;
    held.bg.wake(BackgroundWake::All).await.unwrap();
    held.end(0, "alpha").await;
    // The caller prints how it ended, so no event is owed for it.
    let report = held
        .bg
        .wake_entries(BackgroundWake::Job("alpha".to_owned()))
        .await
        .unwrap();
    assert_eq!(report.len(), 1);
    assert!(!report[0].is_running());
    held.end(1, "beta").await;
    settle().await;
    assert_eq!(told(&mut held.events), [["beta"]]);
}

#[tokio::test]
async fn a_wake_with_nothing_left_to_tell_starts_no_turn() {
    let mut held = Held::start(&["alpha"]).await;
    held.bg.wake(BackgroundWake::All).await.unwrap();
    held.end(0, "alpha").await;
    settle().await;
    assert_eq!(told(&mut held.events), [["alpha"]]);
    held.wake("alpha").await;
    settle().await;
    assert!(told(&mut held.events).is_empty());
}

/// Who a call belongs to, which only a hosted session knows.
struct ByModel;

impl Passes for ByModel {
    fn issue(&self, _origin: Option<&CallId>) -> JobPass {
        JobPass::default()
    }

    fn by_model(&self, call: &CallId) -> bool {
        call.as_str() == "model"
    }
}

/// Real processes, so that a kill ends them.
struct Live {
    bg: Arc<Background>,
    events: Events,
    _root: tempfile::TempDir,
}

impl Live {
    async fn start(jobs: &[(&str, &str)]) -> Self {
        let root = dir();
        let work = workdir(root.path());
        let executor = Arc::new(crate::exec::LocalExecutor::new());
        let bg = Background::new(executor, env(), Duration::from_millis(200), root.path());
        bg.set_passes(Arc::new(ByModel));
        let (listener, events) = watched();
        bg.set_wake_listener(Some(listener));
        for (id, script) in jobs {
            bg.start(id, &argv(&["/bin/sh", "-c", script]), &work)
                .await
                .unwrap();
        }
        Self {
            bg,
            events,
            _root: root,
        }
    }

    async fn kill_as(&self, id: &str, call: &str) {
        let kill = BackgroundKill::new(id).with_origin(Some(CallId::new(call)));
        self.bg.kill_for(&kill).await.unwrap();
    }

    async fn quiet(&self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.bg.has_pending_wake() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("every wake is over");
    }
}

const RUNS_ON: &str = "exec sleep 30";
const ENDS_SOON: &str = "sleep 0.3";

#[tokio::test]
async fn a_job_the_model_kills_wakes_nobody() {
    let mut live = Live::start(&[("alpha", RUNS_ON)]).await;
    live.bg.wake(BackgroundWake::All).await.unwrap();
    live.kill_as("alpha", "model").await;
    live.quiet().await;
    assert!(told(&mut live.events).is_empty());
}

#[tokio::test]
async fn the_other_jobs_of_a_wake_stay_in_it_after_the_model_kills_one() {
    let mut live = Live::start(&[("alpha", RUNS_ON), ("beta", ENDS_SOON)]).await;
    live.bg.wake(BackgroundWake::All).await.unwrap();
    live.kill_as("alpha", "model").await;
    live.quiet().await;
    assert_eq!(told(&mut live.events), [["beta"]]);
}

#[tokio::test]
async fn a_wake_for_the_first_to_end_passes_over_the_job_the_model_killed() {
    let mut live = Live::start(&[("alpha", RUNS_ON), ("beta", ENDS_SOON)]).await;
    live.bg.wake(BackgroundWake::Any).await.unwrap();
    live.kill_as("alpha", "model").await;
    live.quiet().await;
    assert_eq!(told(&mut live.events), [["beta"]]);
}

#[tokio::test]
async fn a_job_the_owner_or_nobody_kills_still_wakes() {
    for call in [Some("owner"), None] {
        let mut live = Live::start(&[("alpha", RUNS_ON)]).await;
        live.bg.wake(BackgroundWake::All).await.unwrap();
        match call {
            Some(call) => live.kill_as("alpha", call).await,
            None => {
                live.bg.kill("alpha").await.unwrap();
            }
        }
        live.quiet().await;
        assert_eq!(told(&mut live.events), [["alpha"]], "killed by {call:?}");
    }
}

#[tokio::test]
async fn a_kill_that_fails_leaves_the_job_in_its_wake() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, rx) = oneshot::channel();
    let deaf = SpawnPlan::pending(rx).with_signal(Arc::new(FakeSignal::default()));
    let bg = background(Arc::new(FakeExecutor::pushing([deaf])), root.path());
    bg.set_passes(Arc::new(ByModel));
    let (listener, mut events) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("alpha", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.wake(BackgroundWake::All).await.unwrap();

    let kill = BackgroundKill::new("alpha").with_origin(Some(CallId::new("model")));
    bg.kill_for(&kill).await.unwrap_err();
    tx.send(exit_of(0)).unwrap();
    bg.wait("alpha", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    settle().await;
    assert_eq!(told(&mut events), [["alpha"]]);
}

#[tokio::test]
async fn killing_an_unknown_job_is_refused() {
    let live = Live::start(&[]).await;
    let kill = BackgroundKill::new("9").with_origin(Some(CallId::new("model")));
    let error = live.bg.kill_for(&kill).await.unwrap_err();
    assert!(
        error.to_string().contains("unknown background job 9"),
        "{error}"
    );
}
