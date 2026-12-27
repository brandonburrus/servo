use super::*;
use crate::protocol::{ModelRef, Usage};

#[test]
fn state_is_per_plugin_and_outlives_one_hook_call() {
    let state = SessionState::new();
    let mine = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "jobs");
    mine.with_state(|count: &mut u32| *count += 1);
    mine.with_state(|count: &mut u32| *count += 1);
    assert_eq!(mine.with_state(|count: &mut u32| *count), 2);

    // The same session, another plugin's view: a fresh value of the same type.
    let theirs = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "hello");
    assert_eq!(theirs.with_state(|count: &mut u32| *count), 0);
    assert_eq!(mine.with_state(|count: &mut u32| *count), 2);
}

/// The session view belongs to the session, not to a plugin: every plugin's
/// context reads one snapshot the host last published.
#[test]
fn every_context_reads_the_view_the_host_last_set() {
    let state = SessionState::new();
    let id = SessionId::from("sess_1");
    let first = state.ctx(&id, "/work".as_ref(), "context");
    let second = state.ctx(&id, "/work".as_ref(), "compaction");
    assert_eq!(first.info(), SessionView::default());

    let sonnet = ModelRef {
        provider: "anthropic".to_owned(),
        model: "sonnet".to_owned(),
    };
    let usage = Usage::new(1_200, 80, Some(900), None);
    let view = SessionView {
        model: Some(sonnet.clone()),
        api: Some("anthropic-messages".to_owned()),
        context_window: Some(200_000),
        last_usage: Some(usage),
        depth: 2,
    };
    state.set_view(view.clone());
    assert_eq!(first.info(), view);
    assert_eq!(second.info(), view);

    let switched = SessionView {
        model: Some(ModelRef {
            provider: "local".to_owned(),
            model: "qwen".to_owned(),
        }),
        api: Some("openai-chat".to_owned()),
        context_window: Some(0),
        last_usage: None,
        depth: 0,
    };
    state.set_view(switched);
    let info = first.info();
    assert_eq!(info.model.map(|m| m.model), Some("qwen".to_owned()));
    assert_eq!(info.context_window, None, "zero is an unknown window");
    assert_eq!(second.info().api.as_deref(), Some("openai-chat"));
}

/// Redaction belongs to the session: every plugin's context scrubs through what
/// the host last set, and a host that set nothing leaves the text alone.
#[test]
fn a_context_redacts_through_what_the_host_set_and_leaves_text_alone_otherwise() {
    let state = SessionState::new();
    let id = SessionId::from("sess_1");
    let first = state.ctx(&id, "/work".as_ref(), "checkpoints");
    let second = state.ctx(&id, "/work".as_ref(), "jobs");
    assert_eq!(
        first.redact("key sk-live-1"),
        "key sk-live-1",
        "until the host says"
    );

    state.set_redactor(Some(Arc::new(|text: &str| {
        text.replace("sk-live-1", "[redacted]")
    })));
    assert_eq!(first.redact("key sk-live-1"), "key [redacted]");
    assert_eq!(second.redact("key sk-live-1"), "key [redacted]");
    assert_eq!(first.redact("nothing here"), "nothing here");

    state.set_redactor(None);
    assert_eq!(
        first.redact("key sk-live-1"),
        "key sk-live-1",
        "a host that withdraws it"
    );
}

/// A plugin's directory is named from the session's, and by the plugin the
/// context was minted for, so one plugin cannot be handed another's.
#[test]
fn a_plugins_directory_is_the_sessions_own_with_the_plugins_id() {
    let state = SessionState::new();
    let id = SessionId::from("sess_1");
    let checkpoints = state.ctx(&id, "/work".as_ref(), "checkpoints");
    assert_eq!(checkpoints.plugin_dir(), None, "until the host says");

    state.set_session_dir(Some(PathBuf::from("/s/sessions/sess_1")));
    assert_eq!(
        checkpoints.plugin_dir(),
        Some(PathBuf::from("/s/sessions/sess_1/plugins/checkpoints"))
    );
    let jobs = state.ctx(&id, "/work".as_ref(), "jobs");
    assert_eq!(
        jobs.plugin_dir(),
        Some(PathBuf::from("/s/sessions/sess_1/plugins/jobs"))
    );

    state.set_session_dir(None);
    assert_eq!(checkpoints.plugin_dir(), None, "a host that withdraws it");
}

