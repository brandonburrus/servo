//! Configured values and credential patterns stripped from free-form content.

use opentelemetry::{KeyValue, StringValue, Value};

use crate::plugins::RedactionBoundary;

pub(crate) const REDACTED: &str = "[redacted]";
pub(crate) const REDACTED_URL: &str = "[redacted-url]";

/// Configured values and credential patterns stripped from free-form content.
#[derive(Clone)]
pub(crate) struct Redactions {
    values: Vec<String>,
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
            if value.len() >= 4 {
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
            values: ordered(all),
            boundary: self.boundary.clone(),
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
            boundary: None,
        }
    }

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
                let sanitized = sanitize_with(&values, original);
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
        let values = self.snapshot();
        sanitize_with(&values, input)
    }
}

fn ordered(mut values: Vec<String>) -> Vec<String> {
    values.retain(|value| !value.is_empty());
    values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    values.dedup();
    values
}

fn sanitize_with(values: &[String], input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        let rest = &input[index..];
        if let Some(end) = url_end(input, index) {
            out.push_str(REDACTED_URL);
            index = end;
            continue;
        }
        if let Some(value) = values.iter().find(|value| rest.starts_with(value.as_str())) {
            out.push_str(REDACTED);
            index += value.len();
            continue;
        }
        if let Some((token_start, token_end)) = credential_scheme_token(input, index) {
            out.push_str(&input[index..token_start]);
            out.push_str(REDACTED);
            index = token_end;
            continue;
        }
        if let Some((value_start, value_end)) = named_credential(input, index) {
            out.push_str(&input[index..value_start]);
            out.push_str(REDACTED);
            index = value_end;
            continue;
        }
        if let Some(end) = secret_token_end(input, index) {
            out.push_str(REDACTED);
            index = end;
            continue;
        }
        let ch = rest.chars().next().expect("index is a char boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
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

fn at_word_boundary(input: &str, index: usize) -> bool {
    index == 0
        || !input[..index]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn url_end(input: &str, start: usize) -> Option<usize> {
    let rest = &input[start..];
    let bytes = rest.as_bytes();
    let scheme = if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return None;
    };
    let mut end = start + scheme;
    for ch in input[end..].chars() {
        if ch.is_whitespace() || matches!(ch, ')' | ']' | '}' | '"' | '\'' | '<' | '>' | '`' | ',')
        {
            break;
        }
        end += ch.len_utf8();
    }
    Some(end)
}

fn credential_scheme_token(input: &str, start: usize) -> Option<(usize, usize)> {
    if !at_word_boundary(input, start) {
        return None;
    }
    let rest = &input[start..];
    let bytes = rest.as_bytes();
    let scheme = if bytes.len() >= 6 && bytes[..6].eq_ignore_ascii_case(b"bearer") {
        if bytes.get(6).is_some_and(u8::is_ascii_whitespace) {
            6
        } else {
            return None;
        }
    } else if bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"basic") {
        if bytes.get(5).is_some_and(u8::is_ascii_whitespace) {
            5
        } else {
            return None;
        }
    } else {
        return None;
    };
    let mut token_start = start + scheme;
    while token_start < input.len() {
        let ch = input[token_start..].chars().next()?;
        if !ch.is_whitespace() {
            break;
        }
        token_start += ch.len_utf8();
    }
    if token_start >= input.len() {
        return None;
    }
    let mut token_end = token_start;
    for ch in input[token_start..].chars() {
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ')' | ']' | '}' | '<' | '>' | '`')
        {
            break;
        }
        token_end += ch.len_utf8();
    }
    (token_end - token_start >= 6).then_some((token_start, token_end))
}

