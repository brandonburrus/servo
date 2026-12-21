//! What a session's own event log says it spent.
//!
//! A hook's state lives in memory and ends with the process, but a cap has to hold
//! across a resume, so the totals are rebuilt from `events.jsonl`, the one record
//! the session keeps of every request it sent. This module only reads that file and
//! keeps one record per model request; counting and pricing belong to the caller, so
//! a report over stored sessions can reuse it unchanged.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Read as _};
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
    let mut file = options.open(path).map_err(|error| {
        // A link opened with `O_NOFOLLOW` fails with the errno for a loop, which
        // says nothing about what is wrong, and a dangling one must not read as a
        // log that does not exist yet.
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            LedgerError::Link
        } else {
            LedgerError::Io(error)
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(LedgerError::Io)?;
    parse(&bytes)
}

/// The records of one log, as bytes: the tail of a log a crash cut short need not
/// be valid UTF-8, so it is not read as text.
///
/// The store's rule for what is committed: a record is one only once its newline is
/// written. What follows the last newline is a write a crash cut short, or one still
/// in flight, and is ignored whether or not it happens to parse. A complete line
/// that does not parse is corruption wherever it sits, the last line included, since
/// no crash writes a newline after half a record.
fn parse(log: &[u8]) -> Result<Ledger, LedgerError> {
    /// The envelope every line has, parsed before deciding whether its type is
    /// one this reader uses. Everything else is ignored without allocating it,
    /// so a tool result's payload is not retained just to be dropped.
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
    for (index, line) in log.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(line) = line.strip_suffix(b"\n") else {
            // No newline: the write was cut off, or has not finished.
            break;
        };
        let bad = |reason: String| LedgerError::Line {
            line: index + 1,
            reason,
        };
        let header: Header =
            serde_json::from_slice(line).map_err(|error| bad(error.to_string()))?;
        // A resumed run writes new timestamps after records that lost theirs. Those
        // later records cannot supply the day for an undated request from before the
        // resume, so fail closed at the boundary instead of borrowing a later one.
        if header.kind.as_deref() == Some("session.resumed")
            && let Some(&(_, line)) = undated.first()
        {
            return Err(LedgerError::Line {
                line,
                reason: "the request has no UTC timestamp".to_owned(),
            });
        }
        let header_day = header.ts.as_ref().and_then(Value::as_str).and_then(day_of);
        let used = matches!(
            header.kind.as_deref(),
            Some("session.created" | "model.request" | "model.response")
        );
        if !used {
            if let Some(day) = header_day {
                last_day = Some(day.clone());
                for (index, _) in undated.drain(..) {
                    ledger.requests[index].day = day.clone();
                }
            }
            continue;
        }
        if header.kind.as_deref() == Some("session.created")
            && let Ok(Some(schema)) = servo_agent_sdk::log_schema(line)
        {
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
        let event: Event = serde_json::from_slice(line).map_err(|error| bad(error.to_string()))?;
        if let Some(seq) = event.seq
            && seq <= copied_through
        {
            continue;
        }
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
                    continue;
                }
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
    }
    if let Some((_, line)) = undated.into_iter().next() {
        return Err(LedgerError::Line {
            line,
            reason: "the request has no UTC timestamp".to_owned(),
        });
    }
    Ok(ledger)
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
                "latency_ms": 1, "raw_blob": "sha256:abc", "interrupted": false}),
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
mod tests {
    use serde_json::json;

    use super::fixtures::{Log, created_record, fork_through, request_record};
    use super::*;

    fn usage(input_tokens: u64, output_tokens: u64) -> Option<Usage> {
        Some(Usage {
            input_tokens,
            output_tokens,
            cached_tokens: None,
            cache_write_tokens: None,
        })
    }

    #[test]
    fn a_request_and_its_reply_make_one_record_with_the_usage_the_reply_reported() {
        let ledger = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 120, 30)
            .finished("turn_1")
            .parsed()
            .unwrap();

