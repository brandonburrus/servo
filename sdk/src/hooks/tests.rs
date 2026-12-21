use super::*;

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

/// The window belongs to the session, not to a plugin: every plugin's context
/// reads the one value the host last set, and an unset window is unknown.
#[test]
fn every_context_reads_the_models_window_the_host_last_set() {
    let state = SessionState::new();
    let id = SessionId::from("sess_1");
    let first = state.ctx(&id, "/work".as_ref(), "context");
    let second = state.ctx(&id, "/work".as_ref(), "compaction");
    assert_eq!(first.context_window(), None);

    state.set_context_window(Some(200_000));
    assert_eq!(first.context_window(), Some(200_000));
    assert_eq!(second.context_window(), Some(200_000));

    state.set_context_window(None);
    assert_eq!(
        first.context_window(),
        None,
        "a switch to an unknown window"
    );
}

/// The model belongs to the session too: absent until the host says, replaced
/// by a switch, and the same for every plugin's context.
#[test]
fn every_context_reads_the_model_the_host_last_set() {
    let state = SessionState::new();
    let id = SessionId::from("sess_1");
    let first = state.ctx(&id, "/work".as_ref(), "budgeting");
    let second = state.ctx(&id, "/work".as_ref(), "context");
    assert_eq!(first.model(), None, "unknown until the host says");

    let sonnet = ModelRef {
        provider: "anthropic".to_owned(),
        model: "sonnet".to_owned(),
    };
    state.set_model(Some(sonnet.clone()));
    assert_eq!(first.model(), Some(sonnet));
    assert_eq!(second.model().map(|m| m.model), Some("sonnet".to_owned()));

    let local = ModelRef {
        provider: "local".to_owned(),
        model: "qwen".to_owned(),
    };
    state.set_model(Some(local.clone()));
    assert_eq!(first.model(), Some(local), "a switch replaces it");

    state.set_model(None);
    assert_eq!(second.model(), None, "a switch to no known model");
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
    ctx.warn("dropped on the floor");

    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&heard);
    state.set_warner(Arc::new(move |plugin: &str, message: &str| {
        sink.lock().unwrap().push(format!("{plugin}: {message}"));
    }));
    ctx.warn("the window is unknown");
    assert_eq!(
        *heard.lock().unwrap(),
        ["compaction: the window is unknown"],
        "tagged with the plugin the context was minted for"
    );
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

#[test]
fn the_point_is_read_back_from_the_event() {
    let mut input = "hi".to_owned();
    assert_eq!(
        HookEvent::UserMessage { input: &mut input }.point(),
        HookPoint::UserMessage
    );
    let mut call = BashCall {
        args: BashArgs {
            command: "ls".to_owned(),
            description: "list".to_owned(),
            dir: None,
            timeout: None,
        },
        call_id: CallId::from("call_1"),
    };
    assert_eq!(
        HookEvent::ToolBefore { call: &mut call }.point(),
        HookPoint::ToolBefore
    );
}
