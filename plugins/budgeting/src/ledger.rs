//! What a session's own event log says it spent.
//!
//! A hook's state lives in memory and ends with the process, but a cap has to hold
//! across a resume, so the totals are rebuilt from `events.jsonl`, the one record
//! the session keeps of every request it sent. This module only reads that file and
//! keeps one record per model request; counting and pricing belong to the caller, so
//! a report over stored sessions can reuse it unchanged.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use servo_agent_sdk::counts_as_request;
use servo_agent_sdk::kept::{KeptRequest, KeptUsage};
use servo_agent_sdk::protocol::{
    CacheTtl, EVENT_SCHEMA_VERSION, Event, EventPayload, ReqId, TurnId, Usage,
};

use crate::usage::Day;

/// The requests one session sent, in the order it sent them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ledger {
    pub requests: Vec<RequestRecord>,
}

/// The records this reader uses.
const USED: [&str; 5] = [
    "session.created",
    "model.request",
    "model.response",
    "model.side_request",
    "model.unfinished",
];

/// One model round: the request, and what the model reported using for it. Or one try of
/// a round that was cut off, which is in the ledger beside the round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestRecord {
    /// Absent for a request beside the conversation, such as a compaction summary,
    /// which spends tokens and money and is no turn.
    pub turn_id: Option<TurnId>,
    /// The first attempt's id, which names the round.
    pub req_id: ReqId,
    /// What it was for, when it is one beside the conversation.
    pub purpose: Option<String>,
    pub provider: String,
    pub model: String,
    /// When it was recorded, as the log writes it.
    pub at: Option<String>,
    /// The UTC day the round was sent, as `YYYY-MM-DD`.
    pub day: String,
    /// Absent when the round got no reply (an error, or a crash before the reply).
    pub usage: Option<Usage>,
    /// How long the provider was asked to keep what the request wrote to its cache.
    pub cache_ttl: Option<CacheTtl>,
    /// Whether this is a try that was cut off, so that `usage` is an estimate.
    pub estimated: bool,
}

impl RequestRecord {
    /// Whether it counts as a request. What one that does not used and cost still counts.
    pub(crate) fn counted(&self) -> bool {
        !self.estimated && counts_as_request(self.purpose.as_deref())
    }

    /// Whether it is a try of a round that is a record of its own.
    pub(crate) fn is_try(&self) -> bool {
        self.estimated && self.turn_id.is_some()
    }
}

/// Why a log could not be read.
#[derive(Debug)]
pub(crate) enum LedgerError {
    Io(io::Error),
    /// The log is a symbolic link, which is not followed.
    Link,
    /// A line, counted from 1, that is not a record this reader understands.
    Line {
        line: usize,
        reason: String,
    },
    /// The log's `session.created` names a schema this build does not read.
    NewerLog {
        schema_version: u32,
        written_by: Option<String>,
    },
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Link => f.write_str("the log is a symbolic link, which is not followed"),
            Self::Line { line, reason } => write!(f, "line {line}: {reason}"),
            Self::NewerLog {
                schema_version,
                written_by,
            } => {
                let writer = match written_by.as_deref().filter(|name| !name.is_empty()) {
                    Some(name) => format!("a newer Servo ({name})"),
                    None => "a newer Servo".to_owned(),
                };
                write!(
                    f,
                    "log was written by {writer} with event schema version {schema_version}; \
                     this build reads up to schema version {EVENT_SCHEMA_VERSION}"
                )
            }
        }
    }
}

impl std::error::Error for LedgerError {}

impl LedgerError {
    /// Whether the file does not exist, which for a session that has not started
    /// yet is an empty ledger and not a failure.
    pub(crate) fn is_missing(&self) -> bool {
        matches!(self, Self::Io(error) if error.kind() == io::ErrorKind::NotFound)
    }
}

/// Where a session's log is: the session-files layout the spec documents, one
/// directory named for the session id under `<servo_home>/sessions`.
pub(crate) fn log_path(servo_home: &Path, session_id: &str) -> PathBuf {
    servo_home
        .join(servo_agent_sdk::SESSIONS_DIR)
        .join(session_id)
        .join(servo_agent_sdk::EVENTS_FILE)
}

