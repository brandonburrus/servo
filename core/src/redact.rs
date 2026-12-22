//! Configured values and credential patterns stripped from free-form content.

use opentelemetry::{KeyValue, StringValue, Value};
use servo_agent_sdk::redaction::{MIN_EXACT_LEN, PatternRedactor};

use crate::plugins::RedactionBoundary;

/// Configured values and credential patterns stripped from free-form content.
#[derive(Clone)]
pub(crate) struct Redactions {
    values: Vec<String>,
    redactor: PatternRedactor,
    /// A live boundary so keys resolved after the log or telemetry handle was
    /// built are redacted too, without reading any store up front.
    boundary: Option<RedactionBoundary>,
}

impl std::fmt::Debug for Redactions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redactions")
            .field("values", &format_args!("<{} redacted>", self.values.len()))
            .field("boundary", &self.boundary.is_some())
            .finish()
    }
}

impl Default for Redactions {
    fn default() -> Self {
        Self::new(std::iter::empty::<&str>())
    }
}

impl Redactions {
    pub(crate) fn new<I, S>(values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut values: Vec<String> = values
            .into_iter()
            .map(|value| value.as_ref().to_owned())
            .collect();
        for (name, value) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if !(is_secret_env_name(&name) || is_endpoint_env_name(&name)) {
                continue;
            }
            let value = value.to_string_lossy();
            if value.chars().count() >= MIN_EXACT_LEN {
                values.push(value.into_owned());
            }
        }
        Self::from_values(values)
    }

    pub(crate) fn with_values<I, S>(&self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut all = self.values.clone();
        all.extend(values.into_iter().map(|value| value.as_ref().to_owned()));
        Self {
            boundary: self.boundary.clone(),
            ..Self::from_values(all)
        }
    }

    pub(crate) fn with_boundary(self, boundary: &RedactionBoundary) -> Self {
        Self {
            boundary: Some(boundary.clone()),
            ..self
        }
    }

    pub(crate) fn from_values(values: Vec<String>) -> Self {
        Self {
            values: ordered(values),
            redactor: PatternRedactor::with_redacted_urls(),
            boundary: None,
        }
    }

    /// The values to strip now: the ones handed in, and any the live boundary
    /// has learned since.
    fn snapshot(&self) -> Vec<String> {
        let Some(boundary) = &self.boundary else {
            return self.values.clone();
        };
        let mut values = self.values.clone();
        values.extend(boundary.known_values());
        ordered(values)
    }

    pub(crate) fn filter_attrs(&self, attrs: Vec<KeyValue>) -> Vec<KeyValue> {
        let values = self.snapshot();
        attrs
            .into_iter()
            .map(|mut attr| {
                if !attr.key.as_str().starts_with("servo.content.") {
                    return attr;
                }
                if !matches!(attr.value, Value::String(_)) {
                    return attr;
                }
                let Value::String(value) = std::mem::replace(&mut attr.value, Value::Bool(false))
                else {
                    return attr;
                };
                let original = value.as_str();
                let sanitized = self.sanitize_with(&values, original);
                attr.value = if sanitized == original {
                    Value::String(value)
                } else {
                    Value::String(StringValue::from(sanitized))
                };
                attr
            })
            .collect()
    }

    pub(crate) fn sanitize(&self, input: &str) -> String {
        self.sanitize_with(&self.snapshot(), input)
    }

    fn sanitize_with(&self, values: &[String], input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        self.redactor
            .redact_without_notice(input, values)
            .map_or_else(|| input.to_owned(), |(redacted, _)| redacted)
    }
}

fn ordered(mut values: Vec<String>) -> Vec<String> {
    values.retain(|value| !value.is_empty());
    values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    values.dedup();
    values
}

fn is_secret_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "API_KEY",
        "PRIVATE_KEY",
        "ACCESS_KEY",
        "AUTH_TOKEN",
        "AUTHORIZATION",
        "AUTH_SOCK",
        "COOKIE",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
        || upper.ends_with("_KEY")
        || upper == "KEY"
        || upper.ends_with("_PAT")
}

fn is_endpoint_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("ENDPOINT") || upper.ends_with("_URL") || upper.ends_with("_BASE_URL")
}

#[cfg(test)]
mod tests;
