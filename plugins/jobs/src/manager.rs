//! The session's background-job metadata store and the host calls behind it.
//!
//! The host owns the process, its guard, and its capped log. This module keeps
//! the plugin's own record of each job under `plugins/jobs/`, reconciles that
//! record with the host on every read, and never lets a stale write walk a
//! terminal state backwards.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    BackgroundProcesses, BackgroundState, BackgroundStatus, BackgroundWake, Error, Result,
    SessionCtx, SessionHandle, without_escapes,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WakeOutcome {
    /// A wake is armed for these running jobs.
    Armed(Vec<String>),
    /// The named job had already stopped, so its record is returned at once.
    Settled(Record),
    /// There was no running job to wake on.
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
    let bytes = match log {
        Some(path) => {
            in_store(move || match fs::read(&path) {
                Ok(bytes) => Ok(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
                Err(error) => Err(error),
            })
            .await?
        }
        None => Vec::new(),
    };
    let sliced = match selection {
        LogSelection::Tail(lines) => slice_tail(&bytes, lines),
        LogSelection::From(offset) => match slice_from(&bytes, offset) {
            Some(sliced) => sliced,
            None => {
                return Err(Error::Invalid(format!(
                    "--from {offset} is past the end of the log ({} bytes)",
                    bytes.len()
                )));
            }
        },
    };
    let text = String::from_utf8_lossy(sliced);
    let safe = without_escapes(&text);
    Ok(redact(&safe))
}

/// Arm a non-blocking wake for the selected jobs.
///
/// This returns as soon as the host has armed its watch. The session wakes the
/// agent with a new turn when the selected jobs settle; a job that already
/// settled is returned here instead of arming a wake just for it.
pub(crate) async fn wake(host: &Host, selector: BackgroundWake) -> Result<WakeOutcome> {
    match &selector {
        BackgroundWake::Job(id) => {
            let record = {
                let _guard = store_lock().lock().await;
                get_locked(host, id).await?.0
            };
            if let Some(reason) = &record.unverified {
                return Err(Error::Process(format!(
                    "background job `{id}` is unverified and cannot be woken on: {reason}"
                )));
            }
            if !record.status.is_running() {
                return Ok(WakeOutcome::Settled(record));
            }
            let Some(background) = host.background() else {
                return Err(Error::Invalid(format!(
                    "background job `{id}` has no live session host to wake on"
                )));
            };
            background.wake(selector.clone()).await?;
            Ok(WakeOutcome::Armed(vec![id.clone()]))
        }
        BackgroundWake::All | BackgroundWake::Any => {
            let listed = list(host).await?;
            let running: Vec<&Record> = listed
                .iter()
                .map(|listed| &listed.record)
                .filter(|record| record.status.is_running())
                .collect();
            let woken: Vec<String> = running
                .iter()
                .filter(|record| record.unverified.is_none())
                .map(|record| record.id.clone())
                .collect();
            if woken.is_empty() {
                if running.iter().any(|record| record.unverified.is_some()) {
                    return Err(Error::Process(
                        "the running background jobs are unverified and cannot be woken on"
                            .to_owned(),
                    ));
                }
                return Ok(WakeOutcome::NothingRunning);
            }
            let Some(background) = host.background() else {
                return Err(Error::Invalid(
                    "background jobs have no live session host to wake on".to_owned(),
                ));
            };
            background.wake(selector).await?;
            Ok(WakeOutcome::Armed(woken))
        }
    }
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

fn slice_tail(bytes: &[u8], lines: usize) -> &[u8] {
    if lines == 0 || bytes.is_empty() {
        return &[];
    }
    let newlines = bytes.iter().filter(|&&byte| byte == b'\n').count();
    let total = newlines + usize::from(bytes.last() != Some(&b'\n'));
    if total <= lines {
        return bytes;
    }
    let skip = total - lines;
    let mut seen = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            seen += 1;
            if seen == skip {
                return &bytes[index + 1..];
            }
        }
    }
    bytes
}

fn slice_from(bytes: &[u8], offset: u64) -> Option<&[u8]> {
    if offset > bytes.len() as u64 {
        return None;
    }
    Some(&bytes[offset as usize..])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use servo_agent_sdk::{BackgroundWakeEvent, BackgroundWakeListener};
    use std::time::Duration;

    #[test]
    fn tail_reads_the_last_lines_and_preserves_an_incomplete_last_line() {
        let bytes = b"one\ntwo\nthree\n";
        assert_eq!(slice_tail(bytes, 2), b"two\nthree\n");
        assert_eq!(slice_tail(bytes, 1), b"three\n");
        assert_eq!(slice_tail(bytes, 3), bytes);
        assert_eq!(slice_tail(bytes, 10), bytes);
        assert_eq!(slice_tail(bytes, 0), b"");
        assert_eq!(slice_tail(b"one\ntwo", 1), b"two");
        assert_eq!(slice_tail(b"one\ntwo", 2), b"one\ntwo");
        assert_eq!(slice_tail(b"a\n\nb", 2), b"\nb");
        assert_eq!(slice_tail(b"", 2), b"");
    }

    #[test]
    fn from_slice_reports_whether_the_offset_is_in_the_log() {
        let bytes = b"abc";
        assert_eq!(slice_from(bytes, 0), Some(&b"abc"[..]));
        assert_eq!(slice_from(bytes, 3), Some(&b""[..]));
        assert_eq!(slice_from(bytes, 4), None);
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
        assert_eq!(armed, WakeOutcome::Armed(vec!["1".to_owned()]));
        assert_eq!(
            fake.wake_calls.lock().unwrap().as_slice(),
            &[BackgroundWake::Job("1".to_owned())]
        );

        let armed = wake(&host, BackgroundWake::All).await.unwrap();
        assert_eq!(
            armed,
            WakeOutcome::Armed(vec!["1".to_owned(), "2".to_owned()])
        );

        fake.wait("1", None).await.unwrap();
        let settled = wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .unwrap();
        match settled {
            WakeOutcome::Settled(record) => {
                assert_eq!(record.status, JobStatus::Exited);
                assert_eq!(record.exit_code, Some(0));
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
