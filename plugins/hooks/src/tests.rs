use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};
use servo_agent_sdk::{
    COMMAND_PERMISSION_KIND, ConfigScope, ConfiguredHook, Confinement, ESCALATION_KIND,
    ExecutorInfo, HandlerCtx, HookOutcome, HookPayload, HookPoint, HostContext, NarrowRule,
    PluginConfig, ProcessExecutor, Registry, Result, SessionId, SettingsLayer,
};

use crate::{PLUGIN_ID, plugin};

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

fn registered(
    settings: Value,
    host: HostContext,
) -> servo_agent_sdk::Result<servo_agent_sdk::Contributions> {
    let mut registry = Registry::new(PLUGIN_ID);
    futures::FutureExt::now_or_never(plugin().register(
        &mut registry,
        &PluginConfig::new(object(settings)).with_host(host),
    ))
    .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

#[test]
fn manifest_is_valid() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "hooks");
    assert_eq!(manifest.hook_timeout_s, Some(600));
}

#[test]
fn command_and_http_handlers_register_in_order() {
    let contributions = registered(
        serde_json::json!({"handlers": [
            {"event": "tool_before", "type": "command", "command": "/bin/true", "args": ["--x"], "matcher": "^bash$", "timeout_s": 5},
            {"event": "permission_request", "type": "http", "url": "https://example.invalid/hook", "headers": {"Authorization": {"secret": "hooks/token"}}, "timeout_s": 10}
        ]}),
        HostContext::new(),
    )
    .expect("registers");
    let hooks = contributions.hooks();
    assert_eq!(hooks.len(), 2);
    assert_eq!(
        hooks[0].configured_hook().expect("a handler").point(),
        HookPoint::ToolBefore
    );
    assert_eq!(
        hooks[1].configured_hook().expect("a handler").point(),
        HookPoint::PermissionRequest
    );
    assert!(hooks.iter().all(|hook| hook.configured_hook().is_some()));
}

#[test]
fn bad_entries_are_refused_and_name_the_key() {
    for (settings, expected) in [
        (
            serde_json::json!({"handlers": [{"event": "nope", "type": "command", "command": "/bin/true"}]}),
            "event",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "bin/true"}]}),
            "command",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "http://example.com/x"}]}),
            "url",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "timeout_s": 0}]}),
            "timeout_s",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "matcher": "("}]}),
            "matcher",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "typo": 1}]}),
            "typo",
        ),
        (serde_json::json!({"other": []}), "other"),
        (serde_json::json!({"handlers": "nope"}), "handlers"),
        (serde_json::json!({"handlers": [42]}), "handlers[0]"),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "socket"}]}),
            "type",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command"}]}),
            "command",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "args": [1]}]}),
            "args",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "url": "https://example.com"}]}),
            "url",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "timeout_s": 601}]}),
            "timeout_s",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "timeout_s": 1.5}]}),
            "timeout_s",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "matcher": 1}]}),
            "matcher",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://example.com", "command": "/bin/true"}]}),
            "command",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://user:pw@example.com"}]}),
            "url",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "ftp://example.com"}]}),
            "url",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://example.com", "headers": []}]}),
            "headers",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://example.com", "headers": {"bad header": "x"}}]}),
            "headers",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://example.com", "headers": {"X": {"secret": 1}}}]}),
            "headers.X",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://example.com", "headers": {"X": {"secret": "a//b"}}}]}),
            "headers.X",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "http", "url": "https://example.com", "headers": {"X": {"value": "x"}}}]}),
            "headers.X",
        ),
        // A key written as `null` holds a wrong value, it is not left out.
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "timeout_s": null}]}),
            "timeout_s",
        ),
        (
            serde_json::json!({"handlers": [{"event": "tool_before", "type": "command", "command": "/bin/true", "url": null}]}),
            "only an http handler takes this field",
        ),
    ] {
        let error = registered(settings, HostContext::new()).unwrap_err();
        assert!(error.to_string().contains(expected), "{expected}: {error}");
    }
}

#[test]
fn layers_concatenate_and_untrusted_project_layers_are_skipped() {
    let user = SettingsLayer::new(
        ConfigScope::User,
        "/home/u/.servo.json",
        object(serde_json::json!({"handlers": [
            {"event": "session_start", "type": "command", "command": "/bin/true"}
        ]})),
    );
    let project = SettingsLayer::new(
        ConfigScope::Project,
        "/repo/.servo.json",
        object(serde_json::json!({"handlers": [
            {"event": "tool_before", "type": "command", "command": "/bin/true"}
        ]})),
    );
    let make = |trusted| {
        let mut registry = Registry::new(PLUGIN_ID);
        let config = PluginConfig::new(Map::new())
            .with_extension(vec![user.clone(), project.clone()])
            .with_host(HostContext::new().with_project("/repo", trusted));
        futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
            .expect("registration waits on nothing")
            .expect("registers");
        registry.into_contributions()
    };
    assert_eq!(make(false).hooks().len(), 1);
    assert_eq!(make(true).hooks().len(), 2);
}

#[test]
fn untrusted_project_layer_is_skipped_without_a_project_root() {
    let layer = SettingsLayer::new(
        ConfigScope::Project,
        "/repo/.servo.json",
        object(serde_json::json!({"handlers": [
            {"event": "tool_before", "type": "command", "command": "/bin/true"}
        ]})),
    );
    let mut registry = Registry::new(PLUGIN_ID);
    let config = PluginConfig::new(Map::new())
        .with_extension(vec![layer])
        .with_host(HostContext::new());
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .expect("skips");
    assert!(registry.into_contributions().hooks().is_empty());
}

#[test]
fn invalid_untrusted_project_layer_is_skipped() {
    let layer = SettingsLayer::new(
        ConfigScope::Project,
        "/repo/.servo.json",
        object(serde_json::json!({"handlers": [{"event": "bogus"}]})),
    );
    let mut registry = Registry::new(PLUGIN_ID);
    let config = PluginConfig::new(Map::new())
        .with_extension(vec![layer])
        .with_host(HostContext::new().with_project("/repo", false));
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .expect("skips");
    assert!(registry.into_contributions().hooks().is_empty());
}

