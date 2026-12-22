//! What a session's own event log says it spent.
//!
//! A hook's state lives in memory and ends with the process, but a cap has to hold
//! across a resume, so the totals are rebuilt from `events.jsonl`, the one record
//! the session keeps of every request it sent. This module only reads that file and
//! keeps one record per model request; counting and pricing belong to the caller, so
//! a report over stored sessions can reuse it unchanged.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use servo_agent_sdk::protocol::{
    EVENT_SCHEMA_VERSION, Event, EventPayload, MIN_EVENT_SCHEMA_VERSION, ReqId, TurnId, Usage,
};

/// The requests one session sent, in the order it sent them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ledger {
    pub requests: Vec<RequestRecord>,
}

/// One model round: the request, and what the model reported using for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestRecord {
    pub turn_id: TurnId,
    /// The first attempt's id, which names the round.
    pub req_id: ReqId,
    pub provider: String,
    pub model: String,
    /// The UTC day the round was sent, as `YYYY-MM-DD`.
    pub day: String,
    /// Absent when the round got no reply (an error, or a crash before the reply).
    pub usage: Option<Usage>,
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
        .join("sessions")
        .join(session_id)
        .join("events.jsonl")
}

/// Read the log at `path`.
///
/// This reads and parses the whole file synchronously; callers on an async
/// runtime run it through `spawn_blocking` (see `hooks::seed`).
///
/// The log is opened without following a link, as the store opens it: a link in
/// its place would otherwise count another session's records as this one's.
///
/// # Errors
///
/// The file cannot be read, is a link, or has a committed line that is not a record.
pub(crate) fn read(path: &Path) -> Result<Ledger, LedgerError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits());
    }
    let file = options.open(path).map_err(|error| {
        // A link opened with `O_NOFOLLOW` fails with the errno for a loop, which
        // says nothing about what is wrong, and a dangling one must not read as a
        // log that does not exist yet.
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            LedgerError::Link
        } else {
            LedgerError::Io(error)
        }
    })?;
    parse_reader(BufReader::new(file))
}

