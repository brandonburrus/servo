use async_trait::async_trait;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::{ExecutorInfo, Stdin};
use tokio::io::ReadBuf;

use super::*;

mod wakes;

struct BytesReader {
    bytes: Vec<u8>,
    pos: usize,
}

impl BytesReader {
    fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, pos: 0 }
    }
}

impl AsyncRead for BytesReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let remaining = &self.bytes[self.pos..];
        let count = remaining.len().min(buf.remaining());
        buf.put_slice(&remaining[..count]);
        self.pos += count;
        Poll::Ready(Ok(()))
    }
}

struct GatedBytesReader {
    inner: BytesReader,
    gate: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl AsyncRead for GatedBytesReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(gate) = self.gate.as_mut() {
            match Pin::new(gate).poll(cx) {
                Poll::Ready(_) => self.gate = None,
                Poll::Pending => return Poll::Pending,
            }
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

enum WaitPlan {
    Exits(ExitStatus),
    Pending(tokio::sync::oneshot::Receiver<ExitStatus>),
}

struct SpawnPlan {
    output: Vec<u8>,
    wait: WaitPlan,
    fail_guard: bool,
    signal: Option<Arc<FakeSignal>>,
    output_gate: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl SpawnPlan {
    fn exit(code: i32) -> Self {
        Self {
            output: Vec::new(),
            wait: WaitPlan::Exits(ExitStatus::new(Some(code), None)),
            fail_guard: false,
            signal: None,
            output_gate: None,
        }
    }

    fn output(mut self, output: impl Into<Vec<u8>>) -> Self {
        self.output = output.into();
        self
    }

    fn pending(rx: tokio::sync::oneshot::Receiver<ExitStatus>) -> Self {
        Self {
            output: Vec::new(),
            wait: WaitPlan::Pending(rx),
            fail_guard: false,
            signal: None,
            output_gate: None,
        }
    }

    fn fail_guard(mut self) -> Self {
        self.fail_guard = true;
        self
    }

    fn with_signal(mut self, signal: Arc<FakeSignal>) -> Self {
        self.signal = Some(signal);
        self
    }

    fn with_output_gate(mut self, gate: tokio::sync::oneshot::Receiver<()>) -> Self {
        self.output_gate = Some(gate);
        self
    }
}

#[derive(Default)]
struct FakeSignal {
    signals: Mutex<Vec<Signal>>,
}

impl ProcessSignal for FakeSignal {
    fn signal_group(&self, sig: Signal) -> Result<()> {
        self.signals.lock().unwrap().push(sig);
        Ok(())
    }
}

struct FakeChild {
    output: Option<Vec<u8>>,
    wait: WaitPlan,
    fail_guard: bool,
    signal: Option<Arc<FakeSignal>>,
    output_gate: Option<tokio::sync::oneshot::Receiver<()>>,
}

#[async_trait]
impl ExecChild for FakeChild {
    fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        None
    }

    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
        Box::new(GatedBytesReader {
            inner: BytesReader::new(self.output.take().unwrap_or_default()),
            gate: self.output_gate.take(),
        })
    }

    fn signal_group(&self, _signal: Signal) -> Result<()> {
        Ok(())
    }

    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        self.signal
            .as_ref()
            .map(|signal| Arc::clone(signal) as Arc<dyn ProcessSignal>)
    }

    fn guard(&self, path: &Path) -> Result<()> {
        if self.fail_guard {
            return Err(Error::Process("could not write the guard".to_owned()));
        }
        std::fs::write(path, "fake guard")
            .map_err(|error| Error::Process(format!("could not write guard: {error}")))
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        match &mut self.wait {
            WaitPlan::Exits(status) => Ok(*status),
            WaitPlan::Pending(rx) => rx
                .await
                .map_err(|_| Error::Process("the fake child was dropped".to_owned())),
        }
    }
}

type PrepareWait = Option<(
    tokio::sync::oneshot::Receiver<()>,
    Option<tokio::sync::oneshot::Sender<()>>,
)>;

#[derive(Default)]
struct FakeExecutor {
    spawns: Mutex<Vec<SpawnSpec>>,
    plans: Mutex<VecDeque<SpawnPlan>>,
    reaps: Mutex<VecDeque<Result<Reaped>>>,
    reaped: Mutex<Vec<PathBuf>>,
    prepare_wait: Mutex<PrepareWait>,
    reap_probe: Mutex<Option<(Duration, Arc<ReapProbe>)>>,
    sticky_unverified: Mutex<Option<String>>,
    listener: Mutex<Option<servo_agent_plugin_sdk::Listener>>,
    /// How many looks at the ports fail before one works.
    failing_looks: AtomicUsize,
    looks: AtomicUsize,
}

#[derive(Default)]
struct ReapProbe {
    active: AtomicUsize,
    max_active: AtomicUsize,
    calls: AtomicUsize,
}

impl FakeExecutor {
    fn pushing(plans: impl IntoIterator<Item = SpawnPlan>) -> Self {
        Self {
            plans: Mutex::new(plans.into_iter().collect()),
            ..Self::default()
        }
    }

    fn reaping(reaps: impl IntoIterator<Item = Result<Reaped>>) -> Self {
        Self {
            reaps: Mutex::new(reaps.into_iter().collect()),
            ..Self::default()
        }
    }

    fn spawns(&self) -> Vec<SpawnSpec> {
        self.spawns.lock().unwrap().clone()
    }

    fn with_prepare_gate(
        self,
        rx: tokio::sync::oneshot::Receiver<()>,
        started: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> Self {
        *self.prepare_wait.lock().unwrap() = Some((rx, started));
        self
    }

    fn with_reap_probe(self, delay: Duration, probe: Arc<ReapProbe>) -> Self {
        *self.reap_probe.lock().unwrap() = Some((delay, probe));
        self
    }

    fn with_sticky_unverified(self, reason: impl Into<String>) -> Self {
        *self.sticky_unverified.lock().unwrap() = Some(reason.into());
        self
    }

    fn failing_looks(self, looks: usize) -> Self {
        self.failing_looks.store(looks, Ordering::SeqCst);
        self
    }

    fn with_listener(self, listener: servo_agent_plugin_sdk::Listener) -> Self {
        *self.listener.lock().unwrap() = Some(listener);
        self
    }
}

impl Executor for FakeExecutor {
    fn id(&self) -> &str {
        "fake"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "fake")
    }

    fn posture(&self) -> servo_agent_plugin_sdk::SandboxPosture {
        servo_agent_plugin_sdk::SandboxPosture::new(
            "fake".to_owned(),
            true,
            true,
            "fake".to_owned(),
            None,
            Vec::new(),
            Vec::new(),
            servo_agent_plugin_sdk::NetworkPolicy::default(),
            None,
            true,
            0,
        )
    }

    fn listening(&self, ports: &[u16]) -> Result<Vec<servo_agent_plugin_sdk::Listener>> {
        if self.looks.fetch_add(1, Ordering::SeqCst) < self.failing_looks.load(Ordering::SeqCst) {
            return Err(Error::Process("lsof took too long".to_owned()));
        }
        Ok(self
            .listener
            .lock()
            .unwrap()
            .iter()
            .filter(|listener| ports.contains(&listener.port))
            .cloned()
            .collect())
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        self.spawns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(spec);
        let plan = self
            .plans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or_else(|| SpawnPlan::exit(0));
        Ok(Box::new(FakeChild {
            output: Some(plan.output),
            wait: plan.wait,
            fail_guard: plan.fail_guard,
            signal: plan.signal,
            output_gate: plan.output_gate,
        }))
    }

