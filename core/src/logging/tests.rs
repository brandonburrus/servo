use super::*;
use crate::config::LogLevel;
use servo_agent_plugin_sdk::{
    BlobRef, CallId, ContentPart, EventPayload, HookPoint, InvocationId, MsgId, ReapOutcome, ReqId,
    SessionId, Sha256Hex, StoppedBy, ToolCall, TransientPayload, TurnId, TurnReason, Usage,
};
use std::sync::Mutex as StdMutex;
use std::time::{Duration, UNIX_EPOCH};

#[derive(Clone)]
struct FakeClock(Arc<StdMutex<SystemTime>>);

impl FakeClock {
    fn new(secs: u64) -> Self {
        Self(Arc::new(StdMutex::new(
            UNIX_EPOCH + Duration::from_secs(secs),
        )))
    }

    fn advance(&self, secs: u64) {
        let mut now = self.0.lock().expect("clock");
        *now += Duration::from_secs(secs);
    }

    fn current(&self) -> SystemTime {
        *self.0.lock().expect("clock")
    }

    fn set(&self, secs: u64) {
        *self.0.lock().expect("clock") = UNIX_EPOCH + Duration::from_secs(secs);
    }

    fn getter(&self) -> Arc<dyn Fn() -> SystemTime + Send + Sync> {
        let now = self.0.clone();
        Arc::new(move || *now.lock().expect("clock"))
    }
}

#[test]
fn late_boundary_values_are_redacted_from_local_logs() {
    let dir = tempfile::tempdir().expect("temp");
    let log = LocalLog::at(dir.path());
    let boundary = RedactionBoundary::new(None, None);
    let handle = log.session_with_boundary(LogLevel::Info, true, Vec::new(), &boundary);

    boundary.add_seeds(["sk-late-secret"]);
    assert_eq!(
        handle.redactions.sanitize("value sk-late-secret here"),
        "value [redacted] here"
    );
}

fn setup(
    level: LogLevel,
    include_content: bool,
    secs: u64,
) -> (tempfile::TempDir, FakeClock, LocalLog, LocalLogHandle) {
    let dir = tempfile::tempdir().expect("temp");
    let clock = FakeClock::new(secs);
    let log = LocalLog::with_clock(dir.path(), clock.getter());
    let handle = log.session(level, include_content, Vec::new());
    (dir, clock, log, handle)
}

fn session() -> SessionId {
    SessionId::from("ses_test")
}

fn warning(message: &str) -> EventPayload {
    EventPayload::Warning {
        code: "w".to_owned(),
        message: message.to_owned(),
        hint: Some("try again".to_owned()),
    }
}

fn tool_started(description: &str, command: &str) -> EventPayload {
    EventPayload::ToolStarted {
        call_id: CallId::from("call_1"),
        description: description.to_owned(),
        command: command.to_owned(),
        timeout_s: 30,
        shell: None,
        allowed: None,
    }
}

fn stopped_reap() -> EventPayload {
    EventPayload::CommandReaped {
        pid: 42,
        outcome: ReapOutcome::Stopped,
        reason: None,
        session_id: None,
    }
}

fn plugin_error() -> EventPayload {
    EventPayload::PluginError {
        plugin: "guard".to_owned(),
        point: HookPoint::ToolBefore,
        message: "boom".to_owned(),
    }
}