/// The records of one log, as bytes: the tail of a log a crash cut short need not
/// be valid UTF-8, so it is not read as text.
///
/// The store's rule for what is committed: a record is one only once its newline is
/// written. What follows the last newline is a write a crash cut short, or one still
/// in flight, and is ignored whether or not it happens to parse. A complete line
/// that does not parse is corruption wherever it sits, the last line included, since
/// no crash writes a newline after half a record.
fn parse_reader<R: io::BufRead>(mut reader: R) -> Result<Ledger, LedgerError> {
    /// The envelope every line has, parsed for types this reader ignores. Everything
    /// else is ignored without allocating it, so a tool result's payload is not
    /// retained just to be dropped.
    #[derive(serde::Deserialize)]
    struct Header {
        #[serde(rename = "type")]
        kind: Option<String>,
        ts: Option<Value>,
    }

    let mut ledger = Ledger::default();
    // Where each attempt's reply will find its round: a retry has an id of its own.
    let mut rounds: HashMap<ReqId, usize> = HashMap::new();
    // Requests whose own record had no timestamp. A report needs a day, so
    // their day comes from the nearest event that has one. A request with no
    // timestamp anywhere cannot be checked against the cap and fails closed.
    let mut missing_ts: Vec<bool> = Vec::new();
    let mut undated: Vec<(usize, usize)> = Vec::new();
    let mut last_day: Option<String> = None;
    // A fork starts with a copy of its source's records, `seq` kept, and says where
    // the copy ends. Nothing at or before that point was sent by this session.
    let mut copied_through = 0;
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
            // No newline: the write was cut off, or has not finished.
            break;
        }
        line.pop();
        let bad = |reason: String| LedgerError::Line {
            line: index + 1,
            reason,
        };
        let scanned = fast_kind(&line);
        let mut fallback_kind = None;
        if !matches!(
            scanned,
            Some("session.created" | "model.request" | "model.response")
        ) {
            let header: Header =
                serde_json::from_slice(&line).map_err(|error| bad(error.to_string()))?;
            if matches!(
                header.kind.as_deref(),
                Some("session.created" | "model.request" | "model.response")
            ) {
                // The byte scan can miss an escaped spelling of a used type.
                fallback_kind = header.kind;
            } else {
                // A resumed run writes new timestamps after records that lost theirs.
                // Those later records cannot supply the day for an undated request from
                // before the resume, so fail closed at the boundary instead of borrowing
                // a later one.
                if header.kind.as_deref() == Some("session.resumed")
                    && let Some(&(_, line)) = undated.first()
                {
                    return Err(LedgerError::Line {
                        line,
                        reason: "the request has no UTC timestamp".to_owned(),
                    });
                }
                let header_day = header.ts.as_ref().and_then(Value::as_str).and_then(day_of);
                if let Some(day) = header_day {
                    last_day = Some(day.clone());
                    for (index, _) in undated.drain(..) {
                        ledger.requests[index].day = day.clone();
                    }
                }
                index += 1;
                continue;
            }
        }
        let kind = scanned.or(fallback_kind.as_deref());
        if kind == Some("session.created") {
            if let Ok(Some(schema)) = servo_agent_sdk::log_schema(&line) {
                if schema.version > EVENT_SCHEMA_VERSION {
                    return Err(LedgerError::NewerLog {
                        schema_version: schema.version,
                        written_by: schema.written_by,
                    });
                }
                if schema.version < MIN_EVENT_SCHEMA_VERSION {
                    return Err(bad(format!(
                        "unsupported event schema version {}",
                        schema.version
                    )));
                }
            }
        }
        // One parse reads both the envelope and the payload of a record this reader
        // uses.
        let event: Event = serde_json::from_slice(&line).map_err(|error| bad(error.to_string()))?;
        if let Some(seq) = event.seq
            && seq <= copied_through
        {
            index += 1;
            continue;
        }
        let header_day = event.ts.as_deref().and_then(day_of);
        match event.payload {
            EventPayload::SessionCreated { forked_from, .. } => {
                copied_through = forked_from.map_or(0, |from| from.seq);
            }
            EventPayload::ModelRequest {
                turn_id,
                req_id,
                attempt,
                provider,
                model,
                ..
            } => {
                // Core mints a new `req_id` for every attempt of a round, so a retry
                // is told apart from a new round by its attempt number, and its reply
                // arrives under the id of the attempt that worked.
                let retry = attempt > 1
                    && ledger
                        .requests
                        .last()
                        .is_some_and(|last| last.turn_id == turn_id);
                if retry {
                    rounds.insert(req_id, ledger.requests.len() - 1);
                } else {
                    let day = match event.ts.as_deref() {
                        Some(ts) => day_of(ts)
                            .ok_or_else(|| bad("the request has no UTC timestamp".to_owned()))?,
                        None => last_day.clone().unwrap_or_default(),
                    };
                    let round = ledger.requests.len();
                    if event.ts.is_none() {
                        missing_ts.push(true);
                        if day.is_empty() {
                            undated.push((round, index + 1));
                        }
                    } else {
                        missing_ts.push(false);
                    }
                    rounds.insert(req_id.clone(), round);
                    ledger.requests.push(RequestRecord {
                        turn_id,
                        req_id,
                        provider,
                        model,
                        day,
                        usage: None,
                    });
                }
            }
            EventPayload::ModelResponse { req_id, usage, .. } => {
                if let Some(round) = rounds.get(&req_id).copied() {
                    ledger.requests[round].usage = Some(usage);
                    if missing_ts.get(round).copied().unwrap_or(false)
                        && let Some(day) = header_day.clone()
                    {
                        // The reply is the nearest event to a request whose own
                        // record lacks a timestamp, so its day is the best
                        // estimate for a report.
                        ledger.requests[round].day = day;
                        undated.retain(|(index, _)| *index != round);
                    }
                }
            }
            _ => {}
        }
        if let Some(day) = header_day {
            last_day = Some(day.clone());
            for (index, _) in undated.drain(..) {
                ledger.requests[index].day = day.clone();
            }
        }
        index += 1;
    }
    if let Some((_, line)) = undated.into_iter().next() {
        return Err(LedgerError::Line {
            line,
            reason: "the request has no UTC timestamp".to_owned(),
        });
    }
    Ok(ledger)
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
    parse_reader(BufReader::new(log))
}

/// The `YYYY-MM-DD` a timestamp opens with, when it opens with one.
fn day_of(ts: &str) -> Option<String> {
    let day = ts.get(..10)?;
    let shaped = day.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    });
    shaped.then(|| day.to_owned())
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