    fn prepare(&self) -> Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        let wait = self
            .prepare_wait
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        Box::pin(async move {
            if let Some((rx, started)) = wait {
                if let Some(started) = started {
                    let _ = started.send(());
                }
                let _ = rx.await;
            }
        })
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        if let Some(reason) = self
            .sticky_unverified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Ok(Reaped::Unverified { pid: 12, reason });
        }
        let probe = self
            .reap_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some((delay, probe)) = probe {
            probe.calls.fetch_add(1, Ordering::SeqCst);
            let active = probe.active.fetch_add(1, Ordering::SeqCst) + 1;
            probe.max_active.fetch_max(active, Ordering::SeqCst);
            std::thread::sleep(delay);
            probe.active.fetch_sub(1, Ordering::SeqCst);
        }
        self.reaped.lock().unwrap().push(guard.to_path_buf());
        self.reaps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or(Ok(Reaped::Gone))
    }
}

struct TrackedExecutor {
    inner: FakeExecutor,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for TrackedExecutor {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

impl Executor for TrackedExecutor {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn info(&self) -> ExecutorInfo {
        self.inner.info()
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        self.inner.spawn(spec)
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }

    fn prepare(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.inner.prepare()
    }
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a temporary directory")
}

fn env() -> Vec<(String, String)> {
    vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())]
}

fn background(executor: Arc<dyn Executor>, root: &Path) -> Arc<Background> {
    Background::new(executor, env(), Duration::from_millis(50), root)
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

const EXIT_ZERO: ExitStatus = ExitStatus::new(Some(0), None);

#[tokio::test]
async fn start_passes_exact_argv_cwd_and_environment_without_a_shell() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::exit(0).output("done\n")]));
    let bg = background(executor.clone(), root.path());

    let status = bg
        .start(
            "job-1",
            &argv(&["/bin/echo", "a; touch injected", "$(echo hi)", ""]),
            &work,
        )
        .await
        .expect("starts");
    assert!(status.state.is_running());
    assert_eq!(status.log, root.path().join("jobs/job-1.log"));

    let final_status = bg
        .wait("job-1", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    assert_eq!(final_status.state, BackgroundState::Exited(EXIT_ZERO));
    assert!(!final_status.truncated);
    assert!(final_status.ended_at_ms.is_some());

    let spawns = executor.spawns();
    assert_eq!(spawns.len(), 1);
    let spec = &spawns[0];
    assert_eq!(spec.program, "/bin/echo");
    assert_eq!(spec.args, ["a; touch injected", "$(echo hi)", ""]);
    assert_eq!(spec.cwd, work);
    assert_eq!(spec.env, env());
    assert_eq!(spec.stdin, Stdin::Null);
    assert_eq!(spec.grant, None);
    assert_eq!(spec.command_id, None);

    assert_eq!(
        std::fs::read_to_string(&final_status.log).unwrap(),
        "done\n"
    );
    assert!(!root.path().join("jobs/run/job-1.guard").exists());
    assert!(!work.join("injected").exists());
}

#[tokio::test]
async fn start_refuses_bad_ids_existing_records_and_bad_directories() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let executor = Arc::new(FakeExecutor::pushing([]));
    let bg = background(executor.clone(), root.path());

    for bad in ["", "../escape", "a/b", "a b", &"x".repeat(MAX_ID_LEN + 1)] {
        let error = bg
            .start(bad, &argv(&["/bin/true"]), &work)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Invalid(_)), "{bad:?}: {error}");
    }
    let error = bg.start("empty", &[], &work).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    let error = bg
        .start("empty", &["".to_owned()], &work)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    let error = bg
        .start("missing", &argv(&["/bin/true"]), &root.path().join("nope"))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    assert!(executor.spawns().is_empty());

    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("held.guard"), "guard").unwrap();
    let error = bg
        .start("held", &argv(&["/bin/true"]), &work)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    std::fs::write(root.path().join("jobs/used.log"), "log").unwrap();
    let error = bg
        .start("used", &argv(&["/bin/true"]), &work)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    assert!(executor.spawns().is_empty());

    let reserved = bg
        .start("taken", &argv(&["/bin/true"]), &work)
        .await
        .unwrap();
    assert!(reserved.state.is_running());
    let error = bg
        .start("taken", &argv(&["/bin/true"]), &work)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    assert_eq!(executor.spawns().len(), 1);
}

#[tokio::test]
async fn a_failed_spawn_or_guard_leaves_no_record_or_job() {
    struct FailingSpawn;
    impl Executor for FailingSpawn {
        fn id(&self) -> &str {
            "failing"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(false, "failing")
        }
        fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
            Err(Error::Process("spawn failed".to_owned()))
        }
    }
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let bg = background(Arc::new(FailingSpawn), root.path());
    let error = bg
        .start("failed", &argv(&["/bin/true"]), &work)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Process(_)));
    assert!(bg.status("failed").await.is_none());
    assert!(!bg.guard_dir().join("failed.guard").exists());
    assert!(!root.path().join("jobs/failed.log").exists());

    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::exit(0).fail_guard()]));
    let bg = background(executor, root.path());
    let error = bg
        .start("unguarded", &argv(&["/bin/true"]), &work)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Process(_)));
    assert!(bg.status("unguarded").await.is_none());
    assert!(!bg.guard_dir().join("unguarded.guard").exists());
    assert!(!root.path().join("jobs/unguarded.log").exists());
}

#[tokio::test]
async fn a_running_job_keeps_its_guard_and_becomes_terminal_when_it_exits() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::pending(rx)]));
    let bg = background(executor, root.path());

    let started = bg
        .start("live", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    assert!(bg.guard_dir().join("live.guard").exists());
    assert_eq!(bg.active_ids(), ["live"]);
    assert!(bg.unverified().is_empty());
    assert_eq!(
        bg.wait("live", Some(Duration::ZERO)).await.unwrap().state,
        BackgroundState::Running
    );
    let still = bg
        .wait("live", Some(Duration::from_millis(5)))
        .await
        .unwrap();
    assert_eq!(still.state, BackgroundState::Running);
    assert_eq!(still.started_at_ms, started.started_at_ms);
    assert!(still.ended_at_ms.is_none());

    tx.send(ExitStatus::new(Some(7), None)).unwrap();
    let finished = bg.wait("live", Some(Duration::from_secs(2))).await.unwrap();
    assert_eq!(
        finished.state,
        BackgroundState::Exited(ExitStatus::new(Some(7), None))
    );
    assert!(finished.ended_at_ms.is_some());
    assert!(bg.active_ids().is_empty());
    assert!(!bg.guard_dir().join("live.guard").exists());
}

#[tokio::test]
async fn a_wait_failure_keeps_the_guard_and_marks_the_job_unverified() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::pending(rx)]));
    let bg = background(executor, root.path());
    bg.start("lost", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    drop(tx);

    let error = bg
        .wait("lost", Some(Duration::from_secs(2)))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Process(_)), "{error:?}");
    let status = bg.status("lost").await.unwrap();
    assert!(
        status
            .unverified
            .as_deref()
            .unwrap()
            .contains("could not be waited for")
    );
    assert!(bg.guard_dir().join("lost.guard").exists());
    assert_eq!(bg.unverified().len(), 1);
    assert!(bg.active_ids().is_empty());

    let settled = bg.retry_reap("lost").await.unwrap();
    assert!(!settled.state.is_running());
    assert!(settled.unverified.is_none());
    assert!(!bg.guard_dir().join("lost.guard").exists());
}

