//! Configured values and credential patterns stripped from free-form content.

use opentelemetry::{KeyValue, StringValue, Value};

pub(crate) const REDACTED: &str = "[redacted]";
pub(crate) const REDACTED_URL: &str = "[redacted-url]";

/// Configured values and credential patterns stripped from free-form content.
#[derive(Debug)]
pub(crate) struct Redactions {
    values: Vec<String>,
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
        Self::from_values(all)
    }

    pub(crate) fn from_values(mut values: Vec<String>) -> Self {
        values.retain(|value| !value.is_empty());
        values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        Self { values }
    }

    pub(crate) fn filter_attrs(&self, attrs: Vec<KeyValue>) -> Vec<KeyValue> {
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
                let sanitized = self.sanitize(original);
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
            if let Some(value) = self
                .values
                .iter()
                .find(|value| rest.starts_with(value.as_str()))
            {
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
        if ch.is_whitespace() || matches!(ch, '"' | '\'') {
            value_start += ch.len_utf8();
        } else {
            break;
        }
    }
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