fn model_response(
    tool_calls: Vec<ToolCall>,
    finish_reason: &str,
    interrupted: bool,
) -> EventPayload {
    EventPayload::ModelResponse {
        req_id: ReqId::from("req_test"),
        msg_id: MsgId::from("msg_test"),
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = String::new();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                tool_calls
                    .into_iter()
                    .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        thought_ms: None,
        finish_reason: servo_agent_plugin_sdk::FinishReason::new(finish_reason),
        usage: Usage::new(1, 1, None, None),
        latency_ms: 5,
        reply_blob: Some(BlobRef::new("blob_test")),
        reply_sha256: None,
        interrupted,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

fn tool_finished(
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    interrupted: bool,
) -> EventPayload {
    EventPayload::ToolFinished {
        call_id: CallId::from("call_1"),
        shell_reset: false,
        shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
        cwd: None,
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(10, String::new())
            .with_exit_code(exit_code)
            .with_signal(signal)
            .with_timed_out(timed_out)
            .with_interrupted(interrupted)
            .with_output_path(None)
            .with_output_bytes(0)
            .with_output_lines(0)
            .with_binary(false),
        parts: Vec::new(),
        annotations: Vec::new(),
    }
}

#[test]
fn approvals_are_logged_without_their_paths_unless_content_is_wanted() {
    for include_content in [false, true] {
        let (_dir, _clock, log, handle) = setup(LogLevel::Info, include_content, 0);
        handle.observe(
            &session(),
            &EventPayload::ApprovalRequested {
                approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
                call_id: CallId::from("call_1"),
                detail: servo_agent_plugin_sdk::Escalation::new(
                    Some(1),
                    vec![servo_agent_plugin_sdk::Denial::new(
                        "file-write-create",
                        "/opt/private/a",
                    )],
                    None,
                ),
            },
        );
        handle.observe(
            &session(),
            &EventPayload::ApprovalResolved {
                approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
                decision: servo_agent_plugin_sdk::ApprovalDecision::Deny,
                by: servo_agent_plugin_sdk::ApprovalBy::Policy,
            },
        );

        let text = read_log(&log);
        assert!(text.contains("approval.requested"), "{text}");
        assert!(text.contains(r#"kind="sandbox.escalation""#), "{text}");
        assert!(text.contains("approval.resolved"), "{text}");
        assert!(text.contains(r#"decision="deny""#), "{text}");
        assert!(text.contains(r#"by="policy""#), "{text}");
        assert_eq!(text.contains("/opt/private/a"), include_content, "{text}");
    }
}

#[test]
fn questions_are_logged_with_their_text_optional_and_never_an_answer() {
    for include_content in [false, true] {
        let (_dir, _clock, log, handle) = setup(LogLevel::Info, include_content, 0);
        handle.observe(
            &session(),
            &EventPayload::QuestionRequested {
                question_id: servo_agent_plugin_sdk::QuestionId::from("q_1"),
                call_id: CallId::from("call_1"),
                question: "which environment?".to_owned(),
                title: Some("Environment".to_owned()),
                choices: vec!["Staging".to_owned(), "Production".to_owned()],
                multiple: true,
                allow_blank: false,
                own_words: false,
                look: servo_agent_plugin_sdk::QuestionLook::default(),
                page: None,
                agent: None,
                steps: Vec::new(),
                later: false,
            },
        );
        handle.observe(
            &session(),
            &EventPayload::QuestionResolved {
                question_id: servo_agent_plugin_sdk::QuestionId::from("q_1"),
                outcome: servo_agent_plugin_sdk::QuestionOutcome::Answered,
                said: None,
            },
        );

        let text = read_log(&log);
        assert!(text.contains("question.requested"), "{text}");
        assert!(text.contains(r#"question_id="q_1""#), "{text}");
        assert!(text.contains("question.resolved"), "{text}");
        assert!(text.contains(r#"outcome="answered""#), "{text}");
        assert!(text.contains("multiple=true"), "{text}");
        for content in ["which environment?", "Environment", "Staging", "Production"] {
            assert_eq!(text.contains(content), include_content, "{content}: {text}");
        }
        assert!(!text.contains("answer="), "{text}");
    }
}

/// A command a person ran is logged like a model's: that it started and how it
/// ended always, what was typed and what it printed only when content is
/// wanted, and the live output never.
#[test]
fn a_persons_command_is_logged_without_its_text_unless_content_is_wanted() {
    for include_content in [false, true] {
        let (_dir, _clock, log, handle) = setup(LogLevel::Info, include_content, 0);
        handle.observe(
            &session(),
            &EventPayload::ShellStarted {
                shell_id: CallId::from("shell_1"),
                command: "cat private.txt".to_owned(),
                timeout_s: 120,
            },
        );
        handle.observe(
            &session(),
            &EventPayload::Transient(TransientPayload::ShellOutput {
                shell_id: CallId::from("shell_1"),
                data: "live chunk".to_owned(),
            }),
        );
        handle.observe(
            &session(),
            &EventPayload::ShellFinished {
                shell_id: CallId::from("shell_1"),
                msg_id: MsgId::from("msg_2"),
                command: "cat private.txt".to_owned(),
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(
                    9,
                    "secret contents".to_owned(),
                )
                .with_exit_code(Some(2))
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(false)
                .with_output_path(None)
                .with_output_bytes(15)
                .with_output_lines(1)
                .with_binary(false),
            },
        );

        let text = read_log(&log);
        assert!(text.contains("shell.started"), "{text}");
        assert!(text.contains(r#"shell_id="shell_1""#), "{text}");
        assert!(text.contains("shell.finished"), "{text}");
        assert!(text.contains("exit_code=2"), "{text}");
        assert!(
            !text.contains("live chunk"),
            "live output is not logged: {text}"
        );
        assert_eq!(text.contains("cat private.txt"), include_content, "{text}");
        assert_eq!(text.contains("secret contents"), include_content, "{text}");
    }
}

/// A command a person ran that failed is an error line, the way a model's is.
#[test]
fn a_persons_command_that_failed_is_logged_as_an_error() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Error, false, 0);
    for (exit_code, interrupted) in [(Some(0), false), (Some(1), false), (None, true)] {
        handle.observe(
            &session(),
            &EventPayload::ShellFinished {
                shell_id: CallId::from("shell_1"),
                msg_id: MsgId::from("msg_2"),
                command: "x".to_owned(),
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1, String::new())
                    .with_exit_code(exit_code)
                    .with_signal(None)
                    .with_timed_out(false)
                    .with_interrupted(interrupted)
                    .with_output_path(None)
                    .with_output_bytes(0)
                    .with_output_lines(0)
                    .with_binary(false),
            },
        );
    }
    let text = read_log(&log);
    assert_eq!(
        text.matches("shell.finished").count(),
        2,
        "a clean exit is below the error level and the other two are not: {text}"
    );
}

fn log_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("logs").join("servo.log")
}

/// The active file once the writer has caught up.
fn read_log(log: &LocalLog) -> String {
    log.flush();
    fs::read_to_string(&log.inner.sink.active).unwrap_or_default()
}

fn lines(log: &LocalLog) -> Vec<String> {
    read_log(log).lines().map(str::to_owned).collect()
}

/// Write one line as the writer thread does, on this thread.
fn append(log: &LocalLog, line: &str) -> bool {
    let sink = &log.inner.sink;
    sink.append((sink.now)(), line)
}

/// A resumed session settling a descendant's group names the descendant in its
/// own log line, under a key of its own: `session_id` on every line is the
/// session that wrote it, and a second one would hide or repeat that.
#[test]
fn a_descendants_reaped_command_names_the_descendant_beside_the_writer() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::CommandReaped {
            pid: 42,
            outcome: ReapOutcome::Stopped,
            reason: None,
            session_id: Some(SessionId::from("ses_child")),
        },
    );
    let text = read_log(&log);
    assert!(text.contains("command.reaped"), "{text}");
    assert!(text.contains("descendant_id=\"ses_child\""), "{text}");
    assert_eq!(text.matches("session_id=").count(), 1, "{text}");
    assert!(text.contains("session_id=\"ses_test\""), "{text}");
}

/// The session's own command logs as it did before the record could name a
/// session: no attribute for a descendant that is not there.
#[test]
fn a_sessions_own_reaped_command_logs_no_descendant() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    handle.observe(&session(), &stopped_reap());
    let text = read_log(&log);
    assert!(text.contains("command.reaped"), "{text}");
    assert!(!text.contains("descendant_id"), "{text}");
}

#[test]
fn level_threshold_filters_each_event_class() {
    for (level, expected) in [
        (LogLevel::Error, vec!["plugin.error"]),
        (LogLevel::Warn, vec!["warning", "plugin.error"]),
        (
            LogLevel::Info,
            vec!["tool.started", "warning", "plugin.error"],
        ),
        (
            LogLevel::Debug,
            vec!["tool.started", "warning", "command.reaped", "plugin.error"],
        ),
        (
            LogLevel::Trace,
            vec!["tool.started", "warning", "command.reaped", "plugin.error"],
        ),
    ] {
        let (_dir, _clock, log, handle) = setup(level, false, 1_780_000_000);
        handle.observe(&session(), &tool_started("list", "ls"));
        handle.observe(&session(), &warning("slow"));
        handle.observe(&session(), &stopped_reap());
        handle.observe(&session(), &plugin_error());
        let records = lines(&log);
        let names: Vec<&str> = records
            .iter()
            .map(|line| line.split(' ').nth(2).expect("name"))
            .collect();
        assert_eq!(names, expected, "at {level:?}");
    }
}

#[test]
fn off_writes_nothing_and_creates_no_directory() {
    let (dir, _clock, _log, handle) = setup(LogLevel::Off, true, 1_780_000_000);
    handle.observe(&session(), &plugin_error());
    handle.hook_started(&session(), HookPoint::ToolBefore, "guard");
    handle.hook_finished(
        &session(),
        HookPoint::ToolBefore,
        "guard",
        "continue",
        true,
        Some("bad"),
    );
    assert!(!dir.path().join("logs").exists());
    assert_eq!(handle.level(), LogLevel::Off);
    assert!(handle.include_content());
}

/// A process that has no terminal has nowhere else to say where it panicked. What the
/// panic said can quote anything, so only the place is written.
#[test]
fn a_panic_is_written_as_the_place_it_happened_at() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Error, true, 1_780_000_000);
    handle.panicked(&session(), "core/src/actor.rs:12:3");
    let lines = lines(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("ERROR process.panicked at=\"core/src/actor.rs:12:3\" session_id="),
        "{lines:?}"
    );

    let (dir, _clock, _log, handle) = setup(LogLevel::Off, true, 1_780_000_000);
    handle.panicked(&session(), "core/src/actor.rs:12:3");
    assert!(!dir.path().join("logs").exists());
}

fn endpoint_credentials() -> servo_agent_plugin_sdk::EndpointSecrets {
    let mut headers = std::collections::BTreeMap::new();
    headers.insert("x-auth".to_owned(), "endpoint-header-secret".to_owned());
    let extra_body = serde_json::json!({
        "wrapper": {"auth": {"token": "endpoint-body-secret"}}
    })
    .as_object()
    .expect("object")
    .clone();
    let endpoint = servo_agent_plugin_sdk::ProviderEndpoint::new("chat_completions").with_base_url(Some(
                "https://alice:endpoint-url-password@gateway.test/v1?api-key=endpoint-query-secret#endpoint-fragment-secret"
                    .to_owned(),
            )).with_api_key(Some("sk-endpoint-api-key".to_owned())).with_extra_body(extra_body).with_headers(headers);
    servo_agent_plugin_sdk::EndpointSecrets::from_endpoint(&endpoint)
}

#[test]
fn endpoint_derived_secrets_are_redacted_from_logs() {
    let secrets = endpoint_credentials();
    let (_dir, _clock, log, _) = setup(LogLevel::Debug, true, 1_780_000_000);
    let handle = log.session(LogLevel::Debug, true, secrets.values().to_vec());
    handle.observe(
        &session(),
        &warning(&format!("credentials: {}", secrets.values().join(" "))),
    );
    handle.observe(
            &session(),
            &tool_started(
                "leak",
                "curl 'https://alice:endpoint-url-password@gateway.test/v1?api-key=endpoint-query-secret'",
            ),
        );
    let text = read_log(&log);
    assert!(text.contains("warning"), "{text}");
    assert!(text.contains("tool.started"), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
    for secret in secrets.values() {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
}

#[test]
fn every_record_is_one_escaped_redacted_line() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, true, 1_780_000_000);
    let secret = "token-123-secret";
    let handle = handle.log.session(
        handle.level(),
        handle.include_content(),
        vec![secret.to_owned()],
    );
    handle.observe(
        &session(),
        &tool_started(
            "quote \" backslash \\ newline \n tab \t bell \u{7}",
            &format!("curl https://example.test/?key={secret}"),
        ),
    );
    handle.observe(&session(), &warning("line one\nline two"));
    let lines = lines(&log);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("tool.started"))
            .count(),
        1
    );
    assert_eq!(
        lines.iter().filter(|line| line.contains("warning")).count(),
        1
    );
    assert!(
        lines[0].contains(r#"description="quote \" backslash \\ newline \n tab \t bell \u{7}""#),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains("command=\"curl [redacted]\""),
        "{}",
        lines[0]
    );
    assert!(!read_log(&log).contains(secret));
    assert!(
        lines[1].contains(r#"message="line one\nline two""#),
        "{}",
        lines[1]
    );
    assert!(!lines[0].contains('\u{7}'));
    assert!(
        lines[0].starts_with("2026-05-28T20:26:40.000Z"),
        "{}",
        lines[0]
    );
}

#[test]
fn content_fields_stay_out_without_opt_in() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let handle = handle
        .log
        .session(LogLevel::Debug, false, vec!["top-secret".to_owned()]);
    handle.observe(
        &session(),
        &tool_started("sensitive description", "echo top-secret"),
    );
    handle.observe(&session(), &warning("sensitive warning"));
    handle.observe(
        &session(),
        &EventPayload::TurnFinished {
            turn_id: TurnId::from("turn_1"),
            reason: TurnReason::Stopped,
            stopped_by: Some(StoppedBy::new("guard".to_owned(), "because".to_owned())),
        },
    );
    let text = read_log(&log);
    assert!(text.contains("tool.started"), "{text}");
    assert!(text.contains("plugin=\"guard\""), "{text}");
    assert!(
        !text.contains("reason="),
        "turn reason should be absent: {text}"
    );
    for hidden in [
        "sensitive description",
        "top-secret",
        "sensitive warning",
        "because",
    ] {
        assert!(!text.contains(hidden), "leaked {hidden}: {text}");
    }
}

#[test]
fn transient_deltas_and_tool_output_are_ignored() {
    let (dir, _clock, log, handle) = setup(LogLevel::Trace, true, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::Transient(TransientPayload::ModelDelta {
            req_id: ReqId::from("req_1"),
            block: None,
            reasoning: Some("think".to_owned()),
            text: Some("hello".to_owned()),
            tool_call_delta: None,
            opaque: None,
        }),
    );
    handle.observe(
        &session(),
        &EventPayload::Transient(TransientPayload::ToolOutput {
            call_id: CallId::from("call_1"),
            data: "chunk".to_owned(),
        }),
    );
    assert!(!log_path(&dir).exists());
    assert!(lines(&log).is_empty());
}

#[test]
fn model_response_and_user_message_respect_content_opt_in() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    let response = EventPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = Some("private thought".to_owned())
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = "private answer".to_owned();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (vec![ToolCall::new(
                    CallId::from("call_1"),
                    "bash".to_owned(),
                    "{}".to_owned(),
                )])
                .into_iter()
                .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        thought_ms: Some(12),
        finish_reason: servo_agent_plugin_sdk::FinishReason::new("stop"),
        usage: Usage::new(10, 5, Some(2), None),
        latency_ms: 20,
        reply_blob: Some(BlobRef::new("blob_1")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    };
    let user = EventPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_0"),
        content: vec![ContentPart::Text {
            text: "private prompt".to_owned(),
        }],
        steered: false,
        queue_id: None,
    };
    let developer = EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg_2"),
        content: "private wake".to_owned(),
        trigger: Some(servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
        steered: false,
        quiet: false,
    };
    handle.observe(&session(), &response);
    handle.observe(&session(), &user);
    handle.observe(&session(), &developer);
    let text = read_log(&log);
    assert!(text.contains("tool_call_count=1"), "{text}");
    assert!(text.contains("parts=1"), "{text}");
    assert!(text.contains("cached_tokens=2"), "{text}");
    assert!(text.contains("thought_ms=12"), "{text}");
    for hidden in [
        "private answer",
        "private thought",
        "private prompt",
        "private wake",
        "tool_calls=",
    ] {
        assert!(!text.contains(hidden), "leaked {hidden}: {text}");
    }

    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    let developer = EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg_2"),
        content: "private wake".to_owned(),
        trigger: Some(servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
        steered: false,
        quiet: false,
    };
    handle.observe(&session(), &response);
    handle.observe(&session(), &user);
    handle.observe(&session(), &developer);
    let text = read_log(&log);
    assert!(text.contains("text=\"private answer\""), "{text}");
    assert!(text.contains("content=\"private wake\""), "{text}");
    assert!(text.contains("reasoning=\"private thought\""), "{text}");
    assert!(text.contains("content=\"private prompt\""), "{text}");
    assert!(text.contains("calls="), "{text}");
}

#[test]
fn a_rename_is_logged_as_a_length_unless_content_is_allowed() {
    let renamed = EventPayload::SessionRenamed {
        title: "private name".to_owned(),
        generated: false,
    };
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    handle.observe(&session(), &renamed);
    let text = read_log(&log);
    assert!(text.contains("session.renamed"), "{text}");
    assert!(text.contains("chars=12"), "{text}");
    assert!(!text.contains("private name"), "leaked the name: {text}");

    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    handle.observe(&session(), &renamed);
    assert!(read_log(&log).contains("title=\"private name\""));
}

#[test]
fn session_event_never_records_cwd_or_prompt_blobs() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::SessionCreated {
            system_prompt_layout: None,
            schema_version: 1,
            session_id: SessionId::from("ses_1"),
            parent_id: None,
            depth: 0,
            cwd: "/private/workspace".to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "openai".to_owned(),
            executor: "local".to_owned(),
            servo_version: "0.1.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
            system_prompt_blob: BlobRef::new("blob_prompt"),
            reasoning_effort: None,
            forked_from: None,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            chat: false,
        },
    );
    let text = read_log(&log);
    assert!(text.contains("session.created"), "{text}");
    assert!(text.contains("session_id=\"ses_1\""), "{text}");
    assert_eq!(text.matches("session_id=").count(), 1, "{text}");
    assert!(!text.contains("/private/workspace"), "{text}");
    assert!(!text.contains("blob_prompt"), "{text}");
}

