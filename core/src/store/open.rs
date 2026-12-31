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

    /// The index entry as it stands now.
    #[must_use]
    pub fn meta(&self) -> SessionMeta {
        self.entry().meta.clone()
    }

    /// Every committed event the log held when it was opened, until
    /// [`take_log`](Self::take_log) moves them out.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        &self.log.events
    }

    /// Bytes dropped from a torn final line, which the caller tells a person.
    ///
    /// This is every byte the log has lost and no `session.resumed` has
    /// recorded yet, not only what this open dropped: a run that died before it
    /// could record the loss leaves the count in the session directory, and the
    /// next open reports it again rather than letting the warning die with it.
    #[must_use]
    pub fn dropped_bytes(&self) -> u64 {
        self.log.dropped_bytes
    }

    /// The log as found, in the shape a resume takes.
    #[must_use]
    pub fn log(&self) -> StoredLog {
        self.log.clone()
    }

    /// The log moved out for the one resume that consumes it, which leaves this
    /// handle holding no copy of the history.
    pub fn take_log(&mut self) -> StoredLog {
        std::mem::take(&mut self.log)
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

    fn entry(&self) -> MutexGuard<'_, Entry> {
        self.entry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn log_file(&self) -> MutexGuard<'_, LogFile> {
        self.log_file.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of the last event in the log, or 0 before there is one.
    pub(super) fn last_seq(&self) -> u64 {
        self.log_file().last_seq
    }

    /// Append `event`, which has to be committed, and give it back for the next sink in the
    /// chain once its line is in the log.
    pub(super) fn write_log(&self, event: Event) -> io::Result<Event> {
        let mut line =
            serde_json::to_vec(&event).map_err(|error| io::Error::other(format!("{error}")))?;
        // The newline is part of the same buffer because it is part of the
        // record: a second `write_all` is a window another writer can land
        // in, and a terminator that arrives after someone else's bytes ends
        // the wrong line.
        line.push(b'\n');
        let mut log = self.log_file();
        log.append(&self.dir, &line)?;
        log.last_seq = event.seq().unwrap_or(log.last_seq);
        self.note(&event);
        // The record now carries the count, so the sidecar is done. An
        // append is not durable until it is synced, so the count goes only
        // after a sync, or power loss could take both. A sync that fails
        // keeps it, which at worst repeats a warning.
        if matches!(&event.payload, EventPayload::SessionResumed { .. }) && self.sync(&log).is_ok()
        {
            clear_dropped(&self.dir);
        }
        // A turn boundary is the record's durability point: the whole
        // turn is in the OS before the frontend hears it is over, and a
        // power loss after this cannot take back a turn already reported.
        if matches!(&event.payload, EventPayload::TurnFinished { .. }) {
            self.sync(&log)?;
        }
        Ok(event)
    }

    /// Keep `meta.json` current for the event that was just appended.
    ///
    /// `session.created` is the one that publishes the entry: it is what gives
    /// the session an identity, and before it there is nothing a listing or a
    /// resume could use. Every later event updates the cache through the same
    /// projection a rebuild uses, so the live entry and the log cannot disagree
    /// about a title, a timestamp, or a status.
    fn note(&self, event: &Event) {
        let publish = matches!(event.payload, EventPayload::SessionCreated { .. });
        let mut entry = self.entry();
        let before = entry.meta.clone();
        let Entry { meta, named } = &mut *entry;
        apply(meta, named, event);
        if publish || *meta != before {
            // A failed index write costs a rebuild, not the session; the change it
            // carried stays in memory either way, so a later write cannot lose it.
            // The cache is atomically replaced now and synced at the turn boundary.
            let _ = write_meta(&self.dir, meta, Sync::Not);
        }
    }

    /// Make the log and the index durable.
    pub(crate) fn sync_log(&self) -> io::Result<()> {
        self.sync(&self.log_file())
    }

    fn sync(&self, log: &LogFile) -> io::Result<()> {
        if let Some(file) = &log.file {
            file.sync_all()?;
        }
        write_meta(&self.dir, &self.entry().meta, Sync::Full)
            .map_err(|error| io::Error::other(error.to_string()))
    }
}

/// What the index says of a session that is open.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(super) meta: SessionMeta,
    /// Whether a person has named the session, which a generated name must not replace.
    pub(super) named: bool,
}

/// The log of an open session, for what is appended to it.
#[derive(Debug, Default)]
pub(crate) struct LogFile {
    /// Opened with the first event that is written.
    file: Option<File>,
    last_seq: u64,
}

impl LogFile {
    /// The one that holds `events` already.
    pub(super) fn after(events: &[Event]) -> Self {
        Self {
            file: None,
            last_seq: events.last().and_then(Event::seq).unwrap_or(0),
        }
    }

    fn append(&mut self, dir: &Path, line: &[u8]) -> io::Result<()> {
        let file = match &mut self.file {
            Some(file) => file,
            none => {
                let path = dir.join(EVENTS_FILE);
                let file = durable::open_to_append(&path).map_err(|error| {
                    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
                })?;
                none.insert(file)
            }
        };
        file.write_all(line)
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
    open_regular(&path).map_err(|error| StoreError::io(&path, error))
}
