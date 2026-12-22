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
    BackgroundProcesses, BackgroundState, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    Error, Result, SessionCtx, SessionHandle, without_escapes,
};
use tokio::sync::Mutex;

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
}

/// What a non-blocking `job wake` request did.
///
/// The host reports which jobs it selected while holding its wake lock. A
/// verified running job is armed; an unverified job is reported but never
/// armed; and a verified job that settled before the host selected it is
/// reported as settled instead of armed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WakeOutcome {
    /// At least one verified running job has a wake armed. `settled` and
    /// `unverified` carry the other jobs the selection observed.
    Armed {
        jobs: Vec<String>,
        settled: Vec<Record>,
        unverified: Vec<BackgroundUnverified>,
    },
    /// No wake was armed because every verified selected job had stopped by
    /// the time the host selected it.
    Settled {
        jobs: Vec<Record>,
        unverified: Vec<BackgroundUnverified>,
    },
    /// There was no running or unverified job to report.
    NothingRunning,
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

    pub(crate) fn for_session(session: &dyn SessionHandle) -> Self {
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
        self.session_dir.as_ref().map(|dir| dir.join("jobs"))
    }

    fn guard_dir(&self) -> Option<PathBuf> {
        self.jobs_dir().map(|dir| dir.join("run"))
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
    session_dir.join("plugins").join(PLUGIN_ID)
}

fn unavailable() -> Error {
    Error::Invalid("background jobs are unavailable in this session".to_owned())
}

