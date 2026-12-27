//! The session's background-job metadata store and the host calls behind it.
//!
//! The host owns the process, its guard, and its capped log. This module keeps
//! the plugin's own record of each job under `plugins/jobs/`, reconciles that
//! record with the host on every read, and never lets a stale write walk a
//! terminal state backwards.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    AgentState, BackgroundEntryState, BackgroundKill, BackgroundKind, BackgroundProcesses,
    BackgroundStart, BackgroundState, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    CallId, Error, JOBS_DIR, PLUGIN_STATE_DIR, Result, SESSION_RUN_DIR, SessionCtx, SessionOps,
    without_escapes,
};
use tokio::sync::Mutex;

use crate::agents;
use crate::settings::ID as PLUGIN_ID;

/// The default number of trailing log lines `job logs` prints.
pub(crate) const DEFAULT_TAIL_LINES: usize = 200;

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn store_lock() -> &'static Mutex<()> {
    STORE_LOCK.get_or_init(|| Mutex::new(()))
}

/// Milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Whether `id` is a single safe path component the host accepts.
pub(crate) fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The plugin's record of one background job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    pub status: JobStatus,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified: Option<String>,
}

/// How a job ended, as stored in the plugin's record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JobStatus {
    Running,
    Exited,
    Killed,
}

impl JobStatus {
    pub(crate) fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// One job as `job list` sees it after reconciliation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub record: Record,
    pub log_bytes: u64,
    /// Where its log is, when that is known.
    pub log: Option<PathBuf>,
}

/// What a non-blocking `job wake` request did.
///
/// The host reports which jobs it selected while holding its wake lock. A
/// verified running job is armed; an unverified job is reported but never
/// armed; and a verified job that settled before the host selected it is
/// reported as settled instead of armed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WakeOutcome {
    /// At least one verified running job or agent has a wake armed. `settled` and
    /// `unverified` carry the other jobs the selection observed.
    Armed {
        jobs: Vec<String>,
        agents: Vec<String>,
        settled: Vec<Record>,
        unverified: Vec<BackgroundUnverified>,
    },
    /// No wake was armed because every verified selected job had stopped by
    /// the time the host selected it.
    Settled {
        jobs: Vec<Record>,
        unverified: Vec<BackgroundUnverified>,
    },
    /// The one agent the request named had already ended.
    AgentEnded(AgentState),
    /// There was no running or unverified job to report among the kind asked for.
    NothingRunning(Option<BackgroundKind>),
}

/// Which part of a log to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LogSelection {
    /// The last `n` lines.
    Tail(usize),
    /// Every byte from byte offset `source`.
    From(u64),
}

/// The session-owned paths and background service a command or hook operates on.
#[derive(Clone)]
pub(crate) struct Host {
    plugin_dir: Option<PathBuf>,
    session_dir: Option<PathBuf>,
    background: Option<Arc<dyn BackgroundProcesses>>,
}

impl Host {
    pub(crate) fn new(
        plugin_dir: Option<PathBuf>,
        session_dir: Option<PathBuf>,
        background: Option<Arc<dyn BackgroundProcesses>>,
    ) -> Self {
        let session_dir = session_dir.or_else(|| {
            plugin_dir
                .as_ref()
                .and_then(|dir| dir.parent())
                .and_then(|dir| dir.parent())
                .map(Path::to_path_buf)
        });
        Self {
            plugin_dir,
            session_dir,
            background,
        }
    }

    pub(crate) fn for_session(session: &dyn SessionOps) -> Self {
        let session_dir = session.dir();
        let plugin_dir = session
            .plugin_dir(PLUGIN_ID)
            .or_else(|| session_dir.as_ref().map(|dir| plugin_state_dir(dir)));
        Self::new(plugin_dir, session_dir, session.background())
    }

    pub(crate) fn from_ctx(ctx: &SessionCtx) -> Self {
        let Some(plugin_dir) = ctx.plugin_dir() else {
            return Self::new(None, None, None);
        };
        let session = ctx.session();
        let session_dir = session
            .as_ref()
            .and_then(|session| session.dir())
            .or_else(|| {
                plugin_dir
                    .parent()
                    .and_then(|dir| dir.parent())
                    .map(Path::to_path_buf)
            });
        let background = session.and_then(|session| session.background());
        Self::new(Some(plugin_dir), session_dir, background)
    }

