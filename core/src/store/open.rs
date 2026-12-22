use super::*;

impl OpenSession {
    /// The session's directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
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
        scan(&id, self.dir, self._lock, self.sync)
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
        write_reaped(&self.dir, reaped, self.sync)
    }

    /// Forget the pending outcomes, once the log records them.
    pub fn forget_reaped(&self) {
        clear_reaped(&self.dir);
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
                sync_dir(&self.dir, self.sync)?;
            }
            durable::atomic_write(&path, bytes, self.sync)
                .map_err(|error| StoreError::io(&path, error))?;
        }
        Ok(BlobRef::new(format!("sha256:{}", hash.as_str())))
    }

    /// A payload stored by [`OpenSession::write_blob`].
    pub fn read_blob(&self, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
        read_blob_in(&self.dir, blob)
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

    /// The sync strength this session's store uses.
    #[must_use]
    pub fn sync_mode(&self) -> SyncMode {
        self.sync
    }

    /// Append one complete log line through the session's shared descriptor.
    fn append_log(&self, line: &[u8]) -> io::Result<()> {
        let mut slot = self.log_file.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            let path = self.dir.join(EVENTS_FILE);
            let file = durable::open_log(&path).map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", path.display()))
            })?;
            *slot = Some(file);
        }
        let file = slot.as_mut().expect("just opened");
        file.write_all(line)
    }

    /// Flush the log descriptor, if one is open.
    pub(crate) fn sync_log(&self) -> io::Result<()> {
        let slot = self.log_file.lock().unwrap_or_else(PoisonError::into_inner);
        match slot.as_ref() {
            Some(file) => durable::sync_all(file, self.sync),
            None => Ok(()),
        }
    }

    /// Rewrite the index, for fields a caller owns rather than the log.
    pub fn update_meta(&self, change: impl FnOnce(&mut SessionMeta)) -> Result<(), StoreError> {
        let mut guard = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        change(&mut meta);
        write_meta(&self.dir, &meta, self.sync)?;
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

impl LogSink {
    /// Keep `meta.json` current for the event that was just appended.
    ///
    /// `session.created` is the one that publishes the entry: it is what gives
    /// the session an identity, and before it there is nothing a listing or a
    /// resume could use. Every later event updates the cache through the same
    /// projection a rebuild uses, so the live entry and the log cannot disagree
    /// about a title, a timestamp, or a status.
    fn note(&self, event: &Event) {
        let publish = matches!(event.payload, EventPayload::SessionCreated { .. });
        self.update(publish, event);
    }

    /// Rewrite the index for a change in memory.
    fn update(&self, publish: bool, event: &Event) {
        let mut guard = self
            .open
            .meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        let mut named = self.open.named.load(Ordering::SeqCst);
        apply(&mut meta, &mut named, event);
        if !publish && meta == *guard {
            self.open.named.store(named, Ordering::SeqCst);
            return;
        }
        // A failed index write costs a rebuild, not the session; the change it
        // carried stays in memory either way, so a later write cannot lose it.
        // The cache is atomically replaced now and synced at the turn boundary.
        let _ = write_meta_cache(self.open.dir(), &meta);
        *guard = meta;
        self.open.named.store(named, Ordering::SeqCst);
    }
}

impl EventSink for LogSink {
    fn sync(&self) -> io::Result<()> {
        self.open.sync_log()?;
        write_meta(self.open.dir(), &self.open.meta(), self.open.sync)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn write(&self, event: Event) -> io::Result<()> {
        if event.is_committed() {
            let mut line =
                serde_json::to_vec(&event).map_err(|error| io::Error::other(format!("{error}")))?;
            // The newline is part of the same buffer because it is part of the
            // record: a second `write_all` is a window another writer can land
            // in, and a terminator that arrives after someone else's bytes ends
            // the wrong line.
            line.push(b'\n');
            self.open.append_log(&line)?;
            if matches!(&event.payload, EventPayload::SessionResumed { .. }) {
                // The record now carries the count, so the sidecar is done. It
                // is cleared only here, after the append is durable, so the
                // fact cannot fall between the two writes.
                clear_dropped(self.open.dir());
            }
            self.note(&event);
            // A turn boundary is the record's durability point: the whole
            // turn is in the OS before the frontend hears it is over, and a
            // power loss after this cannot take back a turn already reported.
            if matches!(&event.payload, EventPayload::TurnFinished { .. }) {
                <Self as EventSink>::sync(self)?;
            }
        }
        match &self.forward {
            Some(forward) => forward.write(event),
            None => Ok(()),
        }
    }
}
