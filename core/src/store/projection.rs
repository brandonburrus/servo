use super::*;

/// The first line of a message, shortened, or nothing if it is empty.
pub(super) fn first_text(content: &[ContentPart]) -> Option<String> {
    let text = content.iter().find_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    // Cleaned before a line is picked: one that draws as nothing is not a title.
    let text = display_safe(text);
    let first = text.lines().find(|line| !line.trim().is_empty())?.trim();
    Some(shorten(first))
}

/// Read and repair the log, then rebuild the index from it.
///
/// The lock comes in already held: [`SessionStore::open`] and
/// [`SessionStore::open_locked`] both take it, and a lock cannot be taken twice
/// in one process.
pub(super) fn scan(
    id: &SessionId,
    dir: PathBuf,
    lock: SessionLock,
) -> Result<OpenSession, StoreError> {
    let read = read_log(&dir)?;
    if !is_initialized(&read.events) {
        return Err(StoreError::NotInitialized(id.clone()));
    }
    ensure_session_tmp(&dir).map_err(|error| StoreError::io(&dir.join(SESSION_TMP_DIR), error))?;
    // The count outlives this process: a resume that died before it could
    // record the loss leaves the number here for the next one to report.
    let previous = read_dropped(&dir);
    // A record naming this exact tail already accounts for it, so a scan
    // retried after a crash adds nothing rather than counting it twice.
    let counted_here = read.dropped > 0 && !previous.counts(read.good, read.dropped);
    let dropped_bytes = previous.total + if counted_here { read.dropped } else { 0 };
    if counted_here {
        // The record goes down before the truncation, because truncating
        // destroys the only evidence of how long the tail was: a crash between
        // the two would otherwise leave a log that lost bytes and a sidecar
        // that never said how many. The recorded tail is what lets a retried
        // scan recognise the same bytes instead of counting them again.
        write_dropped(
            &dir,
            DroppedRecord {
                tail_at: Some(read.good),
                tail_len: read.dropped,
                total: dropped_bytes,
            },
        )?;
    }
    let (events, _) = truncate(&dir, read)?;
    if counted_here || previous.tail_at.is_some() {
        // The bytes the record named are gone from the log now, whether this
        // scan truncated them or the scan that wrote the record died before it
        // could. The total has to stay — that is what a resume reports — and
        // the identity has to go: an identity left naming a tail that no longer
        // exists would let the next tear of the same length at that same offset
        // look like the one already counted, and lose it. A record that never
        // knew a tail is already in this shape, which is why this writes the
        // bare total the legacy form uses.
        write_dropped(
            &dir,
            DroppedRecord {
                tail_at: None,
                tail_len: 0,
                total: dropped_bytes,
            },
        )?;
    }

    let (meta, named) = rebuild_meta(id, &events);
    let cached = read_meta(&dir).ok().filter(|cached| cached.id == *id);
    if cached.as_ref() != Some(&meta) {
        // A failed write costs nothing here: the rebuilt entry is already the
        // truth, and the next open rebuilds it again.
        let _ = write_meta(&dir, &meta);
    }

    Ok(OpenSession {
        dir,
        meta: Arc::new(Mutex::new(meta)),
        log: Some(StoredLog {
            events,
            dropped_bytes,
        }),
        named: Arc::new(AtomicBool::new(named)),
        writer: Mutex::new(None),
        _discard: Discard::kept(),
        _lock: lock,
    })
}

/// Read `meta.json`, if it is there and it parses.
pub(super) fn read_meta(dir: &Path) -> Result<SessionMeta, StoreError> {
    let path = dir.join(META_FILE);
    let bytes = read_private(&path).map_err(|error| StoreError::io(&path, error))?;
    let mut meta: SessionMeta =
        serde_json::from_slice(&bytes).map_err(|error| StoreError::Corrupt {
            path,
            reason: error.to_string(),
        })?;
    // A listing reads this cache without the log, and an earlier build wrote
    // titles into it as they were recorded.
    meta.title = meta.title.map(safe_string);
    Ok(meta)
}

/// Write `meta.json` in one step: a reader sees the old file or the new one.
pub(super) fn write_meta_cache(dir: &Path, meta: &SessionMeta) -> Result<(), StoreError> {
    let path = dir.join(META_FILE);
    let mut bytes = serde_json::to_vec_pretty(meta).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    bytes.push(b'\n');
    durable::atomic_write_unsynced(&path, &bytes).map_err(|error| StoreError::io(&path, error))
}

