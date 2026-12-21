//! Session-scoped background processes.
//!
//! The host owns the process, its guard record under `<session>/jobs/run/`, and
//! its capped private log under `<session>/jobs/`. A plugin names the job, asks
//! what happened, and decides what a person sees; it never holds a child.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use servo_agent_sdk::{
    BackgroundProcesses, BackgroundState, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    BackgroundWakeEvent, BackgroundWakeListener, Error, ExecChild, Executor, ExitStatus,
    ProcessSignal, Reaped, Result, Signal, SpawnSpec, Stdin,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::{JoinHandle, spawn_blocking};

use crate::shell::DRAIN;

/// How long a job that was sent KILL may take to be observed exiting.
const KILL_SETTLE: Duration = Duration::from_secs(2);

/// The largest job id accepted from a caller, in bytes.
const MAX_ID_LEN: usize = 64;

/// How long a finished job's process group has to be observed gone.
const GROUP_SETTLE_TIMEOUT: Duration = Duration::from_secs(2);

/// What one resume reconciliation found among background guards.
#[derive(Clone, Debug, Default)]
pub struct BackgroundReconciliation {
    /// The executor verdicts for guards that were settled or could not be
    /// verified, in the order they were read.
    pub reaped: Vec<Reaped>,
    /// Guards this host could not verify, including ones whose reap failed.
    pub unverified: Vec<BackgroundUnverified>,
    /// Human-readable failures encountered while walking the guard directory.
    pub failed: Vec<String>,
}

struct BackgroundConfig {
    executor: Arc<dyn Executor>,
    env: Vec<(String, String)>,
    grace: Duration,
}

struct Job {
    status: watch::Sender<BackgroundStatus>,
    signal: Option<Arc<dyn ProcessSignal>>,
    kill: AsyncMutex<()>,
}

impl Job {
    fn new(status: BackgroundStatus, signal: Option<Arc<dyn ProcessSignal>>) -> Self {
        let (sender, _) = watch::channel(status);
        Self {
            status: sender,
            signal,
            kill: AsyncMutex::new(()),
        }
    }

    fn status(&self) -> BackgroundStatus {
        self.status.borrow().clone()
    }
}

struct InflightGuard<'a> {
    background: &'a Background,
    id: String,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.background
            .inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

#[derive(Default)]
struct WakeState {
    listener: Option<BackgroundWakeListener>,
    tasks: Vec<JoinHandle<()>>,
}

/// The developer message input a background wake sends the model.
#[must_use]
pub fn wake_prompt(event: &BackgroundWakeEvent) -> String {
    let mut input = String::from("Background jobs you asked to wake on settled:\n");
    for (id, status) in &event.jobs {
        input.push_str(&format!("- {id}: {}\n", describe_status(status)));
    }
    input.push_str("Use `job list` or `job logs <id>` for details, then continue.");
    input
}

fn describe_status(status: &BackgroundStatus) -> String {
    if let Some(reason) = &status.unverified {
        return format!("unverified: {reason}");
    }
    match &status.state {
        BackgroundState::Running => "still running".to_owned(),
        BackgroundState::Exited(exit) => describe_exit("exited", exit),
        BackgroundState::Killed(exit) => describe_exit("killed", exit),
    }
}

fn describe_exit(verb: &str, exit: &ExitStatus) -> String {
    if let Some(code) = exit.code {
        format!("{verb} {code}")
    } else if let Some(signal) = exit.signal {
        format!("{verb} by signal {signal}")
    } else {
        verb.to_owned()
    }
}

/// The session-scoped background process service.
pub struct Background {
    jobs_dir: PathBuf,
    guard_dir: PathBuf,
    config: RwLock<BackgroundConfig>,
    log_cap: Arc<AtomicU64>,
    jobs: Mutex<BTreeMap<String, Arc<Job>>>,
    inflight: Mutex<BTreeSet<String>>,
    wake: Arc<Mutex<WakeState>>,
}

impl std::fmt::Debug for Background {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Background")
            .field("jobs_dir", &self.jobs_dir)
            .field("guard_dir", &self.guard_dir)
            .finish_non_exhaustive()
    }
}

impl Background {
    /// A service for `session_dir`, spawning through `executor` with `env`.
    #[must_use]
    pub fn new(
        executor: Arc<dyn Executor>,
        env: Vec<(String, String)>,
        grace: Duration,
        session_dir: &Path,
    ) -> Arc<Self> {
        let jobs_dir = session_dir.join("jobs");
        let guard_dir = jobs_dir.join("run");
        Arc::new(Self {
            jobs_dir,
            guard_dir,
            config: RwLock::new(BackgroundConfig {
                executor,
                env,
                grace,
            }),
            log_cap: Arc::new(AtomicU64::new(servo_agent_sdk::DEFAULT_BACKGROUND_LOG_CAP)),
            jobs: Mutex::new(BTreeMap::new()),
            inflight: Mutex::new(BTreeSet::new()),
            wake: Arc::new(Mutex::new(WakeState::default())),
        })
    }

