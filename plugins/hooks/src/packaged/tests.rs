use std::path::Path;

use servo_agent_plugin_sdk::SessionId;
use servo_agent_plugin_sdk::packages::PackageValue;

use super::*;

pub(super) fn ctx() -> HandlerCtx {
    HandlerCtx::new("/").with_session(SessionId::from("sess_1"))
}

pub(super) fn at(point: HookPoint) -> HookPayload {
    let mut payload = HookPayload::new(point);
    payload.cwd = Some("/".to_owned());
    payload
}

pub(super) fn before(command: &str) -> HookPayload {
    let mut payload = at(HookPoint::ToolBefore);
    payload.tool_name = Some("bash".to_owned());
    payload.call_id = Some("call_1".to_owned());
    payload.tool_input = Some(json!({ "command": command, "timeout": 3 }));
    payload
}

pub(super) fn after(command: &str, code: i32) -> HookPayload {
    let mut payload = before(command);
    payload.point = HookPoint::ToolAfter;
    payload.exit_code = Some(code);
    payload.tool_output = Some(json!({ "text": "out" }));
    payload
}

pub(super) fn hook(event: PackageEvent, dialect: PackageDialect, line: &str) -> PackageHook {
    PackageHook::new(event, dialect, PackageProgram::Shell(line.to_owned()))
}

pub(super) fn handler(hook: PackageHook) -> PackagedHandler {
    PackagedHandler {
        id: "demo#0".to_owned(),
        package: "demo".to_owned(),
        hook,
        folder: None,
        secrets: SecretsHandle::default(),
    }
}

async fn claude(event: PackageEvent, line: &str, payload: HookPayload) -> Result<HookOutcome> {
    let hook = hook(event, PackageDialect::Claude, line);
    handler(hook).call(payload, &ctx()).await
}

async fn standard(event: PackageEvent, line: &str, payload: HookPayload) -> Result<HookOutcome> {
    let hook = hook(event, PackageDialect::Standard, line);
    handler(hook).call(payload, &ctx()).await
}

pub(super) fn deny(reason: &str) -> HookOutcome {
    HookOutcome::Deny {
        reason: reason.to_owned(),
    }
}

pub(super) fn block(reason: &str) -> HookOutcome {
    HookOutcome::Block {
        reason: reason.to_owned(),
    }
}

pub(super) fn says(text: &str) -> HookOutcome {
    HookOutcome::Context {
        text: text.to_owned(),
    }
}

#[tokio::test]
async fn an_exit_code_of_two_refuses_where_that_is_possible() {
    use PackageEvent::*;
    let line = "echo no >&2; exit 2";
    let prompt = at(HookPoint::UserMessage);
    let stop = at(HookPoint::PreTurnEnd);
    let denied = claude(PreToolUse, line, before("ls")).await;
    assert_eq!(denied.unwrap(), deny("no"));
    let blocked = claude(UserPromptSubmit, line, prompt).await;
    assert_eq!(blocked.unwrap(), block("no"));
    assert_eq!(claude(Stop, line, stop).await.unwrap(), block("no"));
    let told = claude(PostToolUse, line, after("ls", 0)).await;
    assert_eq!(told.unwrap(), says("no"));
    let start = claude(SessionStart, line, at(HookPoint::SessionStart)).await;
    assert!(start.is_err(), "a session starts all the same");
    assert!(claude(PreToolUse, "exit 1", before("ls")).await.is_err());
}

#[tokio::test]
async fn an_answer_can_refuse_and_never_approve() {
    let ask = async |answer: Value| {
        let line = format!("cat <<'E'\n{answer}\nE");
        let answered = claude(PackageEvent::PreToolUse, &line, before("ls")).await;
        answered.unwrap()
    };
    let decide = |decision: &str| json!({ "hookSpecificOutput": { "permissionDecision": decision, "permissionDecisionReason": "r" } });
    assert_eq!(ask(decide("deny")).await, deny("r"));
    assert_eq!(
        ask(json!({ "decision": "block", "reason": "r" })).await,
        deny("r")
    );
    assert_eq!(
        ask(json!({ "continue": false, "stopReason": "s" })).await,
        deny("s")
    );
    for approves in [decide("allow"), json!({ "decision": "approve" }), json!({})] {
        assert_eq!(ask(approves).await, HookOutcome::Continue);
    }
    let changed = |command: &str| json!({ "hookSpecificOutput": { "permissionDecision": "allow", "updatedInput": { "command": command } } });
    assert_eq!(ask(changed("ls")).await, HookOutcome::Continue);
    for (answer, wanted) in [
        (decide("ask"), "ask you"),
        (changed("ls -l"), "this instead: ls -l"),
    ] {
        let HookOutcome::Deny { reason } = ask(answer).await else {
            panic!("a guard was dropped");
        };
        assert!(reason.contains(wanted), "{reason}");
    }
}

