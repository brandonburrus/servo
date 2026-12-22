//! Human, JSON, and diagnostic-bundle renderers for `servo doctor`.

use std::path::Path;

use serde_json::Value;

use super::report::{CheckResult, DoctorReport, Status, sanitize_controls};
use crate::style;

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
    let detail_indent = " ".repeat(id_width + 2 + 4 + 2);
    for check in &report.checks {
        output.push_str(&format!(
            "{:<id_width$}  {:<4}  {}\n",
            check.id,
            check.status.as_str().to_ascii_uppercase(),
            check.summary,
        ));
        if let Some(details) = check.data.get("details").and_then(Value::as_array) {
            for detail in details.iter().filter_map(Value::as_str) {
                output.push_str(&format!("{detail_indent}- {detail}\n"));
            }
        }
        if matches!(check.status, Status::Warn | Status::Fail)
            && let Some(hint) = &check.hint
        {
            output.push_str(&format!("{detail_indent}hint: {hint}\n"));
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
mod tests {

    use serde_json::json;

    use super::*;
    use crate::doctor::report::check;

    fn sample_report() -> DoctorReport {
        let checks = vec![
            check(
                "install",
                Status::Pass,
                "servo `0.9.0` is readable at `~/.cargo/bin/servo`",
                None,
                json!({"version": "0.9.0", "executable": "~/.cargo/bin/servo"}),
            ),
            check(
                "config",
                Status::Fail,
                "configuration error: bad\x1b[31m & terrible\u{1b}[0m\nnext",
                Some("fix it by `servo config`"),
                json!({
                    "errors": [{"problem": "bad\nnext", "hint": "fix it"}],
                    "details": ["bad\nnext", "second `value`"],
                }),
            ),
            check("terminal", Status::Skip, "skipped", None, json!({})),
            check(
                "trust",
                Status::Warn,
                "untrusted",
                Some("run `servo trust grant`"),
                json!({}),
            ),
        ];
        DoctorReport::new("0.9.0 (aarch64-apple-darwin)".to_owned(), checks)
    }

    #[test]
    fn human_report_aligns_rows_and_shows_details_and_hints() {
        let human = render_human(&sample_report());
        assert!(human.starts_with("Servo doctor: fail\nversion: 0.9.0 (aarch64-apple-darwin)\n\n"));
        assert!(human.contains("install   PASS  servo 0.9.0 is readable at ~/.cargo/bin/servo"));
        assert!(human.contains("config    FAIL  configuration error:"));
        assert!(human.contains("                - bad next"));
        assert!(human.contains("                - second value"));
        assert!(human.contains("                hint: fix it by servo config"));
        assert!(human.contains("terminal  SKIP  skipped"));
        assert!(human.contains("trust     WARN  untrusted"));
        assert!(!human.contains('\x1b'));
        assert!(human.ends_with('\n'));
    }

    #[test]
    fn json_report_has_fixed_schema_and_order_without_ansi() {
        let report = sample_report();
        let json = render_json(&report).unwrap();
        assert!(json.ends_with('\n'));
        assert!(!json.contains('\x1b'));
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["version"], "0.9.0 (aarch64-apple-darwin)");
        assert_eq!(value["status"], "fail");
        let checks = value["checks"].as_array().unwrap();
        let ids: Vec<&str> = checks
            .iter()
            .map(|check| check["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["install", "config", "terminal", "trust"]);
        let first = &json[json.find("\"checks\": [").unwrap()..];
        let position = |needle: &str| first.find(needle).unwrap();
        assert!(position("\"id\": \"install\"") < position("\"status\": \"pass\""));
        assert!(position("\"status\": \"pass\"") < position("\"summary\":"));
        assert!(position("\"summary\":") < position("\"hint\":"));
        assert!(position("\"hint\":") < position("\"data\":"));
        assert_eq!(checks[0]["status"], "pass");
        assert_eq!(checks[1]["hint"], "fix it by `servo config`");
    }

    #[test]
    fn home_normalization_uses_longest_prefix_and_path_boundaries() {
        let homes = HomeNormalization::new(
            Some(Path::new("/Users/alice")),
            Some(Path::new("/Users/alice/.servo")),
        );
        assert_eq!(
            homes.normalize("/Users/alice/.servo/logs/servo.log"),
            "~/logs/servo.log"
        );
        assert_eq!(homes.normalize("/Users/alice/project"), "~/project");
        assert_eq!(
            homes.normalize("/Users/alice2/project"),
            "/Users/alice2/project"
        );
        assert_eq!(
            homes.normalize("/mnt/Users/alice/project"),
            "/mnt/Users/alice/project"
        );
        assert_eq!(
            homes.normalize("see `/Users/alice/.servo` and `/Users/alice/p`"),
            "see `~` and `~/p`"
        );
        let root = HomeNormalization::new(Some(Path::new("/")), None);
        assert_eq!(root.normalize("/etc/hosts"), "/etc/hosts");
    }

    #[test]
    fn bundle_is_ascii_safe_normalized_and_has_all_sections() {
        let homes = HomeNormalization::new(
            Some(Path::new("/Users/alice")),
            Some(Path::new("/Users/alice/.servo")),
        );
        let report = DoctorReport::new(
            "0.9.0 (aarch64-apple-darwin)".to_owned(),
            vec![check(
                "install",
                Status::Warn,
                "caf\u{e9} at /Users/alice/.servo/bin \x1b[31m\nline",
                Some("run `/Users/alice/.servo/bin`"),
                json!({"path": "/Users/alice/project", "nested": {"x": "caf\u{e9}"}}),
            )],
        );
        let bundle = render_bundle(&report, &homes);
        assert!(bundle.is_ascii(), "{bundle}");
        assert!(!bundle.contains('\x1b'));
        assert!(bundle.contains("schema_version: 1\n"));
        assert!(bundle.contains("version: 0.9.0 (aarch64-apple-darwin)\n"));
        assert!(bundle.contains("status: warn\n"));
        assert!(bundle.contains("[install] warn\n"));
        assert!(bundle.contains("summary: caf\\u{e9} at ~/bin"));
        assert!(bundle.contains("hint: run `~/bin`\n"));
        assert!(bundle.contains("\"path\":\"~/project\""));
        assert!(bundle.contains("\"x\":\"caf\\u{e9}\""));
        assert!(bundle.contains("data: "));
        assert!(bundle.len() <= BUNDLE_LIMIT_BYTES);
    }

    #[test]
    fn bundle_caps_output_and_marks_truncation() {
        let report = DoctorReport::new(
            "0.9.0 (x86_64-unknown-linux-gnu)".to_owned(),
            vec![CheckResult {
                id: "huge".to_owned(),
                status: Status::Pass,
                summary: "summary ".repeat(5_000),
                hint: Some("hint ".repeat(5_000)),
                data: json!({"details": ["detail ".repeat(1_000)]}),
            }],
        );
        let bundle = render_bundle(&report, &HomeNormalization::default());
        assert_eq!(bundle.len(), BUNDLE_LIMIT_BYTES);
        assert!(bundle.ends_with(BUNDLE_TRUNCATION_MARKER));
        assert!(bundle.is_ascii());
    }
}