#[test]
fn reasoning_events_record_the_effort_they_use() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    let high = servo_agent_plugin_sdk::ReasoningEffort::parse("high").unwrap();
    let low = servo_agent_plugin_sdk::ReasoningEffort::parse("low").unwrap();
    handle.observe(
        &session(),
        &EventPayload::SessionCreated {
            system_prompt_layout: None,
            schema_version: 1,
            session_id: SessionId::from("ses_1"),
            parent_id: None,
            depth: 0,
            cwd: "/work".to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "local".to_owned(),
            servo_version: "0.1.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: Some(high.clone()),
            forked_from: None,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            chat: false,
        },
    );
    handle.observe(
        &session(),
        &EventPayload::SessionResumed {
            system_prompt_layout: None,
            schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
            recovered_events: 1,
            dropped_bytes: 0,
            servo_version: "0.1.0".to_owned(),
            system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            model: None,
            provider: None,
            reasoning_effort: Some(low.clone()),
            executor: None,
        },
    );
    handle.observe(
        &session(),
        &EventPayload::ModelRequest {
            shared_prompt: None,
            cache_ttl: None,
            cache_key: None,
            max_output_tokens: None,
            thinking_digest: None,
            turn_id: TurnId::from("turn_1"),
            req_id: ReqId::from("req_1"),
            attempt: 1,
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            encoder_version: 4,
            model: "gpt-5".to_owned(),
            reasoning_effort: Some(low.clone()),
            message_ids: vec![MsgId::from("msg_1")],
            message_count: 0,
            message_ids_hash: 0,
            context_policy: None,
            context_edits: 0,
            messages_blob: None,
            tools_blob: None,
            params: serde_json::Map::new(),
            system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
            body_sha256: Sha256Hex::new("b".repeat(64)),
            body_len: 12,
            cache_markers: false,
            dialect: Default::default(),
        },
    );
    handle.observe(
        &session(),
        &EventPayload::ReasoningChanged {
            reasoning_effort: Some(high),
        },
    );
    handle.observe(
        &session(),
        &EventPayload::ReasoningChanged {
            reasoning_effort: None,
        },
    );
    let text = read_log(&log);
    assert!(text.contains("session.created"), "{text}");
    assert!(text.contains("session.resumed"), "{text}");
    assert!(text.contains("model.request"), "{text}");
    assert!(text.contains("reasoning.changed"), "{text}");
    assert!(
        text.matches("reasoning_effort=\"high\"").count() >= 2,
        "{text}"
    );
    assert_eq!(
        text.matches("reasoning_effort=\"low\"").count(),
        2,
        "{text}"
    );
}