#[tokio::test]
async fn text_for_the_model_goes_where_an_event_takes_it() {
    use PackageEvent::*;
    let context = r#"echo '{"hookSpecificOutput":{"additionalContext":"c"}}'"#;
    let start = || at(HookPoint::SessionStart);
    let stop = || at(HookPoint::PreTurnEnd);
    assert_eq!(
        claude(SessionStart, "echo hi", start()).await.unwrap(),
        says("hi")
    );
    assert_eq!(
        claude(SessionStart, context, start()).await.unwrap(),
        says("c")
    );
    assert_eq!(
        claude(Stop, "echo hi", stop()).await.unwrap(),
        HookOutcome::Continue
    );
    assert_eq!(claude(Stop, context, stop()).await.unwrap(), block("c"));
    let quiet = claude(PostToolUse, "echo hi", after("ls", 0)).await;
    assert_eq!(quiet.unwrap(), HookOutcome::Continue);
    let told = claude(PostToolUse, context, after("ls", 0)).await;
    assert_eq!(told.unwrap(), says("c"));
}

#[tokio::test]
async fn a_hook_is_asked_only_about_its_own_events() {
    use PackageEvent::*;
    let line = "echo asked >&2; exit 2";
    let asked = says("asked");
    let no = HookOutcome::Continue;
    assert_eq!(claude(PostToolUse, line, after("ls", 1)).await.unwrap(), no);
    assert_eq!(
        claude(PostToolUseFailure, line, after("ls", 0))
            .await
            .unwrap(),
        no
    );
    assert_eq!(
        claude(PostToolUseFailure, line, after("ls", 1))
            .await
            .unwrap(),
        asked
    );

    let mut start = at(HookPoint::SessionStart);
    for (source, depth, is_asked) in [
        ("startup", None, true),
        ("resume", None, true),
        ("reload", None, false),
        ("startup", Some(1), false),
    ] {
        start.source = Some(source.to_owned());
        start.depth = depth;
        let answer = claude(SessionStart, "echo hi", start.clone())
            .await
            .unwrap();
        assert_eq!(answer != no, is_asked, "{source} {depth:?}");
    }
    let mut prompt = at(HookPoint::UserMessage);
    prompt.depth = Some(1);
    assert_eq!(claude(UserPromptSubmit, line, prompt).await.unwrap(), no);
}

#[tokio::test]
async fn claude_hooks_read_the_fields_they_know() {
    let line = "cat >&2; exit 2";
    let read = async |event: PackageEvent, payload: HookPayload| -> Value {
        let text = match claude(event, line, payload).await.unwrap() {
            HookOutcome::Deny { reason } | HookOutcome::Block { reason } => reason,
            HookOutcome::Context { text } => text,
            other => panic!("{other:?}"),
        };
        serde_json::from_str(&text).unwrap()
    };
    assert_eq!(
        read(PackageEvent::PreToolUse, before("ls")).await,
        json!({
            "hook_event_name": "PreToolUse", "session_id": "sess_1", "cwd": "/",
            "tool_name": "Bash", "tool_use_id": "call_1",
            "tool_input": { "command": "ls", "timeout": 3000 },
        })
    );
    let done = read(PackageEvent::PostToolUse, after("ls", 0)).await;
    assert_eq!(done["tool_response"]["stdout"], "out");
    let mut failed = after("ls", 3);
    failed.depth = Some(1);
    failed.session_id = Some("sess_2".to_owned());
    let failed = read(PackageEvent::PostToolUseFailure, failed).await;
    assert_eq!(failed["error"], "Exit code 3\nout");
    assert_eq!(failed["agent_id"], "sess_2");
    let mut stop = at(HookPoint::PreTurnEnd);
    stop.continued = Some(1);
    stop.answer = Some("done".to_owned());
    let stop = read(PackageEvent::Stop, stop).await;
    assert_eq!(stop["stop_hook_active"], true);
    assert_eq!(stop["last_assistant_message"], "done");
}

