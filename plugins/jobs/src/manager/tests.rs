use super::*;
use servo_agent_sdk::{
    BackgroundEntry, BackgroundKill, BackgroundStart, BackgroundWakeEvent, BackgroundWakeListener,
    CallId,
};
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
    BackgroundStatus::new(BackgroundState::Running, PathBuf::from("/tmp/1.log"), 100)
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
    /// Each agent's label and state, under its id.
    pub(crate) agents: std::sync::Mutex<std::collections::BTreeMap<String, (String, AgentState)>>,
    highest_id: std::sync::atomic::AtomicU64,
    pub(crate) killed: std::sync::Mutex<Vec<String>>,
    /// The call each stop was asked for by.
    killed_for: std::sync::Mutex<Vec<(String, Option<CallId>)>>,
    pub(crate) started_for: std::sync::Mutex<Vec<BackgroundStart>>,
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
    no_ids: std::sync::atomic::AtomicBool,
}

impl FakeBackground {
    pub(crate) fn new(session: &Path) -> Self {
        Self {
            jobs: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            agents: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            highest_id: std::sync::atomic::AtomicU64::new(0),
            killed: std::sync::Mutex::new(Vec::new()),
            killed_for: std::sync::Mutex::new(Vec::new()),
            started_for: std::sync::Mutex::new(Vec::new()),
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
            no_ids: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(crate) fn put(&self, status: BackgroundStatus) {
        self.jobs.lock().unwrap().insert("1".to_owned(), status);
    }

    /// Hold an agent called `label`, and answer the id it got.
    pub(crate) fn put_agent(&self, label: &str, state: AgentState) -> String {
        let id = self.give_id(0);
        self.agents
            .lock()
            .unwrap()
            .insert(id.clone(), (label.to_owned(), state));
        id
    }

    fn give_id(&self, above: u64) -> String {
        use std::sync::atomic::Ordering::SeqCst;
        self.highest_id.fetch_max(above, SeqCst);
        (self.highest_id.fetch_add(1, SeqCst) + 1).to_string()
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
        let status = BackgroundStatus::new(BackgroundState::Running, log, 100);
        self.jobs
            .lock()
            .unwrap()
            .insert(id.to_owned(), status.clone());
        Ok(status)
    }

    async fn start_for(&self, job: &BackgroundStart) -> Result<BackgroundStatus> {
        self.started_for.lock().unwrap().push(job.clone());
        self.start(&job.id, &job.argv, &job.cwd).await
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
        let state = self
            .wait_outcome
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(BackgroundState::Exited(servo_agent_sdk::ExitStatus::new(
                Some(0),
                None,
            )));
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
                    listener(BackgroundWakeEvent::new(vec![(id, status)]));
                }
            }
        }
        Ok(())
    }

    async fn wake_entries(&self, selector: BackgroundWake) -> Result<Vec<BackgroundEntry>> {
        self.wake_calls.lock().unwrap().push(selector.clone());
        let settle = std::mem::take(&mut *self.settle_on_wake.lock().unwrap());
        if self
            .omit_wake_report
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(Vec::new());
        }
        let selected: Vec<BackgroundEntry> = self
            .entries()
            .into_iter()
            .filter(|entry| match &selector {
                BackgroundWake::Job(id) => entry.id == *id,
                BackgroundWake::AllOf(kind) | BackgroundWake::AnyOf(kind)
                    if *kind != entry.kind =>
                {
                    false
                }
                _ => match &entry.state {
                    BackgroundEntryState::Command(status) => {
                        status.is_running() || status.unverified.is_some()
                    }
                    _ => entry.is_running(),
                },
            })
            .collect();
        for id in settle {
            if let Some(status) = self.jobs.lock().unwrap().get_mut(&id) {
                status.state =
                    BackgroundState::Exited(servo_agent_sdk::ExitStatus::new(Some(0), None));
                status.ended_at_ms = Some(200);
            }
            if let Some((_, state)) = self.agents.lock().unwrap().get_mut(&id) {
                *state = AgentState::Finished;
            }
        }
        let now = self.entries();
        Ok(selected
            .into_iter()
            .filter_map(|entry| now.iter().find(|held| held.id == entry.id).cloned())
            .collect())
    }

    fn entries(&self) -> Vec<BackgroundEntry> {
        let jobs = self.jobs.lock().unwrap();
        let agents = self.agents.lock().unwrap();
        let mut entries: Vec<BackgroundEntry> = jobs
            .iter()
            .map(|(id, status)| BackgroundEntry::command(id.clone(), status.clone()))
            .chain(agents.iter().map(|(id, (label, state))| {
                BackgroundEntry::agent(id.clone(), label.clone(), *state, 100, None)
            }))
            .collect();
        entries.sort_by(|left, right| natural_cmp(&left.id, &right.id));
        entries
    }

    async fn next_id(&self, above: u64) -> Result<String> {
        if self.no_ids.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Error::Invalid("this service hands out no ids".to_owned()));
        }
        Ok(self.give_id(above))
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
        done.state = BackgroundState::Killed(servo_agent_sdk::ExitStatus::new(None, Some(15)));
        done.ended_at_ms = Some(250);
        done.unverified = None;
        self.jobs
            .lock()
            .unwrap()
            .insert(id.to_owned(), done.clone());
        let _ = fs::remove_file(self.guard_dir.join(format!("{id}.guard")));
        Ok(done)
    }

    async fn kill_for(&self, kill: &BackgroundKill) -> Result<BackgroundStatus> {
        self.killed_for
            .lock()
            .unwrap()
            .push((kill.id.clone(), kill.origin.clone()));
        self.kill(&kill.id).await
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
                status.unverified.as_ref().map(|reason| {
                    servo_agent_sdk::BackgroundUnverified::new(id.clone(), reason.clone())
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
            status.state =
                BackgroundState::Killed(servo_agent_sdk::ExitStatus::new(None, Some(15)));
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
        None,
        1 << 20,
    )
    .await
    .unwrap();
    assert_eq!(first.id, "1");
    assert_eq!(first.status, JobStatus::Running);
    let second = start(&host, &words(&["sleep", "1"]), None, &work, None, 1 << 20)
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
            agents: Vec::new(),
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
            agents: Vec::new(),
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
    // The last one tells the host that the ended job was reported.
    assert_eq!(
        fake.wake_calls.lock().unwrap().as_slice(),
        &[
            BackgroundWake::Job("1".to_owned()),
            BackgroundWake::All,
            BackgroundWake::Job("1".to_owned())
        ]
    );

    let killed = kill(&host, "2", None).await.unwrap();
    assert_eq!(killed.status, JobStatus::Killed);
    assert_eq!(killed.signal, Some(15));
    assert!(fake.killed.lock().unwrap().contains(&"2".to_owned()));
    let terminal = kill(&host, "2", None).await.unwrap();
    assert_eq!(terminal, killed);
    assert_eq!(
        wake(&host, BackgroundWake::Any).await.unwrap(),
        WakeOutcome::NothingRunning(None)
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

    let next = start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(next.id, "8");
    let after = start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(after.id, "9");
}

#[tokio::test]
async fn an_unreadable_record_keeps_its_number() {
    let (temp, host, _) = test_host();
    let dir = host.metadata_dir().unwrap();
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("4.json"), b"not json").unwrap();
    fs::write(dir.join("notes.json"), b"{}").unwrap();
    fs::write(dir.join(".9.1.0.tmp"), b"{}").unwrap();

    let next = start(&host, &words(&["echo"]), None, temp.path(), None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(next.id, "5");
    assert_eq!(fs::read(dir.join("4.json")).unwrap(), b"not json");
}

#[tokio::test]
async fn jobs_and_agents_draw_from_one_set_of_ids() {
    let (temp, host, fake) = test_host();
    assert_eq!(fake.put_agent("parser", AgentState::Running), "1");
    let job = start(&host, &words(&["echo"]), None, temp.path(), None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(job.id, "2");
    assert_eq!(fake.put_agent("docs", AgentState::Queued), "3");
}

#[tokio::test]
async fn two_starts_at_once_get_two_ids() {
    let (temp, host, _) = test_host();
    let argv = words(&["echo"]);
    let (left, right) = tokio::join!(
        start(&host, &argv, None, temp.path(), None, 1 << 20),
        start(&host, &argv, None, temp.path(), None, 1 << 20),
    );
    let mut ids = [left.unwrap().id, right.unwrap().id];
    ids.sort();
    assert_eq!(ids, ["1", "2"]);
    assert_eq!(list(&host).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_job_the_service_has_no_id_for_is_not_started() {
    let (temp, host, fake) = test_host();
    fake.no_ids
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let error = start(&host, &words(&["echo"]), None, temp.path(), None, 1 << 20)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no ids"), "{error}");
    assert!(fake.jobs.lock().unwrap().is_empty());
    assert!(list(&host).await.unwrap().is_empty());
}

fn armed(jobs: &[&str], agents: &[&str]) -> WakeOutcome {
    WakeOutcome::Armed {
        jobs: words(jobs),
        agents: words(agents),
        settled: Vec::new(),
        unverified: Vec::new(),
    }
}

#[tokio::test]
async fn a_wake_reaches_agents_and_one_kind_leaves_the_other_out() {
    let (temp, host, fake) = test_host();
    start(&host, &words(&["echo"]), None, temp.path(), None, 1 << 20)
        .await
        .unwrap();
    fake.put_agent("parser", AgentState::Running);
    fake.put_agent("docs", AgentState::Queued);
    fake.put_agent("done", AgentState::Finished);

    for (selector, expected) in [
        (BackgroundWake::All, armed(&["1"], &["2", "3"])),
        (BackgroundWake::Any, armed(&["1"], &["2", "3"])),
        (
            BackgroundWake::AllOf(BackgroundKind::Agent),
            armed(&[], &["2", "3"]),
        ),
        (
            BackgroundWake::AnyOf(BackgroundKind::Agent),
            armed(&[], &["2", "3"]),
        ),
        (
            BackgroundWake::AllOf(BackgroundKind::Command),
            armed(&["1"], &[]),
        ),
        (BackgroundWake::Job("3".to_owned()), armed(&[], &["3"])),
    ] {
        assert_eq!(
            wake(&host, selector.clone()).await.unwrap(),
            expected,
            "{selector:?}"
        );
        assert_eq!(fake.wake_calls.lock().unwrap().last(), Some(&selector));
    }
}

#[tokio::test]
async fn a_wake_for_a_kind_with_nothing_running_says_which_kind() {
    let (temp, host, fake) = test_host();
    start(&host, &words(&["echo"]), None, temp.path(), None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(
        wake(&host, BackgroundWake::AllOf(BackgroundKind::Agent))
            .await
            .unwrap(),
        WakeOutcome::NothingRunning(Some(BackgroundKind::Agent))
    );
    fake.wait("1", None).await.unwrap();
    fake.put_agent("parser", AgentState::Running);
    assert_eq!(
        wake(&host, BackgroundWake::AnyOf(BackgroundKind::Command))
            .await
            .unwrap(),
        WakeOutcome::NothingRunning(Some(BackgroundKind::Command))
    );
    assert!(fake.wake_calls.lock().unwrap().is_empty());

    // It ends between the listing and the host's selection.
    fake.settle_on_wake.lock().unwrap().push("2".to_owned());
    assert_eq!(
        wake(&host, BackgroundWake::All).await.unwrap(),
        WakeOutcome::NothingRunning(None)
    );
}

#[tokio::test]
async fn an_agent_that_has_ended_answers_with_its_state_and_arms_nothing() {
    let (_temp, host, fake) = test_host();
    let failed = fake.put_agent("parser", AgentState::Failed);
    assert_eq!(
        wake(&host, BackgroundWake::Job(failed)).await.unwrap(),
        WakeOutcome::AgentEnded(AgentState::Failed)
    );
    assert!(fake.wake_calls.lock().unwrap().is_empty());

    let ending = fake.put_agent("docs", AgentState::Running);
    fake.settle_on_wake.lock().unwrap().push(ending.clone());
    assert_eq!(
        wake(&host, BackgroundWake::Job(ending)).await.unwrap(),
        WakeOutcome::AgentEnded(AgentState::Finished)
    );
}

#[tokio::test]
async fn a_wake_the_host_did_not_arm_for_an_agent_is_an_error() {
    let (_temp, host, fake) = test_host();
    let id = fake.put_agent("parser", AgentState::Running);
    fake.omit_wake_report
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let error = wake(&host, BackgroundWake::Job(id)).await.unwrap_err();
    assert!(error.to_string().contains("did not arm a wake"), "{error}");
}

#[tokio::test]
async fn a_live_agent_is_armed_beside_a_job_that_cannot_be_checked() {
    let (_temp, host, fake) = test_host();
    start(
        &host,
        &words(&["echo"]),
        None,
        Path::new("/"),
        None,
        1 << 20,
    )
    .await
    .unwrap();
    let mut unverified = fake.status("1").await.unwrap();
    unverified.unverified = Some("guard cannot be checked".to_owned());
    fake.put(unverified);
    fake.put_agent("parser", AgentState::Running);
    assert_eq!(
        wake(&host, BackgroundWake::All).await.unwrap(),
        WakeOutcome::Armed {
            jobs: Vec::new(),
            agents: words(&["2"]),
            settled: Vec::new(),
            unverified: vec![BackgroundUnverified::new("1", "guard cannot be checked")],
        }
    );
}

#[tokio::test]
async fn a_failed_start_leaves_an_unsettled_guard_and_reports_cleanup() {
    let (temp, host, fake) = test_host();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    *fake.start_failure.lock().unwrap() = Some((true, true));
    let error = start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
            agents: Vec::new(),
            settled: Vec::new(),
            unverified: vec![servo_agent_sdk::BackgroundUnverified::new(
                "2",
                "guard cannot be checked"
            )],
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    fake.settle_on_wake.lock().unwrap().push("1".to_owned());
    let outcome = wake(&host, BackgroundWake::All).await.unwrap();
    match outcome {
        WakeOutcome::Armed {
            jobs,
            agents,
            settled,
            unverified,
        } => {
            assert_eq!(jobs, ["2"]);
            assert!(agents.is_empty());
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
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
        start(&host, &words(&["echo"]), None, &work, None, 10)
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
        WakeOutcome::NothingRunning(None)
    );
    assert!(
        wake(&host, BackgroundWake::Job("1".to_owned()))
            .await
            .is_err()
    );
    assert!(kill(&host, "1", None).await.is_err());
}

#[tokio::test]
async fn stopping_a_job_tells_the_host_which_call_asked() {
    let (temp, host, fake) = test_host();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    let call = CallId::new("call-1");

    kill(&host, "1", Some(&call)).await.unwrap();
    // One that has ended is still reported, because its end is then printed.
    kill(&host, "1", Some(&call)).await.unwrap();

    let asked = ("1".to_owned(), Some(call));
    assert_eq!(*fake.killed_for.lock().unwrap(), [asked.clone(), asked]);
}

#[tokio::test]
async fn a_wake_on_an_ended_job_tells_the_host_it_was_reported() {
    let (temp, host, fake) = test_host();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    start(&host, &words(&["echo"]), None, &work, None, 1 << 20)
        .await
        .unwrap();
    fake.wait("1", None).await.unwrap();

    let selector = BackgroundWake::Job("1".to_owned());
    let outcome = wake(&host, selector.clone()).await.unwrap();

    assert!(matches!(outcome, WakeOutcome::Settled { .. }));
    assert_eq!(*fake.wake_calls.lock().unwrap(), [selector]);
}