/// An edit is logged by what it did and how many messages it named: the
/// summary text is conversation content and stays out of the diagnostic log.
#[test]
fn a_context_edit_is_logged_without_its_summary() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::ContextEdit {
            edit: servo_agent_plugin_sdk::ContextEdit::new(
                servo_agent_plugin_sdk::ContextOp::Summarize,
                vec![MsgId::from("msg_1"), MsgId::from("msg_2")],
                Some("the password is hunter2".to_owned()),
            ),
        },
    );
    let text = read_log(&log);
    assert!(text.contains("context.edit"), "{text}");
    assert!(text.contains("op=\"summarize\""), "{text}");
    assert!(text.contains("message_count=2"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
}

#[test]
fn a_reload_that_withdraws_the_effort_says_so_in_the_log() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::SessionReloaded {
            system_prompt_layout: None,
            system_prompt_sha256: Sha256Hex::new("a".repeat(64)),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            plugins: Vec::new(),
            api: None,
            executor: None,
            reasoning_effort_cleared: true,
        },
    );
    let text = read_log(&log);
    assert!(text.contains("reasoning_effort_cleared=true"), "{text}");
}

#[test]
fn local_date_rotation_moves_the_active_file_to_an_archive() {
    let (dir, clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let first_day = local_date((clock.0.lock().expect("clock")).to_owned());
    handle.observe(&session(), &warning("first"));
    clock.advance(86_400);
    let second_day = local_date((clock.0.lock().expect("clock")).to_owned());
    assert_ne!(first_day, second_day);
    handle.observe(&session(), &warning("second"));
    log.flush();
    let archive = dir
        .path()
        .join("logs")
        .join(format!("servo.log.{first_day}"));
    assert!(archive.exists(), "missing archive {archive:?}");
    let archived = fs::read_to_string(&archive).expect("archive");
    assert!(
        archived.starts_with("2026-05-28T20:26:40.000Z"),
        "{archived:?}"
    );
    assert_eq!(lines(&log).len(), 1);
    assert!(
        read_log(&log).starts_with("2026-05-29T20:26:40.000Z"),
        "{:?}",
        read_log(&log)
    );
}

#[test]
fn rotation_appends_into_an_existing_archive_of_the_same_day() {
    let (dir, clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let first_day = local_date((clock.0.lock().expect("clock")).to_owned());
    handle.observe(&session(), &warning("one"));
    log.flush();
    clock.advance(86_400);
    let archive = dir
        .path()
        .join("logs")
        .join(format!("servo.log.{first_day}"));
    fs::write(&archive, "earlier\n").expect("seed archive");
    handle.observe(&session(), &warning("two"));
    log.flush();
    let archived = fs::read_to_string(&archive).expect("archive");
    assert!(archived.starts_with("earlier\n"), "{archived:?}");
    assert!(
        archived.contains("2026-05-28T20:26:40.000Z"),
        "{archived:?}"
    );
    assert!(
        read_log(&log).starts_with("2026-05-29T20:26:40.000Z"),
        "{:?}",
        read_log(&log)
    );
}

/// A file of `len` bytes that takes no space.
fn sized(path: &std::path::Path, len: u64) {
    let file = fs::File::create(path).expect("a file");
    file.set_len(len).expect("its length");
}

#[test]
fn a_full_file_makes_room_and_all_of_them_stay_within_the_limit() {
    let (dir, clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let today = local_date((clock.0.lock().expect("clock")).to_owned());
    let logs = dir.path().join("logs");
    handle.observe(&session(), &warning("first"));
    log.flush();
    let of_today = logs.join(format!("servo.log.{today}"));
    let older = logs.join("servo.log.2026-01-02");
    sized(&of_today, FILE_LIMIT / 2);
    sized(&older, FILE_LIMIT / 2);
    sized(&log.status().path, FILE_LIMIT);

    clock.advance(1);
    handle.observe(&session(), &warning("second"));
    log.flush();

    assert_eq!(lines(&log).len(), 1, "a new file was begun");
    let archived = fs::metadata(&of_today).expect("the full one").len();
    assert_eq!(
        archived, FILE_LIMIT,
        "in place of the earlier part of the day"
    );
    assert!(!older.exists(), "there is no room for it");

    // Midnight comes, and the two parts of the day do not fit in one file.
    clock.advance(86_400);
    handle.observe(&session(), &warning("third"));
    log.flush();
    let archived = fs::read_to_string(&of_today).expect("the day");
    assert!(
        archived.starts_with("2026-05-28T20:26:41.000Z"),
        "the newest part stays: {archived:?}"
    );
    assert_eq!(archived.lines().count(), 1);
}

#[test]
fn retention_keeps_six_newest_archives_and_ignores_other_files() {
    let dir = tempfile::tempdir().expect("temp");
    let logs = dir.path().join("logs");
    fs::create_dir_all(&logs).expect("mkdir");
    for day in 1..=8 {
        fs::write(logs.join(format!("servo.log.2026-01-{day:02}")), "old\n").expect("seed");
    }
    fs::write(logs.join("servo.log.keep-me"), "keep\n").expect("unrelated archive");
    fs::write(logs.join("other.log"), "keep\n").expect("unrelated file");
    let clock = FakeClock::new(1_780_000_000);
    let log = LocalLog::with_clock(dir.path(), clock.getter());
    let handle = log.session(LogLevel::Info, false, Vec::new());
    handle.observe(&session(), &warning("now"));
    log.flush();
    let mut archives: Vec<String> = fs::read_dir(&logs)
        .expect("read")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name != "servo.log"
                && name != ".servo.log.lock"
                && name != "servo.log.keep-me"
                && name != "other.log"
        })
        .collect();
    archives.sort();
    assert_eq!(archives.len(), KEPT_ARCHIVES, "{archives:?}");
    assert!(logs.join("servo.log.2026-01-08").exists());
    assert!(!logs.join("servo.log.2026-01-01").exists());
    assert!(!logs.join("servo.log.2026-01-02").exists());
    assert!(logs.join("servo.log.keep-me").exists());
    assert!(logs.join("other.log").exists());
}

#[test]
fn status_reports_active_path_size_and_next_midnight() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    let before = log.status();
    assert_eq!(before.path, log_path(&dir));
    assert_eq!(before.size_bytes, 0);
    assert!(
        before.next_rotation_at.ends_with('Z'),
        "{}",
        before.next_rotation_at
    );
    assert!(before.next_rotation_at.contains('T'));
    handle.observe(&session(), &warning("one"));
    log.flush();
    let after = log.status();
    assert_eq!(after.size_bytes as usize, read_log(&log).len());
}

