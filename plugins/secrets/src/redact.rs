//! Pattern and exact-value redaction.
//!
//! Detection is best-effort: common token formats, authorization headers,
//! named credentials, URL userinfo, PEM private keys, and the exact values the
//! keychain holds (longer than a minimum length). It cannot catch encoded or
//! transformed copies of a secret, and it never reports the matched value, its
//! prefix, or the surrounding line.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use regex::Regex;
use servo_agent_sdk::{
    ContentPart, Hook, HookEvent, HookOutcome, HookPoint, Message, Redaction, Redactor, Result,
    SecretStore, SessionCtx, StreamRedaction,
};

use crate::store::KeychainStore;

/// The fixed placeholder every match is replaced with.
pub(crate) const MARKER: &str = "[redacted]";

/// Stored values shorter than this many characters are not matched exactly, so
/// ordinary short words are not mangled.
pub(crate) const MIN_EXACT_LEN: usize = 8;

fn strip_matching_quotes(text: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    text
}

fn is_complete_placeholder(text: &str) -> bool {
    strip_matching_quotes(text) == MARKER
}

fn is_credential_like_token(token: &str) -> bool {
    if token.len() < 8 {
        return false;
    }
    let has_digit = token.bytes().any(|b| b.is_ascii_digit());
    let has_symbol = token
        .bytes()
        .any(|b| matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-'));
    let has_upper = token.bytes().any(|b| b.is_ascii_uppercase());
    let has_lower = token.bytes().any(|b| b.is_ascii_lowercase());
    has_digit || has_symbol || (has_upper && has_lower)
}

fn is_identifier_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn looks_like_property_access(value: &str) -> bool {
    value.len() < 40 && value.contains('.') && value.split('.').all(is_identifier_segment)
}

fn is_named_credential_value(value: &str) -> bool {
    if value.is_empty() || !value.bytes().any(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    if value.starts_with('=') {
        return false;
    }
    let contains_marker = value.contains(MARKER);
    let allowed_punctuation = b"._~+/=-";
    if value.bytes().any(|b| {
        !(b.is_ascii_alphanumeric()
            || allowed_punctuation.contains(&b)
            || (contains_marker && matches!(b, b'[' | b']')))
    }) {
        return false;
    }
    if value.starts_with('/') || value.starts_with('~') || value.starts_with('.') {
        return false;
    }
    if looks_like_property_access(value) {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true"
            | "false"
            | "null"
            | "none"
            | "nil"
            | "undefined"
            | "string"
            | "number"
            | "boolean"
            | "object"
            | "array"
            | "unknown"
            | "any"
            | "void"
            | "default"
            | "this"
            | "self"
    ) {
        return false;
    }
    if value.bytes().all(|b| b.is_ascii_alphabetic()) {
        let has_upper = value.bytes().any(|b| b.is_ascii_uppercase());
        let has_lower = value.bytes().any(|b| b.is_ascii_lowercase());
        if value.len() < MIN_EXACT_LEN || (has_upper && has_lower) {
            return false;
        }
    } else if !contains_marker
        && value.contains('_')
        && !value.bytes().any(|b| b.is_ascii_digit())
        && !value
            .bytes()
            .any(|b| matches!(b, b'.' | b'~' | b'+' | b'/' | b'=' | b'-'))
    {
        // Identifier-like values such as `request_token` without digits or other
        // punctuation read as code, not credential literals.
        return false;
    }
    true
}

struct Rule {
    regex: Regex,
    /// The capture group holding the secret span; the whole match when absent.
    group: Option<usize>,
    /// Optional validator for the captured span to reject prose or code.
    accept: Option<fn(&str) -> bool>,
}

impl Rule {
    fn new(pattern: &str, group: Option<usize>) -> Self {
        Self {
            regex: Regex::new(pattern).expect("redaction pattern is valid"),
            group,
            accept: None,
        }
    }

    fn with_accept(pattern: &str, group: Option<usize>, accept: fn(&str) -> bool) -> Self {
        Self {
            regex: Regex::new(pattern).expect("redaction pattern is valid"),
            group,
            accept: Some(accept),
        }
    }

    fn matches(&self, text: &str, ranges: &mut Vec<(usize, usize)>) {
        self.collect(text, ranges, false);
    }

    /// The full span of every accepted match, including the context before a
    /// captured value, so a stream boundary never splits a match or strips the
    /// context redaction needs.
    fn spans(&self, text: &str, spans: &mut Vec<(usize, usize)>) {
        self.collect(text, spans, true);
    }

    fn collect(&self, text: &str, ranges: &mut Vec<(usize, usize)>, whole: bool) {
        for captures in self.regex.captures_iter(text) {
            let Some(complete) = captures.get(0) else {
                continue;
            };
            let matched = match self.group {
                Some(group) => captures.get(group),
                None => Some(complete),
            };
            let Some(matched) = matched else { continue };
            let matched_text = matched.as_str();
            if is_complete_placeholder(matched_text) {
                continue;
            }
            if let Some(accept) = self.accept
                && !accept(matched_text)
            {
                continue;
            }
            if matched.start() < matched.end() {
                let range = if whole {
                    (complete.start(), complete.end())
                } else {
                    (matched.start(), matched.end())
                };
                ranges.push(range);
            }
        }
    }
}

fn is_quoted_named_credential_value(value: &str) -> bool {
    is_named_credential_value(strip_matching_quotes(value))
}

const NAMED_CREDENTIAL: &str = r#"["']?\b(?:[A-Za-z0-9]+[_-])*(?:api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|client[_-]?secret|secret[_-]?access[_-]?key|secret[_-]?key|access[_-]?key|token|secret|password|passwd)\b["']?"#;

fn compiled_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let named = NAMED_CREDENTIAL;
        vec![
            // PEM private-key blocks, including a truncated block that never ends.
            Rule::new(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
                None,
            ),
            // Common provider and platform token prefixes.
            Rule::new(r"\b(?:sk|rk|pk)-[A-Za-z0-9_-]{16,}\b", None),
            Rule::new(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b", None),
            Rule::new(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b", None),
            Rule::new(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b", None),
            Rule::new(r"\bAKIA[0-9A-Z]{16}\b", None),
            Rule::new(r"\bAIza[0-9A-Za-z_-]{30,}\b", None),
            Rule::new(r"\bglpat-[A-Za-z0-9_-]{16,}\b", None),
            Rule::new(r"\bnpm_[A-Za-z0-9]{20,}\b", None),
            Rule::new(r"\bpypi-[A-Za-z0-9_-]{20,}\b", None),
            Rule::new(r"\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}\b", None),
            // Authorization headers and bare bearer/basic tokens.
            Rule::new(
                r#"(?i)\bauthorization["']?\s*[:=]\s*["']?(?:bearer|basic)\s+([A-Za-z0-9._~+/=-]{8,})"#,
                Some(1),
            ),
            Rule::with_accept(
                r"(?i)\b(?:bearer|basic)\s+([A-Za-z0-9._~+/=-]{8,})",
                Some(1),
                is_credential_like_token,
            ),
            // Named credentials in text, env-style assignments, JSON, and query strings.
            Rule::with_accept(
                &format!(r#"(?i){named}\s*[:=]\s*("[^"]+"|'[^']+')"#),
                Some(1),
                is_quoted_named_credential_value,
            ),
            Rule::with_accept(
                &format!(r#"(?i){named}\s*=\s*([^\s"'&;,}}]+)"#),
                Some(1),
                is_named_credential_value,
            ),
            Rule::with_accept(
                &format!(r#"(?i){named}\s*:\s*([^\s"'&;,}}]+)"#),
                Some(1),
                is_named_credential_value,
            ),
            // URL userinfo (`scheme://user:password@host`).
            Rule::new(r"(?i)\b[a-z][a-z0-9+.-]*://([^/\s@]+)@", Some(1)),
        ]
    })
}

/// The redaction engine.
pub(crate) struct PatternRedactor {
    rules: &'static [Rule],
}

impl Default for PatternRedactor {
    fn default() -> Self {
        Self::new()
    }
}

impl PatternRedactor {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            rules: compiled_rules(),
        }
    }

    fn exact_values<'a>(&self, known: &'a [String]) -> Vec<&'a str> {
        let mut exact: Vec<&str> = known
            .iter()
            .filter(|value| {
                value.chars().count() >= MIN_EXACT_LEN
                    && value.as_str() != MARKER
                    && !value.is_empty()
            })
            .map(String::as_str)
            .collect();
        exact.sort_by_key(|value| std::cmp::Reverse(value.len()));
        exact
    }

    fn ranges(&self, text: &str, known: &[String]) -> Vec<(usize, usize)> {
        let mut ranges = Vec::new();
        for rule in self.rules {
            rule.matches(text, &mut ranges);
        }
        for value in self.exact_values(known) {
            for (start, _) in text.match_indices(value) {
                ranges.push((start, start + value.len()));
            }
        }
        ranges.sort_unstable();
        ranges
    }

    fn spans(&self, text: &str, known: &[String]) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        for rule in self.rules {
            rule.spans(text, &mut spans);
        }
        for value in self.exact_values(known) {
            for (start, _) in text.match_indices(value) {
                spans.push((start, start + value.len()));
            }
        }
        spans.sort_unstable();
        spans
    }

    fn redact_without_notice(&self, text: &str, known: &[String]) -> Option<(String, usize)> {
        let ranges = self.ranges(text, known);
        if ranges.is_empty() {
            return None;
        }

        let mut output = String::with_capacity(text.len() + 32);
        let mut cursor = 0;
        let mut count = 0;
        for (start, end) in ranges {
            if start < cursor {
                cursor = cursor.max(end);
                continue;
            }
            output.push_str(&text[cursor..start]);
            output.push_str(MARKER);
            cursor = end;
            count += 1;
        }
        output.push_str(&text[cursor..]);
        Some((output, count))
    }

    /// The longest prefix of `text` that can be emitted while the rest may
    /// still change a match.
    fn stream_cut(&self, text: &str, known: &[String]) -> usize {
        let mut cut = incomplete_token_start(text);
        if let Some(start) = unresolved_context_start(text) {
            cut = cut.min(start);
        }
        if let Some(start) = partial_known_start(text, known) {
            cut = cut.min(start);
        }
        if let Some(start) = partial_pem_start(text) {
            cut = cut.min(start);
        }
        if let Some(start) = unclosed_credential_quote_start(text) {
            cut = cut.min(start);
        }
        if let Some(start) = unclosed_url_userinfo_start(text) {
            cut = cut.min(start);
        }
        let spans = self.spans(text, known);
        loop {
            let next = spans
                .iter()
                .filter(|&&(start, end)| start < cut && cut < end)
                .map(|&(start, _)| start)
                .min();
            match next {
                Some(start) if start < cut => cut = start,
                _ => break,
            }
        }
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        cut
    }

    fn redact_tool_call_arguments(&self, arguments_raw: &str, known: &[String]) -> Option<String> {
        if serde_json::from_str::<serde_json::Value>(arguments_raw).is_ok() {
            return self.redact_json_string_values(arguments_raw, known);
        }
        self.redact_without_notice(arguments_raw, known)
            .map(|(text, _)| text)
    }

    /// Replaces credential text inside JSON string values without reformatting
    /// the document, reordering keys, or touching object keys.
    fn redact_json_string_values(&self, raw: &str, known: &[String]) -> Option<String> {
        let bytes = raw.as_bytes();
        let mut output = String::with_capacity(raw.len());
        let mut changed = false;
        let mut cursor = 0;
        while cursor < bytes.len() {
            if bytes[cursor] != b'"' {
                let next = raw[cursor..].find('"').map_or(bytes.len(), |n| cursor + n);
                output.push_str(&raw[cursor..next]);
                cursor = next;
                continue;
            }
            let start = cursor;
            cursor += 1;
            let mut escaped = false;
            let mut end = None;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b'\\' if !escaped => escaped = true,
                    b'"' if !escaped => {
                        end = Some(cursor);
                        cursor += 1;
                        break;
                    }
                    _ => escaped = false,
                }
                cursor += 1;
            }
            let Some(end) = end else {
                output.push_str(&raw[start..]);
                break;
            };
            let token = &raw[start..=end];
            let is_key = raw[end + 1..].trim_start().starts_with(':');
            if is_key {
                output.push_str(token);
                continue;
            }
            let Ok(decoded) = serde_json::from_str::<String>(token) else {
                output.push_str(token);
                continue;
            };
            let Some((redacted, _)) = self.redact_without_notice(&decoded, known) else {
                output.push_str(token);
                continue;
            };
            match serde_json::to_string(&redacted) {
                Ok(encoded) => {
                    output.push_str(&encoded);
                    changed = true;
                }
                Err(_) => output.push_str(token),
            }
        }
        changed.then_some(output)
    }
}