    /// The directory holding background logs.
    #[must_use]
    pub fn jobs_dir(&self) -> &Path {
        &self.jobs_dir
    }

    /// The directory holding background guard records.
    #[must_use]
    pub fn guard_dir(&self) -> &Path {
        &self.guard_dir
    }

    /// Update the executor, environment, and kill grace from a reloaded shell
    /// without stopping live jobs.
    pub fn reconfigure(
        &self,
        executor: Arc<dyn Executor>,
        env: Vec<(String, String)>,
        grace: Duration,
    ) {
        let mut config = self.config.write().unwrap_or_else(|e| e.into_inner());
        config.executor = executor;
        config.env = env;
        config.grace = grace;
    }

    /// Keep the host-withheld variable names out of future background spawns.
    pub fn withhold(&self, names: &[String]) {
        if names.is_empty() {
            return;
        }
        let mut config = self.config.write().unwrap_or_else(|e| e.into_inner());
        config.env.retain(|(name, _)| !names.contains(name));
    }

    fn config(&self) -> (Arc<dyn Executor>, Vec<(String, String)>, Duration) {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        (config.executor.clone(), config.env.clone(), config.grace)
    }

    fn log_path(&self, id: &str) -> PathBuf {
        self.jobs_dir.join(format!("{id}.log"))
    }

    fn guard_path(&self, id: &str) -> PathBuf {
        self.guard_dir.join(format!("{id}.guard"))
    }