#[test]
fn directory_and_lock_are_private() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    assert!(log.initialize());
    handle.observe(&session(), &warning("one"));
    log.flush();
    let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&dir.path().join("logs")), 0o700);
    assert_eq!(
        mode(&dir.path().join("logs").join(".servo.log.lock")),
        0o600
    );
    assert_eq!(mode(&log_path(&dir)), 0o600);
}

#[test]
fn failed_initialization_reports_one_shutdown_warning_for_the_process() {
    let dir = tempfile::tempdir().expect("temp");
    let home = dir.path().join("not-a-directory");
    fs::write(&home, "file").expect("write blocker");
    let log = LocalLog::at(&home);
    assert!(!log.initialize());
    let session_a = SessionId::from("ses_a");
    let session_b = SessionId::from("ses_b");
    let handle = log.session(LogLevel::Info, true, Vec::new());
    assert!(handle.warning().claim(&session_a));
    assert!(!handle.warning().claim(&session_b));
    assert_eq!(
        log.take_shutdown_warning(),
        None,
        "a claimed warning must not also print at shutdown"
    );
    handle.warning().settle(&session_a, true);
    assert_eq!(log.take_shutdown_warning(), None);
    assert!(!handle.warning().claim(&session_b));
}

#[test]
fn mid_run_write_failure_pauses_the_sink_and_warns_once() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    assert!(log.initialize());
    let logs = dir.path().join("logs");
    fs::remove_dir_all(&logs).expect("rm logs");
    fs::write(&logs, "blocker").expect("block logs dir");
    handle.observe(&session(), &warning("one"));
    assert!(logs.is_file(), "a file replaced the directory");
    assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
    assert_eq!(log.take_shutdown_warning(), None);
    let status = log.status();
    assert_eq!(status.size_bytes, 0);
    assert!(!log.initialize());
}

#[test]
fn a_rotation_by_another_process_does_not_rotate_the_new_active_file() {
    let dir = tempfile::tempdir().expect("temp");
    let home = dir.path();
    let now = SystemTime::now();
    let day_one = now.duration_since(UNIX_EPOCH).expect("epoch").as_secs();
    let clock_a = FakeClock::new(day_one);
    let clock_b = FakeClock::new(day_one);
    let log_a = LocalLog::with_clock(home, clock_a.getter());
    let log_b = LocalLog::with_clock(home, clock_b.getter());
    assert!(log_a.initialize());
    assert!(log_b.initialize());
    assert!(append(&log_a, "a day one"));
    assert!(append(&log_b, "b day one"));
    let first_day = local_date(clock_a.current());
    let second_day_time = now + Duration::from_secs(86_400);
    assert_ne!(local_date(now), local_date(second_day_time));
    clock_a.set(day_one + 86_400);
    clock_b.set(day_one + 86_400);
    assert!(append(&log_a, "a day two"));
    let active = home.join("logs").join("servo.log");
    fs::File::options()
        .write(true)
        .open(&active)
        .expect("active")
        .set_modified(second_day_time)
        .expect("mtime");
    assert!(append(&log_b, "b day two"));
    let archive = fs::read_to_string(home.join("logs").join(format!("servo.log.{first_day}")))
        .expect("archive");
    assert_eq!(archive.lines().count(), 2, "{archive}");
    assert!(!archive.contains("day two"), "{archive}");
    let current = fs::read_to_string(&active).expect("active");
    assert_eq!(current.lines().count(), 2, "{current}");
    assert!(current.contains("a day two"), "{current}");
    assert!(current.contains("b day two"), "{current}");
}

#[test]
fn an_active_file_that_cannot_be_opened_pauses_the_sink_and_warns_once() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    assert!(log.initialize());
    let active = dir.path().join("logs").join("servo.log");
    fs::create_dir_all(&active).expect("block active file");
    handle.observe(&session(), &warning("one"));
    assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
    assert_eq!(log.take_shutdown_warning(), None);
    assert_eq!(log.status().size_bytes, 0);
    handle.observe(&session(), &warning("two"));
    assert_eq!(log.take_shutdown_warning(), None);
}

