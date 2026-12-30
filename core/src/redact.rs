//! Configured values and credential patterns stripped from free-form content.

use opentelemetry::{KeyValue, StringValue, Value};
use servo_agent_sdk::GivenServers;
use servo_agent_sdk::protocol::connection::ServerReached;
use servo_agent_sdk::redaction::{MARKER, MIN_EXACT_LEN, PatternRedactor};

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
        values.extend(crate::env::held_key().map(str::to_owned));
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

    /// These, for text that the owner reads again: a link stays, as it does in the log.
    pub(crate) fn with_links(self) -> Self {
        Self {
            redactor: PatternRedactor::new(),
            ..self
        }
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

    /// `value` with every string in it sanitized, the names of fields included.
    pub(crate) fn sanitize_json(&self, value: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match value {
            Value::String(text) => Value::String(self.sanitize(&text)),
            Value::Array(values) => values
                .into_iter()
                .map(|value| self.sanitize_json(value))
                .collect(),
            Value::Object(fields) => fields
                .into_iter()
                .map(|(name, value)| (self.sanitize(&name), self.sanitize_json(value)))
                .collect(),
            other => other,
        }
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

/// Text a model endpoint sent in an error, made safe to show and to store: the
/// configured values and credential patterns are removed, then each link is cut to
/// its scheme and host. A path or a query can name an account or carry a signed
/// token, and the host still says where to go (ADR-0095).
pub(crate) fn endpoint_text(values: &[String], text: &str) -> String {
    let cleaned = PatternRedactor::new()
        .redact_without_notice(text, values)
        .map_or_else(|| text.to_owned(), |(redacted, _)| redacted);
    cleaned
        .split_inclusive(ends_a_link)
        .map(link_host_only)
        .collect()
}

fn ends_a_link(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '<' | '>' | '`')
}

/// `word`, a run of text up to and including the character that ends it, with a
/// link in it cut to its scheme and host.
fn link_host_only(word: &str) -> String {
    let body = word.trim_end_matches(ends_a_link);
    let lower = body.to_ascii_lowercase();
    let Some(start) = ["http://", "https://"]
        .iter()
        .filter_map(|scheme| lower.find(scheme))
        .min()
    else {
        return word.to_owned();
    };
    // Punctuation after the link belongs to the sentence. The `]` that closes a
    // redaction marker does not.
    let mut end = body.len();
    while let Some(last) = body[start..end].chars().next_back() {
        if !".,;:!?)]}'".contains(last) || body[..end].ends_with(MARKER) {
            break;
        }
        end -= last.len_utf8();
    }
    let (scheme, rest) = body[start..end].split_once("://").unwrap_or_default();
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{}{scheme}://{host}{}", &body[..start], &word[end..])
}

fn ordered(mut values: Vec<String>) -> Vec<String> {
    values.retain(|value| !value.is_empty());
    values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    values.dedup();
    values
}

/// What must not get out of the servers that clients gave a session: every header value, and
/// each variable whose name says that it is a secret.
#[must_use]
pub fn given_server_secrets(given: &GivenServers) -> Vec<String> {
    let mut secrets = Vec::new();
    for server in given.servers() {
        match server.reached {
            ServerReached::Stdio { env, .. } => {
                let env = env.into_iter();
                secrets.extend(
                    env.filter(|(name, _)| is_secret_env_name(name))
                        .map(|(_, value)| value),
                );
            }
            ServerReached::Http { headers, .. } | ServerReached::Sse { headers, .. } => {
                for value in headers.into_values() {
                    // The key alone, without a scheme such as `Bearer`.
                    let key = value.split_once(' ').map(|(_, key)| key.trim().to_owned());
                    secrets.extend(key);
                    secrets.push(value);
                }
            }
            _ => {}
        }
    }
    secrets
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
