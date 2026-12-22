use super::*;

/// What a log file held, read without changing it.
pub(super) struct Read {
    /// Every event that parsed, in order, up to the first that did not.
    pub(super) events: Vec<Event>,
    /// Bytes at the end that were not a complete event.
    pub(super) dropped: u64,
    /// Bytes that were, which is where a repair truncates to.
    pub(super) good: u64,
    /// Each parsed record's original bytes without its newline, when the reader
    /// must preserve records it does not rewrite.
    pub(super) lines: Vec<Vec<u8>>,
}

/// Read the log, leaving the file alone.
///
/// A crash can leave the last line short of its newline, and nothing in that
/// tail is trustworthy. Dropping it is a write, though, so it is the caller's
/// decision: reading a log is something a listing does to a session someone
/// else may be writing.
///
/// A *complete* record that does not parse is not a torn tail: no crash writes
/// a newline after a half-written line, so the log is corrupt. It is reported
/// and left alone rather than truncated, because dropping it would also drop
/// every valid event behind it.
pub(super) fn read_log(dir: &Path) -> Result<Read, StoreError> {
    read_log_inner(dir, false)
}

/// Read a log with each parsed record's original line bytes, for a fork that
/// copies untouched records verbatim instead of re-encoding them.
pub(super) fn read_log_for_fork(dir: &Path) -> Result<Read, StoreError> {
    read_log_inner(dir, true)
}

pub(super) fn read_log_inner(dir: &Path, keep_lines: bool) -> Result<Read, StoreError> {
    let path = dir.join(EVENTS_FILE);
    let bytes = match read_private(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Read {
                events: Vec::new(),
                dropped: 0,
                good: 0,
                lines: Vec::new(),
            });
        }
        Err(error) => return Err(StoreError::io(&path, error)),
    };
    parse_log(&path, &bytes, keep_lines)
}

/// Parse the bytes of a log, stopping at a torn final line.
///
/// Reading and repairing are separate because a listing or a committed read
/// must not touch what someone else may be writing. Keeping the parser pure
/// lets recovery tests cut a log at every byte without a directory per cut.
pub(super) fn parse_log(path: &Path, bytes: &[u8], keep_lines: bool) -> Result<Read, StoreError> {
    let mut events = Vec::new();
    let mut lines = Vec::new();
    let mut good = 0;
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(text) = line.strip_suffix(b"\n") else {
            // No newline: the write was cut off mid-line.
            break;
        };
        gate_schema_line(path, text, index + 1)?;
        match Logged::parse_line(text) {
            Ok(record) => {
                let expected = events.len() as u64 + 1;
                match record.seq() {
                    Some(seq) if seq == expected => {}
                    Some(seq) => {
                        return Err(StoreError::Corrupt {
                            path: path.to_path_buf(),
                            reason: format!(
                                "line {}: seq {seq} follows {}, expected {expected}",
                                index + 1,
                                expected - 1
                            ),
                        });
                    }
                    None => {
                        return Err(StoreError::Corrupt {
                            path: path.to_path_buf(),
                            reason: format!("line {}: committed record has no seq", index + 1),
                        });
                    }
                }
                events.push(record.into_event());
                if keep_lines {
                    lines.push(text.to_vec());
                }
                good += line.len();
            }
            Err(error) => {
                return Err(StoreError::Corrupt {
                    path: path.to_path_buf(),
                    reason: format!("line {}: {error}", index + 1),
                });
            }
        }
    }

    Ok(Read {
        events,
        dropped: (bytes.len() - good) as u64,
        good: good as u64,
        lines,
    })
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_torn_tail(bytes: &[u8]) -> Result<(usize, u64), String> {
    let read = parse_log(Path::new("events.jsonl"), bytes, false).map_err(|e| e.to_string())?;
    Ok((read.events.len(), read.dropped))
}

/// Gate a log's `session.created` header without reading the rest of the log.
///
/// A listing trusts a cached index for every other field, so the one check it
/// still owes is that the log is one this build can read at all.
pub(super) fn gate_log_header(dir: &Path) -> Result<(), StoreError> {
    let path = dir.join(EVENTS_FILE);
    let mut options = OpenOptions::new();
    options.read(true);
    // A log that cannot be opened or read has no schema answer; a listing
    // falls back to the cached index for that session as it did before, and
    // the resume that chooses it reads the log and reports the failure.
    let Ok(file) = durable::open_private(&path, &mut options) else {
        return Ok(());
    };
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Ok(());
    }
    let mut line = Vec::new();
    if BufReader::new(file).read_until(b'\n', &mut line).is_err() {
        return Ok(());
    }
    let Some(text) = line.strip_suffix(b"\n") else {
        return Ok(());
    };
    gate_schema_line(&path, text, 1)
}

