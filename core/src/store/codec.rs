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
    let log = match open_regular(&path) {
        Ok(log) => log,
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
    parse_log(&path, BufReader::new(log), keep_lines)
}

/// The event a line of a log holds, without its newline, when it holds one.
pub(crate) fn parse_event(line: &[u8]) -> Option<Event> {
    Logged::parse_line(line).ok().map(Logged::into_event)
}

/// Hand each line of `log` to `line_of` with its number, counted from 1, and its
/// newline where it has one, through one buffer: a long log is never held whole, and a
/// line longer than any file of a session may be is refused.
pub(super) fn each_line(
    path: &Path,
    mut log: impl BufRead,
    mut line_of: impl FnMut(usize, &[u8]) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let mut line = Vec::new();
    for number in 1.. {
        line.clear();
        let taken = log
            .by_ref()
            .take(MAX_PRIVATE_FILE_BYTES + 1)
            .read_until(b'\n', &mut line)
            .map_err(|error| StoreError::io(path, error))?;
        if taken == 0 {
            break;
        }
        if taken as u64 > MAX_PRIVATE_FILE_BYTES {
            let error = io::Error::new(io::ErrorKind::InvalidData, "a line is too long to read");
            return Err(StoreError::io(path, error));
        }
        line_of(number, &line)?;
    }
    Ok(())
}

/// Parse the bytes of a log, stopping at a torn final line.
///
/// Reading and repairing are separate because a listing or a committed read
/// must not touch what someone else may be writing. Keeping the parser pure
/// lets recovery tests cut a log at every byte without a directory per cut.
pub(super) fn parse_log(
    path: &Path,
    log: impl BufRead,
    keep_lines: bool,
) -> Result<Read, StoreError> {
    let mut events = Vec::new();
    let mut lines = Vec::new();
    let (good, dropped) = each_event(path, log, |event, line| {
        events.push(event);
        if keep_lines {
            lines.push(line.to_vec());
        }
    })?;
    Ok(Read {
        events,
        dropped,
        good,
        lines,
    })
}

/// Hand each event of `log` to `take` with its line, under the same rules, and say how
/// many bytes held them and how many at the end were not a complete event.
pub(super) fn each_event(
    path: &Path,
    log: impl BufRead,
    mut take: impl FnMut(Event, &[u8]),
) -> Result<(u64, u64), StoreError> {
    let mut good = 0;
    let mut dropped = 0;
    let mut batch = Batch::default();
    each_line(path, log, |number, line| {
        let Some(text) = line.strip_suffix(b"\n") else {
            // No newline: the write was cut off mid-line.
            dropped = line.len() as u64;
            return Ok(());
        };
        batch.push(number, text);
        if batch.text.len() >= BATCH_BYTES {
            good += batch.hand_over(path, &mut take)?;
        }
        Ok(())
    })
    // What is wrong with an earlier line is what is wrong with the log.
    .or_else(|error| batch.hand_over(path, &mut take).and(Err(error)))?;
    good += batch.hand_over(path, &mut take)?;
    Ok((good, dropped))
}

/// How much of a log is read before its lines are parsed, side by side.
const BATCH_BYTES: usize = 8 * 1024 * 1024;

/// What one thread parses at the least, which takes it longer than starting it does.
const PART_BYTES: usize = 256 * 1024;

/// Lines of a log that wait to be parsed.
#[derive(Default)]
struct Batch {
    text: Vec<u8>,
    /// Where each line ends in `text`.
    ends: Vec<usize>,
    /// The number of the first line.
    first: usize,
}

impl Batch {
    fn push(&mut self, number: usize, text: &[u8]) {
        if self.ends.is_empty() {
            self.first = number;
        }
        self.text.extend_from_slice(text);
        self.ends.push(self.text.len());
    }

    /// The line at `index` and its number.
    fn line(&self, index: usize) -> (usize, &[u8]) {
        let begins = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        (self.first + index, &self.text[begins..self.ends[index]])
    }

    /// Parse the lines, hand their events to `take` in order up to the first that is wrong,
    /// and leave the batch empty. Says how many bytes of the log they were.
    fn hand_over(
        &mut self,
        path: &Path,
        take: &mut impl FnMut(Event, &[u8]),
    ) -> Result<u64, StoreError> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let parts = (self.text.len() / PART_BYTES).clamp(1, threads.min(8));
        let parsed = |part: usize| -> Vec<_> {
            // By bytes and not by lines, since one line can be most of a log.
            let begins = |part| {
                let bytes = self.text.len() / parts * part;
                self.ends.partition_point(|&end| end <= bytes)
            };
            let until = match part + 1 == parts {
                true => self.ends.len(),
                false => begins(part + 1),
            };
            let from = if part == 0 { 0 } else { begins(part) };
            let lines = (from..until).map(|index| self.line(index));
            lines
                .map(|(number, text)| committed(path, number, text))
                .collect()
        };
        let events: Vec<_> = std::thread::scope(|scope| {
            let parsed = &parsed;
            let others: Vec<_> = (1..parts)
                .map(|part| scope.spawn(move || parsed(part)))
                .collect();
            let mut events = parsed(0);
            for other in others {
                events.extend(other.join().unwrap_or_else(|panic| {
                    std::panic::resume_unwind(panic);
                }));
            }
            events
        });
        let mut good = 0;
        let mut wrong = None;
        for (index, event) in events.into_iter().enumerate() {
            let (_, text) = self.line(index);
            match event {
                Ok(event) => take(event, text),
                Err(error) => {
                    wrong = Some(error);
                    break;
                }
            }
            good += text.len() as u64 + 1;
        }
        self.text.clear();
        self.ends.clear();
        wrong.map_or(Ok(good), Err)
    }
}