#[tokio::test]
async fn logs_are_capped_and_mark_truncation() {
    for (cap, output, expected, truncated) in [
        (4, "abcdefgh".to_owned(), "", true),
        (8, "abcdefgh".to_owned(), "abcdefgh", false),
        (4, "abc\ndef\n".to_owned(), "abc\n", true),
        (7, "abc\ndef".to_owned(), "abc\ndef", false),
        (6, "abc\ndef".to_owned(), "abc\n", true),
        (4, "abc\n".to_owned(), "abc\n", false),
        (0, "abc".to_owned(), "", true),
        (10, String::new(), "", false),
    ] {
        let root = dir();
        let work = root.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::exit(0).output(output)]));
        let bg = background(executor, root.path());
        bg.set_log_cap(cap);

        bg.start("capped", &argv(&["/bin/true"]), &work)
            .await
            .unwrap();
        let status = bg
            .wait("capped", Some(Duration::from_secs(2)))
            .await
            .unwrap();
        assert_eq!(status.truncated, truncated, "cap {cap}");
        assert_eq!(
            std::fs::read_to_string(&status.log).unwrap(),
            expected,
            "cap {cap}"
        );
    }
}

#[tokio::test]
async fn wait_refuses_unknown_and_unverified_jobs() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let bg = background(Arc::new(FakeExecutor::pushing([])), root.path());
    let error = bg.wait("missing", None).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));

    let (tx, rx) = tokio::sync::oneshot::channel();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::pending(rx)]));
    let bg = background(executor, root.path());
    bg.start("waited", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let _ = tx.send(EXIT_ZERO);
    });
    let status = bg.wait("waited", None).await.unwrap();
    assert_eq!(status.state, BackgroundState::Exited(EXIT_ZERO));
}

#[tokio::test]
async fn reconcile_settles_stale_guards_and_keeps_unverified_records() {
    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([Ok(Reaped::Stopped { pid: 41 })]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("stopped.guard"), "guard").unwrap();
    std::fs::write(bg.guard_dir().join("ignored.txt"), "not a guard").unwrap();
    let report = bg.reconcile();
    assert_eq!(report.reaped, [Reaped::Stopped { pid: 41 }]);
    assert!(report.unverified.is_empty());
    assert!(report.failed.is_empty());
    assert_eq!(
        bg.status("stopped").await.unwrap().state,
        BackgroundState::Killed(ExitStatus::new(None, Some(9)))
    );
    assert!(!bg.guard_dir().join("stopped.guard").exists());
    assert!(bg.guard_dir().join("ignored.txt").exists());
    assert_eq!(executor.reaped.lock().unwrap().len(), 1);

    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([Ok(Reaped::Gone)]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("gone.guard"), "guard").unwrap();
    let report = bg.reconcile();
    assert_eq!(report.reaped, [Reaped::Gone]);
    assert_eq!(
        bg.status("gone").await.unwrap().state,
        BackgroundState::Killed(ExitStatus::new(None, Some(9)))
    );
    assert!(!bg.guard_dir().join("gone.guard").exists());

    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([Ok(Reaped::Unverified {
        pid: 43,
        reason: "could not read the process table".to_owned(),
    })]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("unverified.guard"), "guard").unwrap();
    let report = bg.reconcile();
    assert_eq!(
        report.reaped,
        [Reaped::Unverified {
            pid: 43,
            reason: "could not read the process table".to_owned(),
        }]
    );
    assert_eq!(
        report.unverified,
        [BackgroundUnverified::new(
            "unverified",
            "could not read the process table"
        )]
    );
    let unverified = bg.status("unverified").await.unwrap();
    assert!(unverified.state.is_running());
    assert_eq!(
        unverified.unverified.as_deref(),
        Some("could not read the process table")
    );
    assert!(bg.guard_dir().join("unverified.guard").exists());
    assert!(bg.active_ids().is_empty());
    let error = bg.wait("unverified", None).await.unwrap_err();
    assert!(error.to_string().contains("unverified"), "{error}");

    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([Err(Error::Process(
        "the record could not be parsed".to_owned(),
    ))]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("failed.guard"), "guard").unwrap();
    let report = bg.reconcile();
    assert!(report.reaped.is_empty());
    assert_eq!(
        report.unverified,
        [BackgroundUnverified::new(
            "failed",
            "Process: the record could not be parsed"
        )]
    );
    assert!(
        report
            .failed
            .iter()
            .any(|line| line.contains("failed.guard"))
    );
    let failed = bg.status("failed").await.unwrap();
    assert_eq!(
        failed.unverified.as_deref(),
        Some("Process: the record could not be parsed")
    );
    assert!(bg.guard_dir().join("failed.guard").exists());
    assert_eq!(
        bg.unverified()
            .into_iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>(),
        ["failed"]
    );

    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("bad name.guard"), "still settled").unwrap();
    let report = bg.reconcile();
    assert!(report.reaped.is_empty());
    assert!(bg.status("bad name").await.is_none());
    assert!(!bg.guard_dir().join("bad name.guard").exists());
}

#[tokio::test]
async fn reconcile_skips_live_jobs_and_missing_directories() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (_tx, rx) = tokio::sync::oneshot::channel();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::pending(rx)]));
    let bg = background(executor.clone(), root.path());
    assert!(bg.reconcile().reaped.is_empty());

    bg.start("live", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    let report = bg.reconcile();
    assert!(report.reaped.is_empty());
    assert!(executor.reaped.lock().unwrap().is_empty());
    assert!(bg.guard_dir().join("live.guard").exists());
}

#[tokio::test]
async fn retry_reap_clears_an_unverified_job_only_after_the_executor_agrees() {
    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([
        Ok(Reaped::Unverified {
            pid: 51,
            reason: "gone leader".to_owned(),
        }),
        Err(Error::Process("still could not read it".to_owned())),
        Ok(Reaped::Stopped { pid: 51 }),
    ]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("stuck.guard"), "guard").unwrap();
    bg.reconcile();
    assert!(bg.status("stuck").await.unwrap().unverified.is_some());

    let error = bg.retry_reap("stuck").await.unwrap_err();
    assert!(
        error.to_string().contains("still could not read it"),
        "{error}"
    );
    assert!(bg.guard_dir().join("stuck.guard").exists());
    assert!(bg.status("stuck").await.unwrap().unverified.is_some());

    let status = bg.retry_reap("stuck").await.unwrap();
    assert_eq!(
        status.state,
        BackgroundState::Killed(ExitStatus::new(None, Some(9)))
    );
    assert!(status.unverified.is_none());
    assert!(!bg.guard_dir().join("stuck.guard").exists());

    let before = executor.reaped.lock().unwrap().len();
    let again = bg.retry_reap("stuck").await.unwrap();
    assert_eq!(again, status);
    assert_eq!(executor.reaped.lock().unwrap().len(), before);
    let error = bg.retry_reap("missing").await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
}