/// Read the log at `path`.
///
/// This reads and parses the whole file synchronously; callers on an async
/// runtime run it through `spawn_blocking` (see `hooks::seed`). The SDK log
/// reader owns the store's committed-line framing, no-follow open, and schema
/// gate, so this reader cannot drift from the host's layout.
///
/// # Errors
///
/// The file cannot be read, is a link, names an unsupported schema, or has a
/// committed line that is not a record.
pub(crate) fn read(path: &Path) -> Result<Ledger, LedgerError> {
    read_with(path, |_, _| Ok(()))
}

/// [`read`], with each line also given to `beside`, after what it adds to the ledger is
/// in it.
pub(crate) fn read_with(
    path: &Path,
    mut beside: impl FnMut(&Ledger, Line<'_>) -> Result<(), LedgerError>,
) -> Result<Ledger, LedgerError> {
    let mut parser = Parser::new();
    let visited = servo_agent_sdk::visit_committed(path, |number, bytes| {
        parser.accept(number, bytes)?;
        beside(&parser.ledger, Line { number, bytes })
    });
    match visited {
        Ok(()) => parser.finish(),
        Err(servo_agent_sdk::LogReadError::Io(error)) => Err(LedgerError::Io(error)),
        Err(servo_agent_sdk::LogReadError::Link(_)) => Err(LedgerError::Link),
        Err(servo_agent_sdk::LogReadError::NewerLog {
            schema_version,
            written_by,
        }) => Err(LedgerError::NewerLog {
            schema_version,
            written_by,
        }),
        Err(servo_agent_sdk::LogReadError::UnsupportedSchema { schema_version }) => {
            Err(LedgerError::Line {
                line: 1,
                reason: format!("unsupported event schema version {schema_version}"),
            })
        }
        Err(servo_agent_sdk::LogReadError::Corrupt { line, reason }) => {
            Err(LedgerError::Line { line, reason })
        }
        Err(servo_agent_sdk::LogReadError::Visitor(error)) => Err(error),
        // A failure the SDK names later still leaves the spend uncounted, so it
        // is reported in the reader's own words rather than read past.
        Err(other) => Err(LedgerError::Io(io::Error::other(other.to_string()))),
    }
}

/// The records of one log, as bytes: the tail of a log a crash cut short need not
/// be valid UTF-8, so it is not read as text.
///
/// Used by tests and by `read` through the SDK visitor; both follow the same
/// committed-line rule, so a complete line that does not parse is corruption
/// wherever it sits.
#[cfg(test)]
fn parse_reader<R: io::BufRead>(mut reader: R) -> Result<Ledger, LedgerError> {
    let mut parser = Parser::new();
    let mut line = Vec::new();
    let mut index = 0usize;
    loop {
        line.clear();
        if reader
            .read_until(b'\n', &mut line)
            .map_err(LedgerError::Io)?
            == 0
        {
            break;
        }
        if !line.ends_with(b"\n") {
            break;
        }
        line.pop();
        index += 1;
        match servo_agent_sdk::protocol::log_schema(&line) {
            Ok(Some(schema)) if schema.version > EVENT_SCHEMA_VERSION => {
                return Err(LedgerError::NewerLog {
                    schema_version: schema.version,
                    written_by: schema.written_by,
                });
            }
            Ok(Some(schema))
                if schema.version < servo_agent_sdk::protocol::MIN_EVENT_SCHEMA_VERSION =>
            {
                return Err(LedgerError::Line {
                    line: index,
                    reason: format!("unsupported event schema version {}", schema.version),
                });
            }
            Ok(_) => {}
            Err(error) => {
                return Err(LedgerError::Line {
                    line: index,
                    reason: error.to_string(),
                });
            }
        }
        parser.accept(index, &line)?;
    }
    parser.finish()
}

/// One committed line of a log.
#[derive(Clone, Copy)]
pub(crate) struct Line<'a> {
    /// Counted from 1.
    number: usize,
    bytes: &'a [u8],
}