fn unknown(id: &str) -> Error {
    Error::Invalid(format!("unknown background job `{id}`"))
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
            "could not write background job `{id}` metadata: {error}"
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

fn natural_cmp(left: &str, right: &str) -> std::cmp::Ordering {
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

fn scan_ids(dir: Option<&Path>, extension: &str, out: &mut BTreeSet<String>) -> io::Result<()> {
    let Some(dir) = dir else {
        return Ok(());
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some(extension) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if safe_id(stem) {
            out.insert(stem.to_owned());
        }
    }
    Ok(())
}

fn occupied_ids(host: &Host) -> io::Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    scan_ids(host.metadata_dir(), "json", &mut out)?;
    scan_ids(host.jobs_dir().as_deref(), "log", &mut out)?;
    scan_ids(host.guard_dir().as_deref(), "guard", &mut out)?;
    Ok(out)
}

async fn allocate_id(host: &Host, background: &Arc<dyn BackgroundProcesses>) -> Result<String> {
    let occupied = {
        let host = host.clone();
        in_store(move || occupied_ids(&host)).await?
    };
    let highest = occupied
        .iter()
        .filter_map(|id| id.parse::<u64>().ok())
        .chain(
            background
                .active_ids()
                .into_iter()
                .filter_map(|id| id.parse::<u64>().ok()),
        )
        .chain(
            background
                .unverified()
                .into_iter()
                .filter_map(|job| job.id.parse::<u64>().ok()),
        )
        .max()
        .unwrap_or(0);
    let mut number = highest
        .checked_add(1)
        .ok_or_else(|| Error::Other("background job id space is exhausted".to_owned()))?;
    loop {
        let candidate = number.to_string();
        if !occupied.contains(&candidate) && background.status(&candidate).await.is_none() {
            return Ok(candidate);
        }
        number = number
            .checked_add(1)
            .ok_or_else(|| Error::Other("background job id space is exhausted".to_owned()))?;
    }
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

/// Start one job and record it.
pub(crate) async fn start(
    host: &Host,
    argv: &[String],
    name: Option<&str>,
    cwd: &Path,
    log_cap: u64,
) -> Result<Record> {
    if argv.is_empty() {
        return Err(Error::Invalid(
            "a background job needs a command to run".to_owned(),
        ));
    }
    let background = host.background().ok_or_else(unavailable)?;
    if host.metadata_dir().is_none() {
        return Err(unavailable());
    }
    let _guard = store_lock().lock().await;
    background.set_log_cap(log_cap);
    let id = allocate_id(host, &background).await?;
    let status = match background.start(&id, argv, cwd).await {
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
    let paths: Vec<Option<PathBuf>> = rows.iter().map(|(_, path)| path.clone()).collect();
    let sizes = tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|path| {
                path.and_then(|path| fs::metadata(path).ok())
                    .map_or(0, |metadata| metadata.len())
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|error| Error::Other(format!("background job log scan failed: {error}")))?;
    Ok(rows
        .into_iter()
        .zip(sizes)
        .map(|((record, _), log_bytes)| Listed { record, log_bytes })
        .collect())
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
            let record = {
                let _guard = store_lock().lock().await;
                get_locked(host, id).await?.0
            };
            if let Some(reason) = &record.unverified {
                return Err(unverified_wake_error(&[BackgroundUnverified {
                    id: id.clone(),
                    reason: reason.clone(),
                }]));
            }
            if !record.status.is_running() {
                return Ok(WakeOutcome::Settled {
                    jobs: vec![record],
                    unverified: Vec::new(),
                });
            }
            let Some(background) = host.background() else {
                return Err(Error::Invalid(format!(
                    "background job `{id}` has no live session host to wake on"
                )));
            };
            let report = background
                .wake_with_outcome(BackgroundWake::Job(id.clone()))
                .await?;
            let mut armed = Vec::new();
            let mut settled = Vec::new();
            let mut unverified = Vec::new();
            for (reported_id, status) in report {
                if let Some(reason) = status.unverified {
                    push_unverified(
                        &mut unverified,
                        BackgroundUnverified {
                            id: reported_id,
                            reason,
                        },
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
                        "background job `{id}` is still running but the session host did not arm a wake for it"
                    )));
                }
            }
            if !armed.is_empty() {
                return Ok(WakeOutcome::Armed {
                    jobs: armed,
                    settled,
                    unverified,
                });
            }
            if settled.is_empty() {
                if unverified.is_empty() {
                    return Ok(WakeOutcome::NothingRunning);
                }
                return Err(unverified_wake_error(&unverified));
            }
            Ok(WakeOutcome::Settled {
                jobs: settled,
                unverified,
            })
        }
        BackgroundWake::All | BackgroundWake::Any => {
            let listed = list(host).await?;
            let records: Vec<Record> = listed.into_iter().map(|listing| listing.record).collect();
            let mut running = Vec::new();
            let mut listed_unverified = Vec::new();
            for record in &records {
                if let Some(reason) = &record.unverified {
                    push_unverified(
                        &mut listed_unverified,
                        BackgroundUnverified {
                            id: record.id.clone(),
                            reason: reason.clone(),
                        },
                    );
                } else if record.status.is_running() {
                    running.push(record.id.clone());
                }
            }
            if running.is_empty() {
                if !listed_unverified.is_empty() {
                    return Err(unverified_wake_error(&listed_unverified));
                }
                return Ok(WakeOutcome::NothingRunning);
            }
            let Some(background) = host.background() else {
                return Err(Error::Invalid(
                    "background jobs have no live session host to wake on".to_owned(),
                ));
            };
            let report = background.wake_with_outcome(selector.clone()).await?;
            let mut armed = Vec::new();
            let mut settled = Vec::new();
            let mut unverified: Vec<BackgroundUnverified> = Vec::new();
            let mut reported = BTreeSet::new();
            for (id, status) in report {
                reported.insert(id.clone());
                if let Some(reason) = status.unverified {
                    push_unverified(&mut unverified, BackgroundUnverified { id, reason });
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
            if !armed.is_empty() {
                armed.sort_by(|a, b| natural_cmp(a, b));
                return Ok(WakeOutcome::Armed {
                    jobs: armed,
                    settled,
                    unverified,
                });
            }
            if settled.is_empty() {
                if unverified.is_empty() {
                    return Ok(WakeOutcome::NothingRunning);
                }
                return Err(unverified_wake_error(&unverified));
            }
            Ok(WakeOutcome::Settled {
                jobs: settled,
                unverified,
            })
        }
    }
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
            BackgroundUnverified {
                id: current.id.clone(),
                reason: reason.clone(),
            },
        );
        return Ok(());
    }
    if current.status.is_running() {
        return Err(Error::Process(format!(
            "background job `{id}` is still running but the session host did not arm a wake for it"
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
                format!("`{}`", item.id)
            } else {
                format!("`{}` ({})", item.id, item.reason)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    Error::Process(format!(
        "the running background jobs are unverified and cannot be woken on: {details}"
    ))
}

/// Stop a job and return its terminal record.
pub(crate) async fn kill(host: &Host, id: &str) -> Result<Record> {
    let record = {
        let _guard = store_lock().lock().await;
        get_locked(host, id).await?.0
    };
    if !record.status.is_running() && record.unverified.is_none() {
        return Ok(record);
    }
    let Some(background) = host.background() else {
        let problem = record
            .unverified
            .as_deref()
            .unwrap_or("background jobs are unavailable in this session");
        return Err(Error::Process(format!(
            "background job `{id}` could not be killed: {problem}"
        )));
    };
    match background.kill(id).await {
        Ok(_) => sync_after(host, id).await,
        Err(error) => {
            let _ = sync_after(host, id).await;
            Err(error)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use servo_agent_sdk::{BackgroundWakeEvent, BackgroundWakeListener};
    use std::time::Duration;

    fn selected_bytes(content: &[u8], selection: LogSelection) -> Option<Vec<u8>> {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("job.log");
        fs::write(&path, content).unwrap();
        match read_log_selection(&path, selection).unwrap() {
            LogSelectionRead::Selected {
                bytes,
                selected_start,
            } => Some(bytes[selected_start..].to_vec()),
            LogSelectionRead::PastEnd(_) => None,
        }
    }

    #[test]
    fn tail_reads_the_last_lines_and_preserves_an_incomplete_last_line() {
        let bytes = b"one\ntwo\nthree\n";
        assert_eq!(
            selected_bytes(bytes, LogSelection::Tail(2)).unwrap(),
            b"two\nthree\n"
        );
        assert_eq!(
            selected_bytes(bytes, LogSelection::Tail(1)).unwrap(),
            b"three\n"
        );
        assert_eq!(selected_bytes(bytes, LogSelection::Tail(3)).unwrap(), bytes);
        assert_eq!(
            selected_bytes(bytes, LogSelection::Tail(10)).unwrap(),
            bytes
        );
        assert_eq!(selected_bytes(bytes, LogSelection::Tail(0)).unwrap(), b"");
        assert_eq!(
            selected_bytes(b"one\ntwo", LogSelection::Tail(1)).unwrap(),
            b"two"
        );
        assert_eq!(
            selected_bytes(b"one\ntwo", LogSelection::Tail(2)).unwrap(),
            b"one\ntwo"
        );
        assert_eq!(
            selected_bytes(b"a\n\nb", LogSelection::Tail(2)).unwrap(),
            b"\nb"
        );
        assert_eq!(selected_bytes(b"", LogSelection::Tail(2)).unwrap(), b"");
        assert_eq!(selected_bytes(b"", LogSelection::Tail(0)).unwrap(), b"");
        assert_eq!(
            selected_bytes(b"one\ntwo\nthree\n", LogSelection::Tail(usize::MAX)).unwrap(),
            bytes
        );
    }

    #[test]
    fn tail_scans_across_multiple_blocks_and_keeps_large_logs_bounded() {
        let mut content = Vec::new();
        for line in 0..(TAIL_SCAN_BYTES + 20) {
            content.extend_from_slice(format!("line-{line:06}\n").as_bytes());
        }
        let tail = selected_bytes(&content, LogSelection::Tail(2)).unwrap();
        assert_eq!(
            tail,
            format!(
                "line-{:06}\nline-{:06}\n",
                TAIL_SCAN_BYTES + 18,
                TAIL_SCAN_BYTES + 19
            )
            .as_bytes()
        );
    }

    #[test]
    fn from_reports_whether_the_offset_is_in_the_log() {
        let bytes = b"abc";
        assert_eq!(
            selected_bytes(bytes, LogSelection::From(0)).as_deref(),
            Some(&b"abc"[..])
        );
        assert_eq!(
            selected_bytes(bytes, LogSelection::From(3)).as_deref(),
            Some(&b""[..])
        );
        assert_eq!(selected_bytes(bytes, LogSelection::From(4)), None);
    }

    #[test]
    fn redaction_context_stops_secret_fragments_at_the_selection_boundary() {
        let redact = |text: &str| text.replace("secret", "[redacted]");
        let content = b"secret\n";
        let read = |offset| {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("job.log");
            fs::write(&path, content).unwrap();
            match read_log_selection(&path, LogSelection::From(offset)).unwrap() {
                LogSelectionRead::Selected {
                    bytes,
                    selected_start,
                } => {
                    let (context, selected) = bytes.split_at(selected_start);
                    render_redacted_log(context, selected, &redact)
                }
                LogSelectionRead::PastEnd(_) => panic!("offset should be in log"),
            }
        };
        for offset in 1..=5 {
            let output = read(offset);
            assert_eq!(output, "[redacted]\n", "offset {offset}");
            assert!(!output.contains("ecret"), "offset {offset}");
        }
        // At the byte after the secret the whole secret lies in context, so
        // the selected newline is returned without repeating the redaction.
        assert_eq!(read(6), "\n");
        let context = b"before sec";
        let selected = b"ret after\n";
        assert_eq!(
            render_redacted_log(context, selected, &redact),
            "[redacted] after\n"
        );
        assert_eq!(
            render_redacted_log(b"", b"secret\n", &redact),
            "[redacted]\n"
        );
    }

    #[test]
    fn ids_must_be_safe_single_path_components() {
        assert!(safe_id("1"));
        assert!(safe_id("job-1_a"));
        assert!(!safe_id(""));
        assert!(!safe_id(".."));
        assert!(!safe_id("../x"));
        assert!(!safe_id("a/b"));
        assert!(!safe_id(&"a".repeat(65)));
    }

    #[test]
    fn natural_order_keeps_10_after_2() {
        let mut ids = vec!["10", "2", "1", "custom"];
        ids.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(ids, ["1", "2", "10", "custom"]);
    }

    #[test]
    fn atomic_writes_are_private_and_read_back() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("plugins").join("jobs");
        let record = Record {
            id: "1".to_owned(),
            name: Some("build".to_owned()),
            argv: vec!["echo".to_owned(), "hi".to_owned()],
            started_at_ms: 100,
            ended_at_ms: Some(200),
            status: JobStatus::Exited,
            truncated: true,
            exit_code: Some(0),
            signal: None,
            unverified: None,
        };
        write_record_atomic(&dir, &record).unwrap();
        let json = dir.join("1.json");
        assert_eq!(read_record(&dir, "1").unwrap(), Some(record.clone()));
        assert_eq!(read_all_records(&dir).unwrap(), vec![record]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&json).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn corrupt_or_mismatched_records_are_skipped_by_the_directory_reader() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        fs::write(dir.join("1.json"), b"not json").unwrap();
        fs::write(dir.join("2.json"), br#"{"id":"3","status":"running"}"#).unwrap();
        fs::write(dir.join("4.json"), br#"{"id":"4","status":"running"}"#).unwrap();
        fs::write(dir.join(".4.tmp"), b"whatever").unwrap();
        let records = read_all_records(dir).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, "4");
    }

    fn record_running() -> Record {
        Record {
            id: "1".to_owned(),
            name: None,
            argv: vec!["sleep".to_owned()],
            started_at_ms: 100,
            ended_at_ms: None,
            status: JobStatus::Running,
            truncated: false,
            exit_code: None,
            signal: None,
            unverified: None,
        }
    }

    fn status_running() -> BackgroundStatus {
        BackgroundStatus {
            state: BackgroundState::Running,
            truncated: false,
            log: PathBuf::from("/tmp/1.log"),
            started_at_ms: 100,
            ended_at_ms: None,
            unverified: None,
        }
    }

    #[test]
    fn stale_running_without_a_guard_becomes_killed_signal_nine() {
        let (record, changed) = resolve(record_running(), None, false, 500);
        assert!(changed);
        assert_eq!(record.status, JobStatus::Killed);
        assert_eq!(record.signal, Some(9));
        assert_eq!(record.ended_at_ms, Some(500));
        assert_eq!(record.unverified, None);
    }

    #[test]
    fn stale_running_with_a_guard_becomes_unverified_without_claiming_it_stopped() {
        let (record, changed) = resolve(record_running(), None, true, 500);
        assert!(changed);
        assert_eq!(record.status, JobStatus::Running);
        assert!(
            record
                .unverified
                .as_deref()
                .unwrap()
                .contains("guard remains")
        );
        assert_eq!(record.ended_at_ms, None);
    }

    #[test]
    fn terminal_records_stay_terminal_when_the_host_no_longer_knows_them() {
        let mut record = record_running();
        record.status = JobStatus::Exited;
        record.exit_code = Some(3);
        record.ended_at_ms = Some(200);
        let (same, changed) = resolve(record.clone(), None, false, 500);
        assert!(!changed);
        assert_eq!(same, record);
    }

    #[test]
    fn host_status_wins_and_clears_a_stale_unverified_marker() {
        let mut record = record_running();
        record.unverified = Some("old reason".to_owned());
        let (same, changed) = resolve(record, Some(status_running()), false, 500);
        assert!(changed);
        assert_eq!(same.unverified, None);
        assert_eq!(same.status, JobStatus::Running);
    }

    #[derive(Default)]
    pub(crate) struct FakeBackground {
        pub(crate) jobs: std::sync::Mutex<std::collections::BTreeMap<String, BackgroundStatus>>,
        pub(crate) killed: std::sync::Mutex<Vec<String>>,
        start_failure: std::sync::Mutex<Option<(bool, bool)>>,
        kill_fails: std::sync::atomic::AtomicBool,
        pub(crate) guard_dir: PathBuf,
        log_dir: PathBuf,
        wait_outcome: std::sync::Mutex<Option<BackgroundState>>,
        pub(crate) wake_calls: std::sync::Mutex<Vec<BackgroundWake>>,
        listener: std::sync::Mutex<Option<BackgroundWakeListener>>,
        pub(crate) stopped: std::sync::atomic::AtomicU64,
        pub(crate) stop_all_fails: std::sync::atomic::AtomicBool,
        pub(crate) log_cap: std::sync::atomic::AtomicU64,
        pub(crate) settle_on_wake: std::sync::Mutex<Vec<String>>,
        pub(crate) omit_wake_report: std::sync::atomic::AtomicBool,
    }

    impl FakeBackground {
        pub(crate) fn new(session: &Path) -> Self {
            Self {
                jobs: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                killed: std::sync::Mutex::new(Vec::new()),
                start_failure: std::sync::Mutex::new(None),
                kill_fails: std::sync::atomic::AtomicBool::new(false),
                guard_dir: session.join("jobs").join("run"),
                log_dir: session.join("jobs"),
                wait_outcome: std::sync::Mutex::new(None),
                wake_calls: std::sync::Mutex::new(Vec::new()),
                listener: std::sync::Mutex::new(None),
                stopped: std::sync::atomic::AtomicU64::new(0),
                stop_all_fails: std::sync::atomic::AtomicBool::new(false),
                log_cap: std::sync::atomic::AtomicU64::new(0),
                settle_on_wake: std::sync::Mutex::new(Vec::new()),
                omit_wake_report: std::sync::atomic::AtomicBool::new(false),
            }
        }

        pub(crate) fn put(&self, status: BackgroundStatus) {
            self.jobs.lock().unwrap().insert("1".to_owned(), status);
        }
    }

    #[async_trait::async_trait]
    impl BackgroundProcesses for FakeBackground {
        async fn start(&self, id: &str, _argv: &[String], _cwd: &Path) -> Result<BackgroundStatus> {
            if let Some((fail, leave_guard)) = *self.start_failure.lock().unwrap() {
                if leave_guard {
                    fs::create_dir_all(&self.guard_dir).unwrap();
                    fs::write(self.guard_dir.join(format!("{id}.guard")), "guard").unwrap();
                }
                if fail {
                    return Err(Error::Process("spawn failed".to_owned()));
                }
            }
            fs::create_dir_all(&self.guard_dir).unwrap();
            fs::write(self.guard_dir.join(format!("{id}.guard")), "guard").unwrap();
            let log = self.log_dir.join(format!("{id}.log"));
            fs::write(&log, b"hello\nsecret\n").unwrap();
            let status = BackgroundStatus {
                state: BackgroundState::Running,
                truncated: false,
                log,
                started_at_ms: 100,
                ended_at_ms: None,
                unverified: None,
            };
            self.jobs
                .lock()
                .unwrap()
                .insert(id.to_owned(), status.clone());
            Ok(status)
        }

        async fn status(&self, id: &str) -> Option<BackgroundStatus> {
            self.jobs.lock().unwrap().get(id).cloned()
        }

        async fn wait(&self, id: &str, timeout: Option<Duration>) -> Result<BackgroundStatus> {
            let current = self
                .jobs
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .ok_or_else(|| Error::Invalid("unknown job".to_owned()))?;
            if current.unverified.is_some() || timeout == Some(Duration::ZERO) {
                return Ok(current);
            }
            let state =
                self.wait_outcome
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or(BackgroundState::Exited(servo_agent_sdk::ExitStatus {
                        code: Some(0),
                        signal: None,
                    }));
            let mut done = current;
            done.state = state;
            done.ended_at_ms = Some(200);
            self.jobs
                .lock()
                .unwrap()
                .insert(id.to_owned(), done.clone());
            let _ = fs::remove_file(self.guard_dir.join(format!("{id}.guard")));
            Ok(done)
        }

        async fn wake(&self, selector: BackgroundWake) -> Result<()> {
            self.wake_calls.lock().unwrap().push(selector.clone());
            if let BackgroundWake::Job(id) = selector {
                let status = self
                    .jobs
                    .lock()
                    .unwrap()
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| Error::Invalid(format!("unknown background job `{id}`")))?;
                if let Some(reason) = &status.unverified {
                    return Err(Error::Process(format!(
                        "background job `{id}` is unverified and cannot be woken on: {reason}"
                    )));
                }
                if !status.state.is_running() {
                    let listener = self.listener.lock().unwrap().clone();
                    if let Some(listener) = listener {
                        listener(BackgroundWakeEvent {
                            jobs: vec![(id, status)],
                        });
                    }
                }
            }
            Ok(())
        }

        async fn wake_with_outcome(
            &self,
            selector: BackgroundWake,
        ) -> Result<Vec<(String, BackgroundStatus)>> {
            self.wake_calls.lock().unwrap().push(selector.clone());
            let settle = std::mem::take(&mut *self.settle_on_wake.lock().unwrap());
            let mut jobs = self.jobs.lock().unwrap();
            let selected: Vec<String> = match selector {
                BackgroundWake::Job(id) => vec![id],
                BackgroundWake::All | BackgroundWake::Any => jobs
                    .iter()
                    .filter(|(_, status)| status.is_running() || status.unverified.is_some())
                    .map(|(id, _)| id.clone())
                    .collect(),
            };
            let mut report = Vec::new();
            if self
                .omit_wake_report
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Ok(report);
            }
            for id in selected {
                let Some(status) = jobs.get_mut(&id) else {
                    continue;
                };
                if settle.contains(&id) && status.unverified.is_none() && status.is_running() {
                    status.state = BackgroundState::Exited(servo_agent_sdk::ExitStatus {
                        code: Some(0),
                        signal: None,
                    });
                    status.ended_at_ms = Some(200);
                }
                report.push((id, status.clone()));
            }
            Ok(report)
        }

        fn set_wake_listener(&self, listener: Option<BackgroundWakeListener>) {
            *self.listener.lock().unwrap() = listener;
        }

        async fn kill(&self, id: &str) -> Result<BackgroundStatus> {
            self.killed.lock().unwrap().push(id.to_owned());
            if self.kill_fails.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Process("kill failed".to_owned()));
            }
            let mut done = self
                .jobs
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .ok_or_else(|| Error::Invalid("unknown job".to_owned()))?;
            done.state = BackgroundState::Killed(servo_agent_sdk::ExitStatus {
                code: None,
                signal: Some(15),
            });
            done.ended_at_ms = Some(250);
            done.unverified = None;
            self.jobs
                .lock()
                .unwrap()
                .insert(id.to_owned(), done.clone());
            let _ = fs::remove_file(self.guard_dir.join(format!("{id}.guard")));
            Ok(done)
        }

        async fn retry_reap(&self, id: &str) -> Result<BackgroundStatus> {
            self.status(id)
                .await
                .ok_or_else(|| Error::Invalid("unknown job".to_owned()))
        }

        fn active_ids(&self) -> Vec<String> {
            self.jobs
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, status)| status.is_running())
                .map(|(id, _)| id.clone())
                .collect()
        }

        fn unverified(&self) -> Vec<servo_agent_sdk::BackgroundUnverified> {
            self.jobs
                .lock()
                .unwrap()
                .iter()
                .filter_map(|(id, status)| {
                    status
                        .unverified
                        .as_ref()
                        .map(|reason| servo_agent_sdk::BackgroundUnverified {
                            id: id.clone(),
                            reason: reason.clone(),
                        })
                })
                .collect()
        }

        async fn stop_all(&self) -> Result<()> {
            self.stopped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self
                .stop_all_fails
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(Error::Process("secret stop failed".to_owned()));
            }
            for (id, status) in self.jobs.lock().unwrap().iter_mut() {
                status.state = BackgroundState::Killed(servo_agent_sdk::ExitStatus {
                    code: None,
                    signal: Some(15),
                });
                status.ended_at_ms = Some(300);
                status.unverified = None;
                let _ = fs::remove_file(self.guard_dir.join(format!("{id}.guard")));
            }
            Ok(())
        }

        fn set_log_cap(&self, bytes: u64) {
            self.log_cap
                .store(bytes, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn test_host() -> (tempfile::TempDir, Host, Arc<FakeBackground>) {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("session");
        let plugin = session.join("plugins").join("jobs");
        let fake = Arc::new(FakeBackground::new(&session));
        let host = Host::new(
            Some(plugin),
            Some(session.clone()),
            Some(Arc::clone(&fake) as Arc<dyn BackgroundProcesses>),
        );
        (temp, host, fake)
    }

    fn words(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[tokio::test]
    async fn start_list_logs_wake_and_kill_reconcile_through_the_host() {
        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();

        let first = start(
            &host,
            &words(&["echo", "hi"]),
            Some("build"),
            &work,
            1 << 20,
        )
        .await
        .unwrap();
        assert_eq!(first.id, "1");
        assert_eq!(first.status, JobStatus::Running);
        let second = start(&host, &words(&["sleep", "1"]), None, &work, 1 << 20)
            .await
            .unwrap();
        assert_eq!(second.id, "2");
        assert!(host.metadata_dir().unwrap().join("1.json").exists());

        let listed = list(&host).await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].record.id, "1");
        assert_eq!(listed[0].log_bytes, 13);

        let redact = |text: &str| text.replace("secret", "[redacted]");
        let tail = logs(&host, "1", LogSelection::Tail(1), &redact)
            .await
            .unwrap();
        assert_eq!(tail, "[redacted]\n");
        let all = logs(&host, "1", LogSelection::From(0), &redact)
            .await
            .unwrap();
        assert_eq!(all, "hello\n[redacted]\n");
        assert!(
            logs(&host, "1", LogSelection::From(99), &redact)
                .await
                .is_err()
        );
        assert!(
            logs(&host, "missing", LogSelection::Tail(1), &redact)
                .await
                .is_err()
        );

        let armed = wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .unwrap();
        assert_eq!(
            armed,
            WakeOutcome::Armed {
                jobs: vec!["1".to_owned()],
                settled: Vec::new(),
                unverified: Vec::new(),
            }
        );
        assert_eq!(
            fake.wake_calls.lock().unwrap().as_slice(),
            &[BackgroundWake::Job("1".to_owned())]
        );

        let armed = wake(&host, BackgroundWake::All).await.unwrap();
        assert_eq!(
            armed,
            WakeOutcome::Armed {
                jobs: vec!["1".to_owned(), "2".to_owned()],
                settled: Vec::new(),
                unverified: Vec::new(),
            }
        );

        fake.wait("1", None).await.unwrap();
        let settled = wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .unwrap();
        match settled {
            WakeOutcome::Settled { jobs, unverified } => {
                assert!(unverified.is_empty());
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].status, JobStatus::Exited);
                assert_eq!(jobs[0].exit_code, Some(0));
            }
            other => panic!("expected settled record, got {other:?}"),
        }
        assert_eq!(
            fake.wake_calls.lock().unwrap().as_slice(),
            &[BackgroundWake::Job("1".to_owned()), BackgroundWake::All]
        );

        let killed = kill(&host, "2").await.unwrap();
        assert_eq!(killed.status, JobStatus::Killed);
        assert_eq!(killed.signal, Some(15));
        assert!(fake.killed.lock().unwrap().contains(&"2".to_owned()));
        let terminal = kill(&host, "2").await.unwrap();
        assert_eq!(terminal, killed);
        assert_eq!(
            wake(&host, BackgroundWake::Any).await.unwrap(),
            WakeOutcome::NothingRunning
        );
    }

    #[tokio::test]
    async fn ids_continue_after_the_highest_existing_number() {
        let (temp, host, _) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let dir = host.metadata_dir().unwrap();
        fs::create_dir_all(dir).unwrap();
        let mut record = record_running();
        record.id = "7".to_owned();
        write_record_atomic(dir, &record).unwrap();

        let next = start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        assert_eq!(next.id, "8");
        let after = start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        assert_eq!(after.id, "9");
    }

    #[tokio::test]
    async fn a_failed_start_leaves_an_unsettled_guard_and_reports_cleanup() {
        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        *fake.start_failure.lock().unwrap() = Some((true, true));
        let error = start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("spawn failed"), "{message}");
        assert!(message.contains("left in place"), "{message}");
        assert!(host.guard_path("1").unwrap().exists());
        assert!(!host.metadata_dir().unwrap().join("1.json").exists());
    }

    #[tokio::test]
    async fn wake_and_kill_refuse_unverified_jobs_without_claiming_they_stopped() {
        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        let mut unverified = fake.status("1").await.unwrap();
        unverified.unverified = Some("guard cannot be checked".to_owned());
        fake.put(unverified);
        let listed = list(&host).await.unwrap();
        assert_eq!(listed[0].record.status, JobStatus::Running);
        assert!(listed[0].record.unverified.is_some());
        let error = wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unverified"), "{error}");
        let error = wake(&host, BackgroundWake::All).await.unwrap_err();
        assert!(error.to_string().contains("unverified"), "{error}");
        assert!(error.to_string().contains("cannot be woken on"), "{error}");
        assert!(fake.wake_calls.lock().unwrap().is_empty());
        assert_eq!(fake.killed.lock().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn wake_reports_unverified_jobs_alongside_armed_ones() {
        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        let mut second = fake.status("2").await.unwrap();
        second.unverified = Some("guard cannot be checked".to_owned());
        fake.jobs.lock().unwrap().insert("2".to_owned(), second);

        let outcome = wake(&host, BackgroundWake::All).await.unwrap();
        assert_eq!(
            outcome,
            WakeOutcome::Armed {
                jobs: vec!["1".to_owned()],
                settled: Vec::new(),
                unverified: vec![servo_agent_sdk::BackgroundUnverified {
                    id: "2".to_owned(),
                    reason: "guard cannot be checked".to_owned(),
                }],
            }
        );
        assert_eq!(
            fake.wake_calls.lock().unwrap().as_slice(),
            &[BackgroundWake::All]
        );

        let error = wake(&host, BackgroundWake::Job("2".to_owned()))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unverified"), "{error}");
        assert_eq!(fake.wake_calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn wake_reports_jobs_that_settle_while_the_host_selects_instead_of_arming() {
        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        fake.settle_on_wake.lock().unwrap().push("1".to_owned());
        let outcome = wake(&host, BackgroundWake::All).await.unwrap();
        match outcome {
            WakeOutcome::Armed {
                jobs,
                settled,
                unverified,
            } => {
                assert_eq!(jobs, ["2"]);
                assert_eq!(settled.len(), 1);
                assert_eq!(settled[0].id, "1");
                assert_eq!(settled[0].status, JobStatus::Exited);
                assert!(unverified.is_empty());
            }
            other => panic!("expected mixed armed and settled, got {other:?}"),
        }
        let listed = list(&host).await.unwrap();
        assert!(
            listed
                .iter()
                .any(|item| item.record.id == "1" && item.record.status == JobStatus::Exited)
        );

        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        fake.settle_on_wake.lock().unwrap().push("1".to_owned());
        let outcome = wake(&host, BackgroundWake::Any).await.unwrap();
        match outcome {
            WakeOutcome::Settled { jobs, unverified } => {
                assert!(unverified.is_empty());
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].id, "1");
                assert_eq!(jobs[0].status, JobStatus::Exited);
            }
            other => panic!("expected settled instead of armed, got {other:?}"),
        }

        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        fake.settle_on_wake.lock().unwrap().push("1".to_owned());
        let outcome = wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .unwrap();
        match outcome {
            WakeOutcome::Settled { jobs, unverified } => {
                assert!(unverified.is_empty());
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].id, "1");
            }
            other => panic!("expected settled job, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn wake_refuses_when_a_running_job_was_not_reported_as_armed() {
        let (temp, host, fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        fake.omit_wake_report
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let error = wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("did not arm a wake"), "{error}");
        let error = wake(&host, BackgroundWake::All).await.unwrap_err();
        assert!(error.to_string().contains("did not arm a wake"), "{error}");
    }

    #[tokio::test]
    async fn logs_read_only_the_selected_tail_and_redact_across_the_selection_boundary() {
        let (temp, host, _fake) = test_host();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        start(&host, &words(&["echo"]), None, &work, 1 << 20)
            .await
            .unwrap();
        let (_record, log) = {
            let _guard = store_lock().lock().await;
            get_locked(&host, "1").await.unwrap()
        };
        let log = log.unwrap();
        let redact = |text: &str| text.replace("secret", "[redacted]");

        fs::write(&log, b"secret\n").unwrap();
        assert_eq!(
            logs(&host, "1", LogSelection::From(3), &redact)
                .await
                .unwrap(),
            "[redacted]\n"
        );
        assert_eq!(
            logs(&host, "1", LogSelection::From(6), &redact)
                .await
                .unwrap(),
            "\n"
        );
        assert_eq!(
            logs(&host, "1", LogSelection::From(7), &redact)
                .await
                .unwrap(),
            ""
        );

        let prefix = "a".repeat(200_000);
        fs::write(&log, format!("{prefix}\nsecret-tail\nline\n")).unwrap();
        assert_eq!(
            logs(&host, "1", LogSelection::Tail(2), &redact)
                .await
                .unwrap(),
            "[redacted]-tail\nline\n"
        );
        let start = prefix.len() + 1 + 3;
        assert_eq!(
            logs(&host, "1", LogSelection::From(start as u64), &redact)
                .await
                .unwrap(),
            "[redacted]-tail\nline\n"
        );
        drop(temp);
    }

    #[tokio::test]
    async fn unavailable_host_and_unknown_ids_are_reported() {
        let host = Host::new(None, None, None);
        let temp = tempfile::tempdir().unwrap();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        assert!(
            start(&host, &words(&["echo"]), None, &work, 10)
                .await
                .is_err()
        );
        assert!(
            logs(&host, "1", LogSelection::Tail(1), &|text| text.to_owned())
                .await
                .is_err()
        );
        assert_eq!(
            wake(&host, BackgroundWake::All).await.unwrap(),
            WakeOutcome::NothingRunning
        );
        assert!(
            wake(&host, BackgroundWake::Job("1".to_owned()))
                .await
                .is_err()
        );
        assert!(kill(&host, "1").await.is_err());
    }
}
