use servo_agent_sdk::STORAGE_FILE;
use servo_agent_sdk::SessionSource;
use servo_agent_sdk::TurnId;
use servo_agent_sdk::protocol::ForkWorkspace;

use super::*;
use crate::queue::Left;
use crate::storage::{OUTPUTS, Record, hold_output_number, output_number};

/// Where a copy goes when it is a child of the session it is copied from.
struct Below {
    parent: SessionId,
    depth: u8,
    /// The top session of the run that is not saved and has `parent` in it, which
    /// the copy is then marked with.
    unsaved: Option<SessionId>,
}

/// What a fork is copied from: a session's folder and log, up to the cut.
struct Copied {
    dir: PathBuf,
    read: codec::Read,
    cut: Cut,
}

impl Copied {
    fn point(&self) -> ForkPoint {
        let started = |events: &[Event]| -> Vec<TurnId> {
            events
                .iter()
                .filter_map(|event| match &event.payload {
                    EventPayload::TurnStarted { turn_id } => Some(turn_id.clone()),
                    _ => None,
                })
                .collect()
        };
        let (kept, left) = self.read.events.split_at(self.cut.end);
        ForkPoint {
            cwd: folder_of(&self.read.events).unwrap_or_default(),
            turn: self.cut.turn,
            turns: started(kept),
            went_on: !started(left).is_empty(),
        }
    }
}

/// Where in a session a fork of it is made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkPoint {
    /// The folder the session works in now.
    pub cwd: String,
    /// The turn the fork ends on, counted from 1.
    pub turn: u32,
    /// The turns it keeps, in order.
    pub turns: Vec<TurnId>,
    /// Whether the session started another turn since.
    pub went_on: bool,
}

/// Where a fork is put, and what is recorded about that.
#[derive(Clone, Debug)]
pub struct ForkPlace {
    /// The folder the session works in, absolute.
    pub cwd: String,
    /// What its record says of it.
    pub workspace: ForkWorkspace,
}

/// The folder of the session `events` record: where the last move put it, else
/// where it was made.
pub(crate) fn folder_of(events: &[Event]) -> Option<String> {
    events.iter().rev().find_map(|event| match &event.payload {
        EventPayload::SessionMoved { to, .. } => Some(to.clone()),
        EventPayload::SessionCreated { cwd, .. } => Some(cwd.clone()),
        _ => None,
    })
}

impl SessionStore {
    /// Copy `source` up to the end of a finished turn into a new session.
    ///
    /// `turn` counts from 1; `None` is the latest turn that finished. The new
    /// session is an ordinary one in its source's directory: its log is the
    /// source's records up to the cut ([`crate::fork`] decides where), led by a
    /// `session.created` that names the new id and records where it came from,
    /// and it holds its own copy of every blob and saved output those records
    /// cite. A resume needs nothing from the source, so a fork outlives it.
    ///
    /// The source is read the way an inspector reads it, without its lock, so a
    /// session another process is running can be forked; the fork takes its own
    /// lock while it is written. Nothing of the source is written.
    ///
    /// Every refusal is decided before the new directory is made. A failure after
    /// that takes the directory back with it, because the log is the last thing
    /// written and a directory with no log is one [`Discard`] removes.
    pub fn fork(&self, source: &SessionId, turn: Option<u32>) -> Result<Forked, StoreError> {
        self.fork_placed(source, turn, |_, _| Ok(None))
    }

    /// [`fork`](Self::fork), with the new session put where `place` says. `None` leaves it
    /// in its source's folder and records nothing about that.
    ///
    /// `place` is given the id of the fork and where in its source it is made. It runs once
    /// nothing about the source can refuse the fork any more, and before the fork's log is
    /// written. Whatever it made is the caller's to take back when this fails after it.
    pub fn fork_placed<E: From<StoreError>>(
        &self,
        source: &SessionId,
        turn: Option<u32>,
        place: impl FnOnce(&SessionId, &ForkPoint) -> Result<Option<ForkPlace>, E>,
    ) -> Result<Forked, E> {
        self.copy(source, &self.cut_of(source, turn)?, None, place)
    }

