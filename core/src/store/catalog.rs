use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::protocol::AutomationRun;
use servo_agent_plugin_sdk::{HistoryPage, resume};

use super::*;
use crate::view::StoredConversation;

/// The longest a session is waited for while it is trimmed.
const TRIMMED_WITHIN: Duration = Duration::from_secs(10);

/// How long a probe of a lock has it at the most.
const PROBED_WITHIN: Duration = Duration::from_millis(2);

impl SessionStore {
    /// A store at `<home>/sessions`, the layout `SERVO_HOME` names.
    #[must_use]
    pub fn new(home: impl AsRef<Path>) -> Self {
        Self::at(home.as_ref().join("sessions"))
    }

    /// A store whose root is the sessions directory itself.
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The directory holding every session.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The one session a prefix names.
    ///
    /// A person reads a short id off a listing and types it back, so a prefix is
    /// answered as the id it starts, in either case. One that starts more than one is refused
    /// rather than resolved to the first: continuing the wrong conversation is
    /// worse than being asked for more of the id.
    ///
    /// Read from the directory names, and whether each is marked unsaved. No lock is
    /// taken and no log is read, so this is the step that comes before a session is
    /// locked.
    ///
    /// A session of a run that is not saved is never the answer. It does not make a
    /// prefix ambiguous either, and it is named in the refusal only when the prefix
    /// starts nothing else.
    pub fn resolve(&self, prefix: &str) -> Result<SessionId, StoreError> {
        let wanted = SessionId::from(prefix.to_owned());
        validate_id(&wanted)?;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound(wanted));
            }
            Err(error) => return Err(StoreError::io(&self.root, error)),
        };
        let mut matches = Vec::new();
        let mut unsaved = None;
        let going = crate::storage::going(self);
        for entry in entries {
            let entry = entry.map_err(|error| StoreError::io(&self.root, error))?;
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && name
                    .get(..prefix.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            {
                let id = SessionId::from(name.to_owned());
                if going.contains(&id) {
                    continue;
                }
                if !is_unsaved(&entry.path()) {
                    matches.push(id);
                } else if unsaved.as_ref().is_none_or(|first| id < *first) {
                    unsaved = Some(id);
                }
            }
        }
        match matches.len() {
            0 => Err(unsaved.map_or(StoreError::NotFound(wanted), StoreError::Unsaved)),
            1 => Ok(matches.remove(0)),
            _ => Err(StoreError::Ambiguous {
                prefix: prefix.to_owned(),
                matches,
            }),
        }
    }

    /// The directory for one session, whether or not it exists.
    ///
    /// The id has to be a single plain directory name: one that is empty, is
    /// `.` or `..`, or holds a separator would name the store root or something
    /// outside it. This rejects that before anything touches the filesystem.
    pub fn dir(&self, id: &SessionId) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        Ok(self.root.join(id.as_str()))
    }

    /// The folder that session `id` works in, when its index can say so.
    #[must_use]
    pub fn cwd_of(&self, id: &SessionId) -> Option<PathBuf> {
        let meta = read_meta(&self.dir(id).ok()?).ok()?;
        (meta.id == *id).then(|| PathBuf::from(meta.cwd))
    }

    /// The session that started `id` as an agent, when it is one.
    #[must_use]
    pub fn parent_of(&self, id: &SessionId) -> Option<SessionId> {
        self.listed(id).ok()??.parent_id
    }

    /// Whether an automation started session `id`, as the first line of its log says.
    #[must_use]
    pub fn is_of_automation(&self, id: &SessionId) -> bool {
        self.automation_of(id).is_some()
    }

    /// The run of an automation that session `id` is, as the first line of its log says.
    #[must_use]
    pub fn automation_of(&self, id: &SessionId) -> Option<AutomationRun> {
        self.begun_by(id).0
    }

    /// The run of an automation that session `id` is, and what a plugin opened it for.
    pub(crate) fn begun_by(&self, id: &SessionId) -> (Option<AutomationRun>, Option<String>) {
        let log = self.dir(id).ok().map(|dir| dir.join(EVENTS_FILE));
        let first = log.and_then(|log| durable::first_line(&log, MAX_PRIVATE_FILE_BYTES).ok()?);
        let first = first.and_then(|line| Logged::parse_line(&line).ok());
        match first.map(|first| first.into_event().payload) {
            Some(EventPayload::SessionCreated {
                automation,
                purpose,
                ..
            }) => (automation, purpose),
            _ => (None, None),
        }
    }

    /// What the index of session `id` says, without a look at its log.
    pub(crate) fn index(&self, id: &SessionId) -> Option<SessionMeta> {
        read_meta(&self.dir(id).ok()?).ok()
    }

    /// What a listing says of session `id`, which reads its log when it has no index.
    ///
    /// # Errors
    ///
    /// When its log cannot be read.
    pub fn listed(&self, id: &SessionId) -> Result<Option<SessionMeta>, StoreError> {
        listed_meta(&self.dir(id)?, id)
    }

    /// Make a session directory and take its lock.
    ///
    /// No index entry is written here. A session becomes discoverable when its
    /// first event, `session.created`, is committed; until then it is a
    /// directory holding a lock, and a crash in that window leaves nothing a
    /// listing or a resume would pick up.
    pub fn create(&self, new: NewSession) -> Result<OpenSession, StoreError> {
        self.create_under(crate::id::new_session_id(), new, None, None)
    }

    /// Make a session directory for a child of `parent` at `depth`.
    ///
    /// The child is an ordinary session in the store, one directory beside the
    /// parent's, and `parent_id` in its index is what makes it a child. It is
    /// listed, locked, resumed and recovered exactly like a session someone
    /// started, because everything that reads a session reads it that way. A child
    /// of a session that is not saved is not saved either.
    pub fn create_child(
        &self,
        parent: &SessionId,
        depth: u8,
        new: NewSession,
    ) -> Result<OpenSession, StoreError> {
        let top = unsaved_top(&self.dir(parent)?)?;
        let id = crate::id::new_session_id();
        self.create_under(id, new, Some((parent.clone(), depth)), top)
    }

    /// Make the session `id`, below `parent` when there is one, and marked as one of
    /// the run that started with `unsaved` when there is one.
    pub(super) fn create_under(
        &self,
        id: SessionId,
        new: NewSession,
        parent: Option<(SessionId, u8)>,
        unsaved: Option<SessionId>,
    ) -> Result<OpenSession, StoreError> {
        let dir = self.dir(&id)?;
        self.make_dirs(&dir)?;

        let lock = self.lock(&id, &dir)?;
        let discard = Discard::made(dir.clone());
        if let Some(top) = &unsaved {
            mark_unsaved(&dir, top)?;
        }
        let now = utc_now();
        let chat = parent.is_none() && is_chat(&new.cwd, &id);
        let meta = SessionMeta::new(
            id.clone(),
            new.cwd,
            None,
            now.clone(),
            now,
            new.model,
            new.provider,
            new.api,
            parent.as_ref().map(|(id, _)| id.clone()),
            parent.map_or(0, |(_, depth)| depth),
            None,
            SessionStatus::Idle,
            new.servo_version,
        )
        .as_chat(chat);

        Ok(OpenSession {
            dir,
            entry: Mutex::new(Entry { meta, named: false }),
            log: StoredLog::default(),
            log_file: Mutex::new(LogFile::default()),
            _discard: discard,
            _lock: lock,
        })
    }

    /// Take the lock on an existing session and read its log.
    ///
    /// The tail of the log is repaired here, before anyone can append to it: a
    /// half-written final line is dropped rather than folded into the session.
    /// The index is then rebuilt from the log, because the log is the record: a
    /// cache left behind by a crash, an ignored write, or an earlier run must
    /// never decide which model or title a resume gets.
    pub fn open(&self, id: &SessionId) -> Result<OpenSession, StoreError> {
        self.lock_only(id)?.into_session()
    }

    /// Name a stored session: append a `session.renamed` to its log and put the
    /// name in its index.
    ///
    /// The name is checked before the session is touched, and what comes back is
    /// the title as it is stored, which is the name trimmed and cut to the length a
    /// listing shows. The session is opened the way a resume opens it, under its
    /// lock, so a session another process is running is refused rather than
    /// written to from two places, and a torn tail is repaired before the record
    /// follows it. Nothing else is written: no `session.resumed`, and the session
    /// keeps the date it had, because a name is not activity.
    pub fn rename(&self, id: &SessionId, name: &str) -> Result<String, StoreError> {
        let title = chosen_title(name).map_err(StoreError::Name)?;
        self.record(
            self.open(id)?,
            CommittedPayload::SessionRenamed {
                title: title.clone(),
                generated: false,
            },
        )?;
        Ok(title)
    }

    /// Give the session `open` holds another folder: append `session.moved` to its
    /// log and put the folder in its index. The folder it had is answered.
    ///
    /// Nothing but the record changes. The caller holds the lock and has settled
    /// what was left running. The handle is given up, since the events it read no
    /// longer end the log.
    pub fn record_move(&self, open: OpenSession, to: &str) -> Result<String, StoreError> {
        let from = super::forking::folder_of(open.events())
            .ok_or_else(|| StoreError::NotInitialized(open.meta().id))?;
        self.record(
            open,
            CommittedPayload::SessionMoved {
                from: from.clone(),
                to: to.to_owned(),
                fork: None,
            },
        )?;
        Ok(from)
    }

    /// Append `payload` to the log of the session `open` holds, and nothing else. The
    /// handle is given up, since the events it read no longer end the log.
    pub fn record(&self, open: OpenSession, payload: CommittedPayload) -> Result<(), StoreError> {
        let open = Arc::new(open);
        let event = Event::committed(open.last_seq() + 1, utc_now(), payload);
        let sink = open.append_only();
        // No turn ends after it, so nothing else would make it durable.
        let written = sink
            .write(event)
            .and_then(|()| sink.sync())
            .map_err(|error| StoreError::io(&open.dir().join(EVENTS_FILE), error));
        match &written {
            Ok(()) => {
                let _ = save_usage(open.dir());
            }
            Err(_) => discard_usage(open.dir()),
        }
        written
    }

    /// Keep the session `id` from running a turn for as long as the answer is held, or
    /// `None` while it runs one. A turn that is started meanwhile waits.
    pub fn hold_turns(&self, id: &SessionId) -> Result<Option<TurnLock>, StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }
        TurnLock::take(&dir).map_err(|error| StoreError::io(&dir.join(TURN_LOCK_FILE), error))
    }

    /// A session's committed events, read without its lock.
    ///
    /// A reader that must not disturb what it is reading from — a resume of a
    /// child asking its parent what it was spawned with, while the parent is
    /// still running — cannot open it: the lock is exclusive, and what a running
    /// servo holds would come back as `SessionLocked` for a question the child's
    /// own record already answers. The log is append-only and one record is one
    /// line, so what is on disk is what was committed; a torn tail is left alone
    /// here, exactly as a listing leaves it, and nothing is repaired.
    ///
    /// A session with no log has no events, which is a question not yet
    /// answered, not an error: the caller decides what an absent record means.
    pub fn committed(&self, id: &SessionId) -> Result<Vec<Event>, StoreError> {
        Ok(read_log(&self.dir(id)?)?.events)
    }

    /// What a session did, read as [`SessionStore::committed`] reads its log, with that of
    /// its agents.
    pub fn inspection(
        &self,
        id: &SessionId,
    ) -> Result<servo_agent_plugin_sdk::Inspection, StoreError> {
        crate::inspect::inspect_stored(self, id)
    }

    /// A file that was sent in a session, checked against the hash it is named by: something
    /// else may have changed the copy on disk.
    pub fn sent_file(&self, id: &SessionId, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
        let dir = self.dir(id)?;
        let bytes = read_blob_in(&dir, blob)?;
        if blobs::blob_name(blob)? == sha256_hex(&bytes).as_str() {
            return Ok(bytes);
        }
        let changed = io::Error::new(io::ErrorKind::InvalidData, "the stored copy was changed");
        Err(StoreError::io(&blobs::blob_path_in(&dir, blob)?, changed))
    }

    /// Open the saved output of a session that a result says is at `path`, which only counts for
    /// its name.
    pub fn saved_output(&self, id: &SessionId, path: &str) -> Result<fs::File, StoreError> {
        super::open::output_in(&self.dir(id)?, id, path)
    }

    /// How long the log of a session is, in bytes.
    pub fn log_bytes(&self, id: &SessionId) -> Result<u64, StoreError> {
        let path = self.dir(id)?.join(EVENTS_FILE);
        match fs::metadata(&path) {
            Ok(found) => Ok(found.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(StoreError::io(&path, error)),
        }
    }

    /// The conversation of a session as blocks, read as [`SessionStore::committed`] reads its
    /// log. When no process has the session, what its log leaves unfinished is over.
    pub fn conversation(&self, id: &SessionId) -> Result<StoredConversation, StoreError> {
        // Before the log is read: a session that ends in between is only shown as unfinished.
        let held = self.holder(id)?.is_some();
        let path = self.dir(id)?.join(EVENTS_FILE);
        let mut conversation = StoredConversation::new(path.clone());
        let log = match open_regular(&path) {
            Ok(log) => log,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(conversation),
            Err(error) => return Err(StoreError::io(&path, error)),
        };
        each_event(&path, BufReader::new(log), |event, line| {
            conversation.apply(&event, line.len() + 1);
        })?;
        if !held {
            conversation.over();
        }
        Ok(conversation)
    }

    /// The page of about `limit` of the newest events of a session, read as
    /// [`SessionStore::committed`] reads them.
    pub fn newest(&self, id: &SessionId, limit: usize) -> Result<HistoryPage, StoreError> {
        crate::events::stored_page(&self.dir(id)?.join(EVENTS_FILE), None, limit)
    }

    /// The page of about `limit` events of a session around the one numbered `seq`, read as
    /// [`SessionStore::committed`] reads them.
    pub fn around(
        &self,
        id: &SessionId,
        seq: u64,
        limit: usize,
    ) -> Result<HistoryPage, StoreError> {
        crate::events::stored_page(&self.dir(id)?.join(EVENTS_FILE), Some(seq), limit)
    }

    /// The sessions a session started as children, in the order its log names
    /// them.
    ///
    /// A resume settles what the session below it left running, and the parent's
    /// `child.spawned` is the only place that link is written. It is read the way
    /// [`SessionStore::committed`] reads a log, without the lock and without
    /// repairing anything, but line by line and forgiving: a line that does not
    /// parse is skipped instead of failing the read, because the log a crash
    /// killed ends in a torn line, and one corrupt record fails an `open` while
    /// saying nothing about the children around it, which may be the ones still
    /// running. A fork is left out: it is an independent session, not work the
    /// parent was waiting on. A session with no log started nothing.
    ///
    /// A user fork copies its source's records, `child.spawned` included, and the
    /// ones it copied stay history: the sessions they name are the source's, and
    /// the source is the session a resume settles them for. They are told apart by
    /// the fork's `session.created`, whose `forked_from.seq` is the last record
    /// copied; what the fork spawns after that is its own. A log whose first
    /// record will not read cannot say it was a fork, and names every child it can
    /// read: settling a child twice costs a lock, and skipping one that is still
    /// running costs the workspace.
    ///
    /// The cost is one read of the whole log, and a resume does it for every
    /// descendant. The upgrade path, if that ever matters, is a marker under
    /// `run/` written when the child is made.
    pub fn children_of(&self, id: &SessionId) -> Result<Vec<SessionId>, StoreError> {
        let path = self.dir(id)?.join(EVENTS_FILE);
        let log = match open_regular(&path) {
            Ok(log) => log,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::io(&path, error)),
        };
        let spawn = memchr::memmem::Finder::new("child.spawned");
        let mut copied_through = 0;
        let mut children = Vec::new();
        each_line(&path, BufReader::new(log), |number, line| {
            let text = match line.strip_suffix(b"\n") {
                Some(text) => {
                    gate_schema_line(&path, text, number)?;
                    text
                }
                None => line,
            };
            if number == 1 {
                copied_through = Logged::parse_line(text)
                    .ok()
                    .and_then(|record| match record.into_event().payload {
                        EventPayload::SessionCreated {
                            forked_from: Some(from),
                            ..
                        } => Some(from.seq),
                        _ => None,
                    })
                    .unwrap_or(0);
            }
            // A log holds every reply the model wrote, and only a handful of its
            // lines can name a child: the cheap test keeps a resume from parsing
            // the rest of them for it.
            if spawn.find(text).is_none() {
                return Ok(());
            }
            let Ok(record) = Logged::parse_line(text) else {
                return Ok(());
            };
            let event = record.into_event();
            if event.seq().is_some_and(|seq| seq <= copied_through) {
                return Ok(());
            }
            if let EventPayload::ChildSpawned {
                child_id,
                kind: ChildKind::Child,
                ..
            } = event.payload
                && !children.contains(&child_id)
            {
                children.push(child_id);
            }
            Ok(())
        })?;
        Ok(children)
    }

    /// Take the lock on an existing session and hold nothing but its directory.
    ///
    /// One step further back than [`SessionStore::open`]: neither the
    /// index nor the log is read, so this succeeds for a session whose
    /// `meta.json` is missing and whose log cannot be parsed. That is what a
    /// resume needs, because the command a killed servo left running is
    /// recorded in `run/` and is settled before anything is read: failing the
    /// resume on an unreadable log first would leave that command's process
    /// group running against the workspace the new session is about to use.
    ///
    /// [`LockedDir::into_session`] is the read that follows, on this same lock,
    /// and it is the one that can fail on the index or the log.
    pub fn lock_only(&self, id: &SessionId) -> Result<LockedDir, StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }

        let lock = self.lock(id, &dir)?;
        Ok(LockedDir {
            id: id.clone(),
            dir,
            _lock: lock,
        })
    }

    /// The process holding `id` open, or `None` when no process does.
    ///
    /// A shared lock is tried without waiting and dropped at once, so the probe
    /// never writes the pid file and never blocks. It holds that shared lock for
    /// the moment it takes to drop it: a resume that tries to take the session in
    /// that same moment looks a second time before it says that the session is locked.
    pub fn holder(&self, id: &SessionId) -> Result<Option<u32>, StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }
        let path = dir.join(LOCK_FILE);
        let mut options = OpenOptions::new();
        options.read(true);
        let file = match open_private(&path, &mut options) {
            Ok(file) => file,
            // A session that was never locked has no lock file, and nothing holds it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(StoreError::io(&path, error)),
        };
        held_by(id, &path, file)
    }

    /// The newest session a person started in the checkout `cwd` is in, or in `cwd`
    /// itself outside one, which is what `--resume` means, and the directories a
    /// listing had to leave out while choosing it.
    ///
    /// A child, a session whose index names a `parent_id` at any depth, is never
    /// the answer: a plugin started it for a conversation that is not its own to
    /// continue. A servo killed while a plugin's child session runs leaves the
    /// child with the newest log in the directory and the parent unfinished, so
    /// resuming the newest session of any kind would continue the child and
    /// never settle the parent. A child stays in [`SessionStore::list`] and is resumed by its id,
    /// while the session that started it is still stored; when children are all a
    /// directory holds, [`StoreError::NothingToResume`] says so, because "nothing
    /// stored" would be false.
    ///
    /// An archived session is passed over too, and is resumed by its id.
    ///
    /// Newest is decided from the logs, which are also what the listing
    /// sorts by. The index is a cache: a `meta.json` write that did not
    /// land leaves the entry older than the log behind it, and choosing on that
    /// would resume a conversation the person moved on from while the newer one
    /// sat unread — and unreconciled, because a session this never selects is
    /// one no resume ever takes the lock on. The last committed event's
    /// timestamp is the durable truth, so it is read from the end of each
    /// candidate's log; a log that cannot be read falls back to the cached time
    /// for that one, because a tiebreak is all a missing answer is, and it must
    /// not cost `--resume` every other session.
    ///
    /// A session that cannot be read is passed over in favour of an older one
    /// that can, and comes back in the second half of the pair: it may be newer
    /// than the one returned, so a caller that resumes the fallback silently
    /// would continue an older conversation with no word about the one it
    /// bypassed. When nothing can be read and something could not, that
    /// session's error is the answer: saying there is nothing to resume would
    /// hide a log that needs attention. An unreadable directory has no `cwd` to
    /// compare and no parentage to read, so it counts as a candidate wherever the
    /// caller is, and a directory holding only children and one such directory
    /// answers with that directory's error rather than with "only children".
    pub fn latest_in(&self, cwd: &str) -> Result<(SessionId, Vec<Skipped>), StoreError> {
        let Listed {
            entries, skipped, ..
        } = self.list_here(cwd)?;
        let (children, started): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|meta| meta.parent_id.is_some());
        let archived = crate::storage::marks(self, &started).archived;
        // The listing is already ordered by activity, and partitioning keeps
        // the relative order of the sessions a person started.
        let mut started = started.into_iter();
        if let Some(newest) = started.find(|meta| !archived.contains(&meta.id)) {
            return Ok((newest.id, skipped));
        }
        match skipped.into_iter().next() {
            Some(skipped) => Err(skipped.error),
            None => Err(StoreError::NothingToResume {
                cwd: resume::checkout(Path::new(cwd))
                    .map_or_else(|| cwd.to_owned(), |root| root.display().to_string()),
                only_children: !children.is_empty() && archived.is_empty(),
            }),
        }
    }

    /// Every session, newest activity first.
    ///
    /// The sessions of a run that is not saved are kept apart in
    /// [`Listed::unsaved`], and one of them that cannot be read is in neither half.
    ///
    /// `cwd` restricts the listing to sessions started in that directory, named
    /// by any spelling of it: a session started through a symlink is a session in
    /// the directory the caller is in, and a resume in the real directory has to
    /// find it. A
    /// session whose `meta.json` is unreadable is rebuilt in memory from its
    /// log rather than left out, because a listing is where a person goes to
    /// find it. A directory whose log cannot be read at all is listed under
    /// [`Listed::skipped`] and the walk carries on, unless its cached
    /// `meta.json` is valid: that cache still lists and dates the session for a
    /// resume to report the read failure. One corrupt session must not cost the
    /// person every other one. A log whose `session.created` names a newer
    /// schema is skipped with [`StoreError::NewerLog`], and an older unsupported
    /// schema is corrupt. A directory whose log holds no committed event yet is
    /// skipped silently: it is a session that was never started, not one to
    /// show or resume.
    ///
    /// A listing takes no lock and writes nothing, so it never races the
    /// process that owns a session. Its order is the same activity order
    /// [`SessionStore::latest_in`] chooses in, read from the log rather than
    /// trusted from a cache the writer may not have reached yet. Only a log with
    /// no readable record falls back to the cached `updated_at`.
    pub fn list(&self, cwd: Option<&str>) -> Result<Listed, StoreError> {
        // Resolved once: every entry is compared against the same question, and
        // the answer does not change inside one walk.
        let asked = cwd.map(|cwd| (cwd, fs::canonicalize(cwd).ok()));
        let mut resolved_stored = BTreeMap::new();
        self.list_where(None, |stored| {
            asked.as_ref().is_none_or(|(cwd, resolved)| {
                same_workspace(stored, cwd, resolved.as_deref(), &mut resolved_stored)
            })
        })
    }

    /// What [`list`](Self::list) finds without a directory, for a process that asks again and
    /// again: a session that has not changed since the last time is taken from `index`.
    pub fn list_again(&self, index: &SessionIndex) -> Result<Listed, StoreError> {
        let mut known = index.0.lock().unwrap_or_else(PoisonError::into_inner);
        self.list_where(Some(&mut known), |_| true)
    }

    /// What [`list_here`](Self::list_here) finds, for a process that asks again and again.
    pub fn list_here_again(&self, cwd: &str, index: &SessionIndex) -> Result<Listed, StoreError> {
        let mut listed = self.list_again(index)?;
        let mut wanted = here(cwd);
        listed.entries.retain(|meta| wanted(&meta.cwd));
        listed.unsaved.retain(|meta| wanted(&meta.cwd));
        Ok(listed)
    }

    /// The sessions started anywhere in the checkout `cwd` is in, newest activity
    /// first, or those started in `cwd` itself outside a repository.
    ///
    /// Another worktree of the repository is another checkout, and so is a
    /// repository cloned inside this one. A session whose directory is gone is in no
    /// checkout: nothing says which one it was in.
    pub fn list_here(&self, cwd: &str) -> Result<Listed, StoreError> {
        self.list_where(None, here(cwd))
    }

    /// The sessions started anywhere in the repository `cwd` is in, whichever of its
    /// checkouts that was in, newest activity first. Outside a repository it is what
    /// [`list_here`](Self::list_here) finds.
    pub fn list_repository(&self, cwd: &str) -> Result<Listed, StoreError> {
        self.list_where(None, among(cwd, resume::checkouts(Path::new(cwd))))
    }

    /// Those of `entries` that [`list_repository`](Self::list_repository) finds.
    pub(crate) fn of_repository<'a>(
        cwd: &str,
        entries: &'a [SessionMeta],
    ) -> impl Iterator<Item = &'a SessionMeta> {
        let mut wanted = among(cwd, resume::checkouts(Path::new(cwd)));
        entries.iter().filter(move |meta| wanted(&meta.cwd))
    }

    /// The walk behind every listing, over the sessions whose directory is `wanted`. What is in
    /// `known` and has not changed is not read again, and what was found takes its place there.
    fn list_where(
        &self,
        mut known: Option<&mut Known>,
        mut wanted: impl FnMut(&str) -> bool,
    ) -> Result<Listed, StoreError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Listed::default()),
            Err(error) => return Err(StoreError::io(&self.root, error)),
        };

        let going = crate::storage::going(self);
        let mut stored = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| StoreError::io(&self.root, error))?;
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let id = SessionId::from(entry.file_name().to_string_lossy().into_owned());
            if !going.contains(&id) {
                stored.push((id, entry.path()));
            }
        }

        let before = known.as_deref_mut().map(std::mem::take);
        let looked = crate::parallel::each(&stored, |(id, dir)| {
            // Taken before the files are read, so a write meanwhile shows the next time.
            let from = before.as_ref().and_then(|_| Stamps::of(dir));
            let same = before.as_ref().and_then(|before| before.get(id));
            let same = same.filter(|dated| from.is_some() && dated.from == from);
            let read = match same {
                Some(dated) => Ok(Some(Read::Before(dated.clone()))),
                None => listed_meta(dir, id).map(|meta| meta.map(|meta| Read::Now(meta, from))),
            };
            (is_unsaved(dir), read)
        });

        let mut listed = Listed::default();
        let mut kept = Vec::new();
        for ((id, dir), (unsaved, read)) in stored.into_iter().zip(looked) {
            match read {
                Ok(Some(Read::Now(meta, _))) if !wanted(&meta.cwd) => {}
                Ok(Some(read)) => kept.push((id, dir, unsaved, read)),
                Ok(None) => {}
                // Nobody is owed word of a session no list shows.
                Err(_) if unsaved => {}
                Err(error) => listed.skipped.push(Skipped { id, error }),
            }
        }
        let dates = crate::parallel::each(&kept, |(_, dir, _, read)| match read {
            Read::Before(dated) => dated.clone(),
            Read::Now(meta, from) => dated(dir, meta.clone(), *from),
        });

        let (mut found, mut unsaved_found) = (Vec::new(), Vec::new());
        for ((id, _, unsaved, _), dated) in kept.into_iter().zip(dates) {
            if let Some(known) = known.as_deref_mut() {
                known.insert(id, dated.clone());
            }
            match unsaved {
                true => unsaved_found.push(dated),
                false => found.push(dated),
            }
        }

        listed.entries = ordered_by_activity(found);
        listed.unsaved = ordered_by_activity(unsaved_found);
        Ok(listed)
    }

    pub(super) fn make_dirs(&self, dir: &Path) -> Result<(), StoreError> {
        // The store root is shared and may already exist. The session directory
        // itself must be new: adopting one already there would put two sessions
        // under one lock and let a fresh session inherit another's records.
        create_dir_private(&self.root).map_err(|error| StoreError::io(&self.root, error))?;
        let session = dir.to_path_buf();
        create_new_dir_private(&session).map_err(|error| StoreError::io(&session, error))?;
        for sub in [
            dir.join(BLOBS_DIR),
            dir.join(OUTPUTS_DIR),
            dir.join(RUN_DIR),
            dir.join(BIN_DIR),
            dir.join(SESSION_TMP_DIR),
            dir.join(SESSION_SCRATCH_DIR),
        ] {
            create_new_dir_private(&sub).map_err(|error| StoreError::io(&sub, error))?;
        }
        // The session directory and the folders inside it are entries whose
        // survival a later blob or log depends on.
        for made in [dir, self.root.as_path()] {
            durable::sync_dir_before_log(made).map_err(|error| StoreError::io(made, error))?;
        }
        Ok(())
    }

    /// Take the exclusive lock, or say who has it.
    ///
    /// The pid is written after the lock is held, so a process that reads the
    /// file is reading the current holder's and not a crashed process's, and
    /// [`SessionLock`] clears it before releasing the lock.
    ///
    /// A lock file is made for a session that has none, never for one that is gone:
    /// [`SessionStore::remove`] takes a directory out of the store whole, so one that
    /// is still here is all of it.
    ///
    /// A session that is being trimmed is free again in a moment, so that is waited for.
    /// One that is being deleted is not there any more, whatever is left of it.
    pub(super) fn lock(&self, id: &SessionId, dir: &Path) -> Result<SessionLock, StoreError> {
        let give_up = Instant::now() + TRIMMED_WITHIN;
        loop {
            match self.try_lock(id, dir) {
                Err(StoreError::SessionLocked { .. }) if Instant::now() < give_up => {}
                Ok(_) if crate::storage::going(self).contains(id) => {
                    return Err(StoreError::NotFound(id.clone()));
                }
                answer => return answer,
            }
            if !crate::storage::trimming(self, id) {
                // The trim may have let go of it since the try above.
                return match self.try_lock(id, dir) {
                    Ok(_) if crate::storage::going(self).contains(id) => {
                        Err(StoreError::NotFound(id.clone()))
                    }
                    answer => answer,
                };
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// [`SessionStore::lock_only`], for the pass that trims: it waits for nobody.
    pub(crate) fn lock_now(&self, id: &SessionId) -> Result<LockedDir, StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }
        let lock = self.try_lock(id, &dir)?;
        Ok(LockedDir {
            id: id.clone(),
            dir,
            _lock: lock,
        })
    }

    /// The lock on the session `id` in `dir`, which waits for no process that has it open.
    pub(super) fn try_lock(&self, id: &SessionId, dir: &Path) -> Result<SessionLock, StoreError> {
        match Self::claim_once(id, dir) {
            // A probe of [`holder`](Self::holder) has it for a moment only.
            Err(StoreError::SessionLocked { .. }) => {
                thread::sleep(PROBED_WITHIN);
                Self::claim_once(id, dir)
            }
            answer => answer,
        }
    }

    fn claim_once(id: &SessionId, dir: &Path) -> Result<SessionLock, StoreError> {
        let path = dir.join(LOCK_FILE);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = match open_private(&path, &mut options) {
            Ok(file) => file,
            // Only a missing directory keeps the file from being made.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound(id.clone()));
            }
            Err(error) => return Err(StoreError::io(&path, error)),
        };
        claim(id, &path, file)
    }
}

