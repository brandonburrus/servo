use servo_agent_plugin_sdk::packages::{PackagePiece, PackageValue};
use servo_agent_plugin_sdk::{ConfiguredHook, HookPoint};

use super::super::tests::{after, at, before, block, ctx, deny, handler, hook, says};
use super::*;

async fn ask(event: PackageEvent, line: &str, payload: HookPayload) -> Result<HookOutcome> {
    let hook = hook(event, PackageDialect::Copilot, line);
    handler(hook).call(payload, &ctx()).await
}

fn echo(answer: &Value) -> String {
    format!("cat <<'E'\n{answer}\nE")
}

#[tokio::test]
async fn a_guard_that_does_not_work_refuses() {
    use PackageEvent::*;
    let asked = async |line: &str| ask(PreToolUse, line, before("ls")).await.unwrap();
    assert_eq!(asked("echo no >&2; exit 2").await, deny("no"));
    let approves = r#"echo '{"permissionDecision":"allow","permissionDecisionReason":"r"}'"#;
    assert_eq!(asked(&format!("{approves}; exit 2")).await, deny("r"));
    assert_eq!(asked("exit 2").await, deny(NO_REASON));
    for line in ["exit 1", "kill -9 $$", "no-such-program"] {
        let HookOutcome::Deny { reason } = asked(line).await else {
            panic!("{line}: a guard was dropped");
        };
        assert!(reason.starts_with("the hook did not work ("), "{reason}");
    }
    // Nor does one that cannot even start.
    let mut unset = hook(PreToolUse, PackageDialect::Copilot, "true");
    let missing = PackageValue(vec![PackagePiece::Env("SERVO_TEST_NOT_SET".to_owned())]);
    unset.env = vec![("A".to_owned(), missing)];
    let answer = handler(unset).call(before("ls"), &ctx()).await;
    assert!(matches!(answer.unwrap(), HookOutcome::Deny { .. }));

    // At any other event it lets things go on.
    assert!(ask(PostToolUse, "exit 2", after("ls", 0)).await.is_err());
    let stop = at(HookPoint::PreTurnEnd);
    assert!(ask(Stop, "exit 2", stop).await.is_err());
    let failed = ask(PostToolUseFailure, "echo try b; exit 2", after("ls", 1));
    assert_eq!(failed.await.unwrap(), says("try b"));
}

#[tokio::test]
async fn an_answer_can_refuse_and_never_approve() {
    let asked = async |answer: Value| {
        let line = echo(&answer);
        ask(PackageEvent::PreToolUse, &line, before("ls"))
            .await
            .unwrap()
    };
    let decide =
        |decision: &str| json!({ "permissionDecision": decision, "permissionDecisionReason": "r" });
    assert_eq!(asked(decide("deny")).await, deny("r"));
    assert_eq!(
        asked(json!({ "hookSpecificOutput": decide("deny") })).await,
        deny("r")
    );
    let same = json!({ "modifiedArgs": { "command": "ls" } });
    let none = json!({ "permissionDecision": "allow", "modifiedArgs": null });
    for goes_on in [decide("allow"), same, none, json!({}), json!("hi")] {
        assert_eq!(asked(goes_on).await, HookOutcome::Continue);
    }
    for (answer, wanted) in [
        (decide("ask"), "ask you"),
        (
            json!({ "modifiedArgs": { "command": "ls -l" } }),
            "this instead: ls -l",
        ),
    ] {
        let HookOutcome::Deny { reason } = asked(answer).await else {
            panic!("a guard was dropped");
        };
        assert!(reason.contains(wanted), "{reason}");
    }
}

#[tokio::test]
async fn progress_is_no_part_of_an_answer() {
    let line = r#"echo '{"type":"progress","message":"m"}'
        printf '{\n"permissionDecision":"deny",\n"permissionDecisionReason":"r"}'"#;
    let answer = ask(PackageEvent::PreToolUse, line, before("ls")).await;
    assert_eq!(answer.unwrap(), deny("r"));
    let twice = r#"echo '{"permissionDecision":"deny"}'; echo '{}'"#;
    let answer = ask(PackageEvent::PreToolUse, twice, before("ls")).await;
    assert_eq!(answer.unwrap(), HookOutcome::Continue);
}

