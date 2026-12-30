//! The session's background-job metadata store and the host calls behind it.
//!
//! The host owns the process, its guard, and its capped log. This module keeps
//! the plugin's own record of each job under `plugins/jobs/`, reconciles that
//! record with the host on every read, and never lets a stale write walk a
//! terminal state backwards.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    BackgroundEntryState, BackgroundKill, BackgroundProcesses, BackgroundStart, BackgroundState,
    BackgroundStatus, CallId, Error, JOBS_DIR, PLUGIN_STATE_DIR, Result, SESSION_RUN_DIR,
    SessionCtx, SessionOps, without_escapes,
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
    /// Local ports this job was allowed to listen on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listen: Vec<u16>,
    /// Why Servo ended the job itself, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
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

/// How waiting treats a job from the moment it starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Waits {
    /// Arm a wake for it.
    pub(crate) wake: bool,
    /// Leave it out of a wake for all or for any.
    pub(crate) exclude: bool,
}

/// What a start says besides the command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The `bash` call that asked for it.
    pub(crate) origin: Option<CallId>,
    pub(crate) waits: Waits,
    /// Local ports approved for this job.
    pub(crate) listen: Vec<u16>,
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

pub(crate) fn unknown(id: &str) -> Error {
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

/// Write the record of each `bash` call that became a job, which only the host has seen
/// start.
async fn adopt(host: &Host) -> Result<()> {
    let (Some(background), Some(dir)) = (host.background(), host.metadata_dir()) else {
        return Ok(());
    };
    for entry in background.entries() {
        let (Some(line), BackgroundEntryState::Command(status)) = (entry.line, &entry.state) else {
            continue;
        };
        if !safe_id(&entry.id) || dir.join(format!("{}.json", entry.id)).exists() {
            continue;
        }
        let name = entry.label.as_deref();
        let record = record_from_status(entry.id, name, &[line], &[], status, now_ms());
        persist(host, &record).await?;
    }
    Ok(())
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
    record.reason = status.reason;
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
    adopt(host).await?;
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
    adopt(host).await?;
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
    listen: &[u16],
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
        listen: listen.to_vec(),
        reason: status.reason.clone(),
    }
}

async fn cleanup_started(
    host: &Host,
    background: &Arc<dyn BackgroundProcesses>,
    id: &str,
    origin: Option<CallId>,
) -> Option<String> {
    let mut problems = Vec::new();
    let mut after = background.status(id).await;
    if let Some(status) = &after
        && (status.state.is_running() || status.unverified.is_some())
    {
        match background
            .kill_for(&BackgroundKill::new(id).with_origin(origin))
            .await
        {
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
    asked: Asked,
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
    let listen = asked.listen.clone();
    let job = BackgroundStart::new(&id, argv.to_vec(), cwd)
        .with_origin(asked.origin.clone())
        .with_label(name.map(str::to_owned))
        .with_wake(asked.waits.wake)
        .with_excluded(asked.waits.exclude)
        .with_listen(listen.clone());
    let status = match background.start_for(&job).await {
        Ok(status) => status,
        Err(error) => {
            let cleanup = cleanup_started(host, &background, &id, asked.origin.clone()).await;
            return Err(match cleanup {
                Some(problem) => Error::Process(format!("{error}; cleanup: {problem}")),
                None => error,
            });
        }
    };
    let record = record_from_status(id.clone(), name, argv, &listen, &status, now_ms());
    match persist(host, &record).await {
        Ok(()) => Ok(record),
        Err(write_error) => {
            let cleanup = cleanup_started(host, &background, &id, asked.origin.clone()).await;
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
        LogSelectionRead::Selected { context, selected } => {
            Ok(render_redacted_log(&context, &selected, redact))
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
        LogSelectionRead::Selected { context, selected } => {
            render_redacted_log(&context, &selected, redact)
        }
        LogSelectionRead::PastEnd(_) => String::new(),
    })
}

/// The last `lines` of the log at `path`, but no more than `bytes` of it, safe-rendered and
/// redacted, on this thread. Beside them is whether it has more before that.
pub(crate) fn read_end(
    path: &Path,
    lines: usize,
    bytes: u64,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> io::Result<(String, bool)> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((String::new(), false));
        }
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let start = tail_start(&mut file, len, lines, len.saturating_sub(bytes))?;
    let (context, selected) = read_from(&mut file, start)?;
    Ok((render_redacted_log(&context, &selected, redact), start > 0))
}

const LOG_CONTEXT_BYTES: u64 = 64 * 1024;
const TAIL_SCAN_BYTES: usize = 64 * 1024;

enum LogSelectionRead {
    Selected { context: Vec<u8>, selected: Vec<u8> },
    PastEnd(u64),
}

fn read_log_selection(path: &Path, selection: LogSelection) -> io::Result<LogSelectionRead> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(match selection {
                LogSelection::From(offset) if offset > 0 => LogSelectionRead::PastEnd(0),
                _ => LogSelectionRead::Selected {
                    context: Vec::new(),
                    selected: Vec::new(),
                },
            });
        }
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let raw_start = match selection {
        LogSelection::Tail(lines) => tail_start(&mut file, len, lines, 0)?,
        LogSelection::From(offset) => {
            if offset > len {
                return Ok(LogSelectionRead::PastEnd(len));
            }
            offset
        }
    };
    let (context, selected) = read_from(&mut file, raw_start)?;
    Ok(LogSelectionRead::Selected { context, selected })
}

/// What `file` has from `start` on, and before it what precedes that, in which a secret that
/// spans both can be seen.
fn read_from(file: &mut File, start: u64) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let context_start = start.saturating_sub(LOG_CONTEXT_BYTES);
    file.seek(SeekFrom::Start(context_start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let at = usize::try_from(start - context_start)
        .unwrap_or(bytes.len())
        .min(bytes.len());
    let selected = bytes.split_off(at);
    Ok((bytes, selected))
}

/// Where the last `lines` begin, but not before `floor`.
fn tail_start(file: &mut File, len: u64, lines: usize, floor: u64) -> io::Result<u64> {
    if len == 0 || lines == 0 {
        return Ok(len);
    }
    file.seek(SeekFrom::Start(len - 1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    let trailing_newline = usize::from(last[0] == b'\n');
    let Some(mut remaining) = lines.checked_add(trailing_newline) else {
        return Ok(floor);
    };
    let mut buffer = vec![0u8; TAIL_SCAN_BYTES];
    let mut end = len;
    while end > floor {
        let chunk = usize::try_from((end - floor).min(buffer.len() as u64)).unwrap_or(buffer.len());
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
    Ok(floor)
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