impl Redactor for PatternRedactor {
    fn id(&self) -> &'static str {
        "patterns"
    }

    fn redact(&self, text: &str, known: &[String]) -> Redaction {
        let Some((mut output, count)) = self.redact_without_notice(text, known) else {
            return Redaction::unchanged(text);
        };
        output.push_str(&format!("\n[redacted {count} secret(s)]"));
        Redaction {
            text: output,
            count,
        }
    }

    fn redact_stream(&self, text: &str, known: &[String]) -> StreamRedaction {
        let cut = self.stream_cut(text, known);
        if cut == 0 {
            return StreamRedaction::default();
        }
        let prefix = &text[..cut];
        let text = self
            .redact_without_notice(prefix, known)
            .map_or_else(|| prefix.to_owned(), |(redacted, _)| redacted);
        StreamRedaction {
            text,
            consumed: cut,
        }
    }
}

/// Where the trailing token still being written starts, if more bytes could
/// turn part of it into a credential token.
///
/// Ordinary prose is emitted at once rather than held back just for being the
/// last word of a chunk: only token prefixes and partial URL userinfo can still
/// grow into a match.
fn incomplete_token_start(text: &str) -> usize {
    if text.is_empty() || text.chars().last().is_some_and(char::is_whitespace) {
        return text.len();
    }
    let token_start = text
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let token = &text[token_start..];
    for (offset, ch) in token.char_indices() {
        if !ch.is_ascii_alphabetic() {
            continue;
        }
        if offset > 0 {
            let previous = token[..offset].chars().next_back();
            if previous.is_some_and(|ch| ch.is_alphanumeric() || ch == '_') {
                continue;
            }
        }
        if could_be_secret_token(&token[offset..]) {
            return token_start + offset;
        }
    }
    text.len()
}