#[test]
fn concurrent_writers_append_every_line_once() {
    let dir = tempfile::tempdir().expect("temp");
    let home = dir.path();
    assert!(LocalLog::at(home).initialize());
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let home = home.to_path_buf();
            scope.spawn(move || {
                let mut log = LocalLog::at(&home);
                for seq in 0..40 {
                    let line = format!("thread={thread} seq={seq}");
                    // On a busy machine one writer can wait too long for the lock. Such a
                    // line was not written, and a new handle does not wait out the pause.
                    let written = (0..50).any(|_| {
                        append(&log, &line) || {
                            log = LocalLog::at(&home);
                            false
                        }
                    });
                    assert!(written, "{line}");
                }
            });
        }
    });
    let text = fs::read_to_string(home.join("logs").join("servo.log")).expect("log");
    let lines: std::collections::BTreeSet<&str> = text.lines().collect();
    assert_eq!(lines.len(), 160, "every line is present once");
    assert_eq!(text.lines().count(), 160, "no line is duplicated");
}

#[test]
fn hook_spans_write_boundaries_and_gate_their_reason() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    handle.hook_started(&session(), HookPoint::ToolBefore, "guard");
    handle.hook_finished(
        &session(),
        HookPoint::ToolBefore,
        "guard",
        "continue",
        false,
        Some("secret reason"),
    );
    handle.hook_finished(
        &session(),
        HookPoint::ToolAfter,
        "guard",
        "panic",
        true,
        Some("secret failure"),
    );
    let text = read_log(&log);
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(
        text.contains("hook.started hook.point=\"tool_before\" plugin=\"guard\""),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|line| line.contains("DEBUG hook.finished")
                && line.contains("outcome=\"continue\"")),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|line| line.contains("ERROR hook.finished") && line.contains("failed=true")),
        "{text}"
    );
    assert!(!text.contains("secret"), "{text}");

    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, true, 1_780_000_000);
    handle.hook_finished(
        &session(),
        HookPoint::ToolBefore,
        "guard",
        "continue",
        false,
        Some("because"),
    );
    let text = read_log(&log);
    assert!(text.contains("reason=\"because\""), "{text}");
    assert!(!text.contains("failed=true"));
}

#[test]
fn every_event_and_hook_line_carries_the_session_id() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let first = SessionId::from("ses_first");
    let second = SessionId::from("ses_second");
    handle.observe(&first, &warning("one"));
    handle.observe(&second, &warning("two"));
    handle.hook_started(&first, HookPoint::ToolBefore, "guard");
    handle.hook_finished(
        &first,
        HookPoint::ToolBefore,
        "guard",
        "continue",
        false,
        None,
    );
    let records = lines(&log);
    assert_eq!(records.len(), 4, "{records:?}");
    assert!(
        records[0].contains("session_id=\"ses_first\""),
        "{records:?}"
    );
    assert!(
        records[1].contains("session_id=\"ses_second\""),
        "{records:?}"
    );
    assert!(
        records[2].contains("session_id=\"ses_first\""),
        "{records:?}"
    );
    assert!(
        records[3].contains("session_id=\"ses_first\""),
        "{records:?}"
    );
    assert!(
        records
            .iter()
            .all(|line| line.matches("session_id=").count() == 1),
        "{records:?}"
    );
}

#[test]
fn tool_call_arguments_are_redacted_before_json_encoding() {
    let secret = "quote\"slash\\secret";
    let redactions = Redactions::new([secret]);
    let arguments = serde_json::json!({
        "outer": {
            "inner": format!("before {secret} after"),
            "count": 1,
        },
        "items": [format!("{secret}")],
    });
    let valid = ToolCall::new(
        CallId::from("call_1"),
        "bash".to_owned(),
        arguments.to_string(),
    );
    let malformed = ToolCall::new(
        CallId::from("call_2"),
        format!("tool-{secret}"),
        format!("not-json {{\"value\": \"{secret}\""),
    );
    let calls = FieldValue::ToolCalls(vec![valid, malformed]);
    let encoded = calls.json(&redactions).expect("encoded");
    assert!(!encoded.contains("secret"), "{encoded}");
    assert!(!encoded.contains("quote\\\""), "{encoded}");
    let parsed: serde_json::Value = serde_json::from_str(&encoded).expect("valid json");
    let calls = parsed.as_array().expect("calls array");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["name"], "bash");
    let inner: serde_json::Value = serde_json::from_str(
        calls[0]["arguments_raw"]
            .as_str()
            .expect("arguments string"),
    )
    .expect("inner json");
    assert_eq!(inner["outer"]["inner"], "before [redacted] after");
    assert_eq!(inner["outer"]["count"], 1);
    assert_eq!(inner["items"][0], "[redacted]");
    assert_eq!(calls[1]["name"], "tool-[redacted]");
    assert_eq!(
        calls[1]["arguments_raw"]
            .as_str()
            .expect("fallback is a string"),
        "[unparseable]"
    );
}

#[test]
fn model_response_arguments_do_not_leak_escaped_secrets() {
    let secret = "arg\"quote\\slash-secret";
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    let handle = handle
        .log
        .session(LogLevel::Info, true, vec![secret.to_owned()]);
    let arguments = serde_json::json!({"nested": {"value": format!("x={secret}")}}).to_string();
    let response = model_response(
        vec![ToolCall::new(
            CallId::from("call_1"),
            "bash".to_owned(),
            arguments,
        )],
        "tool_calls",
        false,
    );
    handle.observe(&session(), &response);
    let text = read_log(&log);
    assert!(text.contains("calls="), "{text}");
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains("slash"), "{text}");
}

#[test]
fn tool_call_arguments_redact_unconfigured_named_credentials() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    let response = model_response(
        vec![ToolCall::new(
            CallId::from("call_1"),
            "bash".to_owned(),
            r#"{"command":"true","password":"strawberry-747"}"#.to_owned(),
        )],
        "tool_calls",
        false,
    );
    handle.observe(&session(), &response);
    let text = read_log(&log);
    assert!(text.contains("[redacted]"), "{text}");
    assert!(!text.contains("strawberry-747"), "{text}");
}

#[test]
fn command_argv_is_redacted_before_json_encoding() {
    let secret = "arg\"quote\\slash-secret";
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    let handle = handle
        .log
        .session(LogLevel::Info, true, vec![secret.to_owned()]);
    handle.observe(
        &session(),
        &EventPayload::CommandInvoked {
            call_id: Some(CallId::from("call_1")),
            invocation_id: InvocationId::from("inv_1"),
            name: "run".to_owned(),
            argv: vec![
                "echo".to_owned(),
                format!("prefix={secret}"),
                "plain".to_owned(),
            ],
        },
    );
    let text = read_log(&log);
    assert!(text.contains("argv="), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains("slash"), "{text}");
}

#[test]
fn failure_responses_are_logged_at_error_or_warn() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Warn, false, 1_780_000_000);
    let interrupted = model_response(Vec::new(), "stop", true);
    let error = model_response(Vec::new(), "error", false);
    handle.observe(&session(), &interrupted);
    handle.observe(&session(), &error);
    let records = lines(&log);
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(records[0].contains("WARN model.response"), "{records:?}");
    assert!(records[1].contains("ERROR model.response"), "{records:?}");

    let (_dir, _clock, log, handle) = setup(LogLevel::Error, false, 1_780_000_000);
    handle.observe(&session(), &interrupted);
    handle.observe(&session(), &error);
    let records = lines(&log);
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].contains("ERROR model.response"), "{records:?}");
}