/// A hook has no handle on a session that did not give it one, and a warning
/// has nowhere to go until the host says where.
#[test]
fn a_context_has_no_session_and_no_warning_channel_until_the_host_sets_them() {
    let state = SessionState::new();
    let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "compaction");
    assert!(ctx.session().is_none());
    ctx.warn("dropped on the floor", "try again");

    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&heard);
    state.set_warner(Arc::new(move |plugin: &str, warning: crate::Warning| {
        sink.lock()
            .unwrap()
            .push(format!("{plugin}: {} ({})", warning.message, warning.hint));
    }));
    ctx.warn("the window is unknown", "set the model's context window");
    assert_eq!(
        *heard.lock().unwrap(),
        ["compaction: the window is unknown (set the model's context window)"],
        "tagged with the plugin the context was minted for"
    );

    let notices = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&notices);
    state.set_noticer(Arc::new(move |kind, message: &str| {
        sink.lock().unwrap().push((kind, message.to_owned()));
    }));
    ctx.notice(
        crate::protocol::NoticeKind::Compaction,
        "nothing to compact",
    );
    assert_eq!(
        *notices.lock().unwrap(),
        [(
            crate::protocol::NoticeKind::Compaction,
            "nothing to compact".to_owned()
        )]
    );
}

#[derive(Debug)]
struct Unlimited;

#[async_trait]
impl Spending for Unlimited {
    fn limits(&self) -> Vec<crate::SpendLimit> {
        Vec::new()
    }

    async fn restore(&self) -> Result<()> {
        Ok(())
    }

    fn reached(&self) -> Option<crate::LimitReached> {
        None
    }

    fn reserve(&self, _: Option<crate::Spend>) -> Option<crate::LimitReached> {
        None
    }
}

/// The account is the session's, so every plugin asks the same one.
#[test]
fn every_context_reaches_the_account_the_host_set() {
    let state = SessionState::new();
    let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "budgeting");
    assert!(ctx.spending().is_none(), "until the host says");

    state.set_spending(Arc::new(Unlimited));
    let other = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "other");
    let shared = |ctx: &SessionCtx| ctx.spending().expect("an account");
    assert!(shared(&ctx).limits().is_empty());
    assert!(Arc::ptr_eq(&shared(&ctx), &shared(&other)));
}

struct PanicsOnDefault;

impl Default for PanicsOnDefault {
    fn default() -> Self {
        panic!("a plugin's default value blew up");
    }
}

#[test]
fn a_panicking_default_does_not_poison_the_session() {
    let state = SessionState::new();
    let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "jobs");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ctx.with_state(|_: &mut PanicsOnDefault| ())
    }));
    assert!(panicked.is_err());

    // The shared map was not held while the default ran, so it is still usable.
    ctx.with_state(|count: &mut u32| *count += 1);
    assert_eq!(ctx.with_state(|count: &mut u32| *count), 1);
}

#[test]
fn a_rewritten_output_keeps_its_counts_honest() {
    let mut output = BashOutput {
        call_id: CallId::from("call_1"),
        exit_code: Some(0),
        signal: None,
        timed_out: false,
        interrupted: false,
        duration_ms: 5,
        text: "one\n".to_owned(),
        truncated: false,
        output_path: None,
        output_bytes: 4,
        output_lines: 1,
        binary: false,
        job: None,
    };
    output.set_text("one\ntwo\nthree");
    assert_eq!(output.output_bytes, 13);
    assert_eq!(output.output_lines, 3);

    // A truncated output's counts describe the file, not the tail.
    output.truncated = true;
    output.output_path = Some(PathBuf::from("/s/out.txt"));
    output.set_text("tail");
    assert_eq!(output.output_bytes, 13, "the file still says what it wrote");
    assert_eq!(output.output_lines, 3);

    // A binary output's counts are the command's, and `text` is a description
    // of bytes it never showed, so a rewrite leaves them alone too.
    output.truncated = false;
    output.output_path = None;
    output.binary = true;
    output.set_text("<binary output, 900 bytes>");
    assert_eq!(output.output_bytes, 13, "the bytes are still the command's");
    assert_eq!(output.output_lines, 3);
}