    pub(crate) fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        self.background.clone()
    }

    pub(crate) fn metadata_dir(&self) -> Option<&Path> {
        self.plugin_dir.as_deref()
    }

    fn jobs_dir(&self) -> Option<PathBuf> {
        self.session_dir.as_ref().map(|dir| dir.join(JOBS_DIR))
    }

    fn guard_dir(&self) -> Option<PathBuf> {
        self.jobs_dir().map(|dir| dir.join(SESSION_RUN_DIR))
    }

    pub(crate) fn guard_path(&self, id: &str) -> Option<PathBuf> {
        self.guard_dir().map(|dir| dir.join(format!("{id}.guard")))
    }

    fn default_log_path(&self, id: &str) -> Option<PathBuf> {
        self.jobs_dir().map(|dir| dir.join(format!("{id}.log")))
    }

    pub(crate) fn log_path(&self, id: &str, host_log: Option<&Path>) -> Option<PathBuf> {
        host_log
            .filter(|path| !path.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| self.default_log_path(id))
    }

    fn guard_exists(&self, id: &str) -> bool {
        self.guard_path(id)
            .is_some_and(|path| fs::symlink_metadata(path).is_ok())
    }
}

fn plugin_state_dir(session_dir: &Path) -> PathBuf {
    session_dir.join(PLUGIN_STATE_DIR).join(PLUGIN_ID)
}

fn unavailable() -> Error {
    Error::Invalid("background jobs are unavailable in this session".to_owned())
}

fn unknown(id: &str) -> Error {
    Error::Invalid(format!("unknown background job {id}"))
}

async fn in_store<T, F>(work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> io::Result<T> + Send + 'static,
{
    let joined = tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Other(format!("background job store task failed: {error}")))?;
    joined.map_err(|error| Error::Other(format!("background job store failed: {error}")))
}

async fn load_record(host: &Host, id: &str) -> Result<Record> {
    if !safe_id(id) {
        return Err(unknown(id));
    }
    let dir = host.metadata_dir().ok_or_else(unavailable)?.to_path_buf();
    let wanted = id.to_owned();
    let found = in_store(move || read_record(&dir, &wanted)).await?;
    found.ok_or_else(|| unknown(id))
}

async fn load_all(host: &Host) -> Result<Vec<Record>> {
    let Some(dir) = host.metadata_dir().map(Path::to_path_buf) else {
        return Ok(Vec::new());
    };
    in_store(move || read_all_records(&dir)).await
}

async fn persist(host: &Host, record: &Record) -> Result<()> {
    let dir = host.metadata_dir().ok_or_else(unavailable)?.to_path_buf();
    let record = record.clone();
    let id = record.id.clone();
    let written = in_store(move || write_record_atomic(&dir, &record)).await;
    written.map_err(|error| {
        Error::Other(format!(
            "could not write background job {id} metadata: {error}"
        ))
    })
}

fn read_record(dir: &Path, id: &str) -> io::Result<Option<Record>> {
    if !safe_id(id) {
        return Ok(None);
    }
    let path = dir.join(format!("{id}.json"));
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let record: Record = serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if record.id != id || !safe_id(&record.id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the stored job id does not match its file name",
        ));
    }
    Ok(Some(record))
}

fn read_all_records(dir: &Path) -> io::Result<Vec<Record>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut records = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !safe_id(stem) {
            continue;
        }
        let Ok(Some(record)) = read_record_from_path(&path, stem) else {
            continue;
        };
        records.push(record);
    }
    sort_records(&mut records);
    Ok(records)
}

fn read_record_from_path(path: &Path, expected_id: &str) -> io::Result<Option<Record>> {
    let bytes = fs::read(path)?;
    let Ok(record) = serde_json::from_slice::<Record>(&bytes) else {
        return Ok(None);
    };
    if record.id != expected_id || !safe_id(&record.id) {
        return Ok(None);
    }
    Ok(Some(record))
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    if !dir.is_dir() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_record_atomic(dir: &Path, record: &Record) -> io::Result<()> {
    create_private_dir(dir)?;
    let target = dir.join(format!("{}.json", record.id));
    let bytes = serde_json::to_vec(record)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temporary = dir.join(format!(
        ".{}.{}.{}.tmp",
        record.id,
        std::process::id(),
        sequence
    ));
    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn remove_file(path: &Path, what: &str, problems: &mut Vec<String>) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => problems.push(format!("could not remove background job {what}: {error}")),
    }
}