/// Refuse a complete log whose `session.created` header names a schema this
/// build cannot read, whether it is too new or older than the migrations kept.
///
/// Only the header is inspected, so a newer log is named as such rather than
/// failing on the first field shape this build does not recognize.
pub(super) fn gate_log_schema(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(text) = line.strip_suffix(b"\n") else {
            break;
        };
        gate_schema_line(path, text, index + 1)?;
    }
    Ok(())
}

pub(super) fn gate_schema_line(path: &Path, line: &[u8], number: usize) -> Result<(), StoreError> {
    let Ok(Some(schema)) = servo_agent_sdk::log_schema(line) else {
        return Ok(());
    };
    let version = schema.version;
    if version > EVENT_SCHEMA_VERSION {
        return Err(StoreError::NewerLog {
            schema_version: version,
            written_by: schema.written_by,
        });
    }
    if version < MIN_EVENT_SCHEMA_VERSION {
        return Err(StoreError::Corrupt {
            path: path.to_path_buf(),
            reason: format!("line {number}: unsupported event schema version {version}"),
        });
    }
    Ok(())
}

/// What [`raw_records`] found in the log.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct RawRecords {
    /// The line the log holds for each wanted seq it holds, verbatim. Shared so
    /// every record that names the line holds it without copying it.
    pub(crate) lines: std::collections::BTreeMap<u64, std::sync::Arc<str>>,
    /// The numbers, counted from 1, of the complete lines that are not a record: not a
    /// JSON object, not UTF-8, with no `seq`, or repeating a `seq` an earlier line had.
    /// Opening the session would have refused such a log; one that was damaged while it
    /// ran is why a record can be missing, and the caller says so.
    pub(crate) damaged: Vec<usize>,
}

/// The lines of the committed records numbered `wanted`, verbatim, as the log at
/// `path` holds them.
///
/// It reads the way an inspector reads: with no lock, so a session another process is
/// running is the one it can look at, and through the same no-follow open the store
/// uses, so a link planted where the log should be is not followed. A line with no
/// newline is a write cut off mid-record and was never committed, so it is neither
/// returned nor damage. A seq the log does not hold is missing from `lines`, and the
/// caller says so. Every complete line is checked, wanted or not, because a damaged
/// line anywhere is a reason a wanted record may not be where it should be.
///
/// The whole log is read for each call, which is the ceiling: an inspector that asked
/// more often than a person opens a view would want an index of where each record
/// starts.
///
/// # Errors
///
/// When the log cannot be read, a log that is not there included: a caller that holds
/// committed events and finds no log has lost it, which is not the same as an empty one.
pub(crate) fn raw_records(
    path: &Path,
    wanted: &std::collections::BTreeSet<u64>,
) -> Result<RawRecords, StoreError> {
    #[derive(serde::Deserialize)]
    struct Numbered {
        seq: Option<u64>,
    }
    let bytes = read_private(path).map_err(|error| StoreError::io(path, error))?;
    let mut raw = RawRecords::default();
    let mut seen = std::collections::BTreeSet::new();
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(text) = line.strip_suffix(b"\n") else {
            break;
        };
        // An object, by its first byte: a derived struct also reads from a JSON array,
        // which would attribute `[7]` to seq 7, and the store's own reader refuses it.
        let seq = std::str::from_utf8(text)
            .ok()
            .filter(|text| text.starts_with('{'))
            .and_then(|text| serde_json::from_str::<Numbered>(text).ok())
            .and_then(|record| record.seq);
        match seq {
            Some(seq) if seen.insert(seq) => {
                if wanted.contains(&seq) {
                    raw.lines.insert(
                        seq,
                        std::sync::Arc::from(String::from_utf8_lossy(text).into_owned()),
                    );
                }
            }
            _ => raw.damaged.push(index + 1),
        }
    }
    Ok(raw)
}