    fn lookup(&self, id: &str) -> Result<Arc<Job>> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| Error::Invalid(format!("unknown background job `{id}`")))
    }

    fn ensure_dirs(&self) -> io::Result<()> {
        crate::store::create_dir_private(&self.jobs_dir)?;
        crate::store::create_dir_private(&self.guard_dir)
    }

    /// Settle guards left by a previous host.
    ///
    /// Live jobs in this host are skipped: their worker owns the guard until
    /// the child exits. A guard the executor could not verify stays on disk and
    /// its job is recorded as unverified so every surface refuses to pretend it
    /// stopped.
    pub fn reconcile(&self) -> BackgroundReconciliation {
        let mut found = BackgroundReconciliation::default();
        let entries = match std::fs::read_dir(&self.guard_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
            Err(error) => {
                found
                    .failed
                    .push(format!("{}: {error}", self.guard_dir.display()));
                return found;
            }
        };
        let (executor, _, _) = self.config();
        let known: BTreeMap<String, Arc<Job>> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, job)| (id.clone(), Arc::clone(job)))
            .collect();
        let inflight = self
            .inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    found
                        .failed
                        .push(format!("{}: {error}", self.guard_dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(std::ffi::OsStr::to_str) != Some("guard") {
                continue;
            }
            let raw_id = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if inflight.contains(&raw_id) {
                continue;
            }
            let started_at_ms = file_mtime_ms(&path).unwrap_or_else(now_ms);
            let id = safe_id(&raw_id).then_some(raw_id.clone());
            if let Some(job) = known.get(&raw_id) {
                let Ok(_guard) = job.kill.try_lock() else {
                    continue;
                };
                if job.status().unverified.is_none() {
                    continue;
                }
                let result = executor.reap(&path);
                self.settle_reconciled_guard(
                    &mut found,
                    &path,
                    &raw_id,
                    id,
                    started_at_ms,
                    result,
                    Some(job),
                );
                continue;
            }
            let result = executor.reap(&path);
            self.settle_reconciled_guard(
                &mut found,
                &path,
                &raw_id,
                id,
                started_at_ms,
                result,
                None,
            );
        }
        found
    }

    #[allow(clippy::too_many_arguments)]
    fn settle_reconciled_guard(
        &self,
        found: &mut BackgroundReconciliation,
        path: &Path,
        raw_id: &str,
        id: Option<String>,
        started_at_ms: u64,
        result: Result<Reaped>,
        existing: Option<&Arc<Job>>,
    ) {
        match result {
            Ok(verdict @ (Reaped::Stopped { .. } | Reaped::Gone)) => {
                let _ = std::fs::remove_file(path);
                if let Some(job) = existing {
                    let current = job.status();
                    let status = BackgroundStatus {
                        state: BackgroundState::Killed(reaped_kill_status()),
                        truncated: current.truncated,
                        log: current.log,
                        started_at_ms: current.started_at_ms,
                        ended_at_ms: Some(now_ms()),
                        unverified: None,
                    };
                    job.status.send_replace(status);
                    found.reaped.push(verdict);
                } else if let Some(id) = id {
                    let status = BackgroundStatus {
                        state: BackgroundState::Killed(reaped_kill_status()),
                        truncated: false,
                        log: self.log_path(&id),
                        started_at_ms,
                        ended_at_ms: Some(now_ms()),
                        unverified: None,
                    };
                    self.insert_reconciled(&id, status);
                    found.reaped.push(verdict);
                }
            }
            Ok(Reaped::Unverified { pid, reason }) => {
                if let Some(job) = existing {
                    job.status.send_modify(|status| {
                        status.unverified = Some(reason.clone());
                    });
                } else if let Some(id) = id {
                    let status = BackgroundStatus {
                        state: BackgroundState::Running,
                        truncated: false,
                        log: self.log_path(&id),
                        started_at_ms,
                        ended_at_ms: None,
                        unverified: Some(reason.clone()),
                    };
                    self.insert_reconciled(&id, status);
                }
                found.unverified.push(BackgroundUnverified {
                    id: raw_id.to_owned(),
                    reason: reason.clone(),
                });
                found.reaped.push(Reaped::Unverified { pid, reason });
            }
            Err(error) => {
                let reason = error.to_string();
                if let Some(job) = existing {
                    job.status.send_modify(|status| {
                        status.unverified = Some(reason.clone());
                    });
                } else if let Some(id) = id {
                    let status = BackgroundStatus {
                        state: BackgroundState::Running,
                        truncated: false,
                        log: self.log_path(&id),
                        started_at_ms,
                        ended_at_ms: None,
                        unverified: Some(reason.clone()),
                    };
                    self.insert_reconciled(&id, status);
                }
                found.unverified.push(BackgroundUnverified {
                    id: raw_id.to_owned(),
                    reason,
                });
                found.failed.push(format!("{}: {error}", path.display()));
            }
        }
    }

    async fn reconcile_unknown_guards(&self) -> BackgroundReconciliation {
        let mut found = BackgroundReconciliation::default();
        let entries = match std::fs::read_dir(&self.guard_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
            Err(error) => {
                found
                    .failed
                    .push(format!("{}: {error}", self.guard_dir.display()));
                return found;
            }
        };
        let (executor, _, _) = self.config();
        let known: BTreeSet<String> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        let inflight = self
            .inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut guards = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    found
                        .failed
                        .push(format!("{}: {error}", self.guard_dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(std::ffi::OsStr::to_str) != Some("guard") {
                continue;
            }
            let raw_id = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if known.contains(&raw_id) || inflight.contains(&raw_id) {
                continue;
            }
            let started_at_ms = file_mtime_ms(&path).unwrap_or_else(now_ms);
            let id = safe_id(&raw_id).then_some(raw_id.clone());
            guards.push((path, raw_id, id, started_at_ms));
        }
        let results = futures::future::join_all(guards.into_iter().map(
            |(path, raw_id, id, started_at_ms)| {
                let executor = Arc::clone(&executor);
                async move {
                    let result = reap_offloaded(executor, path.clone()).await;
                    (path, raw_id, id, started_at_ms, result)
                }
            },
        ))
        .await;
        for (path, raw_id, id, started_at_ms, result) in results {
            self.settle_reconciled_guard(
                &mut found,
                &path,
                &raw_id,
                id,
                started_at_ms,
                result,
                None,
            );
        }
        found
    }

    fn insert_reconciled(&self, id: &str, status: BackgroundStatus) {
        let job = Arc::new(Job::new(status, None));
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), job);
    }

    async fn wait_for_terminal(
        &self,
        id: &str,
        timeout: Option<Duration>,
    ) -> Result<BackgroundStatus> {
        let job = self.lookup(id)?;
        let current = job.status();
        if let Some(reason) = &current.unverified {
            return Err(Error::Process(format!(
                "background job `{id}` is unverified: {reason}"
            )));
        }
        if !current.state.is_running() {
            return Ok(current);
        }
        if timeout.is_some_and(|timeout| timeout.is_zero()) {
            return Ok(current);
        }
        let status = wait_status(&job.status, timeout).await;
        if let Some(reason) = &status.unverified {
            return Err(Error::Process(format!(
                "background job `{id}` is unverified: {reason}"
            )));
        }
        Ok(status)
    }

    async fn start_inner(
        &self,
        id: &str,
        argv: &[String],
        cwd: &Path,
        guard_path: PathBuf,
        log_path: PathBuf,
    ) -> Result<BackgroundStatus> {
        if !cwd.is_dir() {
            return Err(Error::Invalid(format!(
                "working directory `{}` does not exist",
                cwd.display()
            )));
        }
        self.ensure_dirs()
            .map_err(|error| Error::Process(format!("could not create jobs directory: {error}")))?;
        let (executor, env, _) = self.config();
        executor.prepare().await;

        let mut reserve = OpenOptions::new();
        reserve.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            reserve.mode(0o600);
        }
        let reserved = reserve.open(&guard_path).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                Error::Invalid(format!("background job id `{id}` is already in use"))
            } else {
                Error::Process(format!("could not reserve job guard: {error}"))
            }
        })?;
        drop(reserved);

        let mut child = match executor.spawn(SpawnSpec {
            program: argv[0].clone(),
            args: argv[1..].to_vec(),
            cwd: cwd.to_path_buf(),
            env,
            stdin: Stdin::Null,
            command_id: None,
            grant: None,
        }) {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&guard_path);
                return Err(error);
            }
        };
        if let Err(error) = child.guard(&guard_path) {
            let _ = child.signal_group(Signal::Kill);
            return match child.wait().await {
                Ok(_) => {
                    let _ = std::fs::remove_file(&guard_path);
                    Err(error)
                }
                Err(wait_error) => {
                    let _ = child.signal_group(Signal::Kill);
                    Err(Error::Process(format!(
                        "{error}; the child did not stop after KILL: {wait_error}"
                    )))
                }
            };
        }
        let log_file = match create_private_file(&log_path) {
            Ok(file) => file,
            Err(error) => {
                let _ = child.signal_group(Signal::Kill);
                return match child.wait().await {
                    Ok(_) => {
                        let _ = std::fs::remove_file(&guard_path);
                        Err(Error::Process(format!(
                            "could not create job log `{}`: {error}",
                            log_path.display()
                        )))
                    }
                    Err(wait_error) => Err(Error::Process(format!(
                        "could not create job log `{}`: {error}; \
                         the child did not stop after KILL: {wait_error}",
                        log_path.display()
                    ))),
                };
            }
        };
        let signal = child.signal_handle();
        let output = child.output();
        let status = BackgroundStatus {
            state: BackgroundState::Running,
            truncated: false,
            log: log_path,
            started_at_ms: now_ms(),
            ended_at_ms: None,
            unverified: None,
        };
        let job = Arc::new(Job::new(status.clone(), signal.clone()));
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), Arc::clone(&job));
        let sender = job.status.clone();
        let log_cap = self.log_cap.load(Ordering::Relaxed);
        tokio::spawn(supervise(
            child, output, log_file, guard_path, log_cap, executor, signal, sender,
        ));
        Ok(status)
    }
}