#[test]
fn failed_tool_and_command_outcomes_are_logged_as_errors() {
    let ok = tool_finished(Some(0), None, false, false);
    let (_dir, _clock, log, handle) = setup(LogLevel::Error, false, 1_780_000_000);
    for payload in [
        ok.clone(),
        tool_finished(Some(1), None, false, false),
        tool_finished(None, None, true, false),
        tool_finished(None, Some(9), false, false),
        tool_finished(None, None, false, true),
    ] {
        handle.observe(&session(), &payload);
    }
    let records = lines(&log);
    assert_eq!(records.len(), 4, "{records:?}");
    assert!(
        records
            .iter()
            .all(|line| line.contains("ERROR tool.finished")),
        "{records:?}"
    );

    let (_dir, _clock, log, handle) = setup(LogLevel::Error, false, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_1"),
            exit_code: 0,
            duration_ms: 3,
        },
    );
    handle.observe(
        &session(),
        &EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_2"),
            exit_code: 2,
            duration_ms: 3,
        },
    );
    let records = lines(&log);
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].contains("ERROR command.finished"), "{records:?}");
    assert!(
        records[0].contains("invocation_id=\"inv_2\""),
        "{records:?}"
    );

    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    handle.observe(&session(), &ok);
    handle.observe(
        &session(),
        &EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_3"),
            exit_code: 0,
            duration_ms: 3,
        },
    );
    let records = lines(&log);
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(records[0].contains("INFO tool.finished"), "{records:?}");
    assert!(records[1].contains("INFO command.finished"), "{records:?}");
}

#[test]
fn existing_directory_and_active_file_are_made_private() {
    let (dir, clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    let logs = dir.path().join("logs");
    fs::create_dir(&logs).expect("logs dir");
    fs::set_permissions(&logs, fs::Permissions::from_mode(0o755)).expect("chmod logs");
    let active = log_path(&dir);
    fs::write(&active, "").expect("seed active");
    fs::set_permissions(&active, fs::Permissions::from_mode(0o644)).expect("chmod active");
    fs::File::options()
        .write(true)
        .open(&active)
        .expect("active")
        .set_modified(clock.current())
        .expect("mtime");
    handle.observe(&session(), &warning("one"));
    log.flush();
    let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&logs), 0o700);
    assert_eq!(mode(&active), 0o600);
    assert!(read_log(&log).contains("warning"), "{}", read_log(&log));
}

#[test]
fn rotation_hardens_active_and_existing_archive_permissions() {
    let (dir, clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let first_day = local_date(clock.current());
    handle.observe(&session(), &warning("before"));
    log.flush();
    let active = log_path(&dir);
    fs::set_permissions(&active, fs::Permissions::from_mode(0o644)).expect("chmod active");
    clock.advance(86_400);
    handle.observe(&session(), &warning("after"));
    log.flush();
    let archive = dir
        .path()
        .join("logs")
        .join(format!("servo.log.{first_day}"));
    let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&archive), 0o600);
    assert_eq!(mode(&active), 0o600);

    let (dir, clock, log, handle) = setup(LogLevel::Debug, false, 1_780_000_000);
    let first_day = local_date(clock.current());
    handle.observe(&session(), &warning("one"));
    log.flush();
    let archive = dir
        .path()
        .join("logs")
        .join(format!("servo.log.{first_day}"));
    fs::write(&archive, "earlier\n").expect("seed archive");
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o644)).expect("chmod archive");
    clock.advance(86_400);
    handle.observe(&session(), &warning("two"));
    log.flush();
    assert_eq!(mode(&archive), 0o600);
    assert_eq!(mode(&log_path(&dir)), 0o600);
    let archived = fs::read_to_string(&archive).expect("archive");
    assert!(archived.contains("warning code=\"w\""), "{archived:?}");
}

#[test]
fn a_held_lock_pauses_the_sink_without_blocking_and_warns_once() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    assert!(log.initialize());
    let lock_path = dir.path().join("logs").join(".servo.log.lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("lock file");
    let _held =
        nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusive).expect("hold lock");
    let started = std::time::Instant::now();
    handle.observe(&session(), &warning("blocked"));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "lock wait must be bounded"
    );
    assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
    handle.observe(&session(), &warning("after"));
    assert_eq!(log.take_shutdown_warning(), None);
    assert!(!log_path(&dir).exists());
}
/// Hook outcomes, a hook-made approval, and MCP elicitation have fixed
/// log lines: the event, the actor, and the optional reason or message.
#[test]
fn hook_approval_and_elicitation_log_lines_are_pinned() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::HookCompleted {
            event: servo_agent_plugin_sdk::HookPoint::ToolBefore,
            handler: "command#0".to_owned(),
            outcome: "denied".to_owned(),
            duration_ms: 12,
            reason: Some("not this command".to_owned()),
        },
    );
    handle.observe(
        &session(),
        &EventPayload::ApprovalResolved {
            approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
            decision: servo_agent_plugin_sdk::ApprovalDecision::Deny,
            by: servo_agent_plugin_sdk::ApprovalBy::Hook,
        },
    );
    handle.observe(
        &session(),
        &EventPayload::McpElicitationRequested {
            server: "fixture".to_owned(),
            request_id: "answer".to_owned(),
            mode: "form".to_owned(),
            message: "Need your name".to_owned(),
        },
    );
    handle.observe(
        &session(),
        &EventPayload::McpElicitationResolved {
            server: "fixture".to_owned(),
            request_id: "answer".to_owned(),
            mode: "form".to_owned(),
            action: "decline".to_owned(),
            source: "policy".to_owned(),
            reason: Some("no_owner".to_owned()),
        },
    );
    insta::assert_snapshot!(read_log(&log));
}

/// Without content the log keeps the shape and drops the handler's reason
/// and the server's message.
#[test]
fn hook_and_elicitation_content_is_omitted_unless_wanted() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    handle.observe(
        &session(),
        &EventPayload::HookCompleted {
            event: servo_agent_plugin_sdk::HookPoint::ToolBefore,
            handler: "command#0".to_owned(),
            outcome: "denied".to_owned(),
            duration_ms: 12,
            reason: Some("not this command".to_owned()),
        },
    );
    handle.observe(
        &session(),
        &EventPayload::McpElicitationRequested {
            server: "fixture".to_owned(),
            request_id: "answer".to_owned(),
            mode: "form".to_owned(),
            message: "Need your name".to_owned(),
        },
    );
    handle.observe(
        &session(),
        &EventPayload::McpElicitationResolved {
            server: "fixture".to_owned(),
            request_id: "answer".to_owned(),
            mode: "form".to_owned(),
            action: "decline".to_owned(),
            source: "policy".to_owned(),
            reason: Some("no_owner".to_owned()),
        },
    );
    let text = read_log(&log);
    assert!(text.contains("hook.completed"), "{text}");
    assert!(text.contains("mcp.elicitation.requested"), "{text}");
    assert!(text.contains("mcp.elicitation.resolved"), "{text}");
    assert!(!text.contains("not this command"), "{text}");
    assert!(!text.contains("Need your name"), "{text}");
    assert!(!text.contains("no_owner"), "{text}");
}

fn hold_lock(dir: &tempfile::TempDir) -> nix::fcntl::Flock<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.path().join("logs").join(".servo.log.lock"))
        .expect("lock file");
    nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusive).expect("hold lock")
}

