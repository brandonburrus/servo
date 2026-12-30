use super::*;

impl OpenSession {
    /// The session's directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether the session belongs to a run that is not saved.
    #[must_use]
    pub fn is_unsaved(&self) -> bool {
        is_unsaved(&self.dir)
    }

    /// Read and repair the log, then rebuild the index from it.
    ///
    /// A handle from [`SessionStore::open_locked`] needs this before anything
    /// reads the history; on one that is already complete it changes nothing.
    pub fn scan(self) -> Result<Self, StoreError> {
        if self.log.is_some() {
            return Ok(self);
        }
        let id = self.meta().id;
        scan(&id, self.dir, self._lock)
    }

    /// The index entry as it stands now.
    #[must_use]
    pub fn meta(&self) -> SessionMeta {
        self.meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every committed event the log held when it was scanned.
    ///
    /// Empty on a handle [`SessionStore::open_locked`] returned, which has not
    /// read the log yet.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        self.log
            .as_ref()
            .map_or(&[][..], |log| log.events.as_slice())
    }

    /// Bytes dropped from a torn final line, which the caller tells a person.
    ///
    /// This is every byte the log has lost and no `session.resumed` has
    /// recorded yet, not only what this open dropped: a run that died before it
    /// could record the loss leaves the count in the session directory, and the
    /// next open reports it again rather than letting the warning die with it.
    #[must_use]
    pub fn dropped_bytes(&self) -> u64 {
        self.log.as_ref().map_or(0, |log| log.dropped_bytes)
    }

    /// The log as found, in the shape a resume takes.
    #[must_use]
    pub fn log(&self) -> StoredLog {
        self.log.clone().unwrap_or_default()
    }