    /// Where a fork of `source` at the end of `turn` would be made, or of its latest finished
    /// turn. It is refused as [`fork`](Self::fork) is, and nothing is written.
    pub fn fork_point(
        &self,
        source: &SessionId,
        turn: Option<u32>,
    ) -> Result<ForkPoint, StoreError> {
        self.cut_of(source, turn).map(|copied| copied.point())
    }

    /// The log of `source` and where a fork at `turn` ends in it.
    fn cut_of(&self, source: &SessionId, turn: Option<u32>) -> Result<Copied, StoreError> {
        let refuse = |refusal| StoreError::Fork {
            source: source.clone(),
            refusal,
        };
        let dir = self.dir(source)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(source.clone()));
        }
        // The fork would be a saved copy of what was not to be saved.
        if is_unsaved(&dir) {
            return Err(StoreError::Unsaved(source.clone()));
        }
        let read = read_log_for_fork(&dir)?;
        match read.events.iter().find_map(|event| match &event.payload {
            EventPayload::SessionCreated {
                parent_id, depth, ..
            } => Some(parent_id.is_some() || *depth > 0),
            _ => None,
        }) {
            None => return Err(StoreError::NotInitialized(source.clone())),
            Some(true) => return Err(refuse(ForkRefusal::Child)),
            Some(false) => {}
        }
        let cut = cut(&read.events, turn).map_err(refuse)?;
        Ok(Copied { dir, read, cut })
    }

    /// Copy what `source` has said so far into a new session below it, at `depth`.
    ///
    /// This is what an agent that starts with its parent's conversation is made
    /// from. The parent is in the middle of the turn that starts it, so the copy ends
    /// before the reply whose calls are still running, which a request could not
    /// carry. It is recorded as a fork, so nothing counts what the copied requests
    /// cost a second time, and as a child, because it is one. The copy of a session
    /// that is not saved is not saved either.
    pub fn fork_below(&self, source: &SessionId, depth: u8) -> Result<Forked, StoreError> {
        let dir = self.dir(source)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(source.clone()));
        }
        let unsaved = unsaved_top(&dir)?;
        let read = read_log_for_fork(&dir)?;
        if !read
            .events
            .iter()
            .any(|event| matches!(event.payload, EventPayload::SessionCreated { .. }))
        {
            return Err(StoreError::NotInitialized(source.clone()));
        }
        let end = settled(&read.events);
        let turns = read.events[..end]
            .iter()
            .filter(|event| matches!(event.payload, EventPayload::TurnStarted { .. }))
            .count();
        let cut = Cut {
            end,
            turn: u32::try_from(turns).unwrap_or(u32::MAX),
            reason: TurnReason::Interrupted,
        };
        let child = Below {
            parent: source.clone(),
            depth,
            unsaved,
        };
        let copied = Copied { dir, read, cut };
        self.copy(source, &copied, Some(child), |_, _| Ok(None))
    }

    /// Write what was read of `source` up to its cut as a new session, below `child`'s session when
    /// there is one, that works where `place` says.
    fn copy<E: From<StoreError>>(
        &self,
        source: &SessionId,
        copied: &Copied,
        child: Option<Below>,
        place: impl FnOnce(&SessionId, &ForkPoint) -> Result<Option<ForkPlace>, E>,
    ) -> Result<Forked, E> {
        let Copied {
            dir: from_dir,
            read,
            cut,
        } = copied;
        let refuse = |refusal| StoreError::Fork {
            source: source.clone(),
            refusal,
        };
        let point = copied.point();
        let kept = &read.events[..cut.end];
        let raw_lines = &read.lines[..cut.end];

        // What the kept records cite, found before anything is made: a source
        // that lost one cannot be copied whole, and a half-made fork is not one.
        let mut files = std::collections::BTreeSet::new();
        let mut outputs = std::collections::BTreeMap::new();
        for event in kept {
            // A result that names its saved output by the path into this session's
            // directory is a log from before results said `$SESSION`: the fork
            // would copy the file and still tell the model to read the source's.
            if let EventPayload::ToolFinished {
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        output_path: Some(path),
                        output_inline,
                        ..
                    },
                ..
            }
            | EventPayload::ShellFinished {
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        output_path: Some(path),
                        output_inline,
                        ..
                    },
                ..
            } = &event.payload
                && spill_file(path, source).is_some()
                && output_inline.contains(path.as_str())
            {
                return Err(refuse(ForkRefusal::AbsoluteSpill {
                    path: PathBuf::from(path),
                })
                .into());
            }
            for blob in cited_blobs(&event.payload) {
                files.insert(PathBuf::from(BLOBS_DIR).join(blob_name(blob)?));
            }
            // A request names the prompt it was sent with by hash alone, and a hook
            // can have replaced the one the session opened with, so a replay of a
            // copied request needs that blob in the fork as well.
            if let Some(hash) = cited_prompt(&event.payload) {
                let blob = BlobRef::new(format!("sha256:{hash}"));
                files.insert(PathBuf::from(BLOBS_DIR).join(blob_name(&blob)?));
            }
            if let Some(name) = spill_name(&event.payload, source) {
                outputs.insert(PathBuf::from(OUTPUTS_DIR).join(name), output_number(name));
            }
        }
        let mut record = Record::read(from_dir)
            .map_err(|error| StoreError::io(&from_dir.join(STORAGE_FILE), error))?;
        // The fork is the person's to keep or not.
        record.kept = false;
        let mut trimmed_through = 0;
        for (file, number) in outputs {
            let number = number.filter(|number| record.covers(OUTPUTS, *number));
            match number.filter(|_| !from_dir.join(&file).exists()) {
                Some(number) => trimmed_through = trimmed_through.max(number),
                None => {
                    files.insert(file);
                }
            }
        }
        for file in &files {
            let path = from_dir.join(file);
            if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Err(refuse(ForkRefusal::Missing { path }).into());
            }
        }

        let id = crate::id::new_session_id();
        let dir = self.dir(&id)?;
        self.make_dirs(&dir)?;
        let lock = self.lock(&id, &dir)?;
        let discard = Discard::made(dir.clone());
        if let Some(top) = child.as_ref().and_then(|below| below.unsaved.as_ref()) {
            mark_unsaved(&dir, top)?;
        }
        for file in &files {
            copy_private(&from_dir.join(file), &dir.join(file))?;
        }
        if record != Record::default() {
            record
                .write(&dir)
                .map_err(|error| StoreError::io(&dir.join(STORAGE_FILE), error))?;
        }
        let named = PathBuf::from(OUTPUTS_DIR).join(format!("bash-{trimmed_through}.txt"));
        if trimmed_through > 0 && !files.contains(&named) {
            hold_output_number(&dir, trimmed_through)
                .map_err(|error| StoreError::io(&dir.join(named), error))?;
        }
        // The copies are on disk, and so are the names they are under, before the
        // log that cites them is: a crash after the log is published must not
        // leave a fork whose records name files that are gone or half written.
        for folder in [BLOBS_DIR, OUTPUTS_DIR] {
            let folder = dir.join(folder);
            if folder.is_dir() {
                sync_dir(&folder)?;
            }
        }

        let now = Some(point.cwd.clone()).filter(|cwd| !cwd.is_empty());
        let place = place(&id, &point)?;
        let first = kept.iter().find_map(|event| match &event.payload {
            EventPayload::SessionCreated { forked_from, .. } => Some(forked_from),
            _ => None,
        });
        let first = first
            .and_then(Option::as_ref)
            .map(|from| from.began_in().clone());
        let from = ForkedFrom::new(
            source.clone(),
            cut.turn,
            kept.last()
                .and_then(|event| event.seq())
                .unwrap_or_default(),
        )
        .with_first(first)
        .with_workspace(place.as_ref().map(|place| place.workspace.clone()));
        let mut copied = Vec::with_capacity(kept.len());
        let mut rewritten = Vec::with_capacity(kept.len());
        let mut named = false;
        let mut pending_questions: Vec<servo_agent_sdk::QuestionId> = Vec::new();
        let mut pending_permissions: Vec<servo_agent_sdk::PermissionId> = Vec::new();
        let mut pending_grants: Vec<servo_agent_sdk::GrantId> = Vec::new();
        let mut pending_elicitations: Vec<(String, String, String)> = Vec::new();
        for event in kept {
            let mut event = event.clone();
            let mut changed = false;
            match &mut event.payload {
                EventPayload::SessionCreated {
                    session_id,
                    forked_from,
                    parent_id,
                    depth,
                    source: started,
                    purpose,
                    handed_off_from,
                    chat,
                    ..
                } if !named => {
                    if let Some(below) = &child {
                        *parent_id = Some(below.parent.clone());
                        *depth = below.depth;
                    }
                    // An agent works in the folder of a chat and is none.
                    *chat &= child.is_none();
                    named = true;
                    changed = true;
                    *session_id = id.clone();
                    *forked_from = Some(from.clone());
                    *purpose = None;
                    *handed_off_from = None;
                    // A person made the fork, whatever started what it was cut from.
                    *started = started.filter(|started| {
                        child.is_none()
                            && matches!(started, SessionSource::App | SessionSource::Terminal)
                    });
                }
                EventPayload::ToolFinished {
                    outcome:
                        servo_agent_sdk::protocol::ExecOutcome {
                            output_path: Some(path),
                            ..
                        },
                    ..
                }
                | EventPayload::ShellFinished {
                    outcome:
                        servo_agent_sdk::protocol::ExecOutcome {
                            output_path: Some(path),
                            ..
                        },
                    ..
                } => {
                    // The record names the file it saved; in the fork that is
                    // the fork's copy, so the log cites nothing outside its own
                    // directory and still reads after the source is gone.
                    if let Some(name) = spill_file(path, source) {
                        *path = dir.join(OUTPUTS_DIR).join(name).display().to_string();
                        changed = true;
                    }
                }
                EventPayload::QuestionRequested { question_id, .. } => {
                    pending_questions.push(question_id.clone());
                }
                EventPayload::QuestionResolved { question_id, .. } => {
                    pending_questions.retain(|open| open != question_id);
                }
                EventPayload::PermissionRequested { permission_id, .. } => {
                    pending_permissions.push(permission_id.clone());
                }
                EventPayload::PermissionResolved { permission_id, .. } => {
                    pending_permissions.retain(|open| open != permission_id);
                }
                EventPayload::GrantRequested { grant_id, .. } => {
                    pending_grants.push(grant_id.clone());
                }
                EventPayload::GrantResolved { grant_id, .. } => {
                    pending_grants.retain(|open| open != grant_id);
                }
                EventPayload::McpElicitationRequested {
                    server,
                    request_id,
                    mode,
                    ..
                } => {
                    pending_elicitations.push((server.clone(), request_id.clone(), mode.clone()));
                }
                EventPayload::McpElicitationResolved {
                    server, request_id, ..
                } => {
                    pending_elicitations.retain(|(open_server, open_id, _)| {
                        open_server != server || open_id != request_id
                    });
                }
                _ => {}
            }
            rewritten.push(changed);
            copied.push(event);
        }
        // A fork works where it was put, else in the folder its source has now, also one
        // made at a turn from before a move, and records it so that its model is told.
        let (now, own) = match place {
            Some(place) => {
                let own = place.workspace.worktree.is_some();
                (Some(place.cwd), own.then_some(place.workspace))
            }
            None => (now, None),
        };
        let moved = match (folder_of(kept), now) {
            (Some(then), Some(now)) if then != now => Some((then, now)),
            _ => None,
        };
        // A fork is a session of its own: a question still pending in the source
        // cannot be answered in the child, so close it as cancelled there.
        let raw_count = copied.len();
        let mut seq = from.seq;
        let ts = copied
            .iter()
            .rev()
            .find_map(Event::ts)
            .map(str::to_owned)
            .unwrap_or_default();
        if let Some((then, now)) = moved {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::SessionMoved {
                    from: then,
                    to: now,
                    fork: own,
                },
            ));
            rewritten.push(true);
        }
        for question_id in pending_questions {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::QuestionResolved {
                    question_id,
                    outcome: servo_agent_sdk::QuestionOutcome::Cancelled,
                },
            ));
            rewritten.push(true);
        }
        for permission_id in pending_permissions {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::PermissionResolved {
                    permission_id,
                    answer: servo_agent_sdk::PermissionDecision::Deny,
                    by: servo_agent_sdk::ApprovalBy::Policy,
                    reason: Some("the session was forked before the user answered".to_owned()),
                    keyed: Vec::new(),
                },
            ));
            rewritten.push(true);
        }
        for grant_id in pending_grants {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::GrantResolved {
                    grant_id,
                    decision: servo_agent_sdk::GrantDecision::Deny,
                    by: servo_agent_sdk::ApprovalBy::Policy,
                },
            ));
            rewritten.push(true);
        }
        // What waits is the source's to send, so the fork would send it a second time.
        for message in Left::by(kept).messages {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::MessageWithdrawn {
                    queue_id: message.id,
                    why: servo_agent_sdk::Withdrawal::Dropped,
                },
            ));
            rewritten.push(true);
        }
        // Cut at an earlier turn, the copy can lack a later switch to a stricter
        // mode, and forking a session must not loosen it.
        if let Some(mode) =
            chosen_mode(&read.events).filter(|mode| chosen_mode(kept) != Some(*mode))
        {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::PermissionModeChanged { mode },
            ));
            rewritten.push(true);
        }
        // A person's fork is held to the budget its source had. An agent's is part of what
        // the session above it may spend.
        if let Some(cost_micros) = crate::spending::chosen(&read.events).filter(|_| child.is_none())
        {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::BudgetChanged { cost_micros },
            ));
            rewritten.push(true);
        }
        for (server, request_id, mode) in pending_elicitations {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::McpElicitationResolved {
                    server,
                    request_id,
                    mode,
                    action: "cancel".to_owned(),
                    source: "cancel".to_owned(),
                    reason: Some("cancelled".to_owned()),
                },
            ));
            rewritten.push(true);
        }
        debug_assert_eq!(raw_lines.len(), raw_count);
        let path = dir.join(EVENTS_FILE);
        let records = copied
            .iter()
            .zip(&rewritten)
            .enumerate()
            .map(|(index, (event, changed))| {
                if *changed {
                    LogRecord::Event(event)
                } else {
                    LogRecord::Raw(raw_lines[index].as_slice())
                }
            })
            .collect::<Vec<_>>();
        publish_fork(&dir, &rebuild_meta(&id, &copied).0, &records).map_err(
            |error| match error {
                StoreError::Corrupt { reason, .. } => StoreError::Corrupt { path, reason },
                other => other,
            },
        )?;
        // The session is only listed once its directory entry is durable too.
        sync_dir(&self.root)?;

        // The log is there, so the discard keeps the directory; the lock goes
        // after it, as it does for every handle.
        drop(discard);
        drop(lock);
        Ok(Forked::new(id, from, cut.reason))
    }
}

/// Put a fork's index and log in its directory, the log last.
///
/// The log is what makes the directory a session, and [`Discard`] takes back a
/// directory with none, so every step that can fail comes before it: a failed
/// index write leaves nothing a listing shows and nothing a retry would make a
/// second fork of. The directory is synced after the log is renamed into place.
pub(super) fn publish_fork(
    dir: &Path,
    meta: &SessionMeta,
    records: &[LogRecord<'_>],
) -> Result<(), StoreError> {
    write_meta(dir, meta)?;
    write_log(dir, records)?;
    sync_dir(dir)
}

/// The permission mode the owner chose last, if they chose one.
fn chosen_mode(events: &[Event]) -> Option<servo_agent_sdk::PermissionMode> {
    crate::permissions::Remembered::from_events(events).mode()
}