impl Line<'_> {
    /// The type of the record, when it can be told without parsing it.
    pub(crate) fn kind(&self) -> Option<&str> {
        fast_kind(self.bytes)
    }

    pub(crate) fn event(&self) -> Result<Event, LedgerError> {
        serde_json::from_slice(self.bytes).map_err(|error| LedgerError::Line {
            line: self.number,
            reason: error.to_string(),
        })
    }
}

struct Parser {
    ledger: Ledger,
    rounds: HashMap<ReqId, usize>,
    /// The tries that were cut off. A reply to one has no count of its own.
    cut: HashSet<ReqId>,
    missing_ts: Vec<bool>,
    undated: Vec<(usize, usize)>,
    last_day: Option<String>,
    copied_through: u64,
}

impl Parser {
    fn new() -> Self {
        Self {
            ledger: Ledger::default(),
            rounds: HashMap::new(),
            cut: HashSet::new(),
            missing_ts: Vec::new(),
            undated: Vec::new(),
            last_day: None,
            copied_through: 0,
        }
    }

    fn accept(&mut self, line_no: usize, line: &[u8]) -> Result<(), LedgerError> {
        /// The envelope every line has, parsed for types this reader ignores and for a
        /// used record with no time. Everything else is ignored without allocating it,
        /// so a tool result's payload is not retained just to be dropped.
        #[derive(serde::Deserialize)]
        struct Header {
            #[serde(rename = "type")]
            kind: Option<String>,
            ts: Option<Value>,
        }
        let bad = |reason: String| LedgerError::Line {
            line: line_no,
            reason,
        };
        let scanned = fast_kind(line);
        let mut fallback_kind = None;
        if !matches!(
            scanned,
            Some(kind) if USED.contains(&kind)
        ) {
            let header: Header =
                serde_json::from_slice(line).map_err(|error| bad(error.to_string()))?;
            if matches!(
                header.kind.as_deref(),
                Some(kind) if USED.contains(&kind)
            ) {
                // The byte scan can miss an escaped spelling of a used type.
                fallback_kind = header.kind;
            } else {
                // A resumed run writes new timestamps after records that lost theirs.
                // Those later records cannot supply the day for an undated request from
                // before the resume, so fail closed at the boundary instead of borrowing
                // a later one.
                if header.kind.as_deref() == Some("session.resumed")
                    && let Some(&(_, line)) = self.undated.first()
                {
                    return Err(LedgerError::Line {
                        line,
                        reason: "the request has no UTC timestamp".to_owned(),
                    });
                }
                let header_day = header.ts.as_ref().and_then(Value::as_str).and_then(day_of);
                if let Some(day) = header_day {
                    self.last_day = Some(day.clone());
                    for (index, _) in self.undated.drain(..) {
                        self.ledger.requests[index].day = day.clone();
                    }
                }
                return Ok(());
            }
        }
        let _ = scanned.or(fallback_kind.as_deref());
        // One parse reads both the envelope and the payload of a record this reader
        // uses.
        let event: Event = serde_json::from_slice(line).map_err(|error| bad(error.to_string()))?;
        if let Some(seq) = event.seq()
            && seq <= self.copied_through
        {
            return Ok(());
        }
        // Owned because the match below takes the payload out of the event.
        let ts = match event.ts() {
            Some(ts) => Some(ts.to_owned()),
            // `Event::ts` reads `"ts": ""` as no time, but only a line with no
            // `ts` at all is undated: a time that was written must name a day.
            None => serde_json::from_slice::<Header>(line)
                .map_err(|error| bad(error.to_string()))?
                .ts
                .map(|_| String::new()),
        };
        let header_day = ts.as_deref().and_then(day_of);
        match event.payload {
            EventPayload::SessionCreated { forked_from, .. } => {
                self.copied_through = forked_from.map_or(0, |from| from.seq);
            }
            EventPayload::ModelRequest {
                turn_id,
                req_id,
                attempt,
                provider,
                model,
                cache_ttl,
                ..
            } => {
                // Core mints a new `req_id` for every attempt of a round, so a retry
                // is told apart from a new round by its attempt number, and its reply
                // arrives under the id of the attempt that worked.
                let last = self
                    .ledger
                    .requests
                    .iter()
                    .rposition(|record| record.turn_id.is_some() && !record.is_try());
                let retried = last.filter(|last| {
                    attempt > 1 && self.ledger.requests[*last].turn_id.as_ref() == Some(&turn_id)
                });
                if let Some(round) = retried {
                    self.rounds.insert(req_id, round);
                } else {
                    let round = self.ledger.requests.len();
                    self.rounds.insert(req_id.clone(), round);
                    self.push_request(
                        RequestRecord {
                            turn_id: Some(turn_id),
                            req_id,
                            purpose: None,
                            at: ts.clone(),
                            provider,
                            model,
                            day: String::new(),
                            usage: None,
                            cache_ttl,
                            estimated: false,
                        },
                        ts.as_deref(),
                        line_no,
                    )?;
                }
            }
            EventPayload::ModelSideRequest {
                req_id,
                purpose,
                provider,
                model,
                usage,
                cache_ttl,
                ..
            } => self.push_request(
                RequestRecord {
                    turn_id: None,
                    req_id,
                    purpose: Some(purpose),
                    at: ts.clone(),
                    provider,
                    model,
                    day: String::new(),
                    usage: Some(usage),
                    cache_ttl,
                    estimated: false,
                },
                ts.as_deref(),
                line_no,
            )?,
            EventPayload::ModelUnfinished {
                req_id,
                purpose,
                provider,
                model,
                usage,
                cache_ttl,
            } => {
                let round = self.rounds.get(&req_id).copied();
                let round = round.map(|round| &mut self.ledger.requests[round]);
                let turn_id = round.and_then(|round| {
                    round.usage = round.usage.filter(|usage| !usage.says_nothing());
                    round.turn_id.clone()
                });
                self.cut.insert(req_id.clone());
                self.push_request(
                    RequestRecord {
                        turn_id,
                        req_id,
                        purpose,
                        at: ts.clone(),
                        provider,
                        model,
                        day: String::new(),
                        usage: Some(usage),
                        cache_ttl,
                        estimated: true,
                    },
                    ts.as_deref(),
                    line_no,
                )?;
            }
            EventPayload::ModelResponse { req_id, usage, .. } => {
                if let Some(round) = self.rounds.get(&req_id).copied() {
                    let uncounted = self.cut.contains(&req_id) && usage.says_nothing();
                    self.ledger.requests[round].usage = (!uncounted).then_some(usage);
                    if self.missing_ts.get(round).copied().unwrap_or(false)
                        && let Some(day) = header_day.clone()
                    {
                        // The reply is the nearest event to a request whose own
                        // record lacks a timestamp, so its day is the best
                        // estimate for a report.
                        self.ledger.requests[round].day = day;
                        self.undated.retain(|(index, _)| *index != round);
                    }
                }
            }
            _ => {}
        }
        if let Some(day) = header_day {
            self.last_day = Some(day.clone());
            for (index, _) in self.undated.drain(..) {
                self.ledger.requests[index].day = day.clone();
            }
        }
        Ok(())
    }