/// Every configurable point's payload has a fixed wire name and fixed field
/// names: a handler reads these keys, so renaming one breaks every hook.
#[test]
fn configured_payloads_are_pinned_on_the_wire() {
    let payload = |point, fill: &dyn Fn(&mut HookPayload)| {
        let mut payload = HookPayload::new(point);
        payload.session_id = Some("sess_1".to_owned());
        payload.cwd = Some("/work".to_owned());
        fill(&mut payload);
        payload
    };
    let payloads = vec![
        payload(HookPoint::Headless, &|p| {
            p.approval_policy = Some("always".to_owned());
            p.depth = Some(1);
        }),
        payload(HookPoint::InstructionsLoaded, &|p| {
            p.trigger = Some("startup".to_owned());
            p.contribution = Some("instructions".to_owned());
            p.kind = Some("context_file".to_owned());
            p.path = Some("AGENTS.md".to_owned());
            p.bytes = Some(42);
            p.truncated = Some(false);
        }),
        payload(HookPoint::SessionStart, &|p| {
            p.source = Some("startup".to_owned());
        }),
        payload(HookPoint::SessionEnd, &|p| {
            p.reason = Some("completed".to_owned());
        }),
        payload(HookPoint::UserMessage, &|p| {
            p.prompt = Some("hello".to_owned());
            p.source = Some("user".to_owned());
        }),
        payload(HookPoint::TurnEnd, &|p| {
            p.turn_id = Some("turn_1".to_owned());
            p.reason = Some("completed".to_owned());
        }),
        payload(HookPoint::Interrupt, &|p| {
            p.turn_id = Some("turn_1".to_owned());
            p.source = Some("turn".to_owned());
        }),
        payload(HookPoint::ToolBefore, &|p| {
            p.call_id = Some("call_1".to_owned());
            p.tool_name = Some("bash".to_owned());
            p.tool_input = Some(serde_json::json!({"command": "ls"}));
        }),
        payload(HookPoint::ToolAfter, &|p| {
            p.call_id = Some("call_1".to_owned());
            p.tool_name = Some("bash".to_owned());
            p.tool_input = Some(serde_json::json!({"command": "ls"}));
            p.tool_output = Some(serde_json::json!("out"));
            p.exit_code = Some(0);
            p.timed_out = Some(false);
            p.truncated = Some(false);
        }),
        payload(HookPoint::PreCompaction, &|p| {
            p.trigger = Some("manual".to_owned());
            p.tokens_before = Some(1_200);
        }),
        payload(HookPoint::PostCompaction, &|p| {
            p.trigger = Some("auto".to_owned());
            p.replaced = Some(2);
            p.merged = Some(1);
            p.removed_bytes = Some(100);
            p.summary_bytes = Some(50);
            p.tokens_before = Some(1_200);
            p.prompt_cache = Some(true);
        }),
        payload(HookPoint::PermissionRequest, &|p| {
            p.approval_id = Some("apr_1".to_owned());
            p.call_id = Some("call_1".to_owned());
            p.kind = Some("sandbox.escalation".to_owned());
            p.detail = Some(serde_json::json!({"exit_code": 1}));
            p.offer = Some(serde_json::json!({"write": ["/out"]}));
        }),
        payload(HookPoint::WorktreeCreate, &|p| {
            p.source = Some("manual".to_owned());
            p.name = Some("feature".to_owned());
            p.root = Some("/repo".to_owned());
            p.branch = Some("feature".to_owned());
        }),
        payload(HookPoint::WorktreeRemove, &|p| {
            p.path = Some("/repo/.worktree/feature".to_owned());
            p.root = Some("/repo".to_owned());
            p.branch = Some("feature".to_owned());
        }),
        payload(HookPoint::PreModelSwitch, &|p| {
            p.from = Some(serde_json::json!({"model": "old", "provider": "anthropic"}));
            p.to = Some(serde_json::json!({"model": "new", "provider": "anthropic"}));
            p.reasoning_changed = Some(true);
        }),
        payload(HookPoint::PostModelSwitch, &|p| {
            p.from = Some(serde_json::json!({"model": "old", "provider": "anthropic"}));
            p.to = Some(serde_json::json!({"model": "new", "provider": "anthropic"}));
            p.reasoning_changed = Some(false);
        }),
        payload(HookPoint::McpElicitation, &|p| {
            p.server = Some("fixture".to_owned());
            p.request_id = Some("answer".to_owned());
            p.mode = Some("form".to_owned());
            p.message = Some("Need your name".to_owned());
            p.requested_schema = Some(serde_json::json!({"type": "object"}));
        }),
        payload(HookPoint::McpElicitationResult, &|p| {
            p.server = Some("fixture".to_owned());
            p.request_id = Some("answer".to_owned());
            p.mode = Some("form".to_owned());
            p.action = Some("accept".to_owned());
            p.source = Some("user".to_owned());
            p.accepted_fields = Some(vec!["name".to_owned()]);
        }),
    ];
    let json = serde_json::to_string_pretty(&payloads).expect("the payloads serialize");
    insta::assert_snapshot!(json);
}

/// Like the window, the over-limit flag is the session's fact: every
/// plugin's context reads the one value the host last set.
#[test]
fn every_context_reads_whether_the_last_request_was_refused_for_its_length() {
    let state = SessionState::new();
    let id = SessionId::from("sess_1");
    let first = state.ctx(&id, "/work".as_ref(), "context");
    let second = state.ctx(&id, "/work".as_ref(), "compaction");
    assert!(!first.rejected_for_length(), "false until the host says");

    state.set_rejected_for_length(true);
    assert!(first.rejected_for_length());
    assert!(second.rejected_for_length());

    state.set_rejected_for_length(false);
    assert!(!first.rejected_for_length(), "the next reply clears it");
}

