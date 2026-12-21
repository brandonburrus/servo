//! Secret redaction hook for the secrets plugin.

#[cfg(test)]
pub(crate) use servo_agent_sdk::redaction::MARKER;
pub(crate) use servo_agent_sdk::redaction::PatternRedactor;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    ContentPart, FaultPolicy, Hook, HookEvent, HookOutcome, HookPoint, Message, Redactor, Result,
    SecretStore, SessionCtx,
};

use crate::store::KeychainStore;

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

    // A redaction fault must never turn this hook off: at points that can end the
    // action it stops or denies, and at the others it stays active so the next
    // message, request, or output is still scrubbed.
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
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
    use servo_agent_sdk::{Redaction, StreamRedaction};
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
        assert!(first.shares_rules(&second));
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
            cache_markers: false,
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
                ],
            }],
            tools: Vec::new(),
            params: serde_json::Map::new(),
            cache_markers: false,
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
    fn bounded_stream_run(
        redactor: &PatternRedactor,
        known: &[String],
        text: &str,
        chunk_bytes: usize,
    ) -> (Vec<String>, String, bool, bool) {
        let mut stream = redactor
            .bounded_stream(known)
            .expect("the pattern redactor streams");
        let mut pieces = Vec::new();
        let mut emitted = String::new();
        let chunk_bytes = chunk_bytes.max(1);
        let mut at = 0;
        while at < text.len() {
            let mut end = (at + chunk_bytes).min(text.len());
            while end > at && !text.is_char_boundary(end) {
                end -= 1;
            }
            if end == at {
                end = (at + 1).min(text.len());
                while !text.is_char_boundary(end) {
                    end += 1;
                }
            }
            let piece = stream.push(&text[at..end]);
            assert!(piece.len() < 32 * 1024, "a chunk emitted unbounded output");
            emitted.push_str(&piece);
            pieces.push(piece);
            at = end;
        }
        let held_at_end = stream.holding();
        let tail = stream.finish();
        emitted.push_str(&tail);
        pieces.push(tail);
        (pieces, emitted, held_at_end, stream.changed())
    }

    #[test]
    fn a_huge_unterminated_pem_stays_bounded_and_redacted() {
        let body = "A".repeat(200_000);
        let text = format!("before\n-----BEGIN PRIVATE KEY-----\n{body}\nafter\n");
        let (pieces, emitted, held, changed) =
            bounded_stream_run(&PatternRedactor::new(), &[], &text, 997);
        assert!(held, "an unterminated key keeps withholders on");
        assert!(changed);
        assert!(emitted.len() < 10_000, "output was {} bytes", emitted.len());
        assert!(!emitted.contains(&"A".repeat(100)));
        assert!(pieces.iter().all(|piece| piece.len() < 10_000));
        assert!(emitted.starts_with("before\n"));
    }

    #[test]
    fn a_huge_token_stays_bounded_and_redacted() {
        let text = format!("start sk-{} end", "a".repeat(100_000));
        let (pieces, emitted, _, changed) =
            bounded_stream_run(&PatternRedactor::new(), &[], &text, 1024);
        assert!(changed);
        assert!(emitted.len() < 10_000, "output was {} bytes", emitted.len());
        assert!(!emitted.contains(&"a".repeat(100)));
        assert!(emitted.contains("start "));
        assert!(pieces.iter().all(|piece| piece.len() < 10_000));
    }

    #[test]
    fn huge_known_values_are_withheld_across_arbitrary_chunk_boundaries() {
        let secret = format!("é{}", "秘".repeat(50));
        let known = vec![secret.clone()];
        let text = format!("before {secret} after");
        for chunk in [1, 2, 3, 5, 7, 101, 4096] {
            let (_, emitted, _, changed) =
                bounded_stream_run(&PatternRedactor::new(), &known, &text, chunk);
            assert!(changed, "chunk size {chunk}");
            assert!(!emitted.contains("秘秘"), "chunk size {chunk}");
            assert!(emitted.starts_with("before "), "chunk size {chunk}");
            assert!(
                emitted.contains(" after"),
                "chunk size {chunk}: {}",
                emitted.len()
            );
        }
    }

    #[test]
    fn streamed_redaction_marks_only_fields_it_changed() {
        let redactor = PatternRedactor::new();
        let (_, unchanged, held, changed) = bounded_stream_run(
            &redactor,
            &[],
            "ordinary output with no credentials in it\n",
            4,
        );
        assert_eq!(unchanged, "ordinary output with no credentials in it\n");
        assert!(!held);
        assert!(!changed);

        let (_, redacted, _, changed) = bounded_stream_run(
            &redactor,
            &[],
            "token: supersecretvalue then words after it\n",
            5,
        );
        assert!(changed);
        assert!(redacted.contains(MARKER));
        assert!(!redacted.contains("supersecretvalue"));
        assert!(redacted.contains("then words after it"));
    }

    #[test]
    fn a_huge_escaped_quote_stays_bounded() {
        let text = format!("password = \"prefix{}\" tail", "\\\"x".repeat(30_000));
        let (_, emitted, _, changed) = bounded_stream_run(&PatternRedactor::new(), &[], &text, 513);
        assert!(changed);
        assert!(emitted.len() < 10_000, "output was {} bytes", emitted.len());
        assert!(emitted.len() < 10_000);
    }

    #[test]
    fn a_huge_known_value_is_dropped_without_buffering_it_all() {
        let secret = format!("é{}", "秘".repeat(20_000));
        let known = vec![secret.clone()];
        let text = format!("before {secret} after");
        let (_, emitted, _, changed) =
            bounded_stream_run(&PatternRedactor::new(), &known, &text, 997);
        assert!(changed);
        assert!(emitted.len() < 10_000, "output was {} bytes", emitted.len());
        assert!(!emitted.contains("秘秘"));
        assert!(emitted.starts_with("before "));
    }

    #[test]
    fn every_redaction_point_fails_closed() {
        let (_dir, store) = test_store();
        for point in [
            HookPoint::SessionStart,
            HookPoint::SessionEnd,
            HookPoint::TurnStart,
            HookPoint::UserMessage,
            HookPoint::ModelRequest,
            HookPoint::ModelResponse,
            HookPoint::ToolBefore,
            HookPoint::ToolAfter,
        ] {
            assert_eq!(
                RedactionHook::new(Arc::clone(&store), point).fault_policy(),
                FaultPolicy::FailClosed,
                "{point:?}"
            );
        }
    }
}