    /// Keep `record`, dated by the time its own line carries, else by the nearest
    /// day the log has given.
    fn push_request(
        &mut self,
        mut record: RequestRecord,
        ts: Option<&str>,
        line: usize,
    ) -> Result<(), LedgerError> {
        record.day = match ts {
            Some(ts) => day_of(ts).ok_or_else(|| LedgerError::Line {
                line,
                reason: "the request has no UTC timestamp".to_owned(),
            })?,
            None => self.last_day.clone().unwrap_or_default(),
        };
        if ts.is_none() && record.day.is_empty() {
            self.undated.push((self.ledger.requests.len(), line));
        }
        self.missing_ts.push(ts.is_none());
        self.ledger.requests.push(record);
        Ok(())
    }

    fn finish(self) -> Result<Ledger, LedgerError> {
        if let Some((_, line)) = self.undated.into_iter().next() {
            return Err(LedgerError::Line {
                line,
                reason: "the request has no UTC timestamp".to_owned(),
            });
        }
        Ok(self.ledger)
    }
}

/// The requests that are kept of a session that was deleted, as its log had them.
pub(crate) fn kept(usage: &KeptUsage) -> impl Iterator<Item = RequestRecord> {
    usage.requests.iter().map(from_kept)
}

/// One request written down without its log, as this reader records it.
pub(crate) fn from_kept(request: &KeptRequest) -> RequestRecord {
    RequestRecord {
        turn_id: request.turn.map(|turn| TurnId::from(turn.to_string())),
        req_id: ReqId::from(request.round.unwrap_or_default().to_string()),
        purpose: request.purpose.clone(),
        provider: request.provider.clone(),
        model: request.model.clone(),
        at: None,
        day: request.day.clone(),
        usage: request.usage,
        cache_ttl: request.cache_ttl,
        estimated: request.estimated,
    }
}