    /// The log moved out for the one resume that consumes it, which leaves this
    /// handle holding no copy of the history.
    pub fn take_log(&mut self) -> StoredLog {
        self.log.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// What an earlier resume found running in `run/` and did not record.
    ///
    /// The executor deletes the record it settles, so an outcome that reached
    /// only this file is still the only account of that command. An outcome
    /// this process reached itself is not here yet: it goes in with
    /// [`OpenSession::remember_reaped`].
    ///
    /// Each outcome is its verdict and the file name of the `run/` record that
    /// settled it, when the sidecar kept one. The name is the identity: `Gone`
    /// names no process, and a number can belong to something else by the next
    /// resume, so a caller matching this against a fresh verdict has only the
    /// name to tell one record from another. A file written before names were
    /// kept reads back with the verdict and no name.
    ///
    /// A missing file is no outcomes. A file that exists but cannot be read or
    /// parsed is an error: it may hold a verdict about a group that is still
    /// running, so a caller must not treat it as empty and then overwrite it.
    pub fn pending_reaped(&self) -> Result<Vec<(Reaped, Option<String>)>, StoreError> {
        read_reaped(&self.dir)
    }

    /// Keep outcomes where a crash cannot take them, until the log records them.
    ///
    /// Takes the pairs [`OpenSession::pending_reaped`] returns, so a verdict
    /// written back still names the record it settled and the next resume can
    /// match a fresh verdict against it rather than adding a second opinion.
    pub fn remember_reaped(&self, reaped: &[(Reaped, Option<String>)]) -> Result<(), StoreError> {
        write_reaped(&self.dir, reaped)
    }

    /// Forget the pending outcomes, once the log records them.
    ///
    /// The log is synced first, so power loss cannot take both the records and
    /// the outcomes they came from. A log that cannot be synced keeps them.
    pub fn forget_reaped(&self) {
        if self.sync_log().is_ok() {
            clear_reaped(&self.dir);
        }
    }

    /// The sink the session writes through: append the log, flush it at turn
    /// boundaries, keep the
    /// index current, then hand the event to the frontend.
    ///
    /// The sink holds the session itself, not a copy of its path and metadata:
    /// an emitter that outlives every other handle still owns the lock, so
    /// another process cannot open the same log while this one can append.
    pub fn sink(self: &Arc<Self>, forward: Arc<dyn EventSink>) -> Arc<dyn EventSink> {
        Arc::new(LogSink {
            open: Arc::clone(self),
            forward: Some(forward),
        })
    }

    /// The durable half of [`OpenSession::sink`], with nothing to hand the event
    /// to afterwards.
    ///
    /// What comes between the log and the frontend is not the log's to order: a
    /// fanout that keeps the committed events and broadcasts them has to record
    /// an event the log already has, so it takes the append here and forwards the
    /// event itself after the record is made.
    pub fn append_only(self: &Arc<Self>) -> Arc<dyn EventSink> {
        Arc::new(LogSink {
            open: Arc::clone(self),
            forward: None,
        })
    }

    /// Store a payload under its own hash, and say where it is.
    ///
    /// Writing the same bytes twice is not an error and not a second copy: the
    /// name is the content.
    pub fn write_blob(&self, bytes: &[u8]) -> Result<BlobRef, StoreError> {
        let hash = sha256_hex(bytes);
        let dir = self.dir.join(BLOBS_DIR);
        let path = dir.join(hash.as_str());
        // A name only stands for its content when the file under it hashes to
        // that name. A zero-length, corrupt or replaced blob is written again
        // instead of being trusted because the path exists; an existing valid
        // copy is left alone. Two writers of the same payload each install a
        // complete file under a unique temporary name, so neither sees a
        // partial write.
        if !blob_matches(&path, hash.as_str()) {
            let existed = fs::symlink_metadata(&dir).is_ok();
            ensure_private_dir(&dir).map_err(|error| StoreError::io(&dir, error))?;
            if !existed {
                durable::sync_dir_before_log(&self.dir)
                    .map_err(|error| StoreError::io(&self.dir, error))?;
            }
            durable::atomic_write_before_log(&path, bytes)
                .map_err(|error| StoreError::io(&path, error))?;
        }
        Ok(BlobRef::new(format!("sha256:{}", hash.as_str())))
    }

    /// A payload stored by [`OpenSession::write_blob`].
    pub fn read_blob(&self, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
        read_blob_in(&self.dir, blob)
    }

    /// How large a stored payload is, without reading it.
    pub(crate) fn blob_size(&self, blob: &BlobRef) -> Result<u64, StoreError> {
        let path = blob_path_in(&self.dir, blob)?;
        let found = fs::symlink_metadata(&path).map_err(|error| StoreError::io(&path, error))?;
        Ok(found.len())
    }

    /// Open the saved output that a result says is at `path`, which only counts for its name.
    pub(crate) fn open_output(&self, path: &str) -> Result<File, StoreError> {
        output_in(&self.dir, &self.meta().id, path)
    }

    /// Where full command output goes: `outputs/bash-<n>.txt`.
    #[must_use]
    pub fn outputs_dir(&self) -> PathBuf {
        self.dir.join(OUTPUTS_DIR)
    }

    /// Where a running command's process group is recorded, so the next resume can
    /// tell what this process left running.
    #[must_use]
    pub fn run_dir(&self) -> PathBuf {
        self.dir.join(RUN_DIR)
    }

    /// Where the session's command shims live, so its shell finds them first.
    #[must_use]
    pub fn bin_dir(&self) -> PathBuf {
        self.dir.join(BIN_DIR)
    }

    /// A private, host-owned temporary directory for this session.
    #[must_use]
    pub fn temp_dir(&self) -> PathBuf {
        self.dir.join(SESSION_TMP_DIR)
    }

    /// The running writer's command channel, started on first use.
    fn writer(&self) -> io::Result<SyncSender<LogCommand>> {
        let mut slot = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            let (tx, rx) = mpsc::sync_channel(LOG_QUEUE_CAPACITY);
            let state = LogWriterState {
                dir: self.dir.clone(),
                meta: Arc::clone(&self.meta),
                named: Arc::clone(&self.named),
                file: None,
            };
            let join = thread::Builder::new()
                .name("servo-log-writer".to_owned())
                .spawn(move || run_writer(state, rx))
                .map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("the log writer did not start: {error}"),
                    )
                })?;
            *slot = Some(LogWriter {
                tx: tx.clone(),
                join: Some(join),
            });
        }
        Ok(slot.as_ref().expect("just started").tx.clone())
    }

    /// Append one committed event through the writer thread and return it for
    /// the next sink in the chain. The ack is what keeps the event un-broadcast
    /// until its line is in the log.
    pub(super) fn write_log(&self, event: Event) -> io::Result<Event> {
        let tx = self.writer()?;
        let (ack, reply) = mpsc::sync_channel(1);
        tx.send(LogCommand::Write {
            event: Box::new(event),
            ack,
        })
        .map_err(|_| io::Error::other("the session's log writer has stopped"))?;
        reply
            .recv()
            .map_err(|_| io::Error::other("the session's log writer has stopped"))?
    }

    /// Flush the log descriptor and the index, waiting for the writer to do it.
    pub(crate) fn sync_log(&self) -> io::Result<()> {
        let tx = match self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            Some(writer) => writer.tx.clone(),
            None => {
                return write_meta(&self.dir, &self.meta())
                    .map_err(|error| io::Error::other(error.to_string()));
            }
        };
        let (ack, reply) = mpsc::sync_channel(1);
        tx.send(LogCommand::Sync { ack })
            .map_err(|_| io::Error::other("the session's log writer has stopped"))?;
        reply
            .recv()
            .map_err(|_| io::Error::other("the session's log writer has stopped"))?
    }

    /// Rewrite the index, for fields a caller owns rather than the log.
    pub fn update_meta(&self, change: impl FnOnce(&mut SessionMeta)) -> Result<(), StoreError> {
        let mut guard = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        change(&mut meta);
        write_meta(&self.dir, &meta)?;
        *guard = meta;
        Ok(())
    }
}