/// How a listing came by a session's entry.
enum Read {
    /// It has not changed since the last listing.
    Before(Dated),
    Now(SessionMeta, Option<Stamps>),
}

/// `meta`, read from `from`, with when something last happened in the session in `dir`.
///
/// That comes from the log's own last activity timestamp. The cache is only the fallback for
/// a log that has no readable record, because a stale `meta.json` must not move a session past
/// one whose log is newer.
fn dated(dir: &Path, meta: SessionMeta, from: Option<Stamps>) -> Dated {
    let activity = last_activity(dir).unwrap_or_else(|| meta.updated_at.clone());
    Dated {
        meta,
        activity,
        from,
    }
}

/// The entries ordered the way a resume chooses: the newest activity first, with the id
/// breaking a tie because a ULID is monotonic in time.
///
/// A listing and the resume that follows it must agree on how recent a session is. A listing
/// is ordered before its limit is applied rather than after.
///
/// The order says nothing about which sessions are listed. A listing shows every session,
/// children included, so its first entry is the newest one of any kind;
/// [`SessionStore::latest_in`] takes the first of the ones a person started, and a child is
/// resumed by its id while the session that started it is still stored.
fn ordered_by_activity(mut entries: Vec<Dated>) -> Vec<SessionMeta> {
    entries.sort_by(|a, b| b.activity.cmp(&a.activity).then(b.meta.id.cmp(&a.meta.id)));
    entries.into_iter().map(|dated| dated.meta).collect()
}

