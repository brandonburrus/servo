//! The shared report model for `servo doctor`.
//!
//! Every renderer reads the same bounded, control-character-free report, so a
//! hostile config value cannot break an alignment, inject an escape sequence,
//! or make JSON and bundle disagree about what was found.

use serde::Serialize;
use serde_json::{Map, Value};

/// The report schema version. Additive fields keep it; a breaking change bumps it.
pub(crate) const SCHEMA_VERSION: u32 = 1;

/// Longest summary or hint kept in a report, in bytes.
pub(crate) const MESSAGE_LIMIT: usize = 240;

/// Longest dynamic string kept in check data, in bytes.
const DATA_STRING_LIMIT: usize = 200;

/// Items kept from any array in check data; the rest are counted in a sibling
/// `<field>_omitted` field.
const COLLECTION_LIMIT: usize = 16;

/// Nesting kept in check data.
const DATA_DEPTH_LIMIT: usize = 8;

/// One check's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Pass,
    Warn,
    Fail,
    Skip,
}

impl Status {
    /// The lowercase word used in every output.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

/// One diagnostic check in the report.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct CheckResult {
    /// Stable kebab-case check id.
    pub id: String,
    /// This check's outcome.
    pub status: Status,
    /// One bounded line saying what was found.
    pub summary: String,
    /// The fix for a warning or failure, when there is one.
    pub hint: Option<String>,
    /// Bounded, secret-free supporting data.
    pub data: Value,
}

/// The complete doctor report.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct DoctorReport {
    /// Report schema version.
    pub schema_version: u32,
    /// The exact `servo --version` line for the running build.
    pub version: String,
    /// The worst status across all checks.
    pub status: Status,
    /// Checks in their documented, fixed order.
    pub checks: Vec<CheckResult>,
}

impl DoctorReport {
    /// Build a report and derive its overall status: `fail` if any check fails,
    /// else `warn` if any warns, else `pass`.
    pub(crate) fn new(version: String, checks: Vec<CheckResult>) -> Self {
        let status = if checks.iter().any(|check| check.status == Status::Fail) {
            Status::Fail
        } else if checks.iter().any(|check| check.status == Status::Warn) {
            Status::Warn
        } else {
            Status::Pass
        };
        Self {
            schema_version: SCHEMA_VERSION,
            version,
            status,
            checks,
        }
    }

    /// The process exit code: one on any failure, zero otherwise.
    pub(crate) fn exit_code(&self) -> u8 {
        u8::from(self.status == Status::Fail)
    }
}

/// Construct a check, applying the message and data bounds up front.
pub(crate) fn check(
    id: &str,
    status: Status,
    summary: impl AsRef<str>,
    hint: Option<&str>,
    data: Value,
) -> CheckResult {
    CheckResult {
        id: sanitize_text(id, 64),
        status,
        summary: clean_message(summary.as_ref()),
        hint: hint.map(clean_message),
        data: bound_value(data, 0),
    }
}

/// Strip or replace control characters and bound a message.
pub(crate) fn clean_message(text: &str) -> String {
    truncate_bytes(&sanitize_controls(text), MESSAGE_LIMIT)
}

/// Remove escape and control characters, replace line breaks with spaces, and
/// drop bidirectional overrides that could visually reorder a report.
pub(crate) fn sanitize_controls(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' | '\r' | '\t' => clean.push(' '),
            '\u{2028}' | '\u{2029}' => clean.push(' '),
            ch if ch.is_control() => {}
            ch if is_bidirectional_control(ch) => {}
            ch => clean.push(ch),
        }
    }
    clean
}

fn is_bidirectional_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Bound text to `max` bytes without splitting a UTF-8 character, marking a
/// cut with an ASCII ellipsis.
pub(crate) fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    const ELLIPSIS: &str = "...";
    let budget = max.saturating_sub(ELLIPSIS.len());
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + ELLIPSIS.len());
    out.push_str(&text[..end]);
    out.push_str(ELLIPSIS);
    out
}

fn sanitize_text(text: &str, max: usize) -> String {
    truncate_bytes(&sanitize_controls(text), max)
}

fn sanitize_data_string(text: &str) -> String {
    truncate_bytes(&sanitize_controls(text), DATA_STRING_LIMIT)
}