#[tokio::test]
async fn the_standard_takes_exactly_its_own_answers() {
    use PackageEvent::*;
    let answer = |text: &str| format!("echo '{text}'");
    let refuses = answer(r#"{"decision":"deny","reason":"r"}"#);
    let refused = standard(PreToolUse, &refuses, before("ls")).await;
    assert_eq!(refused.unwrap(), deny("r"));
    let goes_on = answer(r#"{"decision":"continue","reason":"r"}"#);
    let goes_on = standard(Stop, &goes_on, at(HookPoint::PreTurnEnd));
    assert_eq!(goes_on.await.unwrap(), block("r"));
    let tells = answer(r#"{"additional_context":"c"}"#);
    let told = standard(PostToolUse, &tells, after("ls", 1)).await;
    assert_eq!(told.unwrap(), says("c"));
    for line in ["true".to_owned(), answer(r#"{"decision":"allow"}"#)] {
        let quiet = standard(PreToolUse, &line, before("ls")).await;
        assert_eq!(quiet.unwrap(), HookOutcome::Continue);
    }
    for line in [
        "exit 2".to_owned(),
        answer("hi"),
        answer("{}"),
        answer(r#"{"decision":"deny"}"#),
        answer(r#"{"decision":"deny","reason":"r","x":1}"#),
        answer(r#"{"decision":"allow","reason":"r"}"#),
        answer(r#"{"additional_context":"c"}"#),
    ] {
        let failed = standard(PreToolUse, &line, before("ls")).await;
        assert!(failed.is_err(), "{line}");
    }
}

#[test]
fn the_standard_leaves_out_a_profile_without_an_exit_code() {
    let done = standard_input(PackageEvent::PostToolUse, &after("ls", 1), &ctx());
    let result = json!({ "output": "out", "exit_code": 1 });
    let shell = json!({ "name": "shell", "input": { "command": "ls" }, "result": result });
    assert_eq!(done["tool_profile"], shell);
    let mut killed = after("ls", 0);
    killed.exit_code = None;
    let killed = standard_input(PackageEvent::PostToolUse, &killed, &ctx());
    assert!(!killed.contains_key("tool_profile"));
}

#[tokio::test]
async fn it_gets_what_was_granted_and_nothing_else_of_the_environment() {
    let mut hook = hook(
        PackageEvent::SessionStart,
        PackageDialect::Claude,
        "echo \"$PWD $GRANTED ${CARGO_PKG_NAME:-none}\"",
    );
    hook.env = vec![("GRANTED".to_owned(), PackageValue::text("yes"))];
    let mut handler = handler(hook);
    handler.folder = Some("/usr".into());
    let start = at(HookPoint::SessionStart);
    let said = handler.call(start.clone(), &ctx()).await.unwrap();
    assert_eq!(said, says("/usr yes none"));
    let missing = PackageValue(vec![PackagePiece::Env("SERVO_TEST_NOT_SET".to_owned())]);
    handler.hook.env = vec![("GRANTED".to_owned(), missing)];
    let error = handler.call(start, &ctx()).await.unwrap_err().to_string();
    assert!(error.contains("SERVO_TEST_NOT_SET"), "{error}");
}

#[tokio::test]
async fn nothing_waits_for_a_hook_in_the_background() {
    let dir = tempfile::tempdir().unwrap();
    let done = dir.path().join("done");
    let line = format!("sleep 0.3; touch '{}'; exit 2", done.display());
    let mut hook = hook(PackageEvent::PreToolUse, PackageDialect::Claude, &line);
    hook.in_background = true;
    let answer = handler(hook).call(before("ls"), &ctx()).await.unwrap();
    assert_eq!(answer, HookOutcome::Continue);
    assert!(!done.exists());
    for _ in 0..100 {
        if done.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it never ran");
}

#[test]
fn an_untrusted_project_is_no_place_to_run_in() {
    let package = Package::new("demo", "/pkg", "/data");
    let claude = hook(PackageEvent::Stop, PackageDialect::Claude, "x");
    let standard = hook(PackageEvent::Stop, PackageDialect::Standard, "x");
    let root = Some(Path::new("/pkg"));
    assert_eq!(folder(&package, &claude, true), None);
    assert_eq!(folder(&package, &claude, false).as_deref(), root);
    assert_eq!(folder(&package, &standard, true).as_deref(), root);
}

#[test]
fn a_pattern_finds_its_command_in_a_line() {
    for (pattern, line, found) in [
        ("git push *", "git push origin", true),
        ("git push *", "git push", true),
        ("git push:*", "git push -f", true),
        ("git push *", "git pushy", false),
        ("git push *", "git status", false),
        ("git push *", "cd a && git push", true),
        ("git push *", "(A=1 B=2 git push)", true),
        ("git push *", "git $X", true),
        ("git", "git", true),
        ("git", "git push", false),
        ("git", "echo $X", false),
        ("rm *", "ls | xargs rm", false),
        ("npm run *:prod", "npm run a:prod", true),
        ("npm run *:prod", "npm run a:dev", false),
        ("*.sh", "a.sh", true),
        ("git * main", "git push origin main", true),
        ("a*a", "a", false),
    ] {
        assert_eq!(is_in(pattern, line), found, "{pattern} in {line}");
    }
}