enum WakePlan {
    Settled {
        deliver: Vec<(String, BackgroundStatus)>,
        report: Vec<(String, BackgroundStatus)>,
    },
    Watched {
        wait_all: bool,
        targets: Vec<(String, watch::Receiver<BackgroundStatus>)>,
        report: Vec<(String, BackgroundStatus)>,
    },
    Nothing {
        report: Vec<(String, BackgroundStatus)>,
    },
}

impl Background {
    fn wake_plan(&self, selector: &BackgroundWake) -> Result<WakePlan> {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        match selector {
            BackgroundWake::Job(id) => {
                let Some(job) = jobs.get(id) else {
                    return Err(Error::Invalid(format!("background job `{id}` is unknown")));
                };
                let status = job.status();
                if let Some(reason) = &status.unverified {
                    return Err(Error::Process(format!(
                        "background job `{id}` is unverified and cannot be woken on: {reason}"
                    )));
                }
                if !status.state.is_running() {
                    let entry = vec![(id.clone(), status)];
                    return Ok(WakePlan::Settled {
                        deliver: entry.clone(),
                        report: entry,
                    });
                }
                Ok(WakePlan::Watched {
                    wait_all: true,
                    targets: vec![(id.clone(), job.status.subscribe())],
                    report: vec![(id.clone(), status)],
                })
            }
            BackgroundWake::All | BackgroundWake::Any => {
                let mut targets = Vec::new();
                let mut report = Vec::new();
                for (id, job) in jobs.iter() {
                    let status = job.status();
                    if status.unverified.is_some() {
                        // Unverified jobs have no watch to arm, but their status
                        // is part of the selection so a caller never mistakes an
                        // all-unverified result for "nothing running".
                        report.push((id.clone(), status));
                    } else if status.state.is_running() {
                        report.push((id.clone(), status));
                        targets.push((id.clone(), job.status.subscribe()));
                    }
                }
                if targets.is_empty() {
                    return Ok(WakePlan::Nothing { report });
                }
                Ok(WakePlan::Watched {
                    wait_all: matches!(selector, BackgroundWake::All),
                    targets,
                    report,
                })
            }
        }
    }