async fn host_status(host: &Host, id: &str) -> Option<BackgroundStatus> {
    match &host.background {
        Some(background) => background.status(id).await,
        None => None,
    }
}

fn apply_status(record: &mut Record, status: BackgroundStatus, now: u64) {
    record.truncated = status.truncated;
    if status.started_at_ms != 0 {
        record.started_at_ms = status.started_at_ms;
    }
    match status.state {
        BackgroundState::Running => {
            record.status = JobStatus::Running;
            record.exit_code = None;
            record.signal = None;
            record.ended_at_ms = None;
            record.unverified = status.unverified;
        }
        BackgroundState::Exited(exit) => {
            record.status = JobStatus::Exited;
            record.exit_code = exit.code;
            record.signal = exit.signal;
            record.ended_at_ms = status.ended_at_ms.or(record.ended_at_ms).or(Some(now));
            record.unverified = status.unverified;
        }
        BackgroundState::Killed(exit) => {
            record.status = JobStatus::Killed;
            record.exit_code = exit.code;
            record.signal = exit.signal;
            record.ended_at_ms = status.ended_at_ms.or(record.ended_at_ms).or(Some(now));
            record.unverified = status.unverified;
        }
        _ => {}
    }
}

fn resolve(
    mut record: Record,
    status: Option<BackgroundStatus>,
    guard_exists: bool,
    now: u64,
) -> (Record, bool) {
    let before = record.clone();
    match status {
        Some(status) => apply_status(&mut record, status, now),
        None => match record.status {
            JobStatus::Running => {
                if guard_exists {
                    record.unverified = Some(
                        "the session host has no live process for this job; its guard remains"
                            .to_owned(),
                    );
                } else {
                    record.status = JobStatus::Killed;
                    record.exit_code = None;
                    record.signal = Some(9);
                    record.ended_at_ms = Some(now);
                    record.unverified = None;
                }
            }
            JobStatus::Exited | JobStatus::Killed => {}
        },
    }
    let changed = record != before;
    (record, changed)
}

pub(crate) fn natural_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let key = |id: &str| id.parse::<u64>().ok();
    match (key(left), key(right)) {
        (Some(a), Some(b)) => a.cmp(&b).then_with(|| left.cmp(right)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left.cmp(right),
    }
}

fn sort_records(records: &mut [Record]) {
    records.sort_by(|left, right| natural_cmp(&left.id, &right.id));
}

fn sort_rows(rows: &mut [(Record, Option<PathBuf>)]) {
    rows.sort_by(|left, right| natural_cmp(&left.0.id, &right.0.id));
}

async fn refresh_with_paths_locked(host: &Host) -> Result<Vec<(Record, Option<PathBuf>)>> {
    let now = now_ms();
    let mut rows = Vec::new();
    for record in load_all(host).await? {
        let status = host_status(host, &record.id).await;
        let log = host.log_path(
            &record.id,
            status.as_ref().map(|status| status.log.as_path()),
        );
        let guard_exists = host.guard_exists(&record.id);
        let (record, changed) = resolve(record, status, guard_exists, now);
        if changed {
            persist(host, &record).await?;
        }
        rows.push((record, log));
    }
    sort_rows(&mut rows);
    Ok(rows)
}

async fn get_locked(host: &Host, id: &str) -> Result<(Record, Option<PathBuf>)> {
    let record = load_record(host, id).await?;
    let status = host_status(host, &record.id).await;
    let log = host.log_path(
        &record.id,
        status.as_ref().map(|status| status.log.as_path()),
    );
    let guard_exists = host.guard_exists(id);
    let (record, changed) = resolve(record, status, guard_exists, now_ms());
    if changed {
        persist(host, &record).await?;
    }
    Ok((record, log))
}