/// The event that line `number` of the log at `path` holds.
fn committed(path: &Path, number: usize, text: &[u8]) -> Result<Event, StoreError> {
    gate_schema_line(path, text, number)?;
    let corrupt = |reason: String| StoreError::Corrupt {
        path: path.to_path_buf(),
        reason: format!("line {number}: {reason}"),
    };
    let record = Logged::parse_line(text).map_err(|error| corrupt(error.to_string()))?;
    let expected = number as u64;
    match record.seq() {
        Some(seq) if seq == expected => Ok(record.into_event()),
        Some(seq) => Err(corrupt(format!(
            "seq {seq} follows {}, expected {expected}",
            expected - 1
        ))),
        None => Err(corrupt("committed record has no seq".to_owned())),
    }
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
    // A log that cannot be opened or read has no schema answer; a listing
    // falls back to the cached index for that session as it did before, and
    // the resume that chooses it reads the log and reports the failure.
    match durable::first_line(&path, MAX_PRIVATE_FILE_BYTES) {
        Ok(Some(line)) => gate_schema_line(&path, &line, 1),
        _ => Ok(()),
    }
}

/// Refuse a complete record whose schema this build cannot read, whether it is
/// too new or older than the migrations kept.
///
/// Only the header is inspected, so a newer log is named as such rather than
/// failing on the first field shape this build does not recognize.
pub(super) fn gate_schema_line(path: &Path, line: &[u8], number: usize) -> Result<(), StoreError> {
    let Ok(Some(schema)) = servo_agent_plugin_sdk::log_schema(line) else {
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
    let log = open_regular(path).map_err(|error| StoreError::io(path, error))?;
    let mut raw = RawRecords::default();
    let mut seen = std::collections::BTreeSet::new();
    each_line(path, BufReader::new(log), |number, line| {
        let Some(text) = line.strip_suffix(b"\n") else {
            return Ok(());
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
            _ => raw.damaged.push(number),
        }
        Ok(())
    })?;
    Ok(raw)
}

/// What a record says of itself, read without the rest of it.
#[derive(serde::Deserialize)]
pub(crate) struct Outline<'a> {
    #[serde(borrow, rename = "type")]
    pub(crate) kind: std::borrow::Cow<'a, str>,
    seq: Option<u64>,
    /// Whether a message reached a turn that was already running.
    #[serde(default)]
    pub(crate) steered: bool,
    /// Which try of a request it is.
    pub(crate) attempt: Option<u32>,
}

/// Hand each record of the log at `path` to `take` with its line and where that ends, under
/// the rules of [`each_event`] and without making the events. A log that is not there has none.
pub(crate) fn each_outline(
    path: &Path,
    mut take: impl FnMut(&Outline<'_>, &[u8], u64) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let log = match open_regular(path) {
        Ok(log) => log,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(StoreError::io(path, error)),
    };
    let mut end = 0;
    each_line(path, BufReader::new(log), |number, line| {
        let Some(text) = line.strip_suffix(b"\n") else {
            return Ok(());
        };
        gate_schema_line(path, text, number)?;
        let corrupt = |reason: String| StoreError::Corrupt {
            path: path.to_path_buf(),
            reason: format!("line {number}: {reason}"),
        };
        let outline: Outline<'_> =
            serde_json::from_slice(text).map_err(|error| corrupt(error.to_string()))?;
        if outline.seq != Some(number as u64) {
            return Err(corrupt(format!("its seq is not {number}")));
        }
        end += line.len() as u64;
        take(&outline, text, end)
    })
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
pub(crate) fn last_activity(dir: &Path) -> Option<String> {
    let path = dir.join(EVENTS_FILE);
    let mut file = open_regular(&path).ok()?;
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
                servo_agent_plugin_sdk::protocol::ExecOutcome {
                    output_path: Some(path),
                    ..
                },
            ..
        }
        | EventPayload::ShellFinished {
            outcome:
                servo_agent_plugin_sdk::protocol::ExecOutcome {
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
pub(super) fn write_log(dir: &Path, records: &[LogRecord<'_>]) -> Result<(), StoreError> {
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
    durable::atomic_write(&path, &bytes).map_err(|error| StoreError::io(&path, error))
}