    fn wake_plan_locked(
        &self,
        selector: BackgroundWake,
    ) -> Result<Vec<(String, BackgroundStatus)>> {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        if state.listener.is_none() {
            return Err(Error::Invalid(
                "no session is listening for background wake-ups".to_owned(),
            ));
        }
        match self.wake_plan(&selector)? {
            // Delivered with the lock held: clearing the listener is the session's
            // teardown, and no wake may land after it returns.
            WakePlan::Settled { deliver, report } => {
                if let Some(listener) = &state.listener {
                    listener(BackgroundWakeEvent { jobs: deliver });
                }
                Ok(report)
            }
            WakePlan::Watched {
                wait_all,
                targets,
                report,
            } => {
                state.tasks.retain(|task| !task.is_finished());
                let handle = tokio::spawn(dispatch_wake(wait_all, targets, Arc::clone(&self.wake)));
                state.tasks.push(handle);
                Ok(report)
            }
            WakePlan::Nothing { report } => Ok(report),
        }
    }

    /// Whether a wake this session armed is still waiting for its jobs.
    #[must_use]
    pub fn has_pending_wake(&self) -> bool {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.tasks.retain(|task| !task.is_finished());
        !state.tasks.is_empty()
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        let state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        for task in &state.tasks {
            task.abort();
        }
    }
}

async fn wait_settled(mut rx: watch::Receiver<BackgroundStatus>) -> BackgroundStatus {
    loop {
        let current = rx.borrow_and_update().clone();
        if !current.is_running() {
            return current;
        }
        if rx.changed().await.is_err() {
            return rx.borrow().clone();
        }
    }
}

async fn dispatch_wake(
    wait_all: bool,
    targets: Vec<(String, watch::Receiver<BackgroundStatus>)>,
    wake: Arc<Mutex<WakeState>>,
) {
    let jobs = if wait_all {
        let mut jobs = Vec::with_capacity(targets.len());
        for (id, rx) in targets {
            jobs.push((id, wait_settled(rx).await));
        }
        jobs
    } else {
        let waiting: Vec<_> = targets
            .into_iter()
            .map(|(id, rx)| {
                Box::pin(async move {
                    let status = wait_settled(rx).await;
                    (id, status)
                })
            })
            .collect();
        vec![futures::future::select_all(waiting).await.0]
    };
    // The listener runs under the same lock that installs and clears it, so a
    // session that has cleared its listener is never called after it returned.
    let state = wake.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(listener) = &state.listener {
        listener(BackgroundWakeEvent { jobs });
    }
}

#[async_trait]
impl BackgroundProcesses for Background {
    async fn start(&self, id: &str, argv: &[String], cwd: &Path) -> Result<BackgroundStatus> {
        if !safe_id(id) {
            return Err(Error::Invalid(format!(
                "background job id `{id}` is not a safe single path component"
            )));
        }
        if argv.first().is_none_or(String::is_empty) {
            return Err(Error::Invalid(
                "a background job needs a program to run".to_owned(),
            ));
        }
        let log_path = self.log_path(id);
        let guard_path = self.guard_path(id);
        {
            let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            let exists = self
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(id)
                || inflight.contains(id)
                || log_path.exists()
                || guard_path.exists();
            if exists {
                return Err(Error::Invalid(format!(
                    "background job id `{id}` is already in use"
                )));
            }
            inflight.insert(id.to_owned());
        }
        let _inflight = InflightGuard {
            background: self,
            id: id.to_owned(),
        };
        self.start_inner(id, argv, cwd, guard_path, log_path).await
    }