async fn sync_after(host: &Host, id: &str) -> Result<Record> {
    let _guard = store_lock().lock().await;
    let (record, _) = get_locked(host, id).await?;
    Ok(record)
}

/// The highest number a record in `dir` is filed under. A record that cannot be read
/// still counts, or the next job would be written over it.
fn highest_recorded(dir: &Path) -> io::Result<u64> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut highest = 0;
    for entry in entries {
        let number = entry?
            .file_name()
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|id| id.parse().ok());
        highest = highest.max(number.unwrap_or(0));
    }
    Ok(highest)
}

fn record_from_status(
    id: String,
    name: Option<&str>,
    argv: &[String],
    status: &BackgroundStatus,
    now: u64,
) -> Record {
    let started_at_ms = if status.started_at_ms != 0 {
        status.started_at_ms
    } else {
        now
    };
    let (job_status, exit_code, signal) = match status.state {
        BackgroundState::Running => (JobStatus::Running, None, None),
        BackgroundState::Exited(exit) => (JobStatus::Exited, exit.code, exit.signal),
        BackgroundState::Killed(exit) => (JobStatus::Killed, exit.code, exit.signal),
        _ => (JobStatus::Running, None, None),
    };
    let ended_at_ms = status
        .ended_at_ms
        .or_else(|| (!job_status.is_running()).then_some(now));
    Record {
        id,
        name: name.map(str::to_owned),
        argv: argv.to_vec(),
        started_at_ms,
        ended_at_ms,
        status: job_status,
        truncated: status.truncated,
        exit_code,
        signal,
        unverified: status.unverified.clone(),
    }
}