/// Another process holding the lock for a moment costs the lines written while
/// the sink waits, not the rest of the process's log.
#[test]
fn a_lock_timeout_is_retried_after_a_pause() {
    let (dir, clock, log, handle) = setup(LogLevel::Info, true, 1_780_000_000);
    assert!(log.initialize());
    let held = hold_lock(&dir);
    handle.observe(&session(), &warning("lost-to-the-lock"));
    log.flush();
    drop(held);
    handle.observe(&session(), &warning("lost-in-the-pause"));
    log.flush();
    clock.advance(1);
    handle.observe(&session(), &warning("written-again"));

    let written = read_log(&log);
    assert!(written.contains("written-again"), "{written}");
    assert!(!written.contains("lost-to-the-lock"), "{written}");
    assert!(!written.contains("lost-in-the-pause"), "{written}");
    assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
}

/// Each failure in a row waits twice as long, up to a minute, so a broken log
/// is not retried on every line.
#[test]
fn a_pause_doubles_with_each_failure_up_to_a_minute() {
    let (dir, clock, log, _) = setup(LogLevel::Info, true, 1_780_000_000);
    assert!(log.initialize());
    let active = log_path(&dir);
    fs::create_dir_all(&active).expect("block active file");
    for pause in [1, 2, 4, 8, 16, 32, 60, 60] {
        assert!(!append(&log, "fails"), "{pause}");
        clock.advance(pause - 1);
        assert!(log.is_paused(), "still pausing one second short of {pause}");
        clock.advance(1);
        assert!(!log.is_paused(), "retries after {pause}");
    }
    fs::remove_dir(&active).expect("unblock");
    assert!(append(&log, "works"));
    // A success starts the next pause from a second again.
    fs::remove_file(&active).expect("rm");
    fs::create_dir_all(&active).expect("block again");
    assert!(!append(&log, "fails"));
    clock.advance(1);
    assert!(!log.is_paused());
}

#[test]
fn a_clock_set_back_does_not_leave_the_sink_paused() {
    let (dir, clock, log, _) = setup(LogLevel::Info, true, 1_780_000_000);
    assert!(log.initialize());
    fs::create_dir_all(log_path(&dir)).expect("block active file");
    assert!(!append(&log, "fails"));
    clock.set(1_780_000_000 - 3_600);
    assert!(!log.is_paused());
}

/// Events are observed on the thread that runs every session, so observing one
/// never waits for the file: not for another process's lock, the prune, or the
/// write.
#[test]
fn observing_an_event_does_not_wait_for_the_file() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    assert!(log.initialize());
    let held = hold_lock(&dir);

    let started = std::time::Instant::now();
    handle.observe(&session(), &warning("queued"));
    let waited = started.elapsed();
    drop(held);

    assert!(waited < LOCK_WAIT, "the caller waited {waited:?}");
}

/// A file that stops taking writes costs records, never the session's time.
#[test]
fn a_full_queue_drops_records_instead_of_waiting() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    let stall = log.inner.sink.day.lock().expect("day");

    for _ in 0..QUEUE_CAPACITY + 10 {
        handle.observe(&session(), &warning("queued"));
    }
    drop(stall);
    // `flush` gives up after `FLUSH_TIMEOUT`, as an exiting process has to, and a
    // busy machine can take longer than that over a full queue.
    let sink = &log.inner.sink;
    drop(
        sink.drained
            .wait_while(lock(&sink.queued), |queued| *queued > 0)
            .expect("the queue drains"),
    );

    let written = lines(&log).len();
    // One more than the queue holds when the writer had already taken a line.
    assert!(
        (QUEUE_CAPACITY..=QUEUE_CAPACITY + 1).contains(&written),
        "{written} lines"
    );
}

/// Keep the writer from finishing a line for a moment, from another thread.
fn stall_writer(log: &LocalLog) -> std::thread::JoinHandle<()> {
    let sink = Arc::clone(&log.inner.sink);
    let (stalled, ready) = std::sync::mpsc::channel();
    let staller = std::thread::spawn(move || {
        let _day = sink.day.lock().expect("day");
        stalled.send(()).expect("signal");
        std::thread::sleep(Duration::from_millis(50));
    });
    ready.recv().expect("stalled");
    staller
}

/// A process that ends right after its last event still has that event.
#[test]
fn dropping_the_log_writes_what_it_still_holds() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    let staller = stall_writer(&log);
    handle.observe(&session(), &warning("last"));

    drop(handle);
    drop(log);

    let written = fs::read_to_string(log_path(&dir)).unwrap_or_default();
    assert!(written.contains("warning code=\"w\""), "{written:?}");
    staller.join().expect("staller");
}

/// A failure still in the writer's hands at exit is reported, not dropped.
#[test]
fn the_shutdown_warning_waits_for_the_writer_to_fail() {
    let (dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_780_000_000);
    assert!(log.initialize());
    fs::create_dir_all(log_path(&dir)).expect("block active file");
    let staller = stall_writer(&log);

    handle.observe(&session(), &warning("fails"));

    assert_eq!(log.take_shutdown_warning(), Some(LOGGING_WARNING_MESSAGE));
    staller.join().expect("staller");
}

/// A log whose directory cannot be made, after one line failed to reach it.
fn broken_log() -> (tempfile::TempDir, LocalLog, LocalLogHandle) {
    let dir = tempfile::tempdir().expect("temp");
    let log = LocalLog::at(dir.path());
    let logs = log.status().path.parent().expect("a parent").to_path_buf();
    fs::write(&logs, "a file where the log directory should be").expect("write");
    let handle = log.session(LogLevel::Info, false, Vec::new());
    handle.observe(&session(), &warning("lost"));
    log.flush();
    (dir, log, handle)
}

#[test]
fn a_log_that_cannot_be_written_warns_exactly_one_session() {
    let (_dir, _log, handle) = broken_log();
    let (first, second) = (SessionId::from("s-1"), SessionId::from("s-2"));

    assert!(handle.warning().claim(&first));
    assert!(!handle.warning().claim(&second), "one session owns it");
    handle.warning().settle(&second, false);
    assert!(
        !handle.warning().claim(&second),
        "only the user can release it"
    );
    handle.warning().settle(&first, false);
    assert!(handle.warning().claim(&second), "released, so it moves on");
    handle.warning().settle(&second, true);
    assert!(!handle.warning().claim(&first), "it has been shown");
}

#[test]
fn a_warning_no_session_showed_is_handed_to_shutdown_once() {
    let (_dir, log, handle) = broken_log();

    assert!(log.take_shutdown_warning().is_some());
    assert!(log.take_shutdown_warning().is_none());
    assert!(!handle.warning().claim(&session()));
}

#[test]
fn a_claimed_warning_is_not_repeated_at_shutdown() {
    let (_dir, log, handle) = broken_log();

    assert!(handle.warning().claim(&session()));

    assert!(log.take_shutdown_warning().is_none());
}

#[test]
fn a_healthy_log_has_no_warning_to_claim() {
    let (_dir, _clock, log, handle) = setup(LogLevel::Info, false, 1_700_000_000);
    handle.observe(&session(), &warning("fine"));
    log.flush();

    assert!(!handle.warning().claim(&session()));
    assert!(log.take_shutdown_warning().is_none());
    assert!(format!("{log:?}").contains("logs_dir"));
}