fn bound_value(value: Value, depth: usize) -> Value {
    if depth > DATA_DEPTH_LIMIT {
        return Value::String("[nested data omitted]".to_owned());
    }
    match value {
        Value::String(text) => Value::String(sanitize_data_string(&text)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .take(COLLECTION_LIMIT)
                .map(|item| bound_value(item, depth + 1))
                .collect(),
        ),
        Value::Object(map) => bound_object(map, depth),
        other => other,
    }
}

fn bound_object(map: Map<String, Value>, depth: usize) -> Value {
    let mut bounded = Map::new();
    for (key, value) in map {
        let omitted = match &value {
            Value::Array(items) if items.len() > COLLECTION_LIMIT => {
                Some(items.len() - COLLECTION_LIMIT)
            }
            _ => None,
        };
        let key = sanitize_data_string(&key);
        bounded.insert(key.clone(), bound_value(value, depth + 1));
        if let Some(omitted) = omitted {
            bounded.insert(
                sanitize_data_string(&format!("{key}_omitted")),
                Value::from(omitted),
            );
        }
    }
    Value::Object(bounded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overall_status_follows_fail_then_warn_then_pass() {
        let pass = check("a", Status::Pass, "ok", None, json!({}));
        let skip = check("b", Status::Skip, "n/a", None, json!({}));
        let warn = check("c", Status::Warn, "hmm", Some("fix it"), json!({}));
        let fail = check("d", Status::Fail, "no", Some("fix it"), json!({}));
        assert_eq!(
            DoctorReport::new("v".into(), vec![pass.clone()]).status,
            Status::Pass
        );
        assert_eq!(
            DoctorReport::new("v".into(), vec![pass.clone(), skip]).status,
            Status::Pass
        );
        assert_eq!(
            DoctorReport::new("v".into(), vec![pass.clone(), warn.clone()]).status,
            Status::Warn
        );
        let report = DoctorReport::new("v".into(), vec![pass, warn, fail]);
        assert_eq!(report.status, Status::Fail);
        assert_eq!(report.exit_code(), 1);
        assert_eq!(DoctorReport::new("v".into(), Vec::new()).exit_code(), 0);
    }

    #[test]
    fn control_characters_are_replaced_or_dropped() {
        let clean = sanitize_controls("a\nb\rc\td\x1b[31m\u{202e}f\u{2028}g");
        assert_eq!(clean, "a b c d[31mf g");
        let message = check(
            "x",
            Status::Fail,
            "bad\nline\x1b[31m".repeat(100),
            Some("hint\twith\rcontrols"),
            json!({}),
        );
        assert!(!message.summary.contains('\n'));
        assert!(!message.summary.contains('\x1b'));
        assert!(message.summary.len() <= MESSAGE_LIMIT);
        assert_eq!(message.hint.as_deref(), Some("hint with controls"));
    }

    #[test]
    fn messages_and_data_strings_are_byte_bounded_at_char_boundaries() {
        let long = "é".repeat(1000);
        let message = clean_message(&long);
        assert!(message.len() <= MESSAGE_LIMIT);
        assert!(message.ends_with("..."));
        let built = check("x", Status::Pass, "ok", None, json!({ "text": long }));
        let text = built.data["text"].as_str().unwrap();
        assert!(text.len() <= DATA_STRING_LIMIT);
        assert!(text.ends_with("..."));
    }

    #[test]
    fn collections_are_capped_with_an_omitted_count() {
        let items: Vec<Value> = (0..20).map(Value::from).collect();
        let built = check("x", Status::Pass, "ok", None, json!({ "items": items }));
        assert_eq!(
            built.data["items"].as_array().unwrap().len(),
            COLLECTION_LIMIT
        );
        assert_eq!(built.data["items_omitted"], 4);
    }

    #[test]
    fn deep_data_is_capped() {
        let mut value = json!("leaf");
        for _ in 0..12 {
            value = json!({ "deeper": value });
        }
        let built = check("x", Status::Pass, "ok", None, value);
        let rendered = serde_json::to_string(&built.data).unwrap();
        assert!(rendered.contains("nested data omitted"));
    }
}