async fn cleanup_started(
    host: &Host,
    background: &Arc<dyn BackgroundProcesses>,
    id: &str,
) -> Option<String> {
    let mut problems = Vec::new();
    let mut after = background.status(id).await;
    if let Some(status) = &after
        && (status.state.is_running() || status.unverified.is_some())
    {
        match background.kill(id).await {
            Ok(stopped) => after = Some(stopped),
            Err(error) => {
                problems.push(error.to_string());
                after = background.status(id).await;
            }
        }
    }
    let guard_left = after.is_none()
        && host
            .guard_path(id)
            .is_some_and(|path| fs::symlink_metadata(path).is_ok());
    let settled = !guard_left
        && after
            .as_ref()
            .is_none_or(|status| !status.state.is_running() && status.unverified.is_none());
    if let Some(dir) = host.metadata_dir() {
        remove_file(&dir.join(format!("{id}.json")), "metadata", &mut problems);
    }
    if settled {
        if let Some(log) = host.log_path(id, after.as_ref().map(|status| status.log.as_path())) {
            remove_file(&log, "log", &mut problems);
        }
        if let Some(guard) = host.guard_path(id) {
            remove_file(&guard, "guard", &mut problems);
        }
    } else {
        problems.push(
            "the job's guard could not be verified as stopped, so it was left in place".to_owned(),
        );
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

/// Start one job for the call `origin` and record it.
pub(crate) async fn start(
    host: &Host,
    argv: &[String],
    name: Option<&str>,
    cwd: &Path,
    origin: Option<CallId>,
    log_cap: u64,
) -> Result<Record> {
    if argv.is_empty() {
        return Err(Error::Invalid(
            "a background job needs a command to run".to_owned(),
        ));
    }
    let background = host.background().ok_or_else(unavailable)?;
    let dir = host.metadata_dir().ok_or_else(unavailable)?.to_path_buf();
    let _guard = store_lock().lock().await;
    background.set_log_cap(log_cap);
    let highest = in_store(move || highest_recorded(&dir)).await?;
    let id = background.next_id(highest).await?;
    let job = BackgroundStart::new(&id, argv.to_vec(), cwd).with_origin(origin);
    let status = match background.start_for(&job).await {
        Ok(status) => status,
        Err(error) => {
            let cleanup = cleanup_started(host, &background, &id).await;
            return Err(match cleanup {
                Some(problem) => Error::Process(format!("{error}; cleanup: {problem}")),
                None => error,
            });
        }
    };
    let record = record_from_status(id.clone(), name, argv, &status, now_ms());
    match persist(host, &record).await {
        Ok(()) => Ok(record),
        Err(write_error) => {
            let cleanup = cleanup_started(host, &background, &id).await;
            let message = match cleanup {
                Some(problem) => format!("{write_error}; cleanup: {problem}"),
                None => write_error.to_string(),
            };
            Err(Error::Process(message))
        }
    }
}

/// Reconcile every record and report each job's log size.
pub(crate) async fn list(host: &Host) -> Result<Vec<Listed>> {
    let rows = {
        let _guard = store_lock().lock().await;
        refresh_with_paths_locked(host).await?
    };
    tokio::task::spawn_blocking(move || {
        rows.into_iter()
            .map(|(record, log)| Listed {
                record,
                log_bytes: log
                    .as_deref()
                    .and_then(|log| fs::metadata(log).ok())
                    .map_or(0, |metadata| metadata.len()),
                log,
            })
            .collect()
    })
    .await
    .map_err(|error| Error::Other(format!("background job log scan failed: {error}")))
}

/// Reconcile every record without reporting log sizes.
pub(crate) async fn refresh(host: &Host) -> Result<Vec<Record>> {
    let _guard = store_lock().lock().await;
    let rows = refresh_with_paths_locked(host).await?;
    Ok(rows.into_iter().map(|(record, _)| record).collect())
}

/// Read a job's log, safe-rendered and redacted.
pub(crate) async fn logs(
    host: &Host,
    id: &str,
    selection: LogSelection,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> Result<String> {
    let (_record, log) = {
        let _guard = store_lock().lock().await;
        get_locked(host, id).await?
    };
    let path = log.unwrap_or_default();
    let read = in_store(move || read_log_selection(&path, selection)).await?;
    match read {
        LogSelectionRead::Selected {
            bytes,
            selected_start,
        } => {
            let (context, selected) = bytes.split_at(selected_start);
            Ok(render_redacted_log(context, selected, redact))
        }
        LogSelectionRead::PastEnd(len) => {
            let offset = match selection {
                LogSelection::From(offset) => offset,
                LogSelection::Tail(_) => 0,
            };
            Err(Error::Invalid(format!(
                "--from {offset} is past the end of the log ({len} bytes)"
            )))
        }
    }
}

/// Read part of the log at `path`, safe-rendered and redacted, on this thread. A log that
/// is not there is empty.
pub(crate) fn read_log(
    path: &Path,
    selection: LogSelection,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> io::Result<String> {
    Ok(match read_log_selection(path, selection)? {
        LogSelectionRead::Selected {
            bytes,
            selected_start,
        } => {
            let (context, selected) = bytes.split_at(selected_start);
            render_redacted_log(context, selected, redact)
        }
        LogSelectionRead::PastEnd(_) => String::new(),
    })
}

const LOG_CONTEXT_BYTES: u64 = 64 * 1024;
const TAIL_SCAN_BYTES: usize = 64 * 1024;

enum LogSelectionRead {
    Selected {
        bytes: Vec<u8>,
        selected_start: usize,
    },
    PastEnd(u64),
}

fn read_log_selection(path: &Path, selection: LogSelection) -> io::Result<LogSelectionRead> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(match selection {
                LogSelection::From(offset) if offset > 0 => LogSelectionRead::PastEnd(0),
                _ => LogSelectionRead::Selected {
                    bytes: Vec::new(),
                    selected_start: 0,
                },
            });
        }
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let raw_start = match selection {
        LogSelection::Tail(lines) => tail_start(&mut file, len, lines)?,
        LogSelection::From(offset) => {
            if offset > len {
                return Ok(LogSelectionRead::PastEnd(len));
            }
            offset
        }
    };
    let context_start = raw_start.saturating_sub(LOG_CONTEXT_BYTES);
    file.seek(SeekFrom::Start(context_start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let selected_start = usize::try_from(raw_start.saturating_sub(context_start))
        .unwrap_or(bytes.len())
        .min(bytes.len());
    Ok(LogSelectionRead::Selected {
        bytes,
        selected_start,
    })
}

fn tail_start(file: &mut File, len: u64, lines: usize) -> io::Result<u64> {
    if len == 0 || lines == 0 {
        return Ok(len);
    }
    file.seek(SeekFrom::Start(len - 1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    let trailing_newline = usize::from(last[0] == b'\n');
    let Some(mut remaining) = lines.checked_add(trailing_newline) else {
        return Ok(0);
    };
    let mut buffer = vec![0u8; TAIL_SCAN_BYTES];
    let mut end = len;
    while end > 0 {
        let chunk = usize::try_from(end.min(buffer.len() as u64)).unwrap_or(buffer.len());
        let start = end - chunk as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buffer[..chunk])?;
        for index in (0..chunk).rev() {
            if buffer[index] == b'\n' {
                remaining -= 1;
                if remaining == 0 {
                    return Ok(start + index as u64 + 1);
                }
            }
        }
        end = start;
    }
    Ok(0)
}

fn render_redacted_log(
    context: &[u8],
    selected: &[u8],
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> String {
    let selected_text = String::from_utf8_lossy(selected);
    if context.is_empty() {
        return redact(&without_escapes(&selected_text));
    }
    let context_text = String::from_utf8_lossy(context);
    let selected_redacted = redact(&without_escapes(&selected_text));
    let context_redacted = redact(&without_escapes(&context_text));
    let combined_source = format!("{context_text}{selected_text}");
    let combined_redacted = redact(&without_escapes(&combined_source));
    if combined_redacted == format!("{context_redacted}{selected_redacted}") {
        return selected_redacted;
    }
    // A value the redactor knows (or an escape sequence) spanned the boundary
    // between context and selection. Return the redacted combined text only
    // from the first byte where it differs from redacting the context alone,
    // so no context bytes leak forward and no selected fragment of a secret is
    // exposed on its own.
    let prefix = common_prefix_len(&combined_redacted, &context_redacted);
    combined_redacted[prefix..].to_owned()
}

fn common_prefix_len(left: &str, right: &str) -> usize {
    let mut length = 0;
    for ((offset, a), (_, b)) in left.char_indices().zip(right.char_indices()) {
        if a != b {
            break;
        }
        length = offset + a.len_utf8();
    }
    length
}

/// Arm a non-blocking wake for the selected jobs.
///
/// This returns as soon as the host has armed its watch. The session wakes the
/// agent with a new turn when the selected jobs settle; a job that already
/// settled is returned here instead of arming a wake just for it. Unverified
/// jobs are reported in the outcome but never armed.
pub(crate) async fn wake(host: &Host, selector: BackgroundWake) -> Result<WakeOutcome> {
    match &selector {
        BackgroundWake::Job(id) => {
            let agent = agents::list(host)
                .into_iter()
                .find(|(agent, _)| agent.id == *id);
            if let Some((_, state)) = agent {
                return wake_agent(host, id, state).await;
            }
            let record = {
                let _guard = store_lock().lock().await;
                get_locked(host, id).await?.0
            };
            if let Some(reason) = &record.unverified {
                return Err(unverified_wake_error(&[BackgroundUnverified::new(
                    id.clone(),
                    reason.clone(),
                )]));
            }
            if !record.status.is_running() {
                // Printing how it ended is telling it, so no other wake has to.
                if let Some(background) = host.background() {
                    let _ = background.wake_entries(selector.clone()).await;
                }
                return Ok(WakeOutcome::Settled {
                    jobs: vec![record],
                    unverified: Vec::new(),
                });
            }
            let Some(background) = host.background() else {
                return Err(Error::Invalid(format!(
                    "background job {id} has no live session host to wake on"
                )));
            };
            let (report, _) = arm(&background, selector.clone()).await?;
            let mut armed = Vec::new();
            let mut settled = Vec::new();
            let mut unverified = Vec::new();
            for (reported_id, status) in report {
                if let Some(reason) = status.unverified {
                    push_unverified(
                        &mut unverified,
                        BackgroundUnverified::new(reported_id, reason),
                    );
                } else if status.state.is_running() {
                    armed.push(reported_id);
                } else {
                    let current = sync_after(host, &reported_id).await?;
                    collect_settled(&reported_id, current, &mut settled, &mut unverified)?;
                }
            }
            // If the host reported no entry for a job we saw running, do not
            // claim a watch was armed. Reconcile it: a job that settled in the
            // race is returned as settled; anything still running is refused.
            if !armed.iter().any(|job| job == id)
                && !settled.iter().any(|record| record.id == *id)
                && unverified.is_empty()
            {
                let current = sync_after(host, id).await?;
                if current.unverified.is_some() || !current.status.is_running() {
                    collect_settled(id, current, &mut settled, &mut unverified)?;
                } else if settled.is_empty() {
                    return Err(Error::Process(format!(
                        "background job {id} is still running but the session host did not arm a wake for it"
                    )));
                }
            }
            if !armed.is_empty() {
                return Ok(WakeOutcome::Armed {
                    jobs: armed,
                    agents: Vec::new(),
                    settled,
                    unverified,
                });
            }
            if settled.is_empty() {
                if unverified.is_empty() {
                    return Ok(WakeOutcome::NothingRunning(None));
                }
                return Err(unverified_wake_error(&unverified));
            }
            Ok(WakeOutcome::Settled {
                jobs: settled,
                unverified,
            })
        }
        BackgroundWake::All
        | BackgroundWake::Any
        | BackgroundWake::AllOf(_)
        | BackgroundWake::AnyOf(_) => {
            let only = match &selector {
                BackgroundWake::AllOf(kind) | BackgroundWake::AnyOf(kind) => Some(*kind),
                _ => None,
            };
            let records = if only == Some(BackgroundKind::Agent) {
                Vec::new()
            } else {
                refresh(host).await?
            };
            let agent_live = only != Some(BackgroundKind::Command)
                && agents::list(host).iter().any(|(_, state)| state.is_live());
            let mut running = Vec::new();
            let mut listed_unverified = Vec::new();
            for record in &records {
                if let Some(reason) = &record.unverified {
                    push_unverified(
                        &mut listed_unverified,
                        BackgroundUnverified::new(record.id.clone(), reason.clone()),
                    );
                } else if record.status.is_running() {
                    running.push(record.id.clone());
                }
            }
            if running.is_empty() && !agent_live {
                if !listed_unverified.is_empty() {
                    return Err(unverified_wake_error(&listed_unverified));
                }
                return Ok(WakeOutcome::NothingRunning(only));
            }
            let Some(background) = host.background() else {
                return Err(Error::Invalid(
                    "background jobs have no live session host to wake on".to_owned(),
                ));
            };
            let (report, selected) = arm(&background, selector.clone()).await?;
            // One that ended before the host selected it is left out: its answer
            // reaches the session without a wake.
            let agents: Vec<String> = selected
                .into_iter()
                .filter(|(_, state)| state.is_live())
                .map(|(id, _)| id)
                .collect();
            let mut armed = Vec::new();
            let mut settled = Vec::new();
            let mut unverified: Vec<BackgroundUnverified> = Vec::new();
            let mut reported = BTreeSet::new();
            for (id, status) in report {
                reported.insert(id.clone());
                if let Some(reason) = status.unverified {
                    push_unverified(&mut unverified, BackgroundUnverified::new(id, reason));
                } else if status.state.is_running() {
                    armed.push(id);
                } else {
                    let current = sync_after(host, &id).await?;
                    collect_settled(&id, current, &mut settled, &mut unverified)?;
                }
            }
            for record in &records {
                if reported.contains(&record.id) {
                    continue;
                }
                if !record.status.is_running() && record.unverified.is_none() {
                    continue;
                }
                // A job listed as running that the host did not report
                // settled during the race. Reconcile before reporting it.
                let current = sync_after(host, &record.id).await?;
                collect_settled(&record.id, current, &mut settled, &mut unverified)?;
            }
            sort_unverified(&mut unverified);
            sort_records(&mut settled);
            if !armed.is_empty() || !agents.is_empty() {
                armed.sort_by(|a, b| natural_cmp(a, b));
                return Ok(WakeOutcome::Armed {
                    jobs: armed,
                    agents,
                    settled,
                    unverified,
                });
            }
            if settled.is_empty() {
                if unverified.is_empty() {
                    return Ok(WakeOutcome::NothingRunning(only));
                }
                return Err(unverified_wake_error(&unverified));
            }
            Ok(WakeOutcome::Settled {
                jobs: settled,
                unverified,
            })
        }
        _ => Err(Error::Invalid(
            "unsupported background wake selector".to_owned(),
        )),
    }
}

/// Arm a wake for agent `id`, which stands as `state`.
async fn wake_agent(host: &Host, id: &str, state: AgentState) -> Result<WakeOutcome> {
    if !state.is_live() {
        return Ok(WakeOutcome::AgentEnded(state));
    }
    let background = host.background().ok_or_else(unavailable)?;
    let (_, selected) = arm(&background, BackgroundWake::Job(id.to_owned())).await?;
    match selected.into_iter().find(|(agent, _)| agent == id) {
        Some((_, state)) if !state.is_live() => Ok(WakeOutcome::AgentEnded(state)),
        Some((id, _)) => Ok(WakeOutcome::Armed {
            jobs: Vec::new(),
            agents: vec![id],
            settled: Vec::new(),
            unverified: Vec::new(),
        }),
        None => Err(Error::Process(format!(
            "agent {id} is still running but the session host did not arm a wake for it"
        ))),
    }
}

type Selected = (Vec<(String, BackgroundStatus)>, Vec<(String, AgentState)>);

/// Arm the wake, and part what the host selected into processes and agents.
async fn arm(
    background: &Arc<dyn BackgroundProcesses>,
    selector: BackgroundWake,
) -> Result<Selected> {
    let mut jobs = Vec::new();
    let mut agents = Vec::new();
    for entry in background.wake_entries(selector).await? {
        match entry.state {
            BackgroundEntryState::Command(status) => jobs.push((entry.id, status)),
            BackgroundEntryState::Agent(state) => agents.push((entry.id, state)),
            _ => {}
        }
    }
    Ok((jobs, agents))
}

fn collect_settled(
    id: &str,
    current: Record,
    settled: &mut Vec<Record>,
    unverified: &mut Vec<BackgroundUnverified>,
) -> Result<()> {
    if let Some(reason) = &current.unverified {
        push_unverified(
            unverified,
            BackgroundUnverified::new(current.id.clone(), reason.clone()),
        );
        return Ok(());
    }
    if current.status.is_running() {
        return Err(Error::Process(format!(
            "background job {id} is still running but the session host did not arm a wake for it"
        )));
    }
    if !settled.iter().any(|record| record.id == current.id) {
        settled.push(current);
    }
    Ok(())
}

fn push_unverified(list: &mut Vec<BackgroundUnverified>, item: BackgroundUnverified) {
    if let Some(existing) = list.iter_mut().find(|entry| entry.id == item.id) {
        *existing = item;
    } else {
        list.push(item);
    }
}

fn sort_unverified(items: &mut [BackgroundUnverified]) {
    items.sort_by(|left, right| natural_cmp(&left.id, &right.id));
}

fn unverified_wake_error(items: &[BackgroundUnverified]) -> Error {
    let details = items
        .iter()
        .map(|item| {
            if item.reason.is_empty() {
                item.id.to_string()
            } else {
                format!("{} ({})", item.id, item.reason)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    Error::Process(format!(
        "the running background jobs are unverified and cannot be woken on: {details}"
    ))
}

/// Stop a job and return its terminal record. `origin` is the `bash` call that
/// asked, so the host knows whether the model did.
pub(crate) async fn kill(host: &Host, id: &str, origin: Option<&CallId>) -> Result<Record> {
    let record = {
        let _guard = store_lock().lock().await;
        get_locked(host, id).await?.0
    };
    let kill = BackgroundKill::new(id).with_origin(origin.cloned());
    if !record.status.is_running() && record.unverified.is_none() {
        // Printing how it ended is telling it, which the host has to hear of. A job
        // from an earlier run of the session is one it no longer holds.
        if let Some(background) = host.background() {
            let _ = background.kill_for(&kill).await;
        }
        return Ok(record);
    }
    let Some(background) = host.background() else {
        let problem = record
            .unverified
            .as_deref()
            .unwrap_or("background jobs are unavailable in this session");
        return Err(Error::Process(format!(
            "background job {id} could not be killed: {problem}"
        )));
    };
    match background.kill_for(&kill).await {
        Ok(_) => sync_after(host, id).await,
        Err(error) => {
            let _ = sync_after(host, id).await;
            Err(error)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