/// The store's sink: the log first, whoever is next second.
///
/// The log is the record, so its complete line is handed to the OS before
/// anything else sees the event: a frontend that crashes, or a stdout consumer
/// that goes away, cannot cost the session its history. A turn boundary syncs
/// the log before the frontend is told the turn is over; the index is updated
/// after each write and its failure is not fatal, because it is rebuildable
/// from the log.
struct LogSink {
    /// The session as well as its path and metadata: the lock lives here.
    open: Arc<OpenSession>,
    /// What to hand the event to once the log has it, or nothing for a sink
    /// that is only the append.
    forward: Option<Arc<dyn EventSink>>,
}

impl std::fmt::Debug for LogSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogSink")
            .field("dir", &self.open.dir())
            .finish_non_exhaustive()
    }
}

/// How many appends may wait behind the writer before a caller blocks.
const LOG_QUEUE_CAPACITY: usize = 128;

/// One request to the session's writer thread.
pub(crate) enum LogCommand {
    Write {
        event: Box<Event>,
        ack: SyncSender<io::Result<Event>>,
    },
    Sync {
        ack: SyncSender<io::Result<()>>,
    },
    Shutdown {
        ack: SyncSender<()>,
    },
}

/// The writer thread and its channel. Dropping it stops the thread before the
/// session's directory or lock is released.
pub(crate) struct LogWriter {
    pub(super) tx: SyncSender<LogCommand>,
    join: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for LogWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogWriter").finish_non_exhaustive()
    }
}