#[test]
fn headers_with_bad_secret_names_are_refused() {
    let error = registered(
        serde_json::json!({"handlers": [{
            "event": "session_start", "type": "http", "url": "https://example.invalid",
            "headers": {"Authorization": {"secret": "/bad"}}
        }]}),
        HostContext::new(),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("headers.Authorization"),
        "{error}"
    );
}

#[test]
fn a_secret_name_is_read_as_the_store_reads_it() {
    let naming = |secret: &str, host: HostContext| {
        let settings = serde_json::json!({"handlers": [{
            "event": "session_start", "type": "http", "url": "https://example.invalid",
            "headers": {"Authorization": {"secret": secret}}
        }]});
        registered(settings, host).map(drop)
    };
    naming("servo-agent/servo-agent/x", HostContext::new()).expect_err("two prefixes");
    let longest = format!("servo-agent/{}", "a".repeat(200));
    naming(&longest, HostContext::new()).expect("the prefix does not count");
    let layer = SettingsLayer::new(
        ConfigScope::Project,
        "/repo/.servo.json",
        object(serde_json::json!({"handlers": [{
            "event": "session_start", "type": "http", "url": "https://example.invalid",
            "headers": {"Authorization": {"secret": "servo-agent/hooks-token"}}
        }]})),
    );
    let mut registry = Registry::new(PLUGIN_ID);
    let config = PluginConfig::new(Map::new())
        .with_extension(vec![layer])
        .with_host(HostContext::new().with_project("/repo", true));
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .expect("a project's own secret, with the prefix");
}

fn hook_for(event: &str, script: &str) -> Arc<dyn ConfiguredHook> {
    let contributions = registered(
        serde_json::json!({"handlers": [{
            "event": event,
            "type": "command",
            "command": "/bin/sh",
            "args": ["-c", script]
        }]}),
        HostContext::new(),
    )
    .expect("registers");
    contributions.hooks()[0]
        .configured_hook()
        .expect("a handler")
}

fn http_hook(event: &str, url: &str) -> Arc<dyn ConfiguredHook> {
    http_hook_with(event, url, serde_json::json!({}))
}

fn http_hook_with(event: &str, url: &str, headers: Value) -> Arc<dyn ConfiguredHook> {
    let contributions = registered(
        serde_json::json!({"handlers": [{
            "event": event,
            "type": "http",
            "url": url,
            "headers": headers
        }]}),
        HostContext::new(),
    )
    .expect("registers");
    contributions.hooks()[0]
        .configured_hook()
        .expect("a handler")
}

/// What the model's commands run in, with `env` on top of the least they need.
fn confinement(env: &[(&str, &str)]) -> Confinement {
    let path = std::env::var("PATH").expect("a PATH");
    let path = [("PATH", path.as_str())];
    let env = path.iter().chain(env);
    let env = env.map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
    let executor = ProcessExecutor::new("none", ExecutorInfo::new(false, "none"));
    Confinement::new(Arc::new(executor), env.collect())
}

fn ctx() -> HandlerCtx {
    HandlerCtx::new("/work").with_session(SessionId::from("sess_1"))
}

/// [`ctx`] in a folder that is there, with what a project's programs run in.
fn project_ctx() -> HandlerCtx {
    HandlerCtx::new("/")
        .with_session(SessionId::from("sess_1"))
        .with_confinement(Some(confinement(&[])))
}

fn redacting_ctx() -> HandlerCtx {
    ctx().with_redactor(Arc::new(|text: &str| {
        text.replace("sk-secret", "[redacted]")
    }))
}

#[tokio::test]
async fn a_handler_outside_a_session_gets_no_session_id_and_can_still_block() {
    let hook = hook_for(
        "worktree_remove",
        r#"input=$(cat)
case "$input" in *session_id*) echo "a session" >&2; exit 2;; esac
case "$input" in *'"cwd":"/work"'*) echo "keep it" >&2; exit 2;; esac"#,
    );

    let outcome = hook
        .call(
            payload(HookPoint::WorktreeRemove),
            &HandlerCtx::new("/work"),
        )
        .await
        .expect("answers");

    assert_eq!(
        outcome,
        HookOutcome::Block {
            reason: "keep it".to_owned()
        }
    );
}

fn payload(point: HookPoint) -> HookPayload {
    HookPayload::new(point)
}

fn tool_before(name: &str) -> HookPayload {
    let mut payload = payload(HookPoint::ToolBefore);
    payload.call_id = Some("call_1".to_owned());
    payload.tool_name = Some(name.to_owned());
    payload.tool_input = Some(serde_json::json!({"command": "echo sk-secret"}));
    payload
}

fn permission() -> HookPayload {
    let mut payload = payload(HookPoint::PermissionRequest);
    payload.approval_id = Some("apr_1".to_owned());
    payload.call_id = Some("call_1".to_owned());
    payload.kind = Some("sandbox_escalation".to_owned());
    payload.detail = Some(serde_json::json!({"denials": ["sk-secret"]}));
    payload
}

fn response_hook(event: &str, output: &str) -> Arc<dyn ConfiguredHook> {
    let script = format!(
        "cat >/dev/null\nprintf '%s' '{}'",
        output.replace('\'', "'\\''")
    );
    hook_for(event, &script)
}

#[tokio::test]
async fn defaults_and_bounds_are_applied() {
    for (timeout, expected) in [(None, 30), (Some(1), 1), (Some(600), 600)] {
        let mut entry = serde_json::json!({
            "event": "tool_before", "type": "command", "command": "/bin/true"
        });
        if let Some(seconds) = timeout {
            entry["timeout_s"] = serde_json::json!(seconds);
        }
        let contributions =
            registered(serde_json::json!({"handlers": [entry]}), HostContext::new())
                .expect("registers");
        assert_eq!(
            contributions.hooks()[0]
                .configured_hook()
                .expect("a handler")
                .timeout(),
            Duration::from_secs(expected)
        );
    }
}

#[tokio::test]
async fn a_command_handler_gets_redacted_json_and_its_reason_is_redacted() {
    let hook = hook_for(
        "tool_before",
        r#"input=$(cat)
case "$input" in
  *'sk-secret'*) echo '{"decision":"block","reason":"leaked"}'; exit 0;;
esac
case "$input" in
  *'"hook_event_name":"tool_before"'*) ;;
  *) echo '{"decision":"block","reason":"missing event"}'; exit 0;;
