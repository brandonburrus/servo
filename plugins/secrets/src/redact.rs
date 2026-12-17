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
    SecretStore, SessionCtx,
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
        for captures in self.regex.captures_iter(text) {
            let matched = match self.group {
                Some(group) => captures.get(group),
                None => captures.get(0),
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
                ranges.push((matched.start(), matched.end()));
            }
        }
    }
}

fn is_quoted_named_credential_value(value: &str) -> bool {
    is_named_credential_value(strip_matching_quotes(value))
}

fn compiled_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let named = r#"["']?\b(?:[A-Za-z0-9]+[_-])*(?:api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|client[_-]?secret|secret[_-]?access[_-]?key|secret[_-]?key|access[_-]?key|token|secret|password|passwd)\b["']?"#;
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

    fn redact_without_notice(&self, text: &str, known: &[String]) -> Option<(String, usize)> {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for rule in self.rules {
            rule.matches(text, &mut ranges);
        }
        let mut exact: Vec<&String> = known
            .iter()
            .filter(|value| {
                value.chars().count() >= MIN_EXACT_LEN
                    && value.as_str() != MARKER
                    && !value.is_empty()
            })
            .collect();
        exact.sort_by_key(|value| std::cmp::Reverse(value.len()));
        for value in exact {
            for (start, _) in text.match_indices(value.as_str()) {
                ranges.push((start, start + value.len()));
            }
        }
        if ranges.is_empty() {
            return None;
        }
        ranges.sort_unstable();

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
                        Message::User { content } => {
                            for part in content {
                                if let ContentPart::Text { text } = part {
                                    let redaction = redactor.redact(text, &known);
                                    if redaction.count > 0 {
                                        *text = redaction.text;
                                    }
                                }
                            }
                        }
                        Message::Assistant {
                            content,
                            reasoning,
                            tool_calls,
                        } => {
                            let redaction = redactor.redact(content, &known);
                            if redaction.count > 0 {
                                *content = redaction.text;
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
            messages: vec![
                Message::User {
                    content: vec![ContentPart::Text {
                        text: "user stored-secret-value".to_owned(),
                    }],
                },
                Message::Assistant {
                    content: "assistant stored-secret-value".to_owned(),
                    tool_calls: vec![],
                    reasoning: Some("reasoning stored-secret-value".to_owned()),
                },
                Message::Tool {
                    tool_call_id: CallId::from("call_1"),
                    content: "tool stored-secret-value".to_owned(),
                },
            ],
            tools: Vec::new(),
            params: serde_json::Map::new(),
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
        let Message::User { content } = &request.messages[0] else {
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
                ],
            }],
            tools: Vec::new(),
            params: serde_json::Map::new(),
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
}