impl Drop for LogWriter {
    fn drop(&mut self) {
        let (ack, reply) = mpsc::sync_channel(1);
        if self.tx.send(LogCommand::Shutdown { ack }).is_ok() {
            let _ = reply.recv();
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// What the writer thread owns: the open log descriptor and the shared index.
struct LogWriterState {
    dir: PathBuf,
    meta: Arc<Mutex<SessionMeta>>,
    named: Arc<AtomicBool>,
    file: Option<File>,
}

impl LogWriterState {
    fn append_line(&mut self, line: &[u8]) -> io::Result<()> {
        if self.file.is_none() {
            let path = self.dir.join(EVENTS_FILE);
            let file = durable::open_log(&path).map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", path.display()))
            })?;
            self.file = Some(file);
        }
        self.file.as_mut().expect("just opened").write_all(line)
    }

    fn sync(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_ref() {
            file.sync_all()?;
        }
        write_meta(
            &self.dir,
            &self.meta.lock().unwrap_or_else(PoisonError::into_inner),
        )
        .map_err(|error| io::Error::other(error.to_string()))
    }

    /// Keep `meta.json` current for the event that was just appended.
    ///
    /// `session.created` is the one that publishes the entry: it is what gives
    /// the session an identity, and before it there is nothing a listing or a
    /// resume could use. Every later event updates the cache through the same
    /// projection a rebuild uses, so the live entry and the log cannot disagree
    /// about a title, a timestamp, or a status.
    fn note(&mut self, event: &Event) {
        let publish = matches!(event.payload, EventPayload::SessionCreated { .. });
        let mut guard = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        let mut named = self.named.load(Ordering::SeqCst);
        apply(&mut meta, &mut named, event);
        if !publish && meta == *guard {
            self.named.store(named, Ordering::SeqCst);
            return;
        }
        // A failed index write costs a rebuild, not the session; the change it
        // carried stays in memory either way, so a later write cannot lose it.
        // The cache is atomically replaced now and synced at the turn boundary.
        let _ = write_meta_cache(&self.dir, &meta);
        *guard = meta;
        self.named.store(named, Ordering::SeqCst);
    }

    fn write(&mut self, event: Event) -> io::Result<Event> {
        if event.is_committed() {
            let mut line =
                serde_json::to_vec(&event).map_err(|error| io::Error::other(format!("{error}")))?;
            // The newline is part of the same buffer because it is part of the
            // record: a second `write_all` is a window another writer can land
            // in, and a terminator that arrives after someone else's bytes ends
            // the wrong line.
            line.push(b'\n');
            self.append_line(&line)?;
            self.note(&event);
            // The record now carries the count, so the sidecar is done. An
            // append is not durable until it is synced, so the count goes only
            // after a sync, or power loss could take both. A sync that fails
            // keeps it, which at worst repeats a warning.
            if matches!(&event.payload, EventPayload::SessionResumed { .. }) && self.sync().is_ok()
            {
                clear_dropped(&self.dir);
            }
            // A turn boundary is the record's durability point: the whole
            // turn is in the OS before the frontend hears it is over, and a
            // power loss after this cannot take back a turn already reported.
            if matches!(&event.payload, EventPayload::TurnFinished { .. }) {
                self.sync()?;
            }
        }
        Ok(event)
    }
}

fn run_writer(mut state: LogWriterState, rx: Receiver<LogCommand>) {
    while let Ok(command) = rx.recv() {
        match command {
            LogCommand::Write { event, ack } => {
                let _ = ack.send(state.write(*event));
            }
            LogCommand::Sync { ack } => {
                let _ = ack.send(state.sync());
            }
            LogCommand::Shutdown { ack } => {
                if let Some(file) = state.file.as_mut() {
                    let _ = file.flush();
                }
                let _ = ack.send(());
                break;
            }
        }
    }
}

impl EventSink for LogSink {
    fn wants_transient(&self) -> bool {
        false
    }

    fn sync(&self) -> io::Result<()> {
        self.open.sync_log()
    }

    fn write(&self, event: Event) -> io::Result<()> {
        if !event.is_committed() {
            return match &self.forward {
                Some(forward) => forward.write(event),
                None => Ok(()),
            };
        }
        let event = self.open.write_log(event)?;
        match &self.forward {
            Some(forward) => forward.write(event),
            None => Ok(()),
        }
    }
}

/// Open the saved output of the session `id` in `dir` that a result says is at `path`.
pub(super) fn output_in(dir: &Path, id: &SessionId, path: &str) -> Result<File, StoreError> {
    let name = codec::spill_file(path, id).ok_or_else(|| {
        let error = io::Error::new(io::ErrorKind::NotFound, "this session did not save it");
        StoreError::io(Path::new(path), error)
    })?;
    let path = dir.join(OUTPUTS_DIR).join(name);
    files::open_log(&path).map_err(|error| StoreError::io(&path, error))
}
