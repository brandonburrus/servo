//! Pattern and exact-value redaction.
//!
//! Detection is best-effort: common token formats, authorization headers,
//! named credentials, URL userinfo, PEM private keys, and the exact values the
//! keychain holds (longer than a minimum length). It cannot catch encoded or
//! transformed copies of a secret, and it never reports the matched value, its
//! prefix, or the surrounding line.

use std::sync::Arc;

use async_trait::async_trait;
use regex::Regex;
use servo_agent_sdk::{
    ContentPart, Hook, HookEvent, HookOutcome, HookPoint, Message, Redaction, Redactor, Result,
    SessionCtx,
};

use crate::store::KeychainStore;

/// The fixed placeholder every match is replaced with.
pub(crate) const MARKER: &str = "[redacted]";

/// Stored values shorter than this many characters are not matched exactly, so
/// ordinary short words are not mangled.
pub(crate) const MIN_EXACT_LEN: usize = 8;

struct Rule {
    regex: Regex,
    /// The capture group holding the secret span; the whole match when absent.
    group: Option<usize>,
}

impl Rule {
    fn new(pattern: &str, group: Option<usize>) -> Self {
        Self {
            regex: Regex::new(pattern).expect("redaction pattern is valid"),
            group,
        }
    }

    fn matches(&self, text: &str, ranges: &mut Vec<(usize, usize)>) {
        for captures in self.regex.captures_iter(text) {
            let matched = match self.group {
                Some(group) => captures.get(group),
                None => captures.get(0),
            };
            let Some(matched) = matched else { continue };
            if matched.as_str().contains(MARKER) {
                continue;
            }
            if matched.start() < matched.end() {
                ranges.push((matched.start(), matched.end()));
            }
        }
    }
}

/// The redaction engine.
pub(crate) struct PatternRedactor {
    rules: Vec<Rule>,
}

impl Default for PatternRedactor {
    fn default() -> Self {
        Self::new()
    }
}

impl PatternRedactor {
    #[must_use]
    pub(crate) fn new() -> Self {
        let rules = vec![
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
            Rule::new(r"(?i)\b(?:bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}", None),
            // Named credentials in text, env-style assignments, JSON, and query strings.
            Rule::new(
                r#"(?i)["']?\b(?:api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|client[_-]?secret|secret[_-]?key|token|secret|password|passwd|pwd)\b["']?\s*[:=]\s*("[^"]+"|'[^']+'|[^\s"'&;,}]+)"#,
                Some(1),
            ),
            // URL userinfo (`scheme://user:password@host`).
            Rule::new(r"(?i)\b[a-z][a-z0-9+.-]*://([^/\s@]+)@", Some(1)),
        ];
        Self { rules }
    }
}

impl Redactor for PatternRedactor {
    fn id(&self) -> &'static str {
        "patterns"
    }

    fn redact(&self, text: &str, known: &[String]) -> Redaction {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for rule in &self.rules {
            rule.matches(text, &mut ranges);
        }
        let mut exact: Vec<&String> = known
            .iter()
            .filter(|value| {
                value.chars().count() >= MIN_EXACT_LEN
                    && !value.contains(MARKER)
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
            return Redaction::unchanged(text);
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
        output.push_str(&format!("\n[redacted {count} secret(s)]"));
        Redaction {
            text: output,
            count,
        }
    }
}

#[derive(Default)]
struct SessionSecrets(Option<Vec<String>>);

fn known_values(store: &KeychainStore, ctx: &SessionCtx) -> Vec<String> {
    if let Some(values) = ctx.with_state::<SessionSecrets, _>(|cache| cache.0.clone()) {
        return values;
    }
    let values = store.known_values();
    ctx.with_state::<SessionSecrets, _>(|cache| cache.0 = Some(values.clone()));
    values
}

/// One hook point that scrubs secrets from what the model is about to see.
pub(crate) struct RedactionHook {
    store: Arc<KeychainStore>,
    point: HookPoint,
}

impl RedactionHook {
    pub(crate) fn new(store: Arc<KeychainStore>, point: HookPoint) -> Self {
        Self { store, point }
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

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let known = known_values(&self.store, ctx);
        let redactor = PatternRedactor::new();
        match event {
            HookEvent::SessionStart { .. } => {}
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
                            content, reasoning, ..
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
        SessionState, Sha256Hex,
    };
    use tempfile::tempdir;

    use crate::backend::MemoryBackend;

    fn test_store() -> (tempfile::TempDir, Arc<KeychainStore>) {
        let dir = tempdir().expect("tempdir");
        let store = Arc::new(KeychainStore::new(
            Arc::new(MemoryBackend::new()),
            dir.path().join("secrets-index.json"),
        ));
        (dir, store)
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
            "Basic dXNlcjpwYXNzd29yZA==",
            "API_KEY=supersecretvalue",
            r#"{"password": "hunterhunter2"}"#,
            "https://user:pass@example.com/path",
            "-----BEGIN PRIVATE KEY-----\nMIIEow==\n-----END PRIVATE KEY-----",
            "-----BEGIN RSA PRIVATE KEY-----\ntruncated",
        ];
        for text in cases {
            let result = redact(text);
            assert!(result.count >= 1, "{text}");
            assert!(!result.text.contains("supersecretvalue"), "{}", result.text);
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
    async fn session_start_warms_the_cache_and_unchanged_events_pass_through() {
        let (_dir, store) = test_store();
        let hook = RedactionHook::new(store, HookPoint::SessionStart);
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

        let tool_hook = RedactionHook::new(
            Arc::new(KeychainStore::new(
                Arc::new(MemoryBackend::new()),
                tempdir().unwrap().path().join("secrets-index.json"),
            )),
            HookPoint::ToolAfter,
        );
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
    }

    #[test]
    fn known_values_degrades_to_empty_when_the_store_fails() {
        let (_dir, store) = test_store();
        let (_state, ctx) = context();
        // Without a prior session cache the index read is handled by the store;
        // a broken index path must not panic and yields no exact values.
        let broken = Arc::new(KeychainStore::new(
            Arc::new(MemoryBackend::new()),
            std::path::PathBuf::from("/dev/null/nope/index.json"),
        ));
        assert!(known_values(&broken, &ctx).is_empty());
        assert!(known_values(&store, &ctx).is_empty());
    }
}