#[test]
fn a_stop_made_for_a_kind_carries_the_kind_and_the_hint() {
    let kind = StopKind::new(StopKind::LIMIT);
    assert_eq!(
        TurnStartAnswer::stop_for(kind.clone(), "reached", "raise it"),
        TurnStartAnswer::Stop {
            reason: "reached".to_owned(),
            kind: Some(kind.clone()),
            hint: Some("raise it".to_owned()),
        }
    );
    assert_eq!(
        ModelRequestAnswer::stop_for(kind.clone(), "reached", "raise it"),
        ModelRequestAnswer::Stop {
            reason: "reached".to_owned(),
            patch: None,
            kind: Some(kind),
            hint: Some("raise it".to_owned()),
        }
    );
}

#[test]
fn a_plain_stop_has_no_kind_or_hint_on_the_wire_and_reads_back_without_them() {
    let wire = serde_json::json!({ "Stop": { "reason": "no" } });
    assert_eq!(
        serde_json::to_value(TurnStartAnswer::stop("no")).unwrap(),
        wire
    );
    assert_eq!(
        serde_json::from_value::<TurnStartAnswer>(wire).unwrap(),
        TurnStartAnswer::stop("no")
    );
}

#[test]
fn a_tool_after_patch_keeps_its_annotations_across_the_boundary() {
    let wire = serde_json::json!({
        "text": "out",
        "annotations": [{ "plugin": "", "kind": "attached", "data": { "paths": ["a.md"] } }]
    });

    let patch: ToolAfterPatch = serde_json::from_value(wire.clone()).unwrap();

    assert_eq!(serde_json::to_value(patch).unwrap(), wire);
}

/// Starts nothing, and says what it was asked to start.
#[derive(Default)]
struct Asked(Mutex<Vec<SpawnSpec>>);

impl Executor for Asked {
    fn id(&self) -> &str {
        "asked"
    }

    fn info(&self) -> crate::ExecutorInfo {
        crate::ExecutorInfo::new(true, "asked")
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        lock(&self.0).push(spec);
        Err(Error::Process("nothing starts here".to_owned()))
    }
}

/// A process of a plugin has the environment of the session's commands, with its own on top.
#[tokio::test]
async fn a_plugin_starts_a_process_as_the_session_does() {
    let state = SessionState::new();
    let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "jobs");
    let refused = |result: Result<Box<dyn ExecChild>>| match result {
        Ok(_) => panic!("nothing starts here"),
        Err(error) => error.to_string(),
    };
    let nothing = refused(ctx.spawn(SpawnSpec::new("git", "/work")).await);
    assert!(nothing.contains("nothing to run a process in"), "{nothing}");
    assert!(!ctx.is_sandboxed());

    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let asked = Arc::new(Asked::default());
    state.set_confinement(
        asked.clone(),
        vec![pair("PATH", "/bin"), pair("LANG", "de")],
    );
    let spec = SpawnSpec::new("git", "/work").with_env(vec![pair("LANG", "C")]);
    refused(ctx.spawn(spec).await);
    assert_eq!(
        lock(&asked.0)[0].env,
        [pair("PATH", "/bin"), pair("LANG", "C")]
    );
}

/// Only a folder inside the plugin's own, and not by way of a link.
#[tokio::test]
async fn a_plugin_opens_only_its_own_state() {
    let temp = tempfile::tempdir().expect("temp");
    let session = temp.path().canonicalize().expect("canonical");
    let state = SessionState::new();
    let asked = Arc::new(Asked::default());
    state.set_confinement(asked.clone(), Vec::new());
    state.set_session_dir(Some(session.clone()));
    let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "jobs");
    let own = session.join("plugins/jobs");
    let other = session.join("plugins/other/store");
    for dir in [&own.join("store"), &other] {
        std::fs::create_dir_all(dir).expect("dirs");
    }
    let link = own.join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, &link).expect("linked");
    for refused in [&own, &other, &link, &own.join("gone"), &session] {
        let spec = SpawnSpec::new("git", "/work").with_own_state(Some(refused.clone()));
        assert!(ctx.spawn(spec).await.is_err());
        assert!(lock(&asked.0).is_empty(), "{}", refused.display());
    }
    let spec = SpawnSpec::new("git", "/work").with_own_state(Some(own.join("store")));
    assert!(ctx.spawn(spec).await.is_err());
    assert_eq!(lock(&asked.0).len(), 1);
}