#[tokio::test]
async fn text_for_the_model_goes_where_an_event_takes_it() {
    use PackageEvent::*;
    let context = echo(&json!({ "additionalContext": "c" }));
    for (event, payload) in [
        (SessionStart, at(HookPoint::SessionStart)),
        (UserPromptSubmit, at(HookPoint::UserMessage)),
        (PostToolUse, after("ls", 0)),
        (PostToolUseFailure, after("ls", 1)),
    ] {
        let said = ask(event, &context, payload.clone()).await;
        assert_eq!(said.unwrap(), says("c"), "{event:?}");
        let plain = ask(event, "echo hi", payload).await;
        assert_eq!(plain.unwrap(), HookOutcome::Continue, "{event:?}");
    }
    let stop = || at(HookPoint::PreTurnEnd);
    assert_eq!(
        ask(Stop, &context, stop()).await.unwrap(),
        HookOutcome::Continue
    );
    let goes_on = echo(&json!({ "decision": "block", "reason": "more" }));
    assert_eq!(ask(Stop, &goes_on, stop()).await.unwrap(), block("more"));
    let no_reason = echo(&json!({ "decision": "block" }));
    assert_eq!(
        ask(Stop, &no_reason, stop()).await.unwrap(),
        HookOutcome::Continue
    );
    let changed = echo(&json!({ "modifiedResult": { "textResultForLlm": "x" } }));
    let changed = ask(PostToolUse, &changed, after("ls", 0)).await;
    let why = changed.unwrap_err().to_string();
    assert!(why.contains("change the output"), "{why}");
}

/// What a hook is told, after checking the time in it.
fn told(event: PackageEvent, dialect: PackageDialect, payload: &HookPayload) -> Value {
    let mut input = input(event, dialect, payload, &ctx());
    let time = input.remove("timestamp").unwrap();
    match dialect {
        PackageDialect::Copilot => assert!(time.as_i64().unwrap() > 1_700_000_000_000),
        _ => assert!(time.as_str().unwrap().ends_with('Z')),
    }
    Value::Object(input)
}

#[test]
fn each_name_of_an_event_has_its_own_fields() {
    use PackageDialect::{Copilot, CopilotCompatible};
    use PackageEvent::*;
    assert_eq!(
        told(PreToolUse, Copilot, &before("ls")),
        json!({
            "sessionId": "sess_1", "cwd": "/", "toolName": "bash",
            "toolArgs": { "command": "ls" },
        })
    );
    assert_eq!(
        told(PreToolUse, CopilotCompatible, &before("ls")),
        json!({
            "hook_event_name": "PreToolUse", "session_id": "sess_1", "cwd": "/",
            "tool_name": "Bash", "tool_input": { "command": "ls" },
        })
    );
    let done = told(PostToolUse, Copilot, &after("ls", 0));
    let result = json!({ "resultType": "success", "textResultForLlm": "out" });
    assert_eq!(done["toolResult"], result);
    let done = told(PostToolUse, CopilotCompatible, &after("ls", 0));
    let result = json!({ "result_type": "success", "text_result_for_llm": "out" });
    assert_eq!(done["tool_result"], result);
    let mut failed = after("ls", 3);
    failed.depth = Some(1);
    failed.session_id = Some("sess_2".to_owned());
    let failed = told(PostToolUseFailure, Copilot, &failed);
    assert_eq!(failed["error"], "Exit code 3\nout");
    assert_eq!(failed["agentId"], "sess_2");
    let mut stop = at(HookPoint::PreTurnEnd);
    stop.continued = Some(1);
    let stop = told(Stop, Copilot, &stop);
    assert_eq!(stop["stop_hook_active"], true);
    assert_eq!(stop["stopReason"], "end_turn");
}