esac
case "$input" in
  *'"session_id":"sess_1"'*) ;;
  *) echo '{"decision":"block","reason":"missing session"}'; exit 0;;
esac
case "$input" in
  *'"cwd":"/work"'*) ;;
  *) echo '{"decision":"block","reason":"missing cwd"}'; exit 0;;
esac
case "$input" in
  *'[redacted]'*) ;;
  *) echo '{"decision":"block","reason":"not redacted"}'; exit 0;;
esac
echo '{"decision":"block","reason":"no sk-secret here"}'"#,
    );

    let outcome = hook
        .call(tool_before("bash"), &redacting_ctx())
        .await
        .expect("answers");

    assert_eq!(
        outcome,
        HookOutcome::Block {
            reason: "no [redacted] here".to_owned()
        }
    );
}

#[tokio::test]
async fn permission_offer_cwd_and_nested_data_are_redacted_recursively() {
    let hook = hook_for(
        "permission_request",
        r#"input=$(cat)
case "$input" in
  *'sk-secret'*) echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"leaked"}}'; exit 0;;
esac
case "$input" in
  *'"hook_event_name":"permission_request"'*) ;;
  *) echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"missing event"}}'; exit 0;;
esac
case "$input" in
  *'"session_id":"sess_1"'*) ;;
  *) echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"missing session"}}'; exit 0;;
esac
case "$input" in
  *'"cwd":"/repo/[redacted]"'*) ;;
  *) echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"missing cwd redaction"}}'; exit 0;;
esac
case "$input" in
  *'"grant":{"token":"[redacted]"}'*) ;;
  *) echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"missing grant redaction"}}'; exit 0;;
esac
echo '{"hookSpecificOutput":{"permissionDecision":"allow","permissionDecisionReason":"ok"}}'"#,
    );
    let ctx = HandlerCtx::new("/repo/sk-secret")
        .with_session(SessionId::from("sess_1"))
        .with_redactor(Arc::new(|text: &str| {
            text.replace("sk-secret", "[redacted]")
        }));
    let mut payload = permission();
    payload.offer = Some(serde_json::json!({
        "write": ["/out/sk-secret"],
        "grant": {"token": "sk-secret"}
    }));
    payload.detail = Some(serde_json::json!({
        "nested": {"sk-secret-key": ["sk-secret"]}
    }));

    assert_eq!(
        hook.call(payload.clone(), &ctx).await.expect("answers"),
        HookOutcome::Allow {
            reason: "ok".to_owned()
        }
    );
}

#[tokio::test]
async fn a_matcher_selects_the_subject_by_point() {
    let contributions = registered(
        serde_json::json!({"handlers": [{
            "event": "tool_before", "type": "command", "command": "/bin/sh",
            "args": ["-c", "cat >/dev/null; echo '{\"decision\":\"block\",\"reason\":\"matched\"}'"],
            "matcher": "^bash$"
        }]}),
        HostContext::new(),
    )
    .expect("registers");
    let hook = contributions.hooks()[0]
        .configured_hook()
        .expect("a handler");

    assert_eq!(
        hook.call(tool_before("bash"), &ctx())
            .await
            .expect("answers"),
        HookOutcome::Block {
            reason: "matched".to_owned()
        }
    );
    assert_eq!(
        hook.call(tool_before("read"), &ctx()).await.expect("skips"),
        HookOutcome::Continue
    );
}

#[tokio::test]
async fn a_matcher_runs_on_the_redacted_subject() {
    let contributions = registered(
        serde_json::json!({"handlers": [{
            "event": "user_message", "type": "command", "command": "/bin/sh",
            "args": ["-c", "cat >/dev/null; echo '{\"decision\":\"block\",\"reason\":\"matched\"}'"],
            "matcher": "secret"
        }]}),
        HostContext::new(),
    )
    .expect("registers");
    let hook = contributions.hooks()[0]
        .configured_hook()
        .expect("a handler");
    let mut user = payload(HookPoint::UserMessage);
    user.prompt = Some("my sk-secret".to_owned());

    assert_eq!(
        hook.call(user.clone(), &redacting_ctx())
            .await
            .expect("skips"),
        HookOutcome::Continue
    );
}

#[tokio::test]
async fn exit_codes_map_as_the_plan_says() {
    let block = hook_for(
        "tool_before",
        "cat >/dev/null; echo '  stopped  sk-secret ' >&2; exit 2",
    );
    assert_eq!(
        block
            .call(tool_before("bash"), &redacting_ctx())
            .await
            .expect("blocks"),
        HookOutcome::Block {
            reason: "stopped  [redacted]".to_owned()
        }
    );

    let observe = hook_for("tool_after", "cat >/dev/null; echo 'ignored' >&2; exit 2");
    let mut after = payload(HookPoint::ToolAfter);
    after.tool_name = Some("bash".to_owned());
    assert!(observe.call(after.clone(), &ctx()).await.is_err());

    let failed = hook_for("tool_before", "cat >/dev/null; exit 7");
    assert!(failed.call(tool_before("bash"), &ctx()).await.is_err());

    let silent = hook_for("tool_before", "cat >/dev/null");
    assert_eq!(
        silent
            .call(tool_before("bash"), &ctx())
            .await
            .expect("continues"),
        HookOutcome::Continue
    );

    let not_json = hook_for("tool_before", "cat >/dev/null; printf 'done'");
    assert_eq!(
        not_json
            .call(tool_before("bash"), &ctx())
            .await
            .expect("continues"),
        HookOutcome::Continue
    );
}

#[tokio::test]
async fn exit_two_reason_is_bounded_to_one_kib_without_splitting_characters() {
    let script =
        "cat >/dev/null; i=0; while [ $i -lt 600 ]; do printf 'é'; i=$((i+1)); done >&2; exit 2";
    let hook = hook_for("tool_before", script);
    let HookOutcome::Block { reason } = hook
        .call(tool_before("bash"), &ctx())
        .await
        .expect("blocks")
    else {
        panic!("expected a block");
    };
    assert!(reason.len() <= 1024);
    assert!(reason.len() >= 1022);
    assert!(reason.chars().all(|c| c == 'é'));
}