#[tokio::test]
async fn stop_all_retries_unverified_guards_and_reports_failures() {
    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([
        Ok(Reaped::Unverified {
            pid: 61,
            reason: "first try".to_owned(),
        }),
        Err(Error::Process("reap failed".to_owned())),
    ]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).unwrap();
    std::fs::write(bg.guard_dir().join("stuck.guard"), "guard").unwrap();
    bg.reconcile();

    let error = bg.stop_all().await.unwrap_err();
    assert!(error.to_string().contains("stuck"), "{error}");
    assert!(bg.guard_dir().join("stuck.guard").exists());
}

#[tokio::test]
async fn stop_all_with_nothing_to_stop_is_ok() {
    let root = dir();
    let bg = background(Arc::new(FakeExecutor::pushing([])), root.path());
    bg.stop_all().await.unwrap();
}

#[tokio::test]
async fn reloading_configuration_keeps_live_jobs_and_applies_to_new_ones() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (_tx, rx) = tokio::sync::oneshot::channel();
    let old = Arc::new(FakeExecutor::pushing([SpawnPlan::pending(rx)]));
    let bg = Background::new(
        old,
        vec![("OLD".to_owned(), "1".to_owned())],
        Duration::from_secs(10),
        root.path(),
    );
    bg.start("before", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();

    let new = Arc::new(FakeExecutor::pushing([
        SpawnPlan::exit(0).output("next"),
        SpawnPlan::exit(0).output("later"),
    ]));
    bg.reconfigure(
        new.clone(),
        vec![
            ("OLD".to_owned(), "2".to_owned()),
            ("WITHHELD".to_owned(), "secret".to_owned()),
        ],
        Duration::from_millis(5),
    );
    bg.withhold(&["WITHHELD".to_owned()]);
    bg.set_log_cap(5);
    assert!(bg.status("before").await.unwrap().state.is_running());
    assert_eq!(bg.active_ids(), ["before"]);

    bg.start("after", &argv(&["/bin/true"]), &work)
        .await
        .unwrap();
    assert_eq!(bg.active_ids(), ["after", "before"]);
    bg.wait("after", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    let spec = new.spawns().remove(0);
    assert_eq!(spec.env, [("OLD".to_owned(), "2".to_owned())]);
    assert!(bg.status("before").await.unwrap().state.is_running());
    assert_eq!(bg.active_ids(), ["before"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_real_job_is_killed_after_ignoring_term() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let executor = Arc::new(crate::exec::LocalExecutor::new());
    let bg = Background::new(executor, env(), Duration::from_millis(50), root.path());
    let status = bg
        .start(
            "stubborn",
            &argv(&[
                "/bin/sh",
                "-c",
                "trap '' TERM; echo started; while :; do sleep 1; done",
            ]),
            &work,
        )
        .await
        .unwrap();
    assert!(status.state.is_running());

    let killed = bg.kill("stubborn").await.unwrap();
    assert!(
        matches!(killed.state, BackgroundState::Killed(_)),
        "{killed:?}"
    );
    assert!(killed.ended_at_ms.is_some());
    assert!(!bg.guard_dir().join("stubborn.guard").exists());
    assert!(bg.active_ids().is_empty());

    let again = bg.kill("stubborn").await.unwrap();
    assert_eq!(again, killed);
    let error = bg.kill("missing").await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
}

fn watched() -> (
    BackgroundWakeListener,
    tokio::sync::mpsc::UnboundedReceiver<BackgroundWakeEvent>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let listener: BackgroundWakeListener = Arc::new(move |event| {
        let _ = tx.send(event);
    });
    (listener, rx)
}

fn workdir(root: &Path) -> PathBuf {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    work
}

fn exit_of(code: i32) -> ExitStatus {
    ExitStatus::new(Some(code), None)
}

#[tokio::test]
async fn wake_needs_a_listener_and_a_selection_with_nothing_running_is_a_no_op() {
    let root = dir();
    let work = workdir(root.path());
    let bg = background(Arc::new(FakeExecutor::pushing([])), root.path());

    let error = bg.wake(BackgroundWake::All).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error}");
    assert!(error.to_string().contains("no session is listening"));

    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.wake(BackgroundWake::All).await.unwrap();
    bg.wake(BackgroundWake::Any).await.unwrap();
    assert!(rx.try_recv().is_err());

    let (_tx, pending) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([SpawnPlan::pending(pending)])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("done", &argv(&["/bin/true"]), &work)
        .await
        .unwrap();
    bg.wait("done", Some(Duration::from_secs(2))).await.unwrap();
    bg.wake(BackgroundWake::All).await.unwrap();
    bg.wake(BackgroundWake::Any).await.unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn wake_all_delivers_every_selected_job_when_the_last_one_settles() {
    let root = dir();
    let work = workdir(root.path());
    let (first_tx, first) = tokio::sync::oneshot::channel();
    let (second_tx, second) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([
            SpawnPlan::pending(first),
            SpawnPlan::pending(second),
        ])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("alpha", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.start("beta", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();

    bg.wake(BackgroundWake::All).await.unwrap();
    assert!(rx.try_recv().is_err());
    first_tx.send(exit_of(1)).unwrap();
    bg.wait("alpha", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err(), "all waits for the second job too");

    second_tx.send(exit_of(2)).unwrap();
    bg.wait("beta", Some(Duration::from_secs(2))).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("the wake arrives")
        .expect("the listener stays open");
    assert_eq!(
        event
            .jobs
            .iter()
            .map(|(id, status)| (id.as_str(), status.state.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("alpha", BackgroundState::Exited(exit_of(1))),
            ("beta", BackgroundState::Exited(exit_of(2))),
        ]
    );
}

#[tokio::test]
async fn wake_any_delivers_the_first_job_to_settle() {
    let root = dir();
    let work = workdir(root.path());
    let (first_tx, first) = tokio::sync::oneshot::channel();
    let (second_tx, second) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([
            SpawnPlan::pending(first),
            SpawnPlan::pending(second),
        ])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("alpha", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.start("beta", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();

    bg.wake(BackgroundWake::Any).await.unwrap();
    assert!(rx.try_recv().is_err());
    second_tx.send(exit_of(9)).unwrap();
    bg.wait("beta", Some(Duration::from_secs(2))).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("the wake arrives")
        .expect("the listener stays open");
    assert_eq!(
        event
            .jobs
            .iter()
            .map(|(id, status)| (id.as_str(), status.state.clone()))
            .collect::<Vec<_>>(),
        vec![("beta", BackgroundState::Exited(exit_of(9)))]
    );

    first_tx.send(exit_of(0)).unwrap();
    bg.wait("alpha", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err(), "any fires once, not for the rest");
}

#[tokio::test]
async fn wake_job_waits_for_only_that_job_and_arms_nothing_for_an_ended_one() {
    let root = dir();
    let work = workdir(root.path());
    let (first_tx, first) = tokio::sync::oneshot::channel();
    let (second_tx, second) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([
            SpawnPlan::pending(first),
            SpawnPlan::pending(second),
        ])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("alpha", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.start("beta", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();

    bg.wake(BackgroundWake::Job("beta".to_owned()))
        .await
        .unwrap();
    first_tx.send(exit_of(3)).unwrap();
    bg.wait("alpha", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert!(
        rx.try_recv().is_err(),
        "another job settling does not wake this one"
    );

    second_tx.send(exit_of(4)).unwrap();
    bg.wait("beta", Some(Duration::from_secs(2))).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("the wake arrives")
        .expect("the listener stays open");
    assert_eq!(
        event
            .jobs
            .iter()
            .map(|(id, status)| (id.as_str(), status.state.clone()))
            .collect::<Vec<_>>(),
        vec![("beta", BackgroundState::Exited(exit_of(4)))]
    );

    bg.wake(BackgroundWake::Job("alpha".to_owned()))
        .await
        .unwrap();
    assert!(
        rx.try_recv().is_err(),
        "a job that has ended is reported to the caller, not delivered"
    );
}

#[tokio::test]
async fn wake_job_refuses_unknown_and_unverified_jobs_and_all_skips_unverified() {
    let root = dir();
    let work = workdir(root.path());
    let (_tx, pending) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([SpawnPlan::pending(pending)])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));

    let error = bg
        .wake(BackgroundWake::Job("missing".to_owned()))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error}");

    bg.start("stuck", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    {
        let job = bg
            .jobs
            .lock()
            .unwrap()
            .get("stuck")
            .expect("the started job")
            .clone();
        let mut status = job.status();
        status.unverified = Some("could not read the guard".to_owned());
        job.status.send_replace(status);
    }
    let error = bg
        .wake(BackgroundWake::Job("stuck".to_owned()))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Process(_)), "{error}");
    assert!(error.to_string().contains("unverified"), "{error}");

    bg.wake(BackgroundWake::All).await.unwrap();
    bg.wake(BackgroundWake::Any).await.unwrap();
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn clearing_the_listener_cancels_pending_wakes() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([SpawnPlan::pending(pending)])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("work", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.wake(BackgroundWake::All).await.unwrap();

    bg.set_wake_listener(None);
    tx.send(exit_of(0)).unwrap();
    bg.wait("work", Some(Duration::from_secs(2))).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        rx.try_recv().is_err(),
        "a cleared listener hears nothing when the job settles"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn stop_all_stops_every_live_real_job() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let executor = Arc::new(crate::exec::LocalExecutor::new());
    let bg = Background::new(executor, env(), Duration::from_millis(50), root.path());
    for id in ["one", "two"] {
        bg.start(
            id,
            &argv(&["/bin/sh", "-c", "trap '' TERM; while :; do sleep 1; done"]),
            &work,
        )
        .await
        .unwrap();
    }
    bg.stop_all().await.unwrap();
    assert!(bg.active_ids().is_empty());
    assert!(bg.unverified().is_empty());
    assert!(!bg.guard_dir().join("one.guard").exists());
    assert!(!bg.guard_dir().join("two.guard").exists());
}
#[tokio::test]
async fn wait_without_a_timeout_refuses_a_status_that_became_unverified() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([SpawnPlan::pending(pending)])),
        root.path(),
    );
    bg.start("lost", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    drop(tx);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let error = bg.wait("lost", None).await.unwrap_err();
    assert!(matches!(error, Error::Process(_)), "{error}");
    assert!(error.to_string().contains("unverified"), "{error}");
}

#[tokio::test]
async fn kill_retries_an_unverified_terminal_status_instead_of_reporting_it() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let signal = Arc::new(FakeSignal::default());
    let executor = Arc::new(FakeExecutor {
        plans: Mutex::new(VecDeque::from([
            SpawnPlan::pending(pending).with_signal(Arc::clone(&signal))
        ])),
        reaps: Mutex::new(VecDeque::from([Ok(Reaped::Stopped { pid: 4242 })])),
        ..FakeExecutor::default()
    });
    let bg = background(executor, root.path());
    bg.start("stuck", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    let killer = {
        let bg = Arc::clone(&bg);
        tokio::spawn(async move { bg.kill("stuck").await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(tx);
    let status = killer.await.unwrap().unwrap();
    assert_eq!(status.unverified, None);
    assert_eq!(status.state, BackgroundState::Killed(reaped_kill_status()));
    assert!(!bg.guard_dir().join("stuck.guard").exists());
}

#[tokio::test]
async fn reconcile_retries_known_unverified_jobs_until_the_guard_settles() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let executor = Arc::new(FakeExecutor {
        plans: Mutex::new(VecDeque::from([SpawnPlan::pending(pending)])),
        reaps: Mutex::new(VecDeque::from([
            Ok(Reaped::Unverified {
                pid: 77,
                reason: "the group is still alive".to_owned(),
            }),
            Ok(Reaped::Gone),
        ])),
        ..FakeExecutor::default()
    });
    let bg = background(executor, root.path());
    bg.start("stuck", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    drop(tx);
    tokio::time::sleep(Duration::from_millis(20)).await;

    let first = bg.reconcile();
    assert_eq!(first.unverified.len(), 1);
    let status = bg.status("stuck").await.unwrap();
    assert_eq!(
        status.unverified.as_deref(),
        Some("the group is still alive")
    );
    assert!(bg.guard_dir().join("stuck.guard").exists());

    // Why Servo ended it, which the retry that settles it keeps.
    let job = bg.lookup("stuck").unwrap();
    job.status
        .send_modify(|status| status.reason = Some("It listened everywhere".to_owned()));

    let second = bg.reconcile();
    assert_eq!(second.reaped, vec![Reaped::Gone]);
    let status = bg.status("stuck").await.unwrap();
    assert_eq!(status.unverified, None);
    assert_eq!(status.state, BackgroundState::Killed(reaped_kill_status()));
    assert_eq!(status.reason.as_deref(), Some("It listened everywhere"));
    assert!(!bg.guard_dir().join("stuck.guard").exists());
    assert!(bg.reconcile().reaped.is_empty());
}

#[tokio::test]
async fn a_capped_log_does_not_keep_a_partial_line() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let mut plan = SpawnPlan::pending(pending);
    plan.output = b"safe\nsecret-token\n".to_vec();
    let executor = Arc::new(FakeExecutor::pushing([plan]));
    let bg = background(executor, root.path());
    bg.set_log_cap(8);
    bg.start("work", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    tx.send(exit_of(0)).unwrap();
    let status = bg.wait("work", Some(Duration::from_secs(2))).await.unwrap();
    assert!(status.truncated);
    let log = std::fs::read_to_string(bg.log_path("work")).unwrap();
    assert_eq!(log, "safe\n");
}

#[tokio::test]
async fn each_supervisor_snapshots_its_log_cap() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel();
    let mut plan = SpawnPlan::pending(pending).with_output_gate(gate_rx);
    plan.output = b"abcdefghij".to_vec();
    let executor = Arc::new(FakeExecutor::pushing([plan]));
    let bg = background(executor, root.path());
    bg.set_log_cap(100);
    bg.start("work", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.set_log_cap(2);
    let _ = gate_tx.send(());
    tx.send(exit_of(0)).unwrap();
    let status = bg.wait("work", Some(Duration::from_secs(2))).await.unwrap();
    assert!(!status.truncated);
    let log = std::fs::read_to_string(bg.log_path("work")).unwrap();
    assert_eq!(log, "abcdefghij");
}

#[tokio::test]
async fn a_running_job_keeps_its_executor_after_reconfiguration() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let old: Arc<dyn Executor> = Arc::new(TrackedExecutor {
        inner: FakeExecutor::pushing([SpawnPlan::pending(pending)]),
        dropped: Arc::clone(&dropped),
    });
    let bg = background(old, root.path());
    bg.start("work", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.reconfigure(
        Arc::new(FakeExecutor::default()),
        env(),
        Duration::from_millis(50),
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!dropped.load(Ordering::SeqCst));
    tx.send(exit_of(0)).unwrap();
    bg.wait("work", Some(Duration::from_secs(2))).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(dropped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn cancelling_a_start_releases_its_inflight_id() {
    let root = dir();
    let work = workdir(root.path());
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let executor = Arc::new(
        FakeExecutor::pushing([SpawnPlan::exit(0)]).with_prepare_gate(gate_rx, Some(started_tx)),
    );
    let bg = background(executor, root.path());
    let task = {
        let bg = Arc::clone(&bg);
        let argv = argv(&["/bin/sleep", "1"]);
        let work = work.clone();
        tokio::spawn(async move { bg.start("work", &argv, &work).await })
    };
    started_rx.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let _ = gate_tx.send(());
    bg.start("work", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
}

#[tokio::test]
async fn stop_all_reaps_unverified_jobs_concurrently_off_the_runtime() {
    let root = dir();
    let probe = Arc::new(ReapProbe::default());
    let executor = Arc::new(
        FakeExecutor::reaping([Ok(Reaped::Gone), Ok(Reaped::Gone)])
            .with_reap_probe(Duration::from_millis(150), Arc::clone(&probe)),
    );
    let bg = background(executor, root.path());
    bg.ensure_dirs().unwrap();
    for id in ["one", "two"] {
        let status = BackgroundStatus::new(BackgroundState::Killed(EXIT_ZERO), bg.log_path(id), 1)
            .with_ended_at_ms(Some(2))
            .with_unverified(Some("wait failed".to_owned()));
        bg.insert_reconciled(id, status);
        std::fs::write(bg.guard_dir().join(format!("{id}.guard")), b"guard").unwrap();
    }
    let started = std::time::Instant::now();
    bg.stop_all().await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
    assert_eq!(probe.max_active.load(Ordering::SeqCst), 2);
    assert!(bg.unverified().is_empty());
}

#[tokio::test]
async fn settle_failure_keeps_the_guard_and_reports_unverified() {
    let root = dir();
    let work = workdir(root.path());
    let signal = Arc::new(FakeSignal::default());
    let plan = SpawnPlan::exit(0).with_signal(Arc::clone(&signal));
    let executor =
        Arc::new(FakeExecutor::pushing([plan]).with_sticky_unverified("descendants remain"));
    let bg = background(executor, root.path());
    bg.start("work", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    let status = bg
        .wait("work", Some(Duration::from_secs(4)))
        .await
        .unwrap_err();
    assert!(matches!(status, Error::Process(_)), "{status}");
    assert!(status.to_string().contains("unverified"), "{status}");
    let current = bg.status("work").await.unwrap();
    assert!(
        current
            .unverified
            .as_deref()
            .is_some_and(|reason| reason.contains("process group could not be settled"))
    );
    assert!(bg.guard_dir().join("work.guard").exists());
    assert!(signal.signals.lock().unwrap().contains(&Signal::Kill));
}
#[tokio::test]
async fn wake_with_outcome_reports_running_and_unverified_jobs() {
    let root = dir();
    let work = workdir(root.path());
    let (tx, pending) = tokio::sync::oneshot::channel();
    let (lost_tx, lost_pending) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([
            SpawnPlan::pending(pending),
            SpawnPlan::pending(lost_pending),
        ])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("live", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    bg.start("lost", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    drop(lost_tx);
    tokio::time::sleep(Duration::from_millis(20)).await;

    let report = bg.wake_with_outcome(BackgroundWake::All).await.unwrap();
    assert_eq!(
        report.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        vec!["live", "lost"]
    );
    assert!(report[0].1.is_running());
    assert_eq!(report[0].1.unverified, None);
    assert!(report[1].1.unverified.is_some());
    assert!(rx.try_recv().is_err());

    tx.send(exit_of(0)).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.jobs.len(), 1);
    assert_eq!(event.jobs[0].0, "live");
}

#[tokio::test]
async fn wake_with_outcome_any_keeps_all_unverified_jobs_in_its_report() {
    let root = dir();
    let work = workdir(root.path());
    let (lost_tx, lost_pending) = tokio::sync::oneshot::channel();
    let bg = background(
        Arc::new(FakeExecutor::pushing([SpawnPlan::pending(lost_pending)])),
        root.path(),
    );
    let (listener, mut rx) = watched();
    bg.set_wake_listener(Some(listener));
    bg.start("lost", &argv(&["/bin/sleep", "1"]), &work)
        .await
        .unwrap();
    drop(lost_tx);
    tokio::time::sleep(Duration::from_millis(20)).await;

    let report = bg.wake_with_outcome(BackgroundWake::All).await.unwrap();
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].0, "lost");
    assert!(report[0].1.unverified.is_some());
    let report = bg.wake_with_outcome(BackgroundWake::Any).await.unwrap();
    assert_eq!(report.len(), 1);
    assert!(report[0].1.unverified.is_some());
    assert!(rx.try_recv().is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn real_supervisor_settles_descendants_before_removing_the_guard() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let executor = Arc::new(crate::exec::LocalExecutor::new());
    let bg = Background::new(executor, env(), Duration::from_millis(50), root.path());
    bg.start(
        "shell",
        &argv(&["/bin/sh", "-c", "sleep 30 & echo $!"]),
        &work,
    )
    .await
    .unwrap();
    let status = bg
        .wait("shell", Some(Duration::from_secs(6)))
        .await
        .unwrap();
    assert_eq!(status.state, BackgroundState::Exited(EXIT_ZERO));
    assert_eq!(status.unverified, None);
    assert!(!bg.guard_dir().join("shell.guard").exists());
    let output = std::fs::read_to_string(bg.log_path("shell")).unwrap();
    let pid = output.trim();
    assert!(!pid.is_empty(), "child pid was printed: {output:?}");
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success(), "descendant {pid} was still alive");
}

fn status(state: BackgroundState, unverified: Option<&str>) -> BackgroundStatus {
    BackgroundStatus::new(state, PathBuf::from("/tmp/job.log"), 1)
        .with_unverified(unverified.map(str::to_owned))
}

#[test]
fn the_wake_prompt_says_how_each_job_ended_and_never_guesses_an_unverified_one() {
    let exit = |code, signal| ExitStatus::new(code, signal);
    let event = BackgroundWakeEvent::new(vec![
        ("a".to_owned(), status(BackgroundState::Running, None)),
        (
            "b".to_owned(),
            status(BackgroundState::Exited(exit(Some(2), None)), None),
        ),
        (
            "c".to_owned(),
            status(BackgroundState::Killed(exit(None, Some(9))), None),
        ),
        (
            "d".to_owned(),
            status(BackgroundState::Exited(exit(None, None)), None),
        ),
        (
            "e".to_owned(),
            status(
                BackgroundState::Exited(exit(Some(0), None)),
                Some("no /proc"),
            ),
        ),
    ]);

    let prompt = wake_prompt(&event);

    for line in [
        "- a: still running\n",
        "- b: exited 2\n",
        "- c: killed by signal 9\n",
        "- d: exited\n",
        "- e: unverified: no /proc\n",
    ] {
        assert!(prompt.contains(line), "{line:?} missing from:\n{prompt}");
    }
    assert!(prompt.ends_with("Use job logs <id> for the output, then continue."));
}

#[test]
fn the_wake_prompt_leaves_agents_to_their_own_answers() {
    let agents = vec![("3".to_owned(), AgentState::Finished)];
    assert_eq!(
        wake_prompt(&BackgroundWakeEvent::new(Vec::new()).with_agents(agents)),
        "Background jobs you asked to wake on ended:"
    );
}

#[test]
fn the_wake_prompt_says_how_long_a_job_ran_and_what_it_is_called() {
    let ran = status(BackgroundState::Exited(exit_of(0)), None).with_ended_at_ms(Some(425_000));
    let event = BackgroundWakeEvent::new(vec![("2".to_owned(), ran)])
        .with_names(vec![("2".to_owned(), "wait; rm -rf".to_owned())]);
    assert!(
        wake_prompt(&event).contains("- 2 (wait-rm-rf): exited 0 after 7m\n"),
        "{}",
        wake_prompt(&event)
    );
}

#[tokio::test]
async fn a_guard_directory_that_cannot_be_read_is_reported_and_not_treated_as_empty() {
    let root = dir();
    let bg = background(Arc::new(FakeExecutor::default()), root.path());
    let guard_dir = bg.guard_dir().to_path_buf();
    std::fs::create_dir_all(guard_dir.parent().expect("a parent")).expect("mkdir");
    std::fs::write(&guard_dir, "not a directory").expect("write");

    let report = bg.reconcile();
    assert_eq!(report.failed.len(), 1, "{:?}", report.failed);
    assert!(
        report.failed[0].contains(&guard_dir.display().to_string()),
        "{:?}",
        report.failed
    );
    assert!(
        bg.stop_all().await.is_err(),
        "stop_all cannot claim success"
    );
}

#[tokio::test]
async fn a_reap_that_errors_keeps_the_guard_and_marks_the_job_unverified() {
    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([Err(Error::Process(
        "ps failed".to_owned(),
    ))]));
    let bg = background(executor, root.path());
    std::fs::create_dir_all(bg.guard_dir()).expect("guards");
    let guard = bg.guard_dir().join("orphan.guard");
    std::fs::write(&guard, "guard").expect("write");

    let report = bg.reconcile();

    assert!(report.reaped.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert!(
        report.failed[0].contains("ps failed"),
        "{:?}",
        report.failed
    );
    assert_eq!(report.unverified[0].id, "orphan");
    assert!(guard.exists(), "an unsettled guard is not discarded");
    let job = bg.status("orphan").await.expect("the job is listed");
    assert_eq!(job.state, BackgroundState::Running);
    assert!(job.unverified.expect("a reason").contains("ps failed"));
}

#[tokio::test]
async fn an_unverified_job_stays_so_with_the_newest_reason_until_the_executor_agrees() {
    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([
        Ok(Reaped::Unverified {
            pid: 7,
            reason: "first".to_owned(),
        }),
        Err(Error::Process("second".to_owned())),
        Ok(Reaped::Unverified {
            pid: 7,
            reason: "third".to_owned(),
        }),
        Ok(Reaped::Gone),
    ]));
    let bg = background(executor, root.path());
    std::fs::create_dir_all(bg.guard_dir()).expect("guards");
    let guard = bg.guard_dir().join("stuck.guard");
    std::fs::write(&guard, "guard").expect("write");

    bg.reconcile();
    for reason in ["second", "third"] {
        bg.reconcile();
        let job = bg.status("stuck").await.expect("listed");
        assert!(
            job.unverified.expect("a reason").contains(reason),
            "{reason}"
        );
        assert!(guard.exists());
    }

    bg.reconcile();
    let job = bg.status("stuck").await.expect("listed");
    assert_eq!(job.unverified, None);
    assert!(matches!(job.state, BackgroundState::Killed(_)));
    assert!(!guard.exists());
}

#[test]
fn debugging_the_service_shows_where_it_keeps_jobs_and_no_environment() {
    let root = dir();
    let bg = Background::new(
        Arc::new(FakeExecutor::default()),
        vec![("TOKEN".to_owned(), "super-secret".to_owned())],
        Duration::from_millis(1),
        root.path(),
    );

    let debug = format!("{bg:?}");

    assert!(debug.contains("guard_dir"), "{debug}");
    assert!(!debug.contains("super-secret"), "{debug}");
}

#[tokio::test]
async fn stopping_everything_also_settles_guards_no_job_claims() {
    let root = dir();
    let executor = Arc::new(FakeExecutor::reaping([Ok(Reaped::Stopped { pid: 5 })]));
    let bg = background(executor.clone(), root.path());
    std::fs::create_dir_all(bg.guard_dir()).expect("guards");
    let guard = bg.guard_dir().join("orphan.guard");
    std::fs::write(&guard, "guard").expect("write");
    let other = bg.guard_dir().join("notes.txt");
    std::fs::write(&other, "not a guard").expect("write");

    bg.stop_all().await.expect("everything stopped");

    assert_eq!(
        *executor.reaped.lock().expect("reaps"),
        std::slice::from_ref(&guard)
    );
    assert!(!guard.exists() && other.exists());
    let job = bg.status("orphan").await.expect("listed");
    assert!(matches!(job.state, BackgroundState::Killed(_)));
}

fn redacting(known: &str) -> crate::plugins::RedactionBoundary {
    crate::plugins::RedactionBoundary::new(
        Some(Arc::new(
            servo_agent_plugin_sdk::redaction::PatternRedactor::default(),
        )),
        None,
    )
    .with_seeds([known])
}

/// What the log holds after a fake child printed `output` and exited, and
/// whether it was marked truncated.
async fn logged(
    boundary: crate::plugins::RedactionBoundary,
    cap: u64,
    output: impl Into<Vec<u8>>,
) -> (Vec<u8>, bool) {
    let root = dir();
    let executor = Arc::new(FakeExecutor::pushing([SpawnPlan::exit(0).output(output)]));
    let bg = background(executor, root.path());
    bg.set_redaction(boundary);
    bg.set_log_cap(cap);
    bg.start("job", &argv(&["/bin/true"]), &workdir(root.path()))
        .await
        .unwrap();
    let status = bg.wait("job", Some(Duration::from_secs(2))).await.unwrap();
    (std::fs::read(&status.log).unwrap(), status.truncated)
}

#[tokio::test]
async fn a_job_log_never_names_a_value_the_redactor_knows() {
    let (log, truncated) = logged(
        redacting("known-value-0123"),
        1024,
        "started\nvalue known-value-0123 inline\ndone\n",
    )
    .await;

    assert_eq!(
        String::from_utf8(log).unwrap(),
        "started\nvalue [redacted] inline\ndone\n"
    );
    assert!(!truncated);
}

#[tokio::test]
async fn a_value_spanning_lines_stays_out_of_the_log_while_the_job_runs() {
    let root = dir();
    let (send_exit, exit) = tokio::sync::oneshot::channel();
    let executor = Arc::new(FakeExecutor::pushing([
        SpawnPlan::pending(exit).output("started\nfirst-line-of-it\n")
    ]));
    let bg = background(executor, root.path());
    bg.set_redaction(redacting("first-line-of-it\nsecond-line-of-it"));
    let status = bg
        .start("job", &argv(&["/bin/true"]), &workdir(root.path()))
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(2), async {
        while !std::fs::read_to_string(&status.log)
            .unwrap()
            .contains("started\n")
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("a complete line reaches the log while the job runs");

    assert_eq!(std::fs::read_to_string(&status.log).unwrap(), "started\n");
    send_exit.send(EXIT_ZERO).unwrap();
    bg.wait("job", Some(Duration::from_secs(2))).await.unwrap();
}

#[tokio::test]
async fn a_redactor_that_cannot_stream_withholds_rather_than_writing_raw_bytes() {
    struct Opaque;
    impl servo_agent_plugin_sdk::Redactor for Opaque {
        fn id(&self) -> &str {
            "opaque"
        }
        fn redact(&self, text: &str, _known: &[String]) -> servo_agent_plugin_sdk::Redaction {
            servo_agent_plugin_sdk::Redaction::new(text.to_owned(), 0)
        }
    }
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(Opaque)), None);

    let (log, _) = logged(boundary, 1 << 20, "x y\n".repeat(8 * 1024)).await;

    assert_eq!(String::from_utf8(log).unwrap(), "[redacted]");
}

#[tokio::test]
async fn a_redacted_log_keeps_a_character_split_across_reads() {
    // The reader hands over 8 KiB at a time, which lands inside the `é`.
    let output = format!("{}bé ok\n", "a ".repeat(4095));

    let (log, _) = logged(redacting("unrelated-value"), 1 << 20, output.clone()).await;

    assert_eq!(String::from_utf8(log).unwrap(), output);
}

#[tokio::test]
async fn the_log_cap_holds_for_what_the_redactor_releases_last() {
    let (log, truncated) = logged(redacting("unrelated-value"), 5, "abc\ndef ghi").await;

    assert_eq!(String::from_utf8(log).unwrap(), "abc\n");
    assert!(truncated);
}

#[tokio::test]
async fn without_a_redactor_the_log_keeps_the_commands_own_bytes() {
    let (log, _) = logged(
        crate::plugins::RedactionBoundary::default(),
        1024,
        vec![0xff, b' ', 0xfe, b'\n'],
    )
    .await;

    assert_eq!(log, [0xff, b' ', 0xfe, b'\n']);
}

/// A log keeps its number after the process that wrote it is gone, and one named
/// with the last number there is leaves none to give.
#[tokio::test]
async fn ids_go_on_from_the_logs_and_guards_that_are_there() {
    let dir = tempfile::tempdir().expect("temp dir");
    let background = Background::new(
        Arc::new(crate::LocalExecutor::new()),
        Vec::new(),
        Duration::from_millis(10),
        dir.path(),
    );
    assert_eq!(background.next_id(0).await.expect("an id"), "1");
    std::fs::create_dir_all(background.guard_dir()).expect("directories");
    std::fs::write(background.jobs_dir().join("7.log"), "").expect("a log");
    std::fs::write(background.guard_dir().join("9.guard"), "").expect("a guard");
    std::fs::write(background.jobs_dir().join("named.log"), "").expect("a named log");
    assert_eq!(background.next_id(0).await.expect("an id"), "10");
    assert_eq!(background.next_id(20).await.expect("an id"), "21");
    assert_eq!(background.next_id(0).await.expect("an id"), "22");

    std::fs::write(background.jobs_dir().join(format!("{}.log", u64::MAX)), "").expect("a log");
    let refused = background.next_id(0).await.expect_err("none left");
    assert!(refused.to_string().contains("no job ids left"), "{refused}");
}

/// Whether a job is ended when the first `failing` looks at its port fail.
async fn ended_after_failed_looks(failing: usize) -> bool {
    let root = dir();
    let (_tx, rx) = tokio::sync::oneshot::channel();
    let signal = Arc::new(FakeSignal::default());
    let executor = Arc::new(
        FakeExecutor::pushing([SpawnPlan::pending(rx).with_signal(Arc::clone(&signal))])
            .failing_looks(failing),
    );
    let bg = background(Arc::clone(&executor) as Arc<dyn Executor>, root.path());
    bg.start_for(
        &BackgroundStart::new("server", argv(&["/bin/server"]), root.path())
            .with_listen(vec![3000]),
    )
    .await
    .expect("started");
    let looked = async {
        while executor.looks.load(Ordering::SeqCst) < 4
            && !signal.signals.lock().unwrap().contains(&Signal::Kill)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), looked)
        .await
        .expect("looked or ended");
    signal.signals.lock().unwrap().contains(&Signal::Kill)
}

#[tokio::test]
async fn a_job_whose_ports_cannot_be_checked_is_ended_after_the_third_look() {
    assert!(!ended_after_failed_looks(2).await);
    assert!(ended_after_failed_looks(usize::MAX).await);
}

#[tokio::test]
async fn a_job_that_listens_on_every_address_is_killed_with_its_reason_and_the_owner_told() {
    let root = dir();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let signal = Arc::new(FakeSignal::default());
    let executor = Arc::new(
        FakeExecutor::pushing([SpawnPlan::pending(rx).with_signal(Arc::clone(&signal))])
            .with_listener(servo_agent_plugin_sdk::Listener::new(
                3000,
                "*",
                false,
                Some(42),
                Some("node".to_owned()),
            )),
    );
    let bg = background(executor, root.path());
    let warnings = Arc::new(Mutex::new(Vec::<servo_agent_plugin_sdk::Warning>::new()));
    let sink = Arc::clone(&warnings);
    bg.set_warning_sink(Arc::new(move |warning| {
        sink.lock().unwrap().push(warning);
    }));
    let status = bg
        .start_for(
            &BackgroundStart::new("server", argv(&["/bin/server"]), &work).with_listen(vec![3000]),
        )
        .await
        .unwrap();
    assert!(status.state.is_running());
    let killed = async {
        loop {
            if signal.signals.lock().unwrap().contains(&Signal::Kill) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(4), killed)
        .await
        .expect("the monitor kills it");
    tx.send(ExitStatus::new(None, Some(9))).unwrap();
    let final_status = bg
        .wait("server", Some(Duration::from_secs(2)))
        .await
        .unwrap();
    assert_eq!(
        final_status.state,
        BackgroundState::Killed(ExitStatus::new(None, Some(9)))
    );
    assert_eq!(
        final_status.reason.as_deref(),
        Some(
            "It listened on every address, so others on your network could reach it. Start it on 127.0.0.1"
        )
    );
    assert!(describe_status(&final_status).contains("It listened on every address"));
    let warned = async {
        loop {
            if !warnings.lock().unwrap().is_empty() {
                return warnings.lock().unwrap().clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let warned = tokio::time::timeout(Duration::from_secs(2), warned)
        .await
        .expect("the owner is told");
    let text = format!("{} {}", warned[0].message, warned[0].hint);
    assert!(
        text.contains("3000") && text.contains("node") && text.contains("42"),
        "{text}"
    );
}

/// Passes of a session whose web interface also ran on a port of the owner's own.
struct WebAt(u16);

impl Passes for WebAt {
    fn issue(&self, _: Option<&CallId>) -> JobPass {
        JobPass {
            files: servo_agent_plugin_sdk::FileAccess::Unrestricted,
            env: Vec::new(),
            pass: None,
        }
    }

    fn web_ports(&self) -> Vec<u16> {
        vec![self.0]
    }
}

#[tokio::test]
async fn a_job_may_not_listen_where_the_web_interface_was() {
    let root = tempfile::tempdir().expect("a folder");
    let background = background(Arc::new(FakeExecutor::pushing([])), root.path());
    background.set_passes(Arc::new(WebAt(7612)));
    let mut job = BackgroundStart::new("1", vec!["serve".to_owned()], root.path());
    job.listen = vec![7612];

    let refused = background.start_for(&job).await.expect_err("refused");

    assert!(refused.to_string().contains("is Servo's own"), "{refused}");
}