    async fn status(&self, id: &str) -> Option<BackgroundStatus> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|job| job.status())
    }

    async fn wait(&self, id: &str, timeout: Option<Duration>) -> Result<BackgroundStatus> {
        self.wait_for_terminal(id, timeout).await
    }

    async fn wake(&self, selector: BackgroundWake) -> Result<()> {
        self.wake_plan_locked(selector).map(|_| ())
    }

    async fn wake_with_outcome(
        &self,
        selector: BackgroundWake,
    ) -> Result<Vec<(String, BackgroundStatus)>> {
        self.wake_plan_locked(selector)
    }

    fn set_wake_listener(&self, listener: Option<BackgroundWakeListener>) {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.listener = listener;
        if state.listener.is_none() {
            for task in state.tasks.drain(..) {
                task.abort();
            }
        }
    }

    async fn kill(&self, id: &str) -> Result<BackgroundStatus> {
        let job = self.lookup(id)?;
        if job.status().unverified.is_some() {
            return self.retry_reap(id).await;
        }
        let _guard = job.kill.lock().await;
        let current = job.status();
        if current.unverified.is_some() {
            drop(_guard);
            return self.retry_reap(id).await;
        }
        if !current.state.is_running() {
            return Ok(current);
        }
        let Some(signal) = job.signal.as_ref() else {
            return Err(Error::Process(format!(
                "background job `{id}` has no process group to signal"
            )));
        };
        let (_, _, grace) = self.config();
        let _ = signal.signal_group(Signal::Term);
        let mut status = wait_status(&job.status, Some(grace)).await;
        if status.unverified.is_some() {
            drop(_guard);
            return self.retry_reap(id).await;
        }
        if !status.state.is_running() {
            return Ok(status);
        }
        let kill_error = signal.signal_group(Signal::Kill).err();
        status = wait_status(&job.status, Some(KILL_SETTLE)).await;
        if status.unverified.is_some() {
            drop(_guard);
            return self.retry_reap(id).await;
        }
        if !status.state.is_running() {
            return Ok(status);
        }
        Err(Error::Process(match kill_error {
            Some(error) => format!("background job `{id}` did not stop after KILL: {error}"),
            None => format!("background job `{id}` did not stop after KILL"),
        }))
    }

    async fn retry_reap(&self, id: &str) -> Result<BackgroundStatus> {
        let job = self.lookup(id)?;
        let _guard = job.kill.lock().await;
        let current = job.status();
        if current.unverified.is_none() {
            return Ok(current);
        }
        let (executor, _, _) = self.config();
        let guard_path = self.guard_path(id);
        match reap_offloaded(executor, guard_path.clone()).await {
            Ok(Reaped::Stopped { .. }) | Ok(Reaped::Gone) => {
                let _ = std::fs::remove_file(&guard_path);
                let status = BackgroundStatus {
                    state: BackgroundState::Killed(reaped_kill_status()),
                    ended_at_ms: Some(now_ms()),
                    unverified: None,
                    ..current
                };
                job.status.send_replace(status.clone());
                Ok(status)
            }
            Ok(Reaped::Unverified { reason, .. }) => {
                job.status.send_modify(|status| {
                    status.unverified = Some(reason.clone());
                });
                Err(Error::Process(format!(
                    "background job `{id}` is unverified: {reason}"
                )))
            }
            Err(error) => {
                let reason = error.to_string();
                job.status.send_modify(|status| {
                    status.unverified = Some(reason.clone());
                });
                Err(Error::Process(format!(
                    "background job `{id}` could not be reaped: {reason}"
                )))
            }
        }
    }

    fn active_ids(&self) -> Vec<String> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, job)| {
                let status = job.status();
                status.state.is_running() && status.unverified.is_none()
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn unverified(&self) -> Vec<BackgroundUnverified> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, job)| {
                job.status().unverified.map(|reason| BackgroundUnverified {
                    id: id.clone(),
                    reason,
                })
            })
            .collect()
    }

    async fn stop_all(&self) -> Result<()> {
        let targets: Vec<(String, bool)> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, job)| {
                let status = job.status();
                let unverified = status.unverified.is_some();
                (status.state.is_running() || unverified).then(|| (id.clone(), unverified))
            })
            .collect();
        let results = futures::future::join_all(targets.iter().map(|(id, unverified)| {
            let id = id.clone();
            let unverified = *unverified;
            async move {
                if unverified {
                    self.retry_reap(&id).await
                } else {
                    self.kill(&id).await
                }
            }
        }))
        .await;
        let mut errors: Vec<String> = results
            .into_iter()
            .zip(targets.iter())
            .filter_map(|(result, (id, _))| match result {
                Ok(_) => None,
                Err(error) => Some(format!("{id}: {error}")),
            })
            .collect();

        // A worker removes its own guard once the child is terminal; any guard
        // whose job is already verified terminal is leftover and safe to drop.
        let settled: Vec<String> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, job)| {
                let status = job.status();
                (!status.state.is_running() && status.unverified.is_none()).then(|| id.clone())
            })
            .collect();
        for id in settled {
            let _ = std::fs::remove_file(self.guard_path(&id));
        }

        // Failed stops for known jobs were just retried above; settle any guards
        // this host never knew about or that no job record names.
        let report = self.reconcile_unknown_guards().await;
        for unverified in &report.unverified {
            let message = format!("{}: unverified: {}", unverified.id, unverified.reason);
            if !errors.iter().any(|error| error.contains(&message)) {
                errors.push(message);
            }
        }
        for failure in report.failed {
            if !errors.iter().any(|error| error.contains(&failure)) {
                errors.push(failure);
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(Error::Process(format!(
                "background jobs did not all stop: {}",
                errors.join("; ")
            )))
        }
    }

    fn set_log_cap(&self, bytes: u64) {
        self.log_cap.store(bytes, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
async fn supervise(
    mut child: Box<dyn ExecChild>,
    mut output: Box<dyn AsyncRead + Send + Unpin>,
    log_file: File,
    guard: PathBuf,
    log_cap: u64,
    executor: Arc<dyn Executor>,
    signal: Option<Arc<dyn ProcessSignal>>,
    status: watch::Sender<BackgroundStatus>,
) {
    let mut log = tokio::fs::File::from_std(log_file);
    let mut written: u64 = 0;
    let mut stop_writing = false;
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8 * 1024];
    let mut exited: Option<Result<ExitStatus>> = None;
    let mut wait_failure: Option<String> = None;
    let mut reader_done = false;
    let drain = tokio::time::sleep(Duration::from_millis(0));
    tokio::pin!(drain);
    let mut drain_armed = false;

    loop {
        if exited.is_some() && reader_done {
            break;
        }
        tokio::select! {
            biased;
            wait = child.wait(), if exited.is_none() => {
                let result = wait;
                if let Err(error) = &result {
                    wait_failure = Some(error.to_string());
                    let _ = child.signal_group(Signal::Kill);
                }
                exited = Some(result);
                if !reader_done {
                    drain.as_mut().reset(tokio::time::Instant::now() + DRAIN);
                    drain_armed = true;
                }
            }
            _ = &mut drain, if drain_armed && !reader_done => {
                reader_done = true;
            }
            read = output.read(&mut buffer), if !reader_done => match read {
                Ok(0) | Err(_) => {
                    reader_done = true;
                }
                Ok(count) => {
                    let mut offset = 0;
                    while offset < count && !stop_writing {
                        let remaining = log_cap.saturating_sub(written);
                        let slice = &buffer[offset..count];
                        if let Some(newline) = slice.iter().position(|&byte| byte == b'\n') {
                            let piece = &slice[..=newline];
                            offset += newline + 1;
                            let line_len = pending.len() as u64 + piece.len() as u64;
                            if line_len > remaining {
                                pending.clear();
                                stop_writing = true;
                                mark_truncated(&status);
                                break;
                            }
                            let write_result = async {
                                if !pending.is_empty() {
                                    log.write_all(&pending).await?;
                                    written += pending.len() as u64;
                                    pending.clear();
                                }
                                log.write_all(piece).await?;
                                written += piece.len() as u64;
                                Ok::<(), io::Error>(())
                            }
                            .await;
                            if write_result.is_err() {
                                pending.clear();
                                stop_writing = true;
                                mark_truncated(&status);
                            }
                        } else {
                            if pending.len() as u64 + slice.len() as u64 > remaining {
                                pending.clear();
                                stop_writing = true;
                                mark_truncated(&status);
                                break;
                            }
                            pending.extend_from_slice(slice);
                            offset = count;
                        }
                    }
                }
            },
        }
    }

    if !stop_writing && !pending.is_empty() {
        let remaining = log_cap.saturating_sub(written);
        if pending.len() as u64 > remaining || log.write_all(&pending).await.is_err() {
            mark_truncated(&status);
        }
    }
    let exit = exited.unwrap_or(Ok(ExitStatus {
        code: None,
        signal: None,
    }));
    let state = match exit {
        Ok(status) if status.signal.is_some() => BackgroundState::Killed(status),
        Ok(status) => BackgroundState::Exited(status),
        Err(_) => BackgroundState::Killed(ExitStatus {
            code: None,
            signal: None,
        }),
    };
    let _ = log.flush().await;
    drop(log);
    let settle_failure = if wait_failure.is_none() {
        match signal {
            Some(signal) => settle_process_group(executor, &guard, signal).await.err(),
            None => None,
        }
    } else {
        None
    };
    if wait_failure.is_none() && settle_failure.is_none() {
        let _ = tokio::fs::remove_file(&guard).await;
    }
    let mut final_status = status.borrow().clone();
    final_status.state = state;
    final_status.ended_at_ms = Some(now_ms());
    final_status.unverified = match (wait_failure, settle_failure) {
        (Some(reason), _) => Some(format!(
            "the background job could not be waited for: {reason}"
        )),
        (None, Some(reason)) => Some(format!(
            "the background job's process group could not be settled: {reason}"
        )),
        (None, None) => None,
    };
    status.send_replace(final_status);
}

async fn settle_process_group(
    executor: Arc<dyn Executor>,
    guard: &Path,
    signal: Arc<dyn ProcessSignal>,
) -> std::result::Result<(), String> {
    let deadline = tokio::time::Instant::now() + GROUP_SETTLE_TIMEOUT;
    let mut signalled = false;
    loop {
        let last_reason = match reap_offloaded(Arc::clone(&executor), guard.to_path_buf()).await {
            Ok(Reaped::Stopped { .. } | Reaped::Gone) => return Ok(()),
            Ok(Reaped::Unverified { reason, .. }) => reason,
            Err(error) => error.to_string(),
        };
        if !signalled {
            let _ = signal.signal_group(Signal::Kill);
            signalled = true;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(last_reason);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn mark_truncated(status: &watch::Sender<BackgroundStatus>) {
    status.send_if_modified(|current| {
        if current.truncated {
            false
        } else {
            current.truncated = true;
            true
        }
    });
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn file_mtime_ms(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

fn reaped_kill_status() -> ExitStatus {
    ExitStatus {
        code: None,
        signal: Some(9),
    }
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

async fn reap_offloaded(executor: Arc<dyn Executor>, path: PathBuf) -> Result<Reaped> {
    spawn_blocking(move || executor.reap(&path))
        .await
        .map_err(|error| Error::Process(format!("the process-group reap task failed: {error}")))?
}

async fn wait_status(
    status: &watch::Sender<BackgroundStatus>,
    timeout: Option<Duration>,
) -> BackgroundStatus {
    let mut rx = status.subscribe();
    let deadline = timeout.map(|duration| tokio::time::Instant::now() + duration);
    loop {
        let current = rx.borrow_and_update().clone();
        if !current.state.is_running() || current.unverified.is_some() {
            return current;
        }
        let changed = rx.changed();
        match deadline {
            Some(deadline) => {
                tokio::select! {
                    result = changed => {
                        if result.is_err() {
                            return rx.borrow().clone();
                        }
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        return rx.borrow().clone();
                    }
                }
            }
            None => {
                if changed.await.is_err() {
                    return rx.borrow().clone();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;
    use std::task::{Context, Poll};

    use servo_agent_sdk::ExecutorInfo;
    use tokio::io::ReadBuf;

    use super::*;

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
                wait: WaitPlan::Exits(ExitStatus {
                    code: Some(code),
                    signal: None,
                }),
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
    }

    impl Executor for FakeExecutor {
        fn id(&self) -> &str {
            "fake"
        }

        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(false, "fake")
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

    const EXIT_ZERO: ExitStatus = ExitStatus {
        code: Some(0),
        signal: None,
    };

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

        tx.send(ExitStatus {
            code: Some(7),
            signal: None,
        })
        .unwrap();
        let finished = bg.wait("live", Some(Duration::from_secs(2))).await.unwrap();
        assert_eq!(
            finished.state,
            BackgroundState::Exited(ExitStatus {
                code: Some(7),
                signal: None,
            })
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
            BackgroundState::Killed(ExitStatus {
                code: None,
                signal: Some(9),
            })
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
            BackgroundState::Killed(ExitStatus {
                code: None,
                signal: Some(9),
            })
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
            [BackgroundUnverified {
                id: "unverified".to_owned(),
                reason: "could not read the process table".to_owned(),
            }]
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
            [BackgroundUnverified {
                id: "failed".to_owned(),
                reason: "Process: the record could not be parsed".to_owned(),
            }]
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
            BackgroundState::Killed(ExitStatus {
                code: None,
                signal: Some(9),
            })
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
        ExitStatus {
            code: Some(code),
            signal: None,
        }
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
    async fn wake_job_waits_for_only_that_job_and_delivers_a_settled_one_at_once() {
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
        let immediate = rx
            .try_recv()
            .expect("an already settled job is delivered at once");
        assert_eq!(
            immediate
                .jobs
                .iter()
                .map(|(id, status)| (id.as_str(), status.state.clone()))
                .collect::<Vec<_>>(),
            vec![("alpha", BackgroundState::Exited(exit_of(3)))]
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

        let second = bg.reconcile();
        assert_eq!(second.reaped, vec![Reaped::Gone]);
        let status = bg.status("stuck").await.unwrap();
        assert_eq!(status.unverified, None);
        assert_eq!(status.state, BackgroundState::Killed(reaped_kill_status()));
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
            FakeExecutor::pushing([SpawnPlan::exit(0)])
                .with_prepare_gate(gate_rx, Some(started_tx)),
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
            let status = BackgroundStatus {
                state: BackgroundState::Killed(EXIT_ZERO),
                truncated: false,
                log: bg.log_path(id),
                started_at_ms: 1,
                ended_at_ms: Some(2),
                unverified: Some("wait failed".to_owned()),
            };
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
}