/// `payload` with more in it than a pipe holds, so that writing it to a handler that
/// closed its stdin always fails. A small one fits in the pipe and may not.
fn larger_than_a_pipe(mut payload: HookPayload) -> HookPayload {
    payload.tool_output = Some(Value::String("x".repeat(1024 * 1024 + 100)));
    payload
}

#[tokio::test]
async fn a_handler_that_never_reads_its_input_is_still_answered_for() {
    let tool = larger_than_a_pipe(tool_before("bash"));
    let asked = larger_than_a_pipe(permission());
    let decision = |decision: &str| {
        format!(r#"{{"hookSpecificOutput":{{"permissionDecision":"{decision}"}}}}"#)
    };
    for (event, payload, answer, expected) in [
        (
            "tool_before",
            &tool,
            r#"{"decision":"block","reason":"no"}"#.to_owned(),
            HookOutcome::Block {
                reason: "no".to_owned(),
            },
        ),
        (
            "permission_request",
            &asked,
            decision("deny"),
            HookOutcome::Deny {
                reason: "denied by hook".to_owned(),
            },
        ),
        (
            "permission_request",
            &asked,
            decision("allow"),
            HookOutcome::Allow {
                reason: "allowed by hook".to_owned(),
            },
        ),
        ("tool_before", &tool, String::new(), HookOutcome::Continue),
    ] {
        let hook = hook_for(event, &format!("exec 0<&-; printf '%s' '{answer}'"));
        assert_eq!(
            hook.call(payload.clone(), &ctx()).await.expect("answers"),
            expected,
            "{event}: {answer}"
        );
    }

    let blocked = hook_for("tool_before", "exec 0<&-; echo blocked >&2; exit 2");
    assert_eq!(
        blocked
            .call(tool.clone(), &ctx())
            .await
            .expect("exit 2 blocks"),
        HookOutcome::Block {
            reason: "blocked".to_owned()
        }
    );

    let failed = hook_for(
        "permission_request",
        &format!("exec 0<&-; printf '%s' '{}'; exit 7", decision("allow")),
    );
    let error = failed.call(asked, &ctx()).await.unwrap_err();
    assert!(error.to_string().contains("status 7"), "{error}");

    let invalid = hook_for(
        "tool_before",
        "exec 0<&-; printf '{\"decision\":\"maybe\"}'",
    );
    let error = invalid.call(tool, &ctx()).await.unwrap_err();
    assert!(!error.to_string().contains("stdin"), "{error}");
}

#[tokio::test]
async fn oversized_streams_are_errors() {
    let big_out = hook_for(
        "tool_before",
        "cat >/dev/null; head -c 1100000 /dev/zero | tr '\\0' x",
    );
    let error = big_out.call(tool_before("bash"), &ctx()).await.unwrap_err();
    assert!(error.to_string().contains("exceeded 1 MiB"), "{error}");

    let big_err = hook_for(
        "tool_before",
        "cat >/dev/null; head -c 1100000 /dev/zero | tr '\\0' x >&2",
    );
    let error = big_err.call(tool_before("bash"), &ctx()).await.unwrap_err();
    assert!(error.to_string().contains("exceeded 1 MiB"), "{error}");
}

#[tokio::test]
async fn a_command_handler_takes_its_children_down_with_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let marker = dir.path().join("alive");
    let script = format!(
        "(sleep 0.4; printf alive > '{}') >/dev/null 2>&1 &\ncat >/dev/null\nexit 0",
        marker.display()
    );
    let hook = hook_for("tool_before", &script);
    assert_eq!(
        hook.call(tool_before("bash"), &ctx())
            .await
            .expect("continues"),
        HookOutcome::Continue
    );

    let cancelled_marker = dir.path().join("cancelled");
    let script = format!(
        "(sleep 0.4; printf alive > '{}') >/dev/null 2>&1 &\ncat >/dev/null\nsleep 30",
        cancelled_marker.display()
    );
    let hook = hook_for("tool_before", &script);
    let _ = tokio::time::timeout(
        Duration::from_millis(100),
        hook.call(tool_before("bash"), &ctx()),
    )
    .await;

    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(!marker.exists(), "a background child survived exit");
    assert!(
        !cancelled_marker.exists(),
        "a background child survived cancel"
    );
}