pub(super) fn write_meta(dir: &Path, meta: &SessionMeta) -> Result<(), StoreError> {
    let path = dir.join(META_FILE);
    let mut bytes = serde_json::to_vec_pretty(meta).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    bytes.push(b'\n');
    durable::atomic_write(&path, &bytes).map_err(|error| StoreError::io(&path, error))
}

/// Apply one committed event to the index entry a log projects.
///
/// This is the only place metadata is derived from an event: the live cache
/// and [`rebuild_meta`] both call it, so a timestamp, title, or status cannot
/// mean one thing while a session runs and another after a crash. `named`
/// records whether a person has named the session, which keeps a later
/// generated title from replacing their choice.
pub(super) fn apply(meta: &mut SessionMeta, named: &mut bool, event: &Event) {
    if let Some(ts) = activity_ts(event) {
        meta.updated_at = ts.to_owned();
    }
    if meta.created_at.is_empty()
        && let Some(ts) = event.ts()
    {
        meta.created_at = ts.to_owned();
    }
    match &event.payload {
        EventPayload::SessionCreated {
            cwd,
            model,
            provider,
            api,
            parent_id,
            depth,
            forked_from,
            servo_version,
            ..
        } => {
            if let Some(ts) = event.ts() {
                meta.created_at = ts.to_owned();
            }
            meta.cwd = safe_string(cwd.clone());
            meta.model = safe_string(model.clone());
            meta.provider = safe_string(provider.clone());
            meta.api = safe_string(api.clone());
            meta.parent_id = parent_id.clone();
            meta.depth = *depth;
            meta.forked_from = forked_from.clone();
            meta.servo_version = safe_string(servo_version.clone());
        }
        EventPayload::SessionResumed {
            model,
            provider,
            servo_version,
            ..
        } => {
            // `-m` and a different endpoint on a resume: the log says what
            // this run uses, so the cache has to say it too or a flag-free
            // resume reads the model it replaced.
            if let Some(model) = model {
                meta.model = safe_string(model.clone());
            }
            if let Some(provider) = provider {
                meta.provider = safe_string(provider.clone());
            }
            meta.servo_version = safe_string(servo_version.clone());
        }
        EventPayload::ModelChanged {
            provider,
            model,
            api,
        } => {
            // The list shows the model a session is on now, not the one it
            // started on.
            meta.model = safe_string(model.clone());
            meta.provider = safe_string(provider.clone());
            meta.api = safe_string(api.clone());
        }
        EventPayload::SessionReloaded { api: Some(api), .. } => {
            meta.api = safe_string(api.clone());
        }
        EventPayload::UserMessage { content, .. } => {
            if meta.title.is_none() {
                meta.title = first_text(content);
            }
        }
        // Not activity: renaming an old session does not make it the one a
        // bare resume picks, so `updated_at` is left where it was. A person's
        // name stays whatever the summarizer says later, and a generated name
        // that lost that race is not the title.
        EventPayload::SessionRenamed { title, generated } => {
            if !*generated {
                *named = true;
                meta.title = Some(safe_string(title.clone()));
            } else if !*named {
                meta.title = Some(safe_string(title.clone()));
            }
        }
        EventPayload::TurnStarted { .. } => {
            meta.status = SessionStatus::Active;
        }
        EventPayload::TurnFinished { reason, .. } => {
            meta.status = match reason {
                TurnReason::Completed | TurnReason::Stopped => SessionStatus::Idle,
                TurnReason::Interrupted => SessionStatus::Interrupted,
                TurnReason::Error => SessionStatus::Error,
                _ => SessionStatus::Error,
            };
        }
        _ => {}
    }
}

/// The timestamp by which an event dates a session, or `None` for a rename or
/// an event recorded without a time.
pub(super) fn activity_ts(event: &Event) -> Option<&str> {
    if matches!(event.payload, EventPayload::SessionRenamed { .. }) {
        return None;
    }
    event.ts()
}

/// The index entry the log implies, for a `meta.json` that is gone or wrong,
/// and whether a person named the session.
pub(super) fn rebuild_meta(id: &SessionId, events: &[Event]) -> (SessionMeta, bool) {
    let mut meta = SessionMeta::new(
        id.clone(),
        String::new(),
        None,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        None,
        0,
        None,
        SessionStatus::Idle,
        String::new(),
    );
    let mut named = false;
    for event in events {
        apply(&mut meta, &mut named, event);
    }
    if meta.created_at.is_empty() {
        meta.created_at = utc_now();
    }
    if meta.updated_at.is_empty() {
        meta.updated_at = meta.created_at.clone();
    }
    (meta, named)
}
