//! Human, JSON, and diagnostic-bundle renderers for `servo doctor`.

use std::path::Path;

use serde_json::Value;

use super::report::{CheckResult, DoctorReport, Status, sanitize_controls};
use crate::style;
use crate::table::hanging;

/// Hard cap for the plain-text diagnostic bundle.
pub(crate) const BUNDLE_LIMIT_BYTES: usize = 32 * 1024;

const BUNDLE_TRUNCATION_MARKER: &str = "\n[bundle truncated: output exceeded 32 KiB]\n";

/// Render the aligned human report. The caller writes it with a trailing newline.
pub(crate) fn render_human(report: &DoctorReport) -> String {
    let mut output = format!(
        "Servo doctor: {}\nversion: {}\n\n",
        report.status.as_str(),
        report.version
    );
    let id_width = report
        .checks
        .iter()
        .map(|check| check.id.len())
        .max()
        .unwrap_or(0);
    let indent = id_width + 2 + 4 + 2;
    let detail_indent = " ".repeat(indent);
    for check in &report.checks {
        output.push_str(&format!(
            "{:<id_width$}  {:<4}  {}\n",
            check.id,
            check.status.as_str().to_ascii_uppercase(),
            hanging(indent, &check.summary),
        ));
        if let Some(details) = check.data.get("details").and_then(Value::as_array) {
            for detail in details.iter().filter_map(Value::as_str) {
                output.push_str(&format!(
                    "{detail_indent}- {}\n",
                    hanging(indent + 2, detail)
                ));
            }
        }
        if matches!(check.status, Status::Warn | Status::Fail)
            && let Some(hint) = &check.hint
        {
            output.push_str(&format!(
                "{detail_indent}hint: {}\n",
                hanging(indent + 6, hint)
            ));
        }
    }
    style::stdout(output)
}

/// Render the stable JSON report with a trailing newline.
pub(crate) fn render_json(report: &DoctorReport) -> Result<String, serde_json::Error> {
    let mut output = serde_json::to_string_pretty(report)?;
    output.push('\n');
    Ok(output)
}

/// Path prefixes normalized to `~` in the diagnostic bundle, longest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HomeNormalization {
    prefixes: Vec<String>,
}

impl HomeNormalization {
    pub(crate) fn new(user_home: Option<&Path>, servo_home: Option<&Path>) -> Self {
        let mut prefixes = Vec::new();
        for path in [servo_home, user_home].into_iter().flatten() {
            let prefix = path.to_string_lossy();
            let prefix = prefix.trim_end_matches(['/', '\\']);
            if prefix.is_empty() || prefix.len() <= 1 {
                continue;
            }
            let prefix = prefix.to_owned();
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
        prefixes.sort_by_key(|prefix| std::cmp::Reverse(prefix.len()));
        Self { prefixes }
    }

    pub(crate) fn from_sources(sources: &servo_agent_core::Sources) -> Self {
        let servo_home = sources
            .servo_home()
            .map(|home| crate::sessions::absolute_home(&home).unwrap_or(home));
        let user_home = crate::app::user_home(&sources.env);
        Self::new(user_home.as_deref(), servo_home.as_deref())
    }

    pub(crate) fn normalize(&self, text: &str) -> String {
        if self.prefixes.is_empty() {
            return text.to_owned();
        }
        let mut output = String::with_capacity(text.len());
        let mut index = 0;
        while index < text.len() {
            let rest = &text[index..];
            let previous = text[..index].chars().next_back();
            let previous_ok = previous.is_none_or(|ch| !is_path_continuation(ch));
            let mut replaced = None;
            if previous_ok {
                for prefix in &self.prefixes {
                    if let Some(after) = rest.strip_prefix(prefix)
                        && after.chars().next().is_none_or(|ch| {
                            ch == '/'
                                || ch == '\\'
                                || !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '~'))
                        })
                    {
                        replaced = Some(prefix.len());
                        break;
                    }
                }
            }
            if let Some(length) = replaced {
                output.push('~');
                index += length;
                continue;
            }
            if let Some(ch) = rest.chars().next() {
                output.push(ch);
                index += ch.len_utf8();
            } else {
                break;
            }
        }
        output
    }
}

fn is_path_continuation(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '/' | '\\' | '_' | '-' | '.' | '~')
}

fn ascii_safe(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            output.push(ch);
        } else {
            output.extend(ch.escape_unicode());
        }
    }
    output
}

fn bundle_text(text: &str, homes: &HomeNormalization) -> String {
    ascii_safe(&sanitize_controls(&homes.normalize(text)))
}

fn normalized_json(value: &Value, homes: &HomeNormalization) -> Value {
    match value {
        Value::String(text) => Value::String(homes.normalize(text)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| normalized_json(item, homes))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), normalized_json(value, homes)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn bundle_data(check: &CheckResult, homes: &HomeNormalization) -> String {
    let normalized = normalized_json(&check.data, homes);
    match serde_json::to_string(&normalized) {
        Ok(serialized) => ascii_safe(&serialized),
        Err(_) => "\"{}\"".to_owned(),
    }
}

/// Render the plain ASCII-safe diagnostic bundle, capped at 32 KiB.
pub(crate) fn render_bundle(report: &DoctorReport, homes: &HomeNormalization) -> String {
    let mut output = String::new();
    output.push_str("servo doctor diagnostic bundle\n");
    output.push_str(&format!("schema_version: {}\n", report.schema_version));
    output.push_str(&format!(
        "version: {}\n",
        bundle_text(&report.version, homes)
    ));
    output.push_str(&format!("status: {}\n", report.status.as_str()));
    for check in &report.checks {
        output.push('\n');
        output.push_str(&format!(
            "[{}] {}\n",
            bundle_text(&check.id, homes),
            check.status.as_str()
        ));
        output.push_str(&format!(
            "summary: {}\n",
            bundle_text(&check.summary, homes)
        ));
        if let Some(hint) = &check.hint {
            output.push_str(&format!("hint: {}\n", bundle_text(hint, homes)));
        }
        output.push_str(&format!("data: {}\n", bundle_data(check, homes)));
    }
    if output.len() > BUNDLE_LIMIT_BYTES {
        let keep = BUNDLE_LIMIT_BYTES.saturating_sub(BUNDLE_TRUNCATION_MARKER.len());
        output.truncate(keep);
        output.push_str(BUNDLE_TRUNCATION_MARKER);
    }
    output
}

#[cfg(test)]
mod tests;