fn could_be_secret_token(suffix: &str) -> bool {
    type AllowedChar = fn(char) -> bool;
    const TOKEN_PATTERNS: &[(&str, AllowedChar)] = &[
        ("sk-", is_auth_token_char),
        ("rk-", is_auth_token_char),
        ("pk-", is_auth_token_char),
        ("ghp_", |ch| ch.is_ascii_alphanumeric()),
        ("gho_", |ch| ch.is_ascii_alphanumeric()),
        ("ghu_", |ch| ch.is_ascii_alphanumeric()),
        ("ghs_", |ch| ch.is_ascii_alphanumeric()),
        ("ghr_", |ch| ch.is_ascii_alphanumeric()),
        ("github_pat_", |ch| ch.is_ascii_alphanumeric() || ch == '_'),
        ("xoxb-", |ch| ch.is_ascii_alphanumeric() || ch == '-'),
        ("xoxa-", |ch| ch.is_ascii_alphanumeric() || ch == '-'),
        ("xoxp-", |ch| ch.is_ascii_alphanumeric() || ch == '-'),
        ("xoxr-", |ch| ch.is_ascii_alphanumeric() || ch == '-'),
        ("xoxs-", |ch| ch.is_ascii_alphanumeric() || ch == '-'),
        ("AKIA", |ch| ch.is_ascii_uppercase() || ch.is_ascii_digit()),
        ("AIza", |ch| {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
        }),
        ("glpat-", |ch| {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
        }),
        ("npm_", |ch| ch.is_ascii_alphanumeric()),
        ("pypi-", is_auth_token_char),
        ("SG.", |ch| {
            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
        }),
    ];
    for (literal, allowed) in TOKEN_PATTERNS {
        if literal.starts_with(suffix) {
            return true;
        }
        if let Some(rest) = suffix.strip_prefix(literal)
            && rest.chars().all(allowed)
        {
            return true;
        }
    }
    false
}

/// Where a URL that has not yet terminated its userinfo starts.
fn unclosed_url_userinfo_start(text: &str) -> Option<usize> {
    static SCHEME: OnceLock<Regex> = OnceLock::new();
    let scheme = SCHEME.get_or_init(|| {
        Regex::new(r"(?i)\b[a-z][a-z0-9+.-]*://").expect("URL scheme pattern is valid")
    });
    for found in scheme.find_iter(text) {
        let rest = &text[found.end()..];
        if rest.is_empty() {
            return Some(found.start());
        }
        if let Some(end) = rest.find(|ch: char| ch == '@' || ch == '/' || ch.is_whitespace()) {
            if rest[end..].starts_with('@') {
                continue;
            }
            continue;
        }
        return Some(found.start());
    }
    None
}

fn is_named_value_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '&' | ';' | ',' | '}')
}

fn is_auth_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