/// The top-level `"type"` string of a JSON object line, when it is one the reader
/// recognizes. Looking at the bytes first avoids deserializing a large ignored
/// payload just to learn its type.
fn fast_kind(line: &[u8]) -> Option<&str> {
    fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    }
    fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
        if bytes.get(start) != Some(&b'"') {
            return None;
        }
        let mut i = start + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return Some(i),
                _ => i += 1,
            }
        }
        None
    }
    fn skip_value(bytes: &[u8], i: usize) -> Option<usize> {
        let i = skip_ws(bytes, i);
        match bytes.get(i)? {
            b'"' => string_end(bytes, i).map(|end| end + 1),
            b'{' | b'[' => {
                let mut depth = 0usize;
                let mut i = i;
                while i < bytes.len() {
                    match bytes[i] {
                        b'"' => i = string_end(bytes, i)? + 1,
                        b'{' | b'[' => {
                            depth += 1;
                            i += 1;
                        }
                        b'}' | b']' => {
                            depth -= 1;
                            i += 1;
                            if depth == 0 {
                                return Some(i);
                            }
                        }
                        _ => i += 1,
                    }
                }
                None
            }
            _ => {
                let mut i = i;
                while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b']') {
                    i += 1;
                }
                Some(i)
            }
        }
    }
    let mut i = skip_ws(line, 0);
    if line.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let mut found = None;
    loop {
        i = skip_ws(line, i);
        match line.get(i)? {
            b'}' => return found,
            b',' => {
                i += 1;
                continue;
            }
            b'"' => {
                let key_end = string_end(line, i)?;
                let key = &line[i + 1..key_end];
                i = skip_ws(line, key_end + 1);
                if line.get(i) != Some(&b':') {
                    return None;
                }
                i = skip_ws(line, i + 1);
                if key == b"type" && line.get(i) == Some(&b'"') {
                    let end = string_end(line, i)?;
                    found = std::str::from_utf8(&line[i + 1..end]).ok();
                    i = end + 1;
                } else {
                    i = skip_value(line, i)?;
                }
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
fn parse(log: &[u8]) -> Result<Ledger, LedgerError> {
    parse_reader(std::io::BufReader::new(log))
}

/// The `YYYY-MM-DD` a timestamp opens with, when it opens with a real day.
fn day_of(ts: &str) -> Option<String> {
    Day::parse(ts.get(..10)?).map(|day| day.as_str().to_owned())
}

/// Logs written the way the store writes them, for this module's tests and the
/// hooks' that seed from one.
#[cfg(test)]
pub(crate) mod fixtures {
    use serde_json::{Value, json};

    use super::{Ledger, LedgerError, parse};

    /// A log written the way the store writes one: a record per line, `seq` from 1
    /// and gap-free, `ts` on every record.
    #[derive(Default)]
    pub(crate) struct Log(pub(crate) Vec<Value>);

    impl Log {
        pub(crate) fn push(mut self, mut record: Value) -> Self {
            record["seq"] = json!(self.0.len() + 1);
            if record.get("ts").is_none() {
                record["ts"] = json!("2026-12-18T10:00:00.000Z");
            }
            self.0.push(record);
            self
        }

        pub(crate) fn created(self) -> Self {
            self.push(created_record(None))
        }

        pub(crate) fn turn(self, turn_id: &str) -> Self {
            self.push(json!({"type": "turn.started", "turn_id": turn_id}))
        }

        pub(crate) fn request(self, turn_id: &str, req_id: &str, attempt: u32) -> Self {
            self.push(request_record(turn_id, req_id, attempt, "openai", "gpt-5"))
        }

        pub(crate) fn reply(self, req_id: &str, input_tokens: u64, output_tokens: u64) -> Self {
            self.reply_with_cache(req_id, input_tokens, output_tokens, None, None)
        }

        /// A reply that says how much of its input the provider's cache served
        /// (`cached`) and took in (`written`), as a provider that reports them does;
        /// one that does not leaves the keys out.
        pub(crate) fn reply_with_cache(
            self,
            req_id: &str,
            input_tokens: u64,
            output_tokens: u64,
            cached: Option<u64>,
            written: Option<u64>,
        ) -> Self {
            let mut usage = json!({"input_tokens": input_tokens, "output_tokens": output_tokens});
            if let Some(cached) = cached {
                usage["cached_tokens"] = json!(cached);
            }
            if let Some(written) = written {
                usage["cache_write_tokens"] = json!(written);
            }
            self.push(
                json!({"type": "model.response", "req_id": req_id, "msg_id": "msg_9",
                "text": "ok", "tool_calls": [], "finish_reason": "stop",
                "usage": usage,
                "latency_ms": 1, "reply_blob": "sha256:abc", "interrupted": false}),
            )
        }

        /// A request beside the conversation, such as a compaction summary.
        pub(crate) fn side(self, req_id: &str, input_tokens: u64, output_tokens: u64) -> Self {
            self.push(
                json!({"type": "model.side_request", "req_id": req_id, "purpose": "compaction",
                "provider": "openai", "model": "gpt-5-mini", "finish_reason": "stop",
                "usage": {"input_tokens": input_tokens, "output_tokens": output_tokens},
                "latency_ms": 1}),
            )
        }

        pub(crate) fn finished(self, turn_id: &str) -> Self {
            self.push(json!({"type": "turn.finished", "turn_id": turn_id, "reason": "completed"}))
        }

        pub(crate) fn text(&self) -> String {
            self.0.iter().map(|record| format!("{record}\n")).collect()
        }

        pub(crate) fn parsed(&self) -> Result<Ledger, LedgerError> {
            parse(self.text().as_bytes())
        }
    }

    pub(crate) fn created_record(forked_from: Option<Value>) -> Value {
        let mut record = json!({"type": "session.created", "schema_version": 1,
            "session_id": "sess_1", "depth": 0, "cwd": "/work", "model": "gpt-5",
            "provider": "openai", "api": "chat_completions", "executor": "none",
            "servo_version": "0.0.0", "plugins": [], "system_prompt_sha256": "abc",
            "system_prompt_blob": "sha256:abc"});
        if let Some(from) = forked_from {
            record["forked_from"] = from;
        }
        record
    }

    pub(crate) fn request_record(
        turn_id: &str,
        req_id: &str,
        attempt: u32,
        provider: &str,
        model: &str,
    ) -> Value {
        json!({"type": "model.request", "turn_id": turn_id, "req_id": req_id,
            "attempt": attempt, "provider": provider, "api": "chat_completions",
            "encoder_version": 1, "model": model, "message_ids": [], "params": {},
            "system_prompt_sha256": "abc", "body_sha256": "def", "body_len": 10})
    }

    /// A fork the way the store makes one: the source's records up to the end of a
    /// turn, `seq` and `ts` kept, with only `session.created` rewritten to name the
    /// fork and where the copy ends. What the fork does next continues the `seq`.
    pub(crate) fn fork_through(source: &Log, last_copied_seq: usize) -> Log {
        let mut fork = Log::default();
        for record in &source.0[..last_copied_seq] {
            let mut record = record.clone();
            if record["type"] == "session.created" {
                record["session_id"] = json!("sess_fork");
                record["forked_from"] =
                    json!({"session_id": "sess_src", "turn": 1, "seq": last_copied_seq});
            }
            fork.0.push(record);
        }
        fork
    }
}

#[cfg(test)]
mod tests;