/// Drop the torn tail of a log this process holds the lock on.
///
/// Only an incomplete final record is dropped; a complete record that does not
/// parse is corruption, which [`read_log`] reports without touching the file.
///
/// The count comes back for the caller to report and to persist: a resumed
/// session that lost its last record says so rather than pretending the log was
/// whole, and the session directory keeps saying it until a resume records it.
pub(super) fn truncate(dir: &Path, read: Read) -> Result<(Vec<Event>, u64), StoreError> {
    if read.dropped > 0 {
        let path = dir.join(EVENTS_FILE);
        let mut options = OpenOptions::new();
        options.write(true);
        let file =
            open_private(&path, &mut options).map_err(|error| StoreError::io(&path, error))?;
        file.set_len(read.good)
            .map_err(|error| StoreError::io(&path, error))?;
    }
    Ok((read.events, read.dropped))
}

/// The timestamp of the last committed event a log holds, read from its end.
///
/// The selection in [`SessionStore::latest_in`] needs this instead of the cached
/// `updated_at`, and a listing may be looking at a log someone else is still
/// appending to, so the file is read and never opened for writing.
///
/// The read starts at the last 4 KiB, which holds the newest activity in almost
/// every log, and doubles while the window has no readable activity: the log
/// grows without bound, so reading all of it up front would make a listing cost
/// the size of every history. The window can start in the middle of a record,
/// and the final record can be a torn tail a crash left behind or one a listing
/// is not allowed to truncate, so the lines are walked backwards and a line that
/// does not parse is passed over rather than ending the search. `None` when the
/// whole log holds no readable event, which is the caller's cue to fall back to
/// the cache.
pub(super) fn last_activity(dir: &Path) -> Option<String> {
    let path = dir.join(EVENTS_FILE);
    let mut options = OpenOptions::new();
    options.read(true);
    let mut file = open_private(&path, &mut options).ok()?;
    let len = file.metadata().ok()?.len();
    let mut window = TAIL_BYTES;
    loop {
        let start = len.saturating_sub(window);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        for line in bytes.split(|byte| *byte == b'\n').rev() {
            let Ok(record) = Logged::parse_line(line) else {
                continue;
            };
            let event = record.into_event();
            if let Some(ts) = activity_ts(&event) {
                return Some(ts.to_owned());
            }
        }
        if start == 0 {
            return None;
        }
        window = window.saturating_mul(2);
    }
}

/// The name of the saved output a `tool.finished` points at in `session`'s own
/// `outputs/`, when it points at one.
pub(super) fn spill_name<'a>(payload: &'a EventPayload, session: &SessionId) -> Option<&'a str> {
    match payload {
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
        } => spill_file(path, session),
        _ => None,
    }
}

/// The file name of `path` when it is `<session>/outputs/<name>`.
///
/// Matched on the last three components rather than the store's root, because
/// the root may be spelled differently from one run to the next (a symlinked
/// home), and a path that ends anywhere else is not a file this store saved.
pub(super) fn spill_file<'a>(path: &'a str, session: &SessionId) -> Option<&'a str> {
    let path = Path::new(path);
    let outputs = path.parent()?;
    let owner = outputs.parent()?;
    (outputs.file_name()? == OUTPUTS_DIR && owner.file_name()? == session.as_str())
        .then(|| path.file_name()?.to_str())
        .flatten()
}

/// One record when a fork publishes its log: an event it rewrote, serialized
/// canonically, or the source line bytes it left untouched.
pub(super) enum LogRecord<'a> {
    Event(&'a Event),
    Raw(&'a [u8]),
}

/// Write a whole log at once: synced to a file beside it, then renamed into
/// place, so a crash leaves either no log or all of it. A log cut short would be
/// read as a torn tail and silently repaired into a shorter fork.
pub(super) fn write_log(
    dir: &Path,
    records: &[LogRecord<'_>],
    sync: SyncMode,
) -> Result<(), StoreError> {
    let path = dir.join(EVENTS_FILE);
    let mut bytes = Vec::new();
    for record in records {
        match record {
            LogRecord::Event(event) => {
                serde_json::to_writer(&mut bytes, event).map_err(|error| StoreError::Corrupt {
                    path: path.clone(),
                    reason: error.to_string(),
                })?;
            }
            LogRecord::Raw(line) => bytes.extend_from_slice(line),
        }
        bytes.push(b'\n');
    }
    durable::atomic_write(&path, &bytes, sync).map_err(|error| StoreError::io(&path, error))
}