/// The index entry a listing shows for the session in `dir`, or `None` for one that
/// was never started.
pub(super) fn listed_meta(dir: &Path, id: &SessionId) -> Result<Option<SessionMeta>, StoreError> {
    // A missing or empty log is a session that was never started, and
    // skipping it silently is right. Any other failure is a directory
    // the listing owed the person, and hiding it would also hide it
    // from the resume that promises to warn about what it bypassed.
    if !has_committed_event(dir)? {
        return Ok(None);
    }
    // A cached `meta.json` is only trusted after the log's own header
    // says this build reads its schema. The header is the first line,
    // so this check is one read rather than a scan of the whole log.
    gate_log_header(dir)?;
    match read_meta(dir) {
        Ok(meta) if meta.id == *id => Ok(Some(meta)),
        _ => {
            // The entry stays in memory: a listing holds no lock,
            // and the session may be one another process is writing to.
            let path = dir.join(EVENTS_FILE);
            let log = open_regular(&path).map_err(|error| StoreError::io(&path, error))?;
            let mut created = false;
            let mut rebuilt = Rebuilt::new(id);
            each_event(&path, BufReader::new(log), |event, _| {
                created |= is_initialized(std::slice::from_ref(&event));
                rebuilt.apply(&event);
            })?;
            Ok(created.then(|| rebuilt.finish().0))
        }
    }
}

/// Whether a stored folder is in the checkout that `cwd` is in, or outside a repository is
/// `cwd` itself.
fn here(cwd: &str) -> impl FnMut(&str) -> bool {
    among(cwd, Vec::from_iter(resume::checkout(Path::new(cwd))))
}

/// Whether a stored folder is in one of `checkouts`, or when there are none is `cwd` itself.
fn among(cwd: &str, checkouts: Vec<PathBuf>) -> impl FnMut(&str) -> bool {
    let (cwd, resolved) = (cwd.to_owned(), fs::canonicalize(cwd).ok());
    // Many sessions share a directory, and finding its checkout reads the disk.
    let (mut in_checkout, mut resolved_stored) = (BTreeMap::new(), BTreeMap::new());
    move |stored| match checkouts.is_empty() {
        false => *in_checkout
            .entry(stored.to_owned())
            .or_insert_with(|| resume::checkout_of(Path::new(stored), &checkouts).is_some()),
        true => same_workspace(stored, &cwd, resolved.as_deref(), &mut resolved_stored),
    }
}