/// Where a credential context that still needs its value starts in the tail.
///
/// A named credential can be split between its keyword, separator, and value,
/// and an authorization header between its scheme and token. Emitting any part
/// of that context before the value ends would drop the context the later
/// redaction needs to recognize the value.
fn unresolved_context_start(text: &str) -> Option<usize> {
    let mut start: Option<usize> = None;
    let mut hold = |at: usize| {
        start = Some(start.map_or(at, |held: usize| held.min(at)));
    };

    static NAMED_OPEN: OnceLock<Regex> = OnceLock::new();
    let named_open = NAMED_OPEN.get_or_init(|| {
        Regex::new(&format!(r#"(?i)({NAMED_CREDENTIAL})\s*([:=])\s*(["']?)"#))
            .expect("named credential opener pattern is valid")
    });
    for captures in named_open.captures_iter(text) {
        let Some(full) = captures.get(0) else {
            continue;
        };
        let quote = captures.get(3).map_or("", |matched| matched.as_str());
        if !quote.is_empty() {
            continue;
        }
        let rest = &text[full.end()..];
        if rest.is_empty() || !rest.chars().any(is_named_value_delimiter) {
            hold(full.start());
        }
    }

    static NAMED_TRAILING: OnceLock<Regex> = OnceLock::new();
    let named_trailing = NAMED_TRAILING.get_or_init(|| {
        Regex::new(&format!(r#"(?i){NAMED_CREDENTIAL}\s*$"#))
            .expect("named credential trailing pattern is valid")
    });
    if let Some(found) = named_trailing.find(text) {
        hold(found.start());
    }

    static AUTH_OPEN: OnceLock<Regex> = OnceLock::new();
    let auth_open = AUTH_OPEN.get_or_init(|| {
        Regex::new(r#"(?i)\bauthorization\b["']?\s*[:=]\s*["']?"#)
            .expect("authorization opener pattern is valid")
    });
    for found in auth_open.find_iter(text) {
        let rest = &text[found.end()..];
        let scheme_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let scheme = rest[..scheme_end].to_ascii_lowercase();
        if !("bearer".starts_with(&scheme) || "basic".starts_with(&scheme)) {
            continue;
        }
        if scheme_end == rest.len() {
            hold(found.start());
            continue;
        }
        let after = rest[scheme_end..].trim_start_matches(char::is_whitespace);
        if after.is_empty() {
            hold(found.start());
            continue;
        }
        let mut chars = after.chars();
        if chars.next().is_some_and(is_auth_token_char) && chars.all(is_auth_token_char) {
            hold(found.start());
        }
    }

    static BEARER_WORD: OnceLock<Regex> = OnceLock::new();
    let bearer_word = BEARER_WORD
        .get_or_init(|| Regex::new(r"(?i)\b(?:bearer|basic)\b").expect("bearer pattern is valid"));
    for found in bearer_word.find_iter(text) {
        let rest = &text[found.end()..];
        match rest.chars().next() {
            None => hold(found.start()),
            Some(ch) if !ch.is_whitespace() => {}
            Some(_) => {
                let after = rest.trim_start_matches(char::is_whitespace);
                if after.is_empty() {
                    hold(found.start());
                } else {
                    let mut chars = after.chars();
                    if chars.next().is_some_and(is_auth_token_char) && chars.all(is_auth_token_char)
                    {
                        hold(found.start());
                    }
                }
            }
        }
    }

    static AUTH_TRAILING: OnceLock<Regex> = OnceLock::new();
    let auth_trailing = AUTH_TRAILING.get_or_init(|| {
        Regex::new(r#"(?i)\bauthorization\b["']?\s*$"#)
            .expect("authorization trailing pattern is valid")
    });
    if let Some(found) = auth_trailing.find(text) {
        hold(found.start());
    }

    start
}

/// Where a stored value that is still arriving starts in the tail of `text`.
fn partial_known_start(text: &str, known: &[String]) -> Option<usize> {
    let mut best = None;
    for value in known {
        if value.is_empty() || value.chars().count() < MIN_EXACT_LEN || value.as_str() == MARKER {
            continue;
        }
        let max = value.len().min(text.len());
        for k in (1..=max).rev() {
            if !value.is_char_boundary(k) || !text.is_char_boundary(text.len() - k) {
                continue;
            }
            if text.ends_with(&value[..k]) {
                let start = text.len() - k;
                best = Some(best.map_or(start, |best: usize| best.min(start)));
                break;
            }
        }
    }
    best
}

/// Where a PEM header that has not finished arriving starts, when everything
/// after it could still belong to a private-key block.
fn partial_pem_start(text: &str) -> Option<usize> {
    static PEM_END: OnceLock<Regex> = OnceLock::new();
    let pem_end = PEM_END.get_or_init(|| {
        Regex::new(r"-----END [A-Z0-9 ]*PRIVATE KEY-----").expect("PEM end pattern is valid")
    });
    let idx = text.rfind("-----BEGIN")?;
    let rest = &text[idx + "-----BEGIN".len()..];
    if let Some(marker) = rest.find("PRIVATE KEY-----") {
        let after = &rest[marker + "PRIVATE KEY-----".len()..];
        return (!pem_end.is_match(after)).then_some(idx);
    }
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    if rest
        .chars()
        .any(|ch| ch != '-' && ch != ' ' && !ch.is_ascii_uppercase() && !ch.is_ascii_digit())
    {
        return None;
    }
    Some(idx)
}

/// Where a quoted credential value that has not closed yet starts, including
/// the name and separator before it.
fn unclosed_credential_quote_start(text: &str) -> Option<usize> {
    static OPENER: OnceLock<Regex> = OnceLock::new();
    let opener = OPENER.get_or_init(|| {
        Regex::new(&format!(r#"(?i){NAMED_CREDENTIAL}\s*[:=]\s*(["'])"#))
            .expect("quoted credential opener pattern is valid")
    });
    for captures in opener.captures_iter(text) {
        let Some(open) = captures.get(1) else {
            continue;
        };
        let Some(full) = captures.get(0) else {
            continue;
        };
        let quote = open.as_str().chars().next()?;
        let mut escaped = false;
        let mut closed = false;
        for ch in text[open.end()..].chars() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                closed = true;
                break;
            }
        }
        if !closed {
            return Some(full.start());
        }
    }
    None
}

/// One hook point that scrubs secrets from what the model is about to see.
pub(crate) struct RedactionHook {
    store: Arc<KeychainStore>,
    point: HookPoint,
    redactor: PatternRedactor,
}

impl RedactionHook {
    pub(crate) fn new(store: Arc<KeychainStore>, point: HookPoint) -> Self {
        Self {
            store,
            point,
            redactor: PatternRedactor::new(),
        }
    }
}

#[async_trait]
impl Hook for RedactionHook {
    fn point(&self) -> HookPoint {
        self.point
    }

    fn priority(&self) -> i32 {
        100
    }

    async fn call(&self, event: &mut HookEvent<'_>, _ctx: &SessionCtx) -> Result<HookOutcome> {
        if matches!(event, HookEvent::SessionStart { .. }) {
            return Ok(HookOutcome::Continue);
        }
        let redactor = &self.redactor;
        let known = self.store.known_values();
        match event {
            HookEvent::ToolAfter { output } => {
                let redaction = redactor.redact(&output.text, &known);
                if redaction.count > 0 {
                    output.set_text(redaction.text);
                }
            }
            HookEvent::UserMessage { input } => {
                let redaction = redactor.redact(input, &known);
                if redaction.count > 0 {
                    **input = redaction.text;
                }
            }
            HookEvent::ModelRequest { request } => {
                for message in &mut request.messages {
                    match message {
                        Message::User { content, name } => {
                            if let Some(name) = name {
                                let redaction = redactor.redact(name, &known);
                                if redaction.count > 0 {
                                    *name = redaction.text;
                                }
                            }
                            for part in content {
                                if let ContentPart::Text { text } = part {
                                    let redaction = redactor.redact(text, &known);
                                    if redaction.count > 0 {
                                        *text = redaction.text;
                                    }
                                }
                            }
                        }
                        Message::Developer { content } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
                            }
                        }
                        Message::Assistant {
                            content,
                            reasoning,
                            tool_calls,
                            name,
                            ..
                        } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
                            }
                            if let Some(name) = name {
                                let redaction = redactor.redact(name, &known);
                                if redaction.count > 0 {
                                    *name = redaction.text;
                                }
                            }
                            if let Some(reasoning) = reasoning {
                                let redaction = redactor.redact(reasoning, &known);
                                if redaction.count > 0 {
                                    *reasoning = redaction.text;
                                }
                            }
                            for call in tool_calls {
                                if let Some(redacted) =
                                    redactor.redact_tool_call_arguments(&call.arguments_raw, &known)
                                {
                                    call.arguments_raw = redacted;
                                }
                            }
                        }
                        Message::Tool { content, .. } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
                            }
                        }
                    }
                }
                let redaction = redactor.redact(&request.system_prompt, &known);
                if redaction.count > 0 {
                    request.system_prompt = redaction.text;
                }
            }
            _ => {}
        }
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::{
        BashOutput, CallId, ContentPart, Message, ModelRequest, SecretStore, SessionId,
        SessionState, Sha256Hex, ToolCall,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::tempdir;

    use crate::backend::{DeniedBackend, MemoryBackend, SecretBackend};
    use crate::store::account_for;

    fn test_store() -> (tempfile::TempDir, Arc<KeychainStore>) {
        let dir = tempdir().expect("tempdir");
        let store = Arc::new(KeychainStore::new(
            Arc::new(MemoryBackend::new()),
            dir.path().join("secrets-index.json"),
        ));
        (dir, store)
    }

    #[derive(Debug)]
    struct CountingBackend {
        inner: MemoryBackend,
        gets: Arc<AtomicUsize>,
    }

    impl SecretBackend for CountingBackend {
        fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            self.inner.get(account)
        }

        fn set(&self, account: &str, value: &str) -> keyring_core::Result<()> {
            self.inner.set(account, value)
        }

        fn remove(&self, account: &str) -> keyring_core::Result<bool> {
            self.inner.remove(account)
        }
    }

    fn indexed_store(
        entries: &[(&str, &str)],
    ) -> (tempfile::TempDir, Arc<KeychainStore>, Arc<AtomicUsize>) {
        let dir = tempdir().expect("tempdir");
        let gets = Arc::new(AtomicUsize::new(0));
        let backend = Arc::new(CountingBackend {
            inner: MemoryBackend::new(),
            gets: Arc::clone(&gets),
        });
        for (name, value) in entries {
            backend.inner.set(&account_for(name), value).unwrap();
        }
        let index = format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(name, _)| format!(r#""{name}":null"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        let index_path = dir.path().join("secrets-index.json");
        std::fs::write(&index_path, index).unwrap();
        let store = Arc::new(KeychainStore::new(backend, index_path));
        (dir, store, gets)
    }

    fn context() -> (SessionState, servo_agent_sdk::SessionCtx) {
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_redact"), "/work".as_ref(), "secrets");
        (state, ctx)
    }

    fn redact(text: &str) -> Redaction {
        PatternRedactor::new().redact(text, &[])
    }

    #[test]
    fn common_token_prefixes_are_redacted() {
        for text in [
            "key sk-abcdefghijklmnopqrstuvwxyz",
            "ghp_abcdefghijklmnopqrstuvwxyz012345",
            "github_pat_abcdefghijklmnopqrstuvwxyz_0123",
            "xoxb-1234567890-abcdefghij",
            "AKIAIOSFODNN7EXAMPLE",
            "AIzaSyA1234567890abcdefghijklmnopqrs",
        ] {
            let result = redact(text);
            assert!(result.count >= 1, "{text}");
            assert!(result.text.contains(MARKER), "{text}");
            assert!(result.text.contains("[redacted 1 secret(s)]"), "{text}");
            assert!(!result.text.contains("ghp_"), "{text}");
            assert!(!result.text.contains("sk-abc"), "{text}");
        }
    }

    #[test]
    fn authorization_named_url_and_pem_credentials_are_redacted() {
        let cases = [
            "Authorization: Bearer 1234567890abcdef",
            "Authorization: Bearer supersecrettoken",
            "Basic dXNlcjpwYXNzd29yZA==",
            "API_KEY=supersecretvalue",
            r#"token = "supersecretvalue""#,
            r#"{"password": "hunterhunter2"}"#,
            "https://user:pass@example.com/path",
            "-----BEGIN PRIVATE KEY-----\nMIIEow==\n-----END PRIVATE KEY-----",
            "-----BEGIN RSA PRIVATE KEY-----\ntruncated",
        ];
        for text in cases {
            let result = redact(text);
            assert!(result.count >= 1, "{text}");
            assert!(!result.text.contains("supersecretvalue"), "{}", result.text);
            assert!(!result.text.contains("supersecrettoken"), "{}", result.text);
            assert!(!result.text.contains("hunterhunter2"), "{}", result.text);
            assert!(!result.text.contains("user:pass"), "{}", result.text);
            assert!(!result.text.contains("MIIEow"), "{}", result.text);
            assert!(!result.text.contains("truncated"), "{}", result.text);
        }
    }

    #[test]
    fn exact_stored_values_are_redacted_but_short_values_are_not() {
        let redactor = PatternRedactor::new();
        let known = vec!["ordinary-word-value".to_owned(), "short".to_owned()];
        let result = redactor.redact("here is ordinary-word-value and short", &known);
        assert_eq!(result.count, 1);
        assert!(result.text.contains(MARKER), "{}", result.text);
        assert!(result.text.contains("short"), "{}", result.text);
        assert!(
            !result.text.contains("ordinary-word-value"),
            "{}",
            result.text
        );
    }

    #[test]
    fn already_redacted_text_is_left_alone() {
        let result = redact("api_key=[redacted]");
        assert_eq!(result, Redaction::unchanged("api_key=[redacted]"));
        let result = redact(r#"password="[redacted]""#);
        assert_eq!(result, Redaction::unchanged(r#"password="[redacted]""#));
    }

    #[test]
    fn applying_the_redactor_twice_is_idempotent() {
        let redactor = PatternRedactor::new();
        let known = vec!["exact-secret-value".to_owned()];
        let once = redactor.redact(
            "token=abc123 and exact-secret-value\n{\"key\":\"exact-secret-value\"}",
            &known,
        );
        assert_eq!(once.count, 3);
        assert_eq!(
            once.text,
            "token=[redacted] and [redacted]\n{\"key\":\"[redacted]\"}\n[redacted 3 secret(s)]"
        );
        let twice = redactor.redact(&once.text, &known);
        assert_eq!(twice, Redaction::unchanged(&once.text));

        let json = "{\"key\":\"exact-secret-value\"}";
        let once_json = redactor
            .redact_tool_call_arguments(json, &known)
            .expect("redacted");
        assert_eq!(once_json, r#"{"key":"[redacted]"}"#);
        assert_eq!(
            redactor.redact_tool_call_arguments(&once_json, &known),
            None
        );
    }

    #[test]
    fn only_a_complete_placeholder_is_skipped() {
        for text in [
            r#"password="prefix[redacted]suffix""#,
            "password=prefix[redacted]suffix",
        ] {
            let result = redact(text);
            assert_eq!(result.count, 1, "{text}: {}", result.text);
            assert!(result.text.contains(MARKER), "{text}: {}", result.text);
            assert!(!result.text.contains("prefix"), "{text}: {}", result.text);
            assert!(!result.text.contains("suffix"), "{text}: {}", result.text);
        }

        let known = vec!["prefix[redacted]suffix".to_owned()];
        let result = PatternRedactor::new().redact("value prefix[redacted]suffix end", &known);
        assert_eq!(result.count, 1);
        assert_eq!(result.text, "value [redacted] end\n[redacted 1 secret(s)]");
    }

    #[test]
    fn prefixed_environment_credential_names_are_redacted() {
        for text in [
            "OPENAI_API_KEY=supersecretvalue",
            "GITHUB_TOKEN=supersecretvalue",
            "AWS_SECRET_ACCESS_KEY=supersecretvalue",
            r#"{"OPENAI_API_KEY":"supersecretvalue"}"#,
        ] {
            let result = redact(text);
            assert_eq!(result.count, 1, "{text}: {}", result.text);
            assert!(!result.text.contains("supersecretvalue"), "{}", result.text);
        }
    }

    #[test]
    fn prose_type_annotations_and_expressions_are_left_alone() {
        for text in [
            "Basic configuration",
            "Basic authentication",
            "token: String",
            "token: string",
            "token: Option<String>",
            "let token: String = value;",
            "PWD=/home/runner/work",
            "let api_key = config.api_key;",
            "let token = get_token();",
            r#"let api_key = std::env::var("OPENAI_API_KEY")"#,
            "token == expected_value",
            "token = request_token",
            r#"let token = "plus";"#,
        ] {
            let result = redact(text);
            assert_eq!(result.count, 0, "{text}: {}", result.text);
            assert_eq!(result, Redaction::unchanged(text), "{text}");
        }
    }

    #[test]
    fn rules_are_compiled_once() {
        let first = PatternRedactor::new();
        let second = PatternRedactor::new();
        assert!(std::ptr::eq(first.rules.as_ptr(), second.rules.as_ptr()));
    }

    #[test]
    fn notice_never_contains_the_value_or_a_prefix() {
        let result = redact("value sk-supersecretsupersecret here");
        assert!(
            result.text.contains("[redacted 1 secret(s)]"),
            "{}",
            result.text
        );
        assert!(!result.text.contains("supersecret"), "{}", result.text);
        assert!(!result.text.contains("sk-"), "{}", result.text);
    }

    #[test]
    fn overlapping_matches_count_once_and_replace_cleanly() {
        let result = redact("https://user:sk-supersecretsupersecret@example.com");
        assert_eq!(result.count, 1);
        assert!(
            result.text.starts_with("https://[redacted]@example.com"),
            "{}",
            result.text
        );
    }

    #[tokio::test]
    async fn tool_after_redacts_stored_values_and_keeps_counts_honest() {
        let (_dir, store) = test_store();
        store
            .set(
                "provider/openai",
                &servo_agent_sdk::SecretValue::new("stored-secret-value"),
            )
            .unwrap();
        let hook = RedactionHook::new(store, HookPoint::ToolAfter);
        let (_state, ctx) = context();
        let mut output = BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 5,
            text: "token is stored-secret-value\n".to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: 29,
            output_lines: 1,
            binary: false,
        };
        hook.call(
            &mut HookEvent::ToolAfter {
                output: &mut output,
            },
            &ctx,
        )
        .await
        .unwrap();
        assert!(
            !output.text.contains("stored-secret-value"),
            "{}",
            output.text
        );
        assert!(output.text.contains(MARKER));
        assert_eq!(output.output_lines, output.text.lines().count() as u64);
        assert_eq!(output.output_bytes, output.text.len() as u64);
    }

    #[tokio::test]
    async fn tool_after_leaves_a_truncated_tails_counts_describing_the_file() {
        let (_dir, store) = test_store();
        let hook = RedactionHook::new(store, HookPoint::ToolAfter);
        let (_state, ctx) = context();
        let tail = "last line sk-abcdefghijklmnopqrstuvwxyz\n".to_owned();
        let mut output = BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 5,
            text: tail.clone(),
            truncated: true,
            output_path: Some(std::path::PathBuf::from("/tmp/out.txt")),
            output_bytes: 4096,
            output_lines: 80,
            binary: false,
        };
        hook.call(
            &mut HookEvent::ToolAfter {
                output: &mut output,
            },
            &ctx,
        )
        .await
        .unwrap();
        assert!(!output.text.contains("sk-abcdefghijklmnopqrstuvwxyz"));
        assert_eq!(output.output_bytes, 4096);
        assert_eq!(output.output_lines, 80);
        assert!(output.truncated);
    }

    #[tokio::test]
    async fn user_message_and_model_request_are_scrubbed() {
        let (_dir, store) = test_store();
        store
            .set(
                "provider/openai",
                &servo_agent_sdk::SecretValue::new("stored-secret-value"),
            )
            .unwrap();
        let user_hook = RedactionHook::new(Arc::clone(&store), HookPoint::UserMessage);
        let request_hook = RedactionHook::new(store, HookPoint::ModelRequest);
        let (_state, ctx) = context();

        let mut input =
            "my key is stored-secret-value and sk-abcdefghijklmnopqrstuvwxyz".to_owned();
        user_hook
            .call(&mut HookEvent::UserMessage { input: &mut input }, &ctx)
            .await
            .unwrap();
        assert!(!input.contains("stored-secret-value"), "{input}");
        assert!(!input.contains("sk-abcdefghijklmnopqrstuvwxyz"), "{input}");

        let mut request = ModelRequest {
            system_prompt: "system speaks stored-secret-value".to_owned(),
            reasoning_effort: None,
            media: servo_agent_sdk::Media::default(),
            messages: vec![
                Message::User {
                    content: vec![ContentPart::Text {
                        text: "user stored-secret-value".to_owned(),
                    }],
                    name: None,
                },
                Message::Assistant {
                    content: "assistant stored-secret-value".to_owned(),
                    tool_calls: vec![],
                    reasoning: Some("reasoning stored-secret-value".to_owned()),
                    name: None,
                    reasoning_details: None,
                    reasoning_field: None,
                },
                Message::Tool {
                    tool_call_id: CallId::from("call_1"),
                    content: "tool stored-secret-value".to_owned(),
                },
            ],
            tools: Vec::new(),
            params: serde_json::Map::new(),
            cache_markers: false,
            dialect: Default::default(),
        };
        request_hook
            .call(
                &mut HookEvent::ModelRequest {
                    request: &mut request,
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            !request.system_prompt.contains("stored-secret-value"),
            "{}",
            request.system_prompt
        );
        let Message::User { content, .. } = &request.messages[0] else {
            panic!("user")
        };
        let ContentPart::Text { text } = &content[0] else {
            panic!("text")
        };
        assert!(!text.contains("stored-secret-value"), "{text}");
        let Message::Assistant {
            content, reasoning, ..
        } = &request.messages[1]
        else {
            panic!("assistant")
        };
        assert!(!content.contains("stored-secret-value"), "{content}");
        assert!(
            !reasoning
                .as_deref()
                .unwrap()
                .contains("stored-secret-value"),
            "{reasoning:?}"
        );
        let Message::Tool { content, .. } = &request.messages[2] else {
            panic!("tool")
        };
        assert!(!content.contains("stored-secret-value"), "{content}");
    }

    #[tokio::test]
    async fn the_model_request_hook_redacts_the_speaker_names() {
        let (_dir, store) = test_store();
        store
            .set(
                "provider/openai",
                &servo_agent_sdk::SecretValue::new("stored-secret-value"),
            )
            .unwrap();
        let hook = RedactionHook::new(store, HookPoint::ModelRequest);
        let (_state, ctx) = context();
        let named = |name: &str| {
            vec![
                Message::User {
                    content: vec![],
                    name: Some(name.to_owned()),
                },
                Message::Assistant {
                    content: String::new(),
                    tool_calls: vec![],
                    reasoning: None,
                    reasoning_details: None,
                    name: Some(name.to_owned()),
                    reasoning_field: None,
                },
            ]
        };
        let mut request = ModelRequest {
            system_prompt: String::new(),
            reasoning_effort: None,
            media: servo_agent_sdk::Media::default(),
            messages: [named("stored-secret-value"), named("ada")].concat(),
            tools: Vec::new(),
            params: serde_json::Map::new(),
            cache_markers: false,
            dialect: Default::default(),
        };
        hook.call(
            &mut HookEvent::ModelRequest {
                request: &mut request,
            },
            &ctx,
        )
        .await
        .unwrap();

        for message in &request.messages[..2] {
            let name = message.name().expect("the speaker is still named");
            assert!(!name.contains("stored-secret-value"), "{name}");
        }
        for message in &request.messages[2..] {
            assert_eq!(message.name(), Some("ada"));
        }
    }

    #[tokio::test]
    async fn session_start_and_unchanged_events_do_not_read_the_keychain() {
        let (_dir, store, gets) = indexed_store(&[("provider/openai", "alpha-lazy-value-12345")]);
        let hook = RedactionHook::new(Arc::clone(&store), HookPoint::SessionStart);
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "secrets");
        let info = servo_agent_sdk::SessionInfo {
            session_id: SessionId::from("sess_1"),
            cwd: "/work".to_owned(),
            model: "gpt".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "local".to_owned(),
            servo_version: "test".to_owned(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            reasoning_effort: None,
        };
        let outcome = hook
            .call(&mut HookEvent::SessionStart { session: &info }, &ctx)
            .await
            .unwrap();
        assert_eq!(outcome, HookOutcome::Continue);
        assert_eq!(gets.load(Ordering::SeqCst), 0);

        let tool_hook = RedactionHook::new(store, HookPoint::ToolAfter);
        let mut output = BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 1,
            text: "nothing secret here".to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: 19,
            output_lines: 1,
            binary: false,
        };
        tool_hook
            .call(
                &mut HookEvent::ToolAfter {
                    output: &mut output,
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(output.text, "nothing secret here");
        assert_eq!(gets.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn exact_redaction_uses_only_values_resolved_in_this_process() {
        let (_dir, store, gets) = indexed_store(&[
            ("provider/a", "alpha-lazy-value-12345"),
            ("provider/b", "beta-lazy-value-67890"),
        ]);
        let hook = RedactionHook::new(Arc::clone(&store), HookPoint::ToolAfter);
        let (_state, ctx) = context();

        let mut unresolved = output_with("values alpha-lazy-value-12345 and beta-lazy-value-67890");
        hook.call(
            &mut HookEvent::ToolAfter {
                output: &mut unresolved,
            },
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(
            unresolved.text,
            "values alpha-lazy-value-12345 and beta-lazy-value-67890"
        );
        assert_eq!(gets.load(Ordering::SeqCst), 0);

        assert_eq!(
            store.get("provider/a").unwrap(),
            Some(servo_agent_sdk::SecretValue::new("alpha-lazy-value-12345"))
        );
        assert_eq!(gets.load(Ordering::SeqCst), 1);

        let mut one_resolved =
            output_with("values alpha-lazy-value-12345 and beta-lazy-value-67890");
        hook.call(
            &mut HookEvent::ToolAfter {
                output: &mut one_resolved,
            },
            &ctx,
        )
        .await
        .unwrap();
        assert!(one_resolved.text.contains(MARKER), "{}", one_resolved.text);
        assert!(!one_resolved.text.contains("alpha-lazy-value-12345"));
        assert!(one_resolved.text.contains("beta-lazy-value-67890"));
        assert_eq!(
            gets.load(Ordering::SeqCst),
            1,
            "redaction never fetches an unresolved indexed value"
        );
    }

    #[test]
    fn known_values_is_empty_without_resolved_values() {
        let (_dir, store) = test_store();
        let broken = Arc::new(KeychainStore::new(
            Arc::new(MemoryBackend::new()),
            std::path::PathBuf::from("/dev/null/nope/index.json"),
        ));
        assert!(broken.known_values().is_empty());
        assert!(store.known_values().is_empty());
    }

    #[tokio::test]
    async fn denied_keychain_falls_back_to_pattern_redaction() {
        let dir = tempdir().unwrap();
        let index = dir.path().join("secrets-index.json");
        std::fs::write(&index, r#"{"provider/openai":null}"#).unwrap();
        let store = Arc::new(KeychainStore::new(Arc::new(DeniedBackend), index));
        assert!(store.known_values().is_empty());

        let hook = RedactionHook::new(store, HookPoint::ToolAfter);
        let (_state, ctx) = context();
        let mut output = output_with("Authorization: Bearer supersecrettoken");
        hook.call(
            &mut HookEvent::ToolAfter {
                output: &mut output,
            },
            &ctx,
        )
        .await
        .unwrap();
        assert!(!output.text.contains("supersecrettoken"), "{}", output.text);
        assert!(output.text.contains(MARKER), "{}", output.text);
    }

    fn output_with(text: &str) -> BashOutput {
        BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 5,
            text: text.to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: text.len() as u64,
            output_lines: text.lines().count() as u64,
            binary: false,
        }
    }

    #[tokio::test]
    async fn stored_values_are_redacted_after_storage_changes() {
        let (_dir, store) = test_store();
        let hook = RedactionHook::new(Arc::clone(&store), HookPoint::ToolAfter);
        let (_state, ctx) = context();

        let mut before = output_with("value rotated-secret-value here");
        hook.call(
            &mut HookEvent::ToolAfter {
                output: &mut before,
            },
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(before.text, "value rotated-secret-value here");

        store
            .set(
                "provider/rotated",
                &servo_agent_sdk::SecretValue::new("rotated-secret-value"),
            )
            .unwrap();

        let mut after = output_with("value rotated-secret-value here");
        hook.call(&mut HookEvent::ToolAfter { output: &mut after }, &ctx)
            .await
            .unwrap();
        assert!(
            !after.text.contains("rotated-secret-value"),
            "{}",
            after.text
        );
        assert!(after.text.contains(MARKER), "{}", after.text);
    }

    #[tokio::test]
    async fn model_request_redacts_assistant_tool_call_arguments() {
        let (_dir, store) = test_store();
        store
            .set(
                "provider/openai",
                &servo_agent_sdk::SecretValue::new("stored-secret-value"),
            )
            .unwrap();
        let hook = RedactionHook::new(store, HookPoint::ModelRequest);
        let (_state, ctx) = context();

        let clean_raw = r#"{"z":1,"command":"echo clean"}"#;
        let mut request = ModelRequest {
            system_prompt: "system".to_owned(),
            reasoning_effort: None,
            media: servo_agent_sdk::Media::default(),
            messages: vec![Message::Assistant {
                content: "running".to_owned(),
                reasoning: None,
                tool_calls: vec![
                    ToolCall {
                        call_id: CallId::from("call_secret"),
                        name: "bash".to_owned(),
                        arguments_raw: r#"{"command":"curl -H 'Authorization: Bearer 1234567890abcdef' stored-secret-value","nested":{"token":"password=hunterhunter2","list":["plain","sk-abcdefghijklmnopqrstuvwxyz"]},"count":3,"flag":true}"#.to_owned(),
                    },
                    ToolCall {
                        call_id: CallId::from("call_clean"),
                        name: "bash".to_owned(),
                        arguments_raw: clean_raw.to_owned(),
                    },
                    ToolCall {
                        call_id: CallId::from("call_malformed"),
                        name: "bash".to_owned(),
                        arguments_raw: "not-json sk-abcdefghijklmnopqrstuvwxyz".to_owned(),
                    },
                ], name: None, reasoning_details: None, reasoning_field: None, }],
            tools: Vec::new(),
            params: serde_json::Map::new(),
            cache_markers: false, dialect: Default::default(),
        };
        hook.call(
            &mut HookEvent::ModelRequest {
                request: &mut request,
            },
            &ctx,
        )
        .await
        .unwrap();

        let Message::Assistant { tool_calls, .. } = &request.messages[0] else {
            panic!("assistant")
        };
        let scrubbed = &tool_calls[0];
        assert_eq!(scrubbed.call_id, CallId::from("call_secret"));
        assert_eq!(scrubbed.name, "bash");
        assert!(
            scrubbed.arguments_raw.starts_with(r#"{"command":"#),
            "key order and formatting should be preserved: {}",
            scrubbed.arguments_raw
        );
        assert!(!scrubbed.arguments_raw.contains("stored-secret-value"));
        assert!(!scrubbed.arguments_raw.contains("1234567890abcdef"));
        assert!(!scrubbed.arguments_raw.contains("hunterhunter2"));
        assert!(
            !scrubbed
                .arguments_raw
                .contains("sk-abcdefghijklmnopqrstuvwxyz")
        );
        assert!(!scrubbed.arguments_raw.contains("[redacted 1 secret(s)]"));
        let parsed: serde_json::Value =
            serde_json::from_str(&scrubbed.arguments_raw).expect("arguments remain valid JSON");
        assert_eq!(parsed["count"], 3);
        assert_eq!(parsed["flag"], true);
        assert_eq!(parsed["nested"]["list"][0], "plain");
        assert_eq!(parsed["nested"]["list"][1], MARKER);
        assert!(
            parsed["nested"]["token"]
                .as_str()
                .is_some_and(|value| value.contains(MARKER))
        );

        assert_eq!(tool_calls[1].arguments_raw, clean_raw);
        assert_eq!(tool_calls[1].call_id, CallId::from("call_clean"));

        let malformed = &tool_calls[2];
        assert_eq!(malformed.call_id, CallId::from("call_malformed"));
        assert_eq!(malformed.name, "bash");
        assert!(
            !malformed
                .arguments_raw
                .contains("sk-abcdefghijklmnopqrstuvwxyz")
        );
        assert!(malformed.arguments_raw.contains(MARKER));
    }

    fn stream_chunks(redactor: &PatternRedactor, known: &[String], chunks: &[&str]) -> String {
        let mut pending = String::new();
        let mut output = String::new();
        for chunk in chunks {
            pending.push_str(chunk);
            loop {
                let redaction = redactor.redact_stream(&pending, known);
                assert!(redaction.consumed <= pending.len());
                if redaction.consumed == 0 {
                    break;
                }
                output.push_str(&redaction.text);
                let consumed = redaction.consumed.min(pending.len());
                pending.drain(..consumed);
                if pending.is_empty() {
                    break;
                }
            }
        }
        if !pending.is_empty() {
            let redaction = redactor.redact(&pending, known);
            output.push_str(&redaction.text);
        }
        output
    }

    fn streamed_check(
        chunks: &[&str],
        known: &[String],
        secrets: &[&str],
        eventual: &str,
    ) -> Vec<String> {
        let redactor = PatternRedactor::new();
        let mut pending = String::new();
        let mut emitted = String::new();
        let mut prefixes = Vec::new();
        for chunk in chunks {
            pending.push_str(chunk);
            loop {
                let redaction = redactor.redact_stream(&pending, known);
                if redaction.consumed == 0 {
                    break;
                }
                emitted.push_str(&redaction.text);
                prefixes.push(emitted.clone());
                pending.drain(..redaction.consumed.min(pending.len()));
                if pending.is_empty() {
                    break;
                }
            }
        }
        if !pending.is_empty() {
            let redaction = redactor.redact(&pending, known);
            emitted.push_str(&redaction.text);
            prefixes.push(emitted.clone());
        }
        for secret in secrets {
            for prefix in &prefixes {
                assert!(
                    !prefix.contains(secret),
                    "streamed `{prefix}` leaked `{secret}` before the stream ended"
                );
            }
            assert!(
                !emitted.contains(secret),
                "finished stream `{emitted}` leaked `{secret}`"
            );
        }
        assert!(emitted.contains(eventual), "{emitted}");
        prefixes
    }

    #[test]
    fn streaming_redaction_holds_a_split_token_until_it_is_complete() {
        let prefixes = streamed_check(
            &[
                "Using key sk-secret",
                "secretsecret123456",
                " now done with this answer",
            ],
            &[],
            &["sk-secret", "secretsecret123456"],
            MARKER,
        );
        assert!(
            prefixes
                .iter()
                .any(|prefix| prefix.starts_with("Using key ")),
            "{prefixes:?}"
        );
    }

    #[test]
    fn streaming_redaction_holds_authorization_context_until_the_token_ends() {
        streamed_check(
            &[
                "Authorization: Bea",
                "rer supersecrettok",
                "en and then more words here",
            ],
            &[],
            &["supersecrettok", "supersecrettoken"],
            MARKER,
        );
    }

    #[test]
    fn streaming_redaction_holds_an_unclosed_quoted_credential_with_spaces() {
        let known = vec!["hunter hunter2".to_owned()];
        streamed_check(
            &[
                "please set password = \"hunter ",
                "hunter2\" and ",
                "continue with normal prose here",
            ],
            &known,
            &["hunter"],
            MARKER,
        );
        streamed_check(
            &[
                "it's fine. password = 'hunter ",
                "hunter2' done and more words follow here",
            ],
            &known,
            &["hunter"],
            MARKER,
        );
    }

    #[test]
    fn streaming_redaction_holds_a_pem_block_until_it_ends() {
        streamed_check(
            &[
                "-----BEGIN RSA PRIVATE",
                " KEY-----\nMIIEow",
                "==\n-----END RSA PRIVATE KEY----- trailing words here",
            ],
            &[],
            &["MIIEow", "truncated"],
            MARKER,
        );
    }

    #[test]
    fn streaming_redaction_holds_a_newline_aligned_private_key_header_and_body() {
        let prefixes = streamed_check(
            &[
                "prefix -----BEGIN RSA PRIVATE KEY-----\n",
                "MIIEowIBAAKCAQEA\n",
                "-----END RSA PRIVATE KEY-----\n trailing words",
            ],
            &[],
            &["-----BEGIN RSA PRIVATE KEY-----", "MIIEowIBAAKCAQEA"],
            MARKER,
        );
        assert!(
            prefixes
                .iter()
                .all(|prefix| !prefix.contains("BEGIN RSA PRIVATE KEY")),
            "{prefixes:?}"
        );
    }

    #[test]
    fn streaming_redaction_holds_an_unclosed_url_until_its_userinfo_ends() {
        let prefixes = streamed_check(
            &["See https://alice", ":secret@host and more words"],
            &[],
            &["https://alice:secret@host"],
            MARKER,
        );
        assert!(
            prefixes.iter().any(|prefix| prefix == "See "),
            "{prefixes:?}"
        );
    }

    #[test]
    fn streaming_redaction_holds_a_whole_buffer_that_matches_a_stored_value_prefix() {
        let redactor = PatternRedactor::new();
        let known = vec!["hunter hunter2".to_owned()];
        assert_eq!(
            redactor.redact_stream("hunter ", &known),
            StreamRedaction::default()
        );
        let mut pending = "hunter ".to_owned();
        pending.push_str("hunter2 ");
        let redaction = redactor.redact_stream(&pending, &known);
        assert_eq!(redaction.consumed, pending.len());
        assert!(redaction.text.contains(MARKER), "{:?}", redaction.text);
        assert!(!redaction.text.contains("hunter"), "{:?}", redaction.text);
    }

    #[test]
    fn streaming_redaction_holds_a_stored_value_arriving_in_parts() {
        let known = vec!["ordinary-word-value".to_owned()];
        streamed_check(
            &[
                "value ordinary-wor",
                "d-value and this is more prose after it",
            ],
            &known,
            &["ordinary-wor", "ordinary-word-value"],
            MARKER,
        );
    }

    #[test]
    fn streaming_redaction_emits_long_safe_prefixes_immediately() {
        let redactor = PatternRedactor::new();
        let text = "Hello there friend, this is a long enough sentence";
        let redaction = redactor.redact_stream(text, &[]);
        assert_eq!(redaction.consumed, text.len());
        assert_eq!(redaction.text, text);
    }

    #[test]
    fn streaming_redaction_emits_a_short_field_as_it_arrives() {
        let redactor = PatternRedactor::new();
        assert_eq!(
            redactor.redact_stream("short answer", &[]),
            StreamRedaction {
                text: "short answer".into(),
                consumed: "short answer".len(),
            }
        );
        assert_eq!(
            redactor.redact_stream("short answer ", &[]),
            StreamRedaction {
                text: "short answer ".into(),
                consumed: "short answer ".len(),
            }
        );
    }

    #[test]
    fn streaming_redaction_holds_a_token_literal_prefix_until_it_resolves() {
        let redactor = PatternRedactor::new();
        assert_eq!(
            redactor.redact_stream("use sk", &[]),
            StreamRedaction {
                text: "use ".into(),
                consumed: "use ".len(),
            }
        );
        assert_eq!(
            redactor.redact_stream("use sky", &[]),
            StreamRedaction {
                text: "use sky".into(),
                consumed: "use sky".len(),
            }
        );
    }

    #[test]
    fn streaming_redaction_emits_whitespace_terminated_tokens_immediately() {
        let redactor = PatternRedactor::new();
        for chunk in ["STEP-ONE ", "STEP-TWO ", "STEP-THREE "] {
            assert_eq!(
                redactor.redact_stream(chunk, &[]),
                StreamRedaction {
                    text: chunk.into(),
                    consumed: chunk.len(),
                },
                "{chunk:?}"
            );
        }
    }

    #[test]
    fn streaming_redaction_holds_a_named_credential_until_its_value_ends() {
        let redactor = PatternRedactor::new();
        let mut pending = String::new();
        for (chunk, should_emit) in [
            ("password", false),
            (" ", false),
            ("=", false),
            (" ", false),
            ("hunter2", false),
            (" ", true),
        ] {
            pending.push_str(chunk);
            let redaction = redactor.redact_stream(&pending, &[]);
            if should_emit {
                assert_eq!(redaction.consumed, pending.len(), "{pending:?}");
                assert!(redaction.text.contains(MARKER), "{:?}", redaction.text);
                assert!(!redaction.text.contains("hunter2"), "{:?}", redaction.text);
                pending.clear();
            } else {
                assert_eq!(redaction.consumed, 0, "{pending:?}");
            }
        }
    }

    #[test]
    fn streaming_redaction_holds_a_bare_bearer_until_its_token_ends() {
        let prefixes = streamed_check(
            &["use bearer supersecret12", "3 and then more words go here"],
            &[],
            &["supersecret12", "supersecret123"],
            MARKER,
        );
        assert!(
            prefixes
                .iter()
                .any(|prefix| prefix.starts_with("use bearer ")),
            "{prefixes:?}"
        );
    }

    #[test]
    fn streaming_redaction_flushing_matches_a_whole_field() {
        let redactor = PatternRedactor::new();
        let chunks = [
            "token: ",
            "super",
            "secret",
            "value",
            " and more prose after the secret here",
        ];
        for end in 1..=chunks.len() {
            let text = stream_chunks(&redactor, &[], &chunks[..end]);
            assert!(!text.contains("supersecretvalue"), "{end}: {text}");
        }
        let complete = stream_chunks(&redactor, &[], &chunks);
        assert!(complete.contains(MARKER));
        assert!(complete.contains("and more prose"));
    }
}