        assert_eq!(
            ledger.requests,
            [RequestRecord {
                turn_id: TurnId::from("turn_1"),
                req_id: ReqId::from("req_1"),
                provider: "openai".to_owned(),
                model: "gpt-5".to_owned(),
                day: "2026-12-18".to_owned(),
                usage: usage(120, 30),
            }]
        );
    }

    #[test]
    fn rounds_are_kept_in_the_order_they_were_sent_across_turns_and_days() {
        let ledger = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 10, 1)
            .push(request_record("turn_1", "req_2", 1, "openai", "gpt-5-mini"))
            .reply("req_2", 20, 2)
            .finished("turn_1")
            .turn("turn_2")
            .push({
                let mut record = request_record("turn_2", "req_3", 1, "local", "qwen");
                record["ts"] = json!("2026-12-19T00:00:01.250Z");
                record
            })
            .reply("req_3", 30, 3)
            .parsed()
            .unwrap();

        let seen: Vec<_> = ledger
            .requests
            .iter()
            .map(|r| {
                (
                    r.turn_id.as_str(),
                    r.req_id.as_str(),
                    r.model.as_str(),
                    r.day.as_str(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("turn_1", "req_1", "gpt-5", "2026-12-18"),
                ("turn_1", "req_2", "gpt-5-mini", "2026-12-18"),
                ("turn_2", "req_3", "qwen", "2026-12-19"),
            ]
        );
        assert_eq!(ledger.requests[2].provider, "local");
    }

    #[test]
    fn a_request_that_never_got_a_reply_has_no_usage() {
        let ledger = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .push(
                json!({"type": "model.error", "req_id": "req_1", "error_kind": "timeout",
                "message": "slow"}),
            )
            .parsed()
            .unwrap();
        assert_eq!(ledger.requests.len(), 1);
        assert_eq!(ledger.requests[0].usage, None);
    }

    /// Core mints a new `req_id` for each attempt, so counting distinct ids would
    /// count a retry as a second request, and the reply arrives under the id of the
    /// attempt that worked.
    #[test]
    fn a_retried_round_is_one_request_and_its_reply_finds_it_under_the_last_attempt() {
        let ledger = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .push(
                json!({"type": "model.retry", "req_id": "req_1", "attempt": 1,
                "error_kind": "http_status", "status": 503, "retry_in_ms": 500}),
            )
            .request("turn_1", "req_2", 2)
            .reply("req_2", 70, 7)
            .parsed()
            .unwrap();

        assert_eq!(ledger.requests.len(), 1);
        assert_eq!(
            ledger.requests[0].req_id,
            ReqId::from("req_1"),
            "the round's first id"
        );
        assert_eq!(ledger.requests[0].usage, usage(70, 7));
    }

    #[test]
    fn a_first_attempt_after_a_retried_round_is_a_new_request() {
        let ledger = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .request("turn_1", "req_2", 2)
            .reply("req_2", 1, 1)
            .request("turn_1", "req_3", 1)
            .reply("req_3", 2, 2)
            .parsed()
            .unwrap();
        assert_eq!(ledger.requests.len(), 2);
        assert_eq!(ledger.requests[1].usage, usage(2, 2));
    }

    #[test]
    fn a_log_from_a_newer_schema_is_refused_as_newer() {
        let mut created = created_record(None);
        created["schema_version"] = json!(EVENT_SCHEMA_VERSION + 1);
        created["servo_version"] = json!("9.9.9");
        let error = Log::default().push(created).parsed().unwrap_err();
        assert!(matches!(
            error,
            LedgerError::NewerLog {
                schema_version,
                written_by: Some(ref by),
            } if schema_version == EVENT_SCHEMA_VERSION + 1 && by == "9.9.9"
        ));
        let text = error.to_string();
        assert!(text.contains("newer Servo"), "{text}");
        assert!(text.contains("9.9.9"), "{text}");
    }

    #[test]
    fn a_log_from_an_unsupported_older_schema_is_a_line_error() {
        let mut created = created_record(None);
        created["schema_version"] = json!(MIN_EVENT_SCHEMA_VERSION - 1);
        let error = Log::default().push(created).parsed().unwrap_err();
        assert!(matches!(
            error,
            LedgerError::Line { line: 1, ref reason }
            if reason.contains("unsupported event schema version")
        ));
    }

    #[test]
    fn a_log_with_no_requests_is_an_empty_ledger() {
        for log in [
            Log::default(),
            Log::default().created().turn("turn_1").finished("turn_1"),
        ] {
            assert_eq!(log.parsed().unwrap(), Ledger::default());
        }
    }

    #[test]
    fn unknown_and_unused_event_types_are_ignored_so_an_additive_log_still_reads() {
        let ledger = Log::default()
            .created()
            .push(json!({"type": "something.newer", "weird": [1, {"x": null}]}))
            .push(json!({"type": "plugin.event", "plugin": "x", "kind": "k", "data": {}}))
            .push(json!({"no_type": true}))
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .push(json!({"type": "model.delta", "req_id": "req_1", "text": "hi"}))
            .reply("req_1", 5, 5)
            .parsed()
            .unwrap();
        assert_eq!(ledger.requests.len(), 1);
        assert_eq!(ledger.requests[0].usage, usage(5, 5));
    }

    #[test]
    fn a_torn_last_line_is_ignored_and_what_precedes_it_counts() {
        let log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 5, 5);
        let mut text = log.text();
        text.push_str("{\"type\":\"model.request\",\"turn_id\":\"turn_1\",\"req_id\":\"re");

        let ledger = parse(text.as_bytes()).unwrap();

        assert_eq!(ledger.requests.len(), 1);
        assert_eq!(ledger.requests[0].usage, usage(5, 5));
    }

    #[test]
    fn a_tail_torn_inside_a_multibyte_character_is_still_only_a_torn_tail() {
        let log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1);
        let mut bytes = log.text().into_bytes();
        // The first byte of a two-byte character: not valid UTF-8 on its own.
        bytes.extend_from_slice(b"{\"type\":\"user.message\",\"text\":\"caf\xC3");

        assert_eq!(parse(&bytes).unwrap().requests.len(), 1);
    }

    #[test]
    fn an_unparsable_line_in_the_middle_is_an_error_naming_its_line() {
        let mut text = Log::default().created().turn("turn_1").text();
        text.push_str("{not json}\n");
        text.push_str(&Log::default().request("turn_1", "req_1", 1).text());

        let error = parse(text.as_bytes()).unwrap_err();

        assert!(
            matches!(error, LedgerError::Line { line: 3, .. }),
            "{error}"
        );
        assert!(error.to_string().starts_with("line 3: "), "{error}");
        assert!(!error.is_missing());
    }

    #[test]
    fn a_complete_line_of_a_known_type_that_lacks_a_field_is_an_error() {
        let log = Log::default().created().turn("turn_1").push(json!({
            "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1
        }));
        let error = log.parsed().unwrap_err();
        assert!(
            matches!(error, LedgerError::Line { line: 3, .. }),
            "{error}"
        );
    }

    #[test]
    fn an_explicit_timestamp_without_a_utc_day_is_an_error() {
        for ts in [json!("yesterday"), json!(""), json!("2026-12-1"), json!(5)] {
            let mut record = request_record("turn_1", "req_1", 1, "openai", "gpt-5");
            record["ts"] = ts.clone();
            let error = Log::default().created().push(record).parsed().unwrap_err();
            assert!(
                matches!(error, LedgerError::Line { line: 2, .. }),
                "{ts}: {error}"
            );
        }
    }

    #[test]
    fn a_request_without_a_timestamp_uses_the_event_around_it_for_its_report_day() {
        let mut log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 5, 5);
        log.0[1]["ts"] = json!("2026-12-17T23:59:59.000Z");
        log.0[2].as_object_mut().unwrap().remove("ts");
        log.0[3]["ts"] = json!("2026-12-18T00:00:01.000Z");
        assert_eq!(log.parsed().unwrap().requests[0].day, "2026-12-18");

        let mut log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1);
        log.0[1]["ts"] = json!("2026-12-17T23:59:59.000Z");
        log.0[2].as_object_mut().unwrap().remove("ts");
        assert_eq!(log.parsed().unwrap().requests[0].day, "2026-12-17");
    }

    #[test]
    fn a_request_with_no_timestamp_anywhere_fails_closed() {
        let mut log = Log::default();
        log.0
            .push(request_record("turn_1", "req_1", 1, "openai", "gpt-5"));
        let error = log.parsed().unwrap_err();
        assert!(
            matches!(error, LedgerError::Line { line: 1, .. }),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .contains("the request has no UTC timestamp"),
            "{error}"
        );
    }

    #[test]
    fn a_request_without_a_timestamp_does_not_borrow_one_from_a_later_resume() {
        let mut log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .push(json!({"type": "session.resumed"}));
        for record in &mut log.0[..3] {
            record.as_object_mut().unwrap().remove("ts");
        }
        log.0[3]["ts"] = json!("2026-12-18T10:00:00.000Z");
        let error = log.parsed().unwrap_err();
        assert!(
            matches!(error, LedgerError::Line { line: 3, .. }),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .contains("the request has no UTC timestamp"),
            "{error}"
        );
    }

    /// The store's rule: a record is committed once its newline is written, and
    /// nothing after the last newline is trustworthy, whether or not it parses.
    #[test]
    fn a_final_record_with_no_newline_is_not_committed_even_when_it_parses() {
        let mut text = Log::default().created().turn("turn_1").text();
        text.push_str(
            Log::default()
                .request("turn_1", "req_1", 1)
                .text()
                .trim_end_matches('\n'),
        );

        assert_eq!(parse(text.as_bytes()).unwrap().requests.len(), 0);

        // The same record, once its newline is written, is a request.
        text.push('\n');
        assert_eq!(parse(text.as_bytes()).unwrap().requests.len(), 1);
    }

    #[test]
    fn an_uncommitted_reply_leaves_its_request_with_no_usage() {
        let log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 8, 2);
        let text = log.text();

        let ledger = parse(text.trim_end_matches('\n').as_bytes()).unwrap();

        assert_eq!(ledger.requests.len(), 1);
        assert_eq!(ledger.requests[0].usage, None);
    }

    /// No crash writes a newline after half a record, so a complete line that does
    /// not parse is corruption wherever it sits, the last line included: dropping
    /// it would be dropping what the store itself refuses to open.
    #[test]
    fn a_complete_last_line_that_does_not_parse_is_an_error_like_any_other() {
        let mut text = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .text();
        text.push_str("{not json}\n");

        let error = parse(text.as_bytes()).unwrap_err();

        assert!(
            matches!(error, LedgerError::Line { line: 4, .. }),
            "{error}"
        );
    }

    #[test]
    fn a_blank_complete_line_is_not_a_record_so_it_is_an_error_too() {
        let mut text = Log::default().created().turn("turn_1").text();
        text.push('\n');
        text.push_str(&Log::default().request("turn_1", "req_1", 1).text());

        let error = parse(text.as_bytes()).unwrap_err();

        assert!(
            matches!(error, LedgerError::Line { line: 3, .. }),
            "{error}"
        );
    }

    #[test]
    fn a_crlf_line_ending_is_still_a_committed_record() {
        let log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1);
        let text = log.text().replace('\n', "\r\n");

        assert_eq!(parse(text.as_bytes()).unwrap().requests.len(), 1);
    }

    /// The source's requests were not sent by the session that copied them, so they
    /// are not its spend; what it sends after the cut is.
    #[test]
    fn a_forks_copied_prefix_is_not_its_own_spend() {
        let source = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 900, 100)
            .finished("turn_1")
            .turn("turn_2")
            .request("turn_2", "req_2", 1)
            .reply("req_2", 5_000, 500)
            .finished("turn_2");
        // Cut at the end of turn 1: the first five records, the last of them seq 5.
        let fork = fork_through(&source, 5)
            .turn("turn_3")
            .request("turn_3", "req_3", 1)
            .reply("req_3", 40, 4)
            .finished("turn_3");
        assert_eq!(
            fork.0[5]["seq"],
            json!(6),
            "the fork's own records continue the seq"
        );

        let ledger = fork.parsed().unwrap();

        let ids: Vec<&str> = ledger.requests.iter().map(|r| r.req_id.as_str()).collect();
        assert_eq!(ids, ["req_3"], "only what the fork sent after the cut");
        assert_eq!(ledger.requests[0].usage, usage(40, 4));
        // The source itself, read whole, counts both of its own requests.
        assert_eq!(source.parsed().unwrap().requests.len(), 2);
    }

    /// A fork of a fork copies the first fork's own requests too, and none of them
    /// are the second fork's.
    #[test]
    fn a_fork_of_a_fork_skips_everything_it_copied_including_the_first_forks_own_requests() {
        let source = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 1, 1)
            .finished("turn_1");
        let first = fork_through(&source, 5)
            .turn("turn_2")
            .request("turn_2", "req_2", 1)
            .reply("req_2", 2, 2)
            .finished("turn_2");
        let second = fork_through(&first, 9)
            .turn("turn_3")
            .request("turn_3", "req_3", 1);

        let ids: Vec<String> = second
            .parsed()
            .unwrap()
            .requests
            .iter()
            .map(|r| r.req_id.to_string())
            .collect();

        assert_eq!(ids, ["req_3"]);
    }

    #[test]
    fn a_fork_cut_right_after_its_session_created_skips_only_that_record() {
        let from = json!({"session_id": "sess_src", "turn": 1, "seq": 1});
        let ledger = Log::default()
            .push(created_record(Some(from)))
            .turn("turn_9")
            .request("turn_9", "req_9", 1)
            .parsed()
            .unwrap();
        assert_eq!(ledger.requests.len(), 1);
    }

    #[test]
    fn a_log_that_is_not_a_fork_skips_nothing() {
        let ledger = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .parsed()
            .unwrap();
        assert_eq!(ledger.requests.len(), 1);
    }

    #[test]
    fn a_sessions_log_is_events_jsonl_in_its_directory_under_the_servo_homes_sessions() {
        assert_eq!(
            log_path(Path::new("/home/u/.servo"), "01JABC"),
            Path::new("/home/u/.servo/sessions/01JABC/events.jsonl")
        );
    }

    #[test]
    fn reading_a_file_that_is_not_there_reports_it_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let error = read(&dir.path().join("events.jsonl")).unwrap_err();
        assert!(error.is_missing(), "{error}");
    }

    #[test]
    fn reading_a_path_that_cannot_be_read_is_an_error_that_is_not_missing() {
        let dir = tempfile::tempdir().unwrap();
        let error = read(dir.path()).unwrap_err();
        assert!(matches!(error, LedgerError::Io(_)), "{error}");
        assert!(!error.is_missing(), "{error}");
    }

    #[test]
    fn a_file_on_disk_is_read_like_the_bytes_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 8, 2);
        std::fs::write(&path, log.text()).unwrap();

        let ledger = read(&path).unwrap();

        assert_eq!(ledger, log.parsed().unwrap());
        assert_eq!(ledger.requests.len(), 1);
    }

    /// The store opens a log without following a link, so a link in its place is not
    /// a log to read: a link to another session's log would otherwise count that
    /// session twice.
    #[cfg(unix)]
    #[test]
    fn a_log_that_is_a_symbolic_link_is_refused_and_is_not_missing() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("other-session.jsonl");
        std::fs::write(&real, Log::default().created().text()).unwrap();
        let link = dir.path().join("events.jsonl");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let error = read(&link).unwrap_err();

        assert!(error.to_string().contains("symbolic link"), "{error}");
        assert!(!error.is_missing(), "{error}");
    }

    /// A link whose target is gone is still a link, not a session with no log yet.
    #[cfg(unix)]
    #[test]
    fn a_dangling_symbolic_link_is_refused_too_and_not_taken_for_a_missing_log() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("events.jsonl");
        std::os::unix::fs::symlink(dir.path().join("nowhere"), &link).unwrap();

        let error = read(&link).unwrap_err();

        assert!(error.to_string().contains("symbolic link"), "{error}");
        assert!(!error.is_missing(), "{error}");
    }

    /// Only the log itself is held to this: the directories above it may be links, as
    /// a servo home reached through one is.
    #[cfg(unix)]
    #[test]
    fn a_log_reached_through_a_linked_directory_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(
            real.join("events.jsonl"),
            Log::default().created().turn("turn_1").text(),
        )
        .unwrap();
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&real, &linked).unwrap();

        assert!(read(&linked.join("events.jsonl")).is_ok());
    }
}