fn named_credential(input: &str, start: usize) -> Option<(usize, usize)> {
    if !at_word_boundary(input, start) {
        return None;
    }
    const NAMES: [&str; 8] = [
        "authorization",
        "access_token",
        "api_key",
        "apikey",
        "password",
        "passwd",
        "secret",
        "token",
    ];
    let rest = &input[start..];
    let lower: String = rest.chars().take(14).flat_map(char::to_lowercase).collect();
    let name = NAMES.iter().find(|name| lower.starts_with(**name))?;
    let mut value_start = start + name.len();
    if let Some(ch) = input[value_start..].chars().next()
        && matches!(ch, '"' | '\'')
    {
        value_start += ch.len_utf8();
    }
    while value_start < input.len() {
        let ch = input[value_start..].chars().next()?;
        if ch == '=' || ch == ':' {
            value_start += ch.len_utf8();
            break;
        }
        if ch.is_whitespace() {
            value_start += ch.len_utf8();
            continue;
        }
        return None;
    }
    while value_start < input.len() {
        let ch = input[value_start..].chars().next()?;
        if ch.is_whitespace() {
            value_start += ch.len_utf8();
        } else {
            break;
        }
    }
    let value_quote = match input[value_start..].chars().next() {
        Some(quote @ ('"' | '\'')) => {
            value_start += quote.len_utf8();
            Some(quote)
        }
        _ => None,
    };
    if *name == "authorization" {
        let scheme: String = input[value_start..]
            .chars()
            .take(8)
            .flat_map(char::to_lowercase)
            .collect();
        for prefix in ["bearer", "basic", "token"] {
            if scheme.starts_with(prefix) {
                let after = value_start + prefix.len();
                if input
                    .as_bytes()
                    .get(after)
                    .is_some_and(u8::is_ascii_whitespace)
                {
                    value_start = after;
                    while value_start < input.len() {
                        let ch = input[value_start..].chars().next()?;
                        if ch.is_whitespace() || matches!(ch, '"' | '\'') {
                            value_start += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                }
                break;
            }
        }
    }
    if value_start >= input.len() {
        return None;
    }
    let mut value_end = value_start;
    if let Some(quote) = value_quote {
        while value_end < input.len() {
            let ch = input[value_end..].chars().next()?;
            if ch == '\\' {
                value_end += ch.len_utf8();
                if value_end < input.len() {
                    let escaped = input[value_end..].chars().next()?;
                    value_end += escaped.len_utf8();
                }
                continue;
            }
            if ch == quote {
                break;
            }
            value_end += ch.len_utf8();
        }
    } else {
        for ch in input[value_start..].chars() {
            if ch.is_whitespace()
                || matches!(
                    ch,
                    '"' | '\'' | ',' | ')' | ']' | '}' | '<' | '>' | '`' | '&'
                )
            {
                break;
            }
            value_end += ch.len_utf8();
        }
    }
    (value_end > value_start).then_some((value_start, value_end))
}

fn secret_token_end(input: &str, start: usize) -> Option<usize> {
    if !at_word_boundary(input, start) {
        return None;
    }
    let rest = &input[start..];
    const PREFIXES: [&str; 12] = [
        "sk-",
        "rk-",
        "pk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghu_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "AKIA",
        "AIza",
    ];
    if !PREFIXES.iter().any(|prefix| rest.starts_with(prefix)) {
        return None;
    }
    let mut end = start;
    for ch in rest.chars() {
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ')' | ']' | '}' | '<' | '>' | '`')
        {
            break;
        }
        end += ch.len_utf8();
    }
    (end - start >= 8).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_reports_only_the_value_count() {
        let redactions = Redactions::from_values(vec![
            "provider-key-value".to_owned(),
            "header-secret".to_owned(),
        ]);
        let rendered = format!("{redactions:?}");
        assert!(!rendered.contains("provider-key-value"));
        assert!(!rendered.contains("header-secret"));
        assert!(rendered.contains('2'));
    }

    #[test]
    fn redacts_quoted_json_credentials() {
        let redactions = Redactions::default();
        assert_eq!(
            redactions.sanitize(r#"{"password":"strawberry-747"}"#),
            r#"{"password":"[redacted]"}"#
        );
        assert_eq!(
            redactions.sanitize(r#"{"password": "strawberry-747"}"#),
            r#"{"password": "[redacted]"}"#
        );
        assert_eq!(
            redactions.sanitize(r#"{"api_key":"abc\"def\\ghi"}"#),
            r#"{"api_key":"[redacted]"}"#
        );
        assert_eq!(
            redactions.sanitize(r#"{"secret":"abc\\"}"#),
            r#"{"secret":"[redacted]"}"#
        );
        assert_eq!(
            redactions.sanitize("'access_token': 'token-value'"),
            "'access_token': '[redacted]'"
        );
        assert_eq!(
            redactions.sanitize(r#"{"authorization":"Bearer abcdef123"}"#),
            r#"{"authorization":"Bearer [redacted]"}"#
        );
    }

    #[test]
    fn leaves_quoted_prose_and_unquoted_credentials_intact() {
        let redactions = Redactions::default();
        assert_eq!(
            redactions.sanitize(r#""password" is a field name"#),
            r#""password" is a field name"#
        );
        assert_eq!(
            redactions.sanitize("the token in prose"),
            "the token in prose"
        );
        assert_eq!(
            redactions.sanitize("password=abc123"),
            "password=[redacted]"
        );
    }
}