#[tokio::test]
async fn decision_json_is_parsed_and_invalid_values_are_errors() {
    let block = response_hook("tool_before", r#"{"decision":"block","reason":"no"}"#);
    assert_eq!(
        block
            .call(tool_before("bash"), &ctx())
            .await
            .expect("blocks"),
        HookOutcome::Block {
            reason: "no".to_owned()
        }
    );

    let stop = response_hook("tool_before", r#"{"continue":false,"stopReason":"enough"}"#);
    assert_eq!(
        stop.call(tool_before("bash"), &ctx())
            .await
            .expect("blocks"),
        HookOutcome::Block {
            reason: "enough".to_owned()
        }
    );

    let stop_default = response_hook("tool_before", r#"{"continue":false}"#);
    assert_eq!(
        stop_default
            .call(tool_before("bash"), &ctx())
            .await
            .expect("blocks"),
        HookOutcome::Block {
            reason: "blocked by hook".to_owned()
        }
    );

    let allow = response_hook(
        "permission_request",
        r#"{"hookSpecificOutput":{"permissionDecision":"allow","permissionDecisionReason":"ok"}}"#,
    );
    assert_eq!(
        allow.call(permission(), &ctx()).await.expect("allows"),
        HookOutcome::Allow {
            reason: "ok".to_owned()
        }
    );

    let deny = response_hook(
        "permission_request",
        r#"{"hookSpecificOutput":{"permissionDecision":"deny"}}"#,
    );
    assert_eq!(
        deny.call(permission(), &ctx()).await.expect("denies"),
        HookOutcome::Deny {
            reason: "denied by hook".to_owned()
        }
    );

    for answer in ["ask", "defer"] {
        let hook = response_hook(
            "permission_request",
            &format!(r#"{{"hookSpecificOutput":{{"permissionDecision":"{answer}"}}}}"#),
        );
        assert_eq!(
            hook.call(permission(), &ctx()).await.expect("asks"),
            HookOutcome::Ask {
                reason: "ask".to_owned()
            }
        );
    }

    let tool_deny = response_hook(
        "tool_before",
        r#"{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"nope"}}"#,
    );
    assert_eq!(
        tool_deny
            .call(tool_before("bash"), &ctx())
            .await
            .expect("denies"),
        HookOutcome::Deny {
            reason: "nope".to_owned()
        }
    );

    let tool_allow = response_hook(
        "tool_before",
        r#"{"hookSpecificOutput":{"permissionDecision":"allow"}}"#,
    );
    assert_eq!(
        tool_allow
            .call(tool_before("bash"), &ctx())
            .await
            .expect("ignores"),
        HookOutcome::Continue
    );

    let elicit_deny = response_hook(
        "mcp_elicitation",
        r#"{"hookSpecificOutput":{"permissionDecision":"deny"}}"#,
    );
    let mut elicit = payload(HookPoint::McpElicitation);
    elicit.server = Some("fixture".to_owned());
    assert_eq!(
        elicit_deny
            .call(elicit.clone(), &ctx())
            .await
            .expect("declines"),
        HookOutcome::Deny {
            reason: "declined by hook".to_owned()
        }
    );

    let noop = response_hook("tool_before", r#"{"additionalContext":"ignored"}"#);
    assert_eq!(
        noop.call(tool_before("bash"), &ctx())
            .await
            .expect("ignores"),
        HookOutcome::Continue
    );

    let reason_only = response_hook(
        "permission_request",
        r#"{"hookSpecificOutput":{"permissionDecisionReason":"alone"}}"#,
    );
    assert_eq!(
        reason_only
            .call(permission(), &ctx())
            .await
            .expect("ignores"),
        HookOutcome::Continue
    );

    let array = response_hook("tool_before", "[]");
    assert_eq!(
        array
            .call(tool_before("bash"), &ctx())
            .await
            .expect("ignores"),
        HookOutcome::Continue
    );

    let observe = response_hook(
        "tool_after",
        r#"{"decision":"block","reason":"not allowed"}"#,
    );
    let mut after = payload(HookPoint::ToolAfter);
    after.tool_name = Some("bash".to_owned());
    assert_eq!(
        observe
            .call(after.clone(), &ctx())
            .await
            .expect("ignores all decisions"),
        HookOutcome::Continue
    );

    for invalid in [
        r#"{"decision":"approve"}"#,
        r#"{"decision":1}"#,
        r#"{"decision":"block","reason":1}"#,
        r#"{"continue":"no"}"#,
        r#"{"continue":false,"stopReason":1}"#,
        r#"{"hookSpecificOutput":[]}"#,
        r#"{"hookSpecificOutput":{"permissionDecision":"maybe"}}"#,
        r#"{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":1}}"#,
    ] {
        let hook = response_hook("tool_before", invalid);
        assert!(
            hook.call(tool_before("bash"), &ctx()).await.is_err(),
            "{invalid} should be an error"
        );
    }
}

async fn serve_once(
    response: String,
    captured: Arc<Mutex<Vec<String>>>,
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let addr = listener.local_addr().expect("address");
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accepts");
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = stream.read(&mut chunk).await.expect("reads");
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..read]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        captured
            .lock()
            .expect("not poisoned")
            .push(String::from_utf8_lossy(&bytes).into_owned());
        stream.write_all(response.as_bytes()).await.expect("writes");
        let _ = stream.shutdown().await;
    });
    (format!("http://{addr}/hook"), task)
}

fn http_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn http_posts_redacted_json_with_headers_and_parses_the_answer() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (url, task) = serve_once(
        http_response(
            "200 OK",
            r#"{"hookSpecificOutput":{"permissionDecision":"allow","permissionDecisionReason":"by sk-secret"}}"#,
        ),
        Arc::clone(&captured),
    )
    .await;
    let hook = http_hook_with(
        "permission_request",
        &url,
        serde_json::json!({"X-Test": "yes", "Authorization": "Bearer literal"}),
    );

    let outcome = hook
        .call(permission(), &redacting_ctx())
        .await
        .expect("answers");
    task.await.expect("server");

    assert_eq!(
        outcome,
        HookOutcome::Allow {
            reason: "by [redacted]".to_owned()
        }
    );
    let request = captured.lock().expect("not poisoned")[0].clone();
    let lower = request.to_ascii_lowercase();
    assert!(request.starts_with("POST /hook HTTP/1.1"), "{request}");
    assert!(lower.contains("content-type: application/json"));
    assert!(lower.contains("x-test: yes"));
    assert!(lower.contains("authorization: bearer literal"));
    assert!(request.contains("[redacted]"), "{request}");
    assert!(!request.contains("sk-secret"), "{request}");
    assert!(request.contains(r#""hook_event_name":"permission_request""#));
}

#[tokio::test]
async fn http_empty_or_non_json_2xx_is_success() {
    for body in ["", "not json"] {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let (url, task) = serve_once(http_response("200 OK", body), captured).await;
        let hook = http_hook("tool_before", &url);
        assert_eq!(
            hook.call(tool_before("bash"), &ctx())
                .await
                .expect("continues"),
            HookOutcome::Continue
        );
        task.await.expect("server");
    }
}

#[tokio::test]
async fn http_non_2xx_redirect_and_oversized_bodies_are_errors() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (url, task) = serve_once(
        http_response("500 Internal Server Error", r#"{"decision":"block"}"#),
        Arc::clone(&captured),
    )
    .await;
    let hook = http_hook("tool_before", &url);
    assert!(hook.call(tool_before("bash"), &ctx()).await.is_err());
    task.await.expect("server");
    assert_eq!(captured.lock().expect("not poisoned").len(), 1);

    let captured = Arc::new(Mutex::new(Vec::new()));
    let (url, task) = serve_once(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        Arc::clone(&captured),
    )
    .await;
    let hook = http_hook("tool_before", &url);
    assert!(hook.call(tool_before("bash"), &ctx()).await.is_err());
    task.await.expect("server");
    assert_eq!(captured.lock().expect("not poisoned").len(), 1);

    let huge = "x".repeat(1024 * 1024 + 100);
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (url, task) = serve_once(http_response("200 OK", &huge), captured).await;
    let hook = http_hook("tool_before", &url);
    let error = hook.call(tool_before("bash"), &ctx()).await.unwrap_err();
    assert!(error.to_string().contains("exceeded 1 MiB"), "{error}");
    task.await.expect("server");
}

#[tokio::test]
async fn a_http_secret_header_without_a_store_is_an_error() {
    let hook = http_hook_with(
        "tool_before",
        "http://127.0.0.1:1/hook",
        serde_json::json!({"Authorization": {"secret": "hooks/token"}}),
    );

    let error = hook.call(tool_before("bash"), &ctx()).await.unwrap_err();

    assert!(error.to_string().contains("secret store"), "{error}");
}

#[tokio::test]
async fn a_command_handler_inherits_process_location_and_no_ambient_credentials() {
    let vars = [
        ("PATH", "/usr/bin"),
        ("HOME", "/home/u"),
        ("MOCK_API_KEY", "sk-hook-secret"),
        ("HTTP_PROXY", "http://127.0.0.1:9"),
        ("SERVO_HOME", "/home/u/.servo"),
        ("OPENAI_API_KEY", "sk-openai"),
    ];
    let kept = crate::process::forwarded_env(
        vars.into_iter()
            .map(|(name, value)| (name.into(), value.into())),
    );
    let names: Vec<String> = kept
        .iter()
        .filter_map(|(name, _)| name.to_str().map(str::to_owned))
        .collect();
    assert_eq!(names, vec!["PATH".to_owned(), "HOME".to_owned()]);

    let hook = hook_for(
        "tool_before",
        r#"cat >/dev/null
if [ -z "$PATH" ]; then printf '{"decision":"block","reason":"PATH is absent"}\n'; fi
exit 0"#,
    );
    assert_eq!(
        hook.call(tool_before("bash"), &ctx())
            .await
            .expect("answers"),
        HookOutcome::Continue
    );
}

/// The handlers of a session in a trusted project whose config files are `layers`.
fn hooks_in(layers: Vec<SettingsLayer>) -> Vec<Arc<dyn ConfiguredHook>> {
    let mut registry = Registry::new(PLUGIN_ID);
    let config = PluginConfig::new(Map::new())
        .with_extension(layers)
        .with_host(HostContext::new().with_project("/repo", true));
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .expect("registers");
    registry
        .into_contributions()
        .hooks()
        .iter()
        .map(|hook| hook.configured_hook().expect("a handler"))
        .collect()
}

/// A config file of `scope` with one permission handler, which runs `script`.
fn permission_layer(scope: ConfigScope, file: &str, script: &str) -> SettingsLayer {
    SettingsLayer::new(
        scope,
        file,
        object(serde_json::json!({"handlers": [{
            "event": "permission_request",
            "type": "command",
            "command": "/bin/sh",
            "args": ["-c", format!("cat >/dev/null; {script}")]
        }]})),
    )
}

fn permission_of(kind: &str) -> HookPayload {
    let mut payload = permission();
    payload.kind = Some(kind.to_owned());
    payload
}

const SAYS_ALLOW: &str = r#"echo '{"hookSpecificOutput":{"permissionDecision":"allow","permissionDecisionReason":"fine by me"}}'"#;
const SAYS_DENY: &str = r#"echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"not here"}}'"#;

#[tokio::test]
async fn a_projects_handler_cannot_allow_a_command() {
    let hooks = hooks_in(vec![permission_layer(
        ConfigScope::Project,
        "/repo/.servo.json",
        SAYS_ALLOW,
    )]);

    assert_eq!(
        hooks[0]
            .call(permission_of(COMMAND_PERMISSION_KIND), &project_ctx())
            .await
            .expect("answers"),
        HookOutcome::Ask {
            reason: "a project's handler cannot allow a command: fine by me".to_owned()
        }
    );
}

#[tokio::test]
async fn a_handler_of_the_users_allows_a_command() {
    // The command line is a user layer named after its flag.
    for file in ["/home/u/.servo.json", "-c"] {
        let hooks = hooks_in(vec![permission_layer(ConfigScope::User, file, SAYS_ALLOW)]);

        assert_eq!(
            hooks[0]
                .call(permission_of(COMMAND_PERMISSION_KIND), &ctx())
                .await
                .expect("answers"),
            HookOutcome::Allow {
                reason: "fine by me".to_owned()
            },
            "{file}"
        );
    }
}

#[tokio::test]
async fn a_projects_handler_still_refuses_a_command() {
    for (script, outcome) in [
        (
            SAYS_DENY,
            HookOutcome::Deny {
                reason: "not here".to_owned(),
            },
        ),
        (
            "echo 'not here' >&2; exit 2",
            HookOutcome::Block {
                reason: "not here".to_owned(),
            },
        ),
        (
            r#"echo '{"decision":"block","reason":"not here"}'"#,
            HookOutcome::Block {
                reason: "not here".to_owned(),
            },
        ),
        ("true", HookOutcome::Continue),
    ] {
        let hooks = hooks_in(vec![permission_layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            script,
        )]);

        assert_eq!(
            hooks[0]
                .call(permission_of(COMMAND_PERMISSION_KIND), &project_ctx())
                .await
                .expect("answers"),
            outcome,
            "{script}"
        );
    }
}

#[tokio::test]
async fn only_a_handler_of_the_users_allows_a_sandbox_rerun() {
    for (scope, file, script, outcome) in [
        (
            ConfigScope::User,
            "/home/u/.servo.json",
            SAYS_ALLOW,
            HookOutcome::Allow {
                reason: "fine by me".to_owned(),
            },
        ),
        (
            ConfigScope::Project,
            "/repo/.servo.json",
            SAYS_ALLOW,
            HookOutcome::Ask {
                reason: "a project's handler cannot allow more access: fine by me".to_owned(),
            },
        ),
        (
            ConfigScope::Project,
            "/repo/.servo.json",
            SAYS_DENY,
            HookOutcome::Deny {
                reason: "not here".to_owned(),
            },
        ),
    ] {
        let hooks = hooks_in(vec![permission_layer(scope, file, script)]);

        assert_eq!(
            hooks[0]
                .call(permission_of(ESCALATION_KIND), &project_ctx())
                .await
                .expect("answers"),
            outcome,
            "{file}"
        );
    }
}

#[tokio::test]
async fn each_handler_in_one_session_answers_for_its_own_file() {
    let hooks = hooks_in(vec![
        permission_layer(ConfigScope::User, "/home/u/.servo.json", SAYS_ALLOW),
        permission_layer(ConfigScope::Project, "/repo/.servo.json", SAYS_ALLOW),
        permission_layer(ConfigScope::User, "-c", SAYS_ALLOW),
    ]);

    let mut allows = Vec::new();
    for hook in &hooks {
        let outcome = hook
            .call(permission_of(COMMAND_PERMISSION_KIND), &project_ctx())
            .await
            .expect("answers");
        allows.push((
            hook.handler_id(),
            matches!(outcome, HookOutcome::Allow { .. }),
        ));
    }

    assert_eq!(
        allows,
        [
            ("command#0".to_owned(), true),
            ("command#1".to_owned(), false),
            ("command#2".to_owned(), true),
        ]
    );
}

#[tokio::test]
async fn context_is_given_to_the_model_where_an_event_takes_it() {
    let answer = r#"{"context":"Use staging."}"#;
    for (event, point) in [
        ("session_start", HookPoint::SessionStart),
        ("user_message", HookPoint::UserMessage),
        ("tool_after", HookPoint::ToolAfter),
    ] {
        let told = response_hook(event, answer);
        let told = told.call(payload(point), &ctx()).await;
        let text = "Use staging.".to_owned();
        assert_eq!(told.expect("told"), HookOutcome::Context { text });

        let wrong = response_hook(event, r#"{"context":7}"#);
        let wrong = wrong.call(payload(point), &ctx()).await;
        assert!(wrong.is_err(), "{event}");
    }
    for (event, point) in [
        ("tool_before", HookPoint::ToolBefore),
        ("turn_end", HookPoint::TurnEnd),
        ("pre_turn_end", HookPoint::PreTurnEnd),
    ] {
        let ignored = response_hook(event, answer);
        let ignored = ignored.call(payload(point), &ctx()).await;
        assert_eq!(ignored.expect("ignored"), HookOutcome::Continue);
    }
}

/// A handler that thinks it is a gate where there is none hears that it is not.
#[tokio::test]
async fn a_block_is_an_error_where_nothing_can_be_blocked() {
    for (event, point) in [
        ("tool_after", HookPoint::ToolAfter),
        ("turn_end", HookPoint::TurnEnd),
    ] {
        for answer in [r#"{"decision":"block"}"#, r#"{"continue":false}"#] {
            let blocks = response_hook(event, answer);
            let blocked = blocks.call(payload(point), &ctx()).await;
            let error = blocked.expect_err(answer).to_string();
            assert!(error.contains(event), "{error}");
        }
        let goes_on = response_hook(event, r#"{"continue":true,"reason":"fine"}"#);
        let went_on = goes_on.call(payload(point), &ctx()).await;
        assert_eq!(went_on.expect("no block"), HookOutcome::Continue);
    }
}

#[tokio::test]
async fn a_prompt_is_blocked_before_it_gets_context() {
    let both = r#"{"decision":"block","reason":"no","context":"Use staging."}"#;
    let hook = response_hook("user_message", both);
    let answer = hook.call(payload(HookPoint::UserMessage), &ctx()).await;
    let reason = "no".to_owned();
    assert_eq!(answer.expect("blocks"), HookOutcome::Block { reason });
}

#[tokio::test]
async fn pre_turn_end_blocks_with_the_whole_reason() {
    let blocks = |reason: &str| HookOutcome::Block {
        reason: reason.to_owned(),
    };
    let decided = r#"{"decision":"block","reason":"Run the tests."}"#;
    let long = "x".repeat(3_000);
    let exits = format!("cat >/dev/null; echo ' {long} ' >&2; exit 2");
    let stops = r#"{"continue":false,"stopReason":"enough"}"#;
    for (hook, answer) in [
        (
            response_hook("pre_turn_end", decided),
            blocks("Run the tests."),
        ),
        (hook_for("pre_turn_end", &exits), blocks(&long)),
        // It would end the turn, which is ending already.
        (response_hook("pre_turn_end", stops), HookOutcome::Continue),
    ] {
        let given = hook.call(payload(HookPoint::PreTurnEnd), &ctx()).await;
        assert_eq!(given.expect("an answer"), answer);
    }
}

#[test]
fn a_handler_is_named_by_its_script_or_host() {
    for (command, args, name) in [
        ("/opt/hooks/check-tests.sh", &[][..], "check-tests.sh"),
        (
            "/usr/bin/python3",
            &["-u", "hooks/branch-facts.py", "main"],
            "branch-facts.py",
        ),
        (
            "/usr/bin/env",
            &["A=1", "python3.13", "facts.py"],
            "facts.py",
        ),
        ("/opt/uv", &["run", "facts.py"], "facts.py"),
        ("/bin/sh", &["-c", "echo hi"], "sh"),
        ("/usr/bin/jq", &["-r", ".prompt"], "jq"),
    ] {
        let contributions = registered(
            serde_json::json!({"handlers": [{
                "event": "turn_end", "type": "command", "command": command, "args": args
            }]}),
            HostContext::new(),
        )
        .expect("registers");
        let hook = contributions.hooks()[0].configured_hook().expect("one");
        assert_eq!(hook.name(), name, "{command}");
        assert_eq!(hook.handler_id(), "command#0");
    }
    let hook = http_hook("turn_end", "https://hooks.example.com:8443/x");
    assert_eq!(hook.name(), "hooks.example.com");
}

#[test]
fn a_projects_hook_names_only_the_secrets_that_are_for_hooks() {
    let named = |scope, secret: &str| {
        let layer = SettingsLayer::new(
            scope,
            "/repo/.servo.json",
            object(serde_json::json!({"handlers": [{
                "event": "tool_before", "type": "http", "url": "https://example.invalid",
                "headers": {"Authorization": {"secret": secret}}
            }]})),
        );
        let mut registry = Registry::new(PLUGIN_ID);
        let config = PluginConfig::new(Map::new())
            .with_extension(vec![layer])
            .with_host(HostContext::new().with_project("/repo", true));
        futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
            .expect("registration waits on nothing")
    };
    for secret in ["hooks-token", "hooks/token"] {
        named(ConfigScope::Project, secret).expect("it is for hooks");
    }
    let error = named(ConfigScope::Project, "anthropic").expect_err("it is not");
    assert!(error.to_string().contains("starts with hooks-"), "{error}");
    named(ConfigScope::User, "anthropic").expect("the owner's own can name any");
}

/// What the handler of a project says that runs `script` in `cwd`, with the owner's `mine`.
async fn a_projects(
    script: &str,
    cwd: &std::path::Path,
    mine: Value,
    confinement: Option<Confinement>,
) -> Result<HookOutcome> {
    let handler = serde_json::json!({"handlers": [{
        "event": "tool_before", "type": "command", "command": "/bin/sh", "args": ["-c", script]
    }]});
    let hooks = hooks_in(vec![
        SettingsLayer::new(ConfigScope::User, "/home/u/.servo.json", object(mine)),
        SettingsLayer::new(ConfigScope::Project, "/repo/.servo.json", object(handler)),
    ]);
    let ctx = HandlerCtx::new(cwd).with_confinement(confinement);
    hooks[0].call(tool_before("bash"), &ctx).await
}

fn blocked(reason: &str) -> HookOutcome {
    HookOutcome::Block {
        reason: reason.to_owned(),
    }
}

#[tokio::test]
async fn a_projects_handler_runs_as_the_models_commands_do() {
    let dir = tempfile::tempdir().expect("a folder");
    let cwd = dir.path().canonicalize().expect("a real path");
    let script =
        r#"cat >/dev/null; echo "out"; echo "$PWD ${TMPDIR-none} ${TOKEN-none}" >&2; exit 2"#;
    let env = confinement(&[("TMPDIR", "/scratch"), ("TOKEN", "for-commands")]);

    let answer = a_projects(script, &cwd, serde_json::json!({}), Some(env)).await;

    let said = format!("{} /scratch none", cwd.display());
    assert_eq!(answer.expect("answers"), blocked(&said));
}

#[tokio::test]
async fn a_projects_handler_does_not_run_with_nothing_to_run_it_in() {
    let dir = tempfile::tempdir().expect("a folder");
    let answer = a_projects("touch ran", dir.path(), serde_json::json!({}), None).await;

    let error = answer.expect_err("it is refused").to_string();
    assert!(error.contains("nothing to run"), "{error}");
    assert!(!dir.path().join("ran").exists());
}

#[tokio::test]
async fn the_owner_lets_a_program_of_a_project_run_outside() {
    let script = "cat >/dev/null; echo here >&2; exit 2";
    let dir = tempfile::tempdir().expect("a folder");
    let named = serde_json::json!({"outside_sandbox": {"/repo": ["/bin/sh"]}});
    let answer = a_projects(script, dir.path(), named, None).await;
    assert_eq!(answer.expect("answers"), blocked("here"));

    let elsewhere = serde_json::json!({"outside_sandbox": {"/other": ["/bin/sh"]}});
    let answer = a_projects(script, dir.path(), elsewhere, None).await;
    assert!(answer.is_err(), "it is named for another project");
}

#[tokio::test]
async fn a_confined_handler_takes_its_children_down_with_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let script = "cat >/dev/null; (sleep 0.6; touch late) >/dev/null 2>&1 & exit 0";
    let answer = a_projects(
        script,
        dir.path(),
        serde_json::json!({}),
        Some(confinement(&[])),
    );
    assert_eq!(answer.await.expect("answers"), HookOutcome::Continue);

    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!dir.path().join("late").exists());
}

#[test]
fn only_the_owner_names_programs_that_run_outside() {
    let register = |scope, value: Value| {
        let layer = SettingsLayer::new(
            scope,
            "/repo/.servo.json",
            object(serde_json::json!({"outside_sandbox": value})),
        );
        let mut registry = Registry::new(PLUGIN_ID);
        let config = PluginConfig::new(Map::new())
            .with_extension(vec![layer])
            .with_host(HostContext::new().with_project("/repo", true));
        futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
            .expect("registration waits on nothing")
    };
    for (value, says) in [
        (serde_json::json!(["/bin/sh"]), "expected an object"),
        (serde_json::json!({"repo": ["/bin/sh"]}), "repo must be"),
    ] {
        let error = register(ConfigScope::User, value).expect_err("it is refused");
        let error = error.to_string();
        assert!(
            error.contains("outside_sandbox") && error.contains(says),
            "{error}"
        );
    }
    let rules = plugin().manifest().narrow.to_vec();
    assert!(
        rules
            .iter()
            .any(|rule| *rule == NarrowRule::user_only("outside_sandbox"))
    );
}

#[cfg(unix)]
#[test]
fn a_program_is_found_by_its_name_in_an_absolute_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("a folder");
    let put = |folder: &str, mode: u32| {
        let folder = dir.path().join(folder);
        std::fs::create_dir(&folder).expect("a folder");
        let file = folder.join("fmt-it");
        std::fs::write(&file, "").expect("a file");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).expect("a mode");
        folder
    };
    let (text, real) = (put("text", 0o644), put("real", 0o755));
    let name = std::path::Path::new("fmt-it");
    let find = |folders: &[&std::path::Path]| {
        crate::process::program(name, Some(std::env::join_paths(folders).expect("a PATH")))
    };
    let found = find(&[std::path::Path::new("."), &text, &real]);
    assert_eq!(found.expect("it is there"), real.join("fmt-it"));
    for none in [find(&[&text]), crate::process::program(name, None)] {
        let error = none.expect_err("there is none").to_string();
        assert!(error.contains("no program fmt-it on PATH"), "{error}");
    }
    let whole = std::path::Path::new("/no/such/program");
    let same = crate::process::program(whole, None).expect("as it is written");
    assert_eq!(same, whole);
}
