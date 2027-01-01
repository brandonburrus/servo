use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use servo_agent_core::StoreError;
use servo_agent_core::{
    DiscardEvents, NewSession, OpenSession, PluginSet, SessionStore, Sources, load,
};
use servo_agent_plugin_sdk::Error;
use servo_agent_plugin_sdk::{Reaped, ReasoningEffort, ReasoningInfo, SessionId};

use crate::app::Prepared;
use crate::args::Resume;
use crate::plugins;

use super::{
    NO_SESSION, Request, build, config_warnings, effective_hook_timeouts, hook_timeouts,
    ignored_effort_warnings, lock, missing, models_dev_refresh, scan, settle_below,
    settle_descendants, settle_refresh_within, spec, workspace,
};

fn id() -> SessionId {
    SessionId::from("20260101-120000-dead".to_owned())
}

/// The config a prepared session is built from: one endpoint naming the
/// variable its key is in.
///
/// The variable is `PATH` because two different environments have to agree:
/// `load` checks the key against the `Sources`, and `Prepared::provider`
/// reads it out of the process. Rust 2024 makes writing the process
/// environment unsafe, so the test names one every shell already has and
/// gives the `Sources` a value of its own. The test is that the endpoint is
/// set up at all, not what the key holds.
pub(crate) const CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.example.test/v1",
                "api_key_env": "PATH"
            }
        }
    }"#;

/// A prepared session for `dir`, assembled the way `app::prepare` does but
/// from sources the test owns: the environment a session sees is not the one
/// the person running the suite happens to have.
pub(crate) fn prepared(dir: &std::path::Path) -> Prepared {
    prepared_with(dir, CONFIG)
}

pub(crate) fn prepared_with(dir: &std::path::Path, config: &str) -> Prepared {
    let config_path = dir.join("config.json");
    fs::write(&config_path, config).expect("write the config");
    let user_config = config_path.clone();
    let sources = Sources::new(dir)
        .with_user_config(config_path)
        .with_env("PATH", "sk-test");
    let config = load(&sources, None).expect("a usable config");
    let plugins = crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        &config.plugins,
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the required plugins");
    let store = plugins.secret_store();
    let redaction = plugins
        .redaction()
        .with_seeds(config.credential_values_from_env(&sources.env));
    redaction.withhold(config.secret_env_names());
    Prepared {
        config,
        cwd: dir.to_path_buf(),
        plugins,
        home: Some(dir.join("home")),
        user_config: Some(user_config),
        env: sources.env,
        store,
        redaction,
        policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
        overrides: crate::app::Given::default(),
    }
}

pub(crate) fn new_session(cwd: &str) -> NewSession {
    NewSession {
        cwd: cwd.to_owned(),
        model: "gpt-5".to_owned(),
        provider: "openai".to_owned(),
        api: "chat_completions".to_owned(),
        servo_version: "0.1.0".to_owned(),
    }
}

fn request(store: &SessionStore, prepared: Prepared, open: Arc<OpenSession>) -> Request {
    Request {
        store: store.clone(),
        log: open.log(),
        open,
        workspace: "/work".to_owned(),
        resuming: false,
        left: crate::run::LeftRunning::nothing(),
        descendants: Vec::new(),
        prepared,
        params: serde_json::Map::new(),
        output_schema: None,
        limits: servo_agent_plugin_sdk::SpendLimits::default(),
        effort: None,
        forward: Arc::new(DiscardEvents),
        asks: false,
        owner_questions: false,
        approve: None,
        telemetry: crate::telemetry::TelemetryCell::new(),
        logging: crate::logging::LoggingCell::new(),
        policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
        first: super::First::default(),
    }
}

/// The `session.created` record, written the way the session writes it when
/// it is first used: nothing else in a log can be read without it.
fn created(id: &SessionId) -> servo_agent_plugin_sdk::CommittedPayload {
    servo_agent_plugin_sdk::CommittedPayload::SessionCreated {
        system_prompt_layout: None,
        schema_version: servo_agent_core::SCHEMA_VERSION,
        session_id: id.clone(),
        parent_id: None,
        depth: 0,
        cwd: "/work".to_owned(),
        model: "gpt-5".to_owned(),
        provider: "openai".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "local".to_owned(),
        servo_version: "0.1.0".to_owned(),
        plugins: Vec::new(),
        system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("00"),
        system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:00"),
        reasoning_effort: None,
        forked_from: None,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        chat: false,
    }
}

/// A model whose provider declares the levels `low`, `medium`, and `high`,
/// and whose default is `medium`.
pub(crate) const LEVELS: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.example.test/v1",
                "api_key_env": "PATH",
                "capabilities": {"reasoning": {"efforts": ["low", "medium", "high"]}},
                "models": {"gpt-5": {"default_reasoning_effort": "medium"}}
            }
        }
    }"#;

/// A level left in `extra_body` is never sent, so the run says so.
#[test]
fn the_flag_outranks_config_and_a_person_outranks_both() {
    use super::effective_approval;
    use servo_agent_core::PermissionsConfig;
    use servo_agent_plugin_sdk::ApprovalPolicy::{Always, Never};
    for (asks, flag, configured, expected) in [
        (false, None, Never, Never),
        (false, None, Always, Always),
        (false, Some(Never), Always, Never),
        (false, Some(Always), Never, Always),
        (true, None, Always, Always),
    ] {
        let permissions = PermissionsConfig {
            headless: configured,
            roots: vec![PathBuf::from("/opt/out")],
            hosts: vec!["example.test".to_owned()],
            ..PermissionsConfig::default()
        };
        let report = effective_approval(asks, flag, &permissions);
        assert_eq!(report.headless, expected, "{flag:?} {configured:?}");
        assert_eq!(report.asks, asks);
        assert_eq!(report.roots, permissions.roots);
        assert_eq!(report.hosts, permissions.hosts);
    }
}

#[tokio::test]
async fn a_reasoning_effort_in_extra_body_is_warned_about() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let config = LEVELS.replace(
        r#""api_key_env": "PATH","#,
        r#""api_key_env": "PATH", "extra_body": {"reasoning_effort": "high"},"#,
    );
    let built = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        ..request(&store, prepared_with(dir.path(), &config), open)
    })
    .await
    .expect("a session");
    assert!(
        built.warnings.iter().any(|warning| warning
            .message
            .starts_with("providers.openai.extra_body.reasoning_effort is ignored")),
        "{:?}",
        built.warnings
    );
}

#[test]
fn a_reviewer_that_can_change_under_its_cutoff_is_warned_about() {
    let dir = tempfile::tempdir().expect("temp dir");
    let warned = |api: &str, model: &str| {
        let config = format!(
            r#"{{"model": {{"default": "openai/m", "permissions": "judge/{model}"}},
                "providers": {{
                    "openai": {{"base_url": "http://localhost/v1", "api_key_env": "PATH"}},
                    "judge": {{
                        "api": "{api}", "base_url": "http://localhost/v1", "api_key_env": "PATH"
                    }}}}}}"#
        );
        !config_warnings(&prepared_with(dir.path(), &config).config).is_empty()
    };
    assert!(warned("systemone", "jev-latest"));
    assert!(!warned("systemone", "jev-1.13"));
    assert!(!warned("chat_completions", "gpt-latest"));

    let gateway = r#"{"model": {"default": "or/m", "permissions": "or/~typesafe/jev-latest"},
        "providers": {"or": {"preset": "openrouter", "api_key_env": "PATH"}}}"#;
    let config = prepared_with(dir.path(), gateway).config;
    assert!(!config_warnings(&config).is_empty(), "behind a gateway too");
}

#[test]
fn an_effort_is_warned_about_where_the_api_would_read_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let warned = |api: &str, extra_body: &str| {
        let config = format!(
            r#"{{"model": {{"default": "mine/m"}}, "providers": {{"mine": {{
                "api": "{api}", "base_url": "http://localhost/v1", "api_key_env": "PATH",
                "extra_body": {extra_body}}}}}}}"#
        );
        ignored_effort_warnings(&prepared_with(dir.path(), &config).config.providers)
            .into_iter()
            .map(|warning| {
                let (key, _) = warning
                    .message
                    .split_once(" is ignored")
                    .expect("what is ignored");
                key.to_owned()
            })
            .collect::<Vec<String>>()
    };
    for (api, setting, nested) in [
        (
            "messages",
            "output_config.effort",
            r#""output_config": {"effort": "high"}"#,
        ),
        (
            "responses",
            "reasoning.effort",
            r#""reasoning": {"effort": "high"}"#,
        ),
        (
            "generate_content",
            "generationConfig.thinkingConfig.thinkingLevel",
            r#""generationConfig": {"thinkingConfig": {"thinkingLevel": "high"}}"#,
        ),
        (
            "interactions",
            "generation_config.thinking_level",
            r#""generation_config": {"thinking_level": "high"}"#,
        ),
    ] {
        let setting = format!("providers.mine.extra_body.{setting}");
        assert_eq!(
            warned(api, &format!("{{{nested}}}")),
            std::slice::from_ref(&setting)
        );
        assert_eq!(
            warned(api, &format!(r#"{{"reasoning_effort": "high", {nested}}}"#)),
            [
                "providers.mine.extra_body.reasoning_effort".to_owned(),
                setting
            ]
        );
        // Sent as it is to an API that has no such field of its own.
        assert!(warned("chat_completions", &format!("{{{nested}}}")).is_empty());
    }
    for (api, nothing_dropped) in [
        ("messages", "{}"),
        ("messages", r#"{"output_config": {"format": null}}"#),
        ("responses", r#"{"reasoning": null}"#),
        ("responses", r#"{"reasoning": {"summary": null}}"#),
        ("responses", r#"{"reasoning": {"effort": null}}"#),
        (
            "generate_content",
            r#"{"generationConfig": {"thinkingConfig": {"thinkingBudget": 1024}}}"#,
        ),
        (
            "interactions",
            r#"{"generation_config": {"thinking_summaries": "none"}}"#,
        ),
    ] {
        assert!(warned(api, nothing_dropped).is_empty(), "{nothing_dropped}");
    }
}

/// A session that has already run, so a resume has a log to pick up.
///
/// The session is built the way a surface builds it and then commits its
/// `session.created`: a session is only named on disk once it holds a
/// message, so the record the resume reads is written here the way the first
/// turn writes it.
/// Let the runtime drop the tasks a dropped build aborted, so the lock they
/// held is free.
async fn settle() {
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

async fn stored(dir: &std::path::Path) -> (SessionStore, SessionId) {
    stored_with(dir, CONFIG, None).await
}

pub(crate) async fn stored_with(
    dir: &std::path::Path,
    config: &str,
    effort: Option<&str>,
) -> (SessionStore, SessionId) {
    stored_in("/work", dir, config, effort).await
}

/// The same for a session that works in `work`, which a resume needs to be there.
pub(crate) async fn stored_in(
    work: &str,
    dir: &std::path::Path,
    config: &str,
    effort: Option<&str>,
) -> (SessionStore, SessionId) {
    let store = SessionStore::new(dir.join("store"));
    let open = Arc::new(store.create(new_session(work)).expect("a session"));
    let log = Arc::clone(&open);
    let built = build(request(&store, prepared_with(dir, config), open))
        .await
        .expect("a session");
    let id = built.session.id().clone();
    drop(built);
    // The build hosts the `context` command, so it started a dispatcher whose
    // accepting task still holds the session until the runtime has dropped it.
    settle().await;
    let mut payload = created(&id);
    if let servo_agent_plugin_sdk::CommittedPayload::SessionCreated {
        cwd,
        reasoning_effort,
        ..
    } = &mut payload
    {
        *cwd = work.to_owned();
        *reasoning_effort =
            effort.map(|level| ReasoningEffort::parse(level).expect("a valid test effort"));
    }
    servo_agent_core::Emitter::new(log.sink(Arc::new(DiscardEvents))).commit(payload);
    drop(log);
    (store, id)
}

/// A child of `parent` with a log of its own, committed after whatever was
/// stored before it: what a `delegate` leaves in the store.
fn stored_child(store: &SessionStore, parent: &SessionId) -> SessionId {
    let open = Arc::new(
        store
            .create_child(parent, 1, new_session("/work"))
            .expect("a child session"),
    );
    let id = open.meta().id.clone();
    let mut payload = created(&id);
    if let servo_agent_plugin_sdk::CommittedPayload::SessionCreated {
        parent_id, depth, ..
    } = &mut payload
    {
        *parent_id = Some(parent.clone());
        *depth = 1;
    }
    servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents))).commit(payload);
    id
}

/// A session in `store` with a log of its own: its `session.created`, as the
/// session writes it when it is first used, and then `payloads`.
fn logged(
    store: &SessionStore,
    parent: Option<&SessionId>,
    payloads: Vec<servo_agent_plugin_sdk::CommittedPayload>,
) -> SessionId {
    let depth = u8::from(parent.is_some());
    let open = Arc::new(
        match parent {
            Some(parent) => store.create_child(parent, depth, new_session("/work")),
            None => store.create(new_session("/work")),
        }
        .expect("a session"),
    );
    let id = open.meta().id.clone();
    let mut opening = created(&id);
    if let servo_agent_plugin_sdk::CommittedPayload::SessionCreated {
        parent_id,
        depth: recorded,
        ..
    } = &mut opening
    {
        *parent_id = parent.cloned();
        *recorded = depth;
    }
    let emitter = servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents)));
    emitter.commit(opening);
    for payload in payloads {
        emitter.commit(payload);
    }
    id
}

/// More events on the end of a session's log, numbered on from what is there.
fn appended(
    store: &SessionStore,
    id: &SessionId,
    payloads: Vec<servo_agent_plugin_sdk::CommittedPayload>,
) {
    let open = Arc::new(store.open(id).expect("the session reads"));
    let last = open
        .events()
        .last()
        .and_then(|event| event.seq())
        .unwrap_or(0);
    let emitter = servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents)));
    emitter.adopt_seq(last);
    for payload in payloads {
        emitter.commit(payload);
    }
}

/// What the parent's log says when a command starts a child: the only place
/// the link is written.
fn link(store: &SessionStore, parent: &SessionId, child: &SessionId) {
    appended(
        store,
        parent,
        vec![servo_agent_plugin_sdk::CommittedPayload::ChildSpawned {
            child_id: child.clone(),
            kind: servo_agent_plugin_sdk::ChildKind::Child,
            spec: servo_agent_plugin_sdk::ChildSpawnSpec::new("go"),
            agent_id: None,
        }],
    );
}

fn turn_started() -> servo_agent_plugin_sdk::CommittedPayload {
    servo_agent_plugin_sdk::CommittedPayload::TurnStarted {
        turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
    }
}

/// What an earlier resume found running in a session and did not get to record,
/// which is where a verdict about a command that no longer exists lives.
fn leave(store: &SessionStore, id: &SessionId, reaped: Vec<Reaped>) {
    let pending: Vec<(Reaped, Option<String>)> = reaped
        .into_iter()
        .enumerate()
        .map(|(index, reaped)| (reaped, Some(format!("5000-{index}.guard"))))
        .collect();
    store
        .lock_only(id)
        .expect("the lock")
        .remember_reaped(&pending)
        .expect("remember");
}

fn kept_pending(store: &SessionStore, id: &SessionId) -> bool {
    store.dir(id).expect("a path").join("reaped").exists()
}

fn events_of(store: &SessionStore, id: &SessionId) -> Vec<servo_agent_plugin_sdk::EventPayload> {
    store
        .committed(id)
        .expect("the log reads")
        .into_iter()
        .map(|event| event.payload)
        .collect()
}

fn temp_store() -> (tempfile::TempDir, SessionStore) {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    (dir, store)
}

/// A command a killed servo started a child from is settled with the child: the
/// child is a session of its own, so its commands are stopped, its turn is read
/// as the one that was running, and it is held until the resume has written
/// what it found.
#[test]
fn a_session_the_resumed_one_started_is_stopped_and_read() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    assert!(recovery.is_empty(), "{recovery:?}");
    assert!(!below.unlisted);
    let [node] = &below.nodes[..] else {
        panic!("one session below it: {}", below.nodes.len());
    };
    assert_eq!(
        node.summary(),
        servo_agent_core::Descendant {
            id: child,
            interrupted: true,
            reaped: vec![Reaped::Stopped { pid: 4242 }],
            unsettled: false,
            children: Vec::new(),
        }
    );
    assert!(node.left.rewrite, "its own file may be rewritten");
    assert!(node.open.is_some(), "it is held for the repair");
}

/// A session whose last turn finished left nothing running and was not what the
/// killed servo was waiting on.
#[test]
fn a_session_below_that_finished_its_turn_is_not_interrupted() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(
        &store,
        Some(&root),
        vec![
            turn_started(),
            servo_agent_plugin_sdk::CommittedPayload::TurnFinished {
                turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
                reason: servo_agent_plugin_sdk::TurnReason::Completed,
                stopped_by: None,
            },
        ],
    );
    link(&store, &root, &child);

    let below = settle_below(&store, &root, &mut Vec::new());

    let [node] = &below.nodes[..] else {
        panic!("one session below it");
    };
    assert!(!node.summary().interrupted);
    assert!(node.summary().reaped.is_empty());
}

/// A session with one finished turn and a prompt blob on disk, which is what a
/// fork needs of its source.
fn finished_once(store: &SessionStore) -> SessionId {
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let id = open.meta().id.clone();
    let mut opening = created(&id);
    if let servo_agent_plugin_sdk::CommittedPayload::SessionCreated {
        system_prompt_blob, ..
    } = &mut opening
    {
        *system_prompt_blob = open.write_blob(b"the prompt").expect("the prompt blob");
    }
    let emitter = servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents)));
    emitter.commit(opening);
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: servo_agent_plugin_sdk::MsgId::from("msg_1"),
        content: Vec::new(),
        steered: false,
        queue_id: None,
    });
    emitter.commit(turn_started());
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::TurnFinished {
        turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
        reason: servo_agent_plugin_sdk::TurnReason::Completed,
        stopped_by: None,
    });
    id
}

/// A provider that caches by conversation is told of one for a session and its forks.
#[test]
fn a_fork_goes_on_in_the_conversation_of_its_source() {
    let (_dir, store) = temp_store();
    let root = finished_once(&store);
    let fork = store.fork(&root, None).expect("a fork").id;
    let again = store.fork(&fork, None).expect("a fork of the fork").id;
    for id in [&root, &fork, &again] {
        let open = store.open(id).expect("it opens");
        assert_eq!(crate::plan::conversation(&open), root);
    }
}

/// A fork copies the record that names its source's child, and the child is
/// still the source's: resuming the fork walks nothing below it, so the
/// command the child left running is left for the source's own resume, which
/// is the one whose log was waiting on it.
#[test]
fn a_fork_leaves_the_sessions_its_source_started_for_the_source() {
    let (_dir, store) = temp_store();
    let root = finished_once(&store);
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
    let forked = store.fork(&root, None).expect("a fork of the whole log");

    let mut recovery = Vec::new();
    let below = settle_below(&store, &forked.id, &mut recovery);

    assert!(
        below.nodes.is_empty(),
        "{} below the fork",
        below.nodes.len()
    );
    assert!(recovery.is_empty(), "{recovery:?}");
    assert!(
        kept_pending(&store, &child),
        "what the child left is still there for the source's resume"
    );
    let own = settle_below(&store, &root, &mut Vec::new());
    assert_eq!(own.nodes.len(), 1, "the source still finds its child");
}

/// The tree is walked all the way down: a grandchild is a session with its own
/// `run/`, and the command it left running is the one still writing.
#[test]
fn the_sessions_below_a_child_are_settled_too() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let grandchild = logged(&store, Some(&child), vec![turn_started()]);
    link(&store, &child, &grandchild);
    leave(&store, &grandchild, vec![Reaped::Stopped { pid: 77 }]);

    let below = settle_below(&store, &root, &mut Vec::new());

    let [middle] = &below.nodes[..] else {
        panic!("one session below the root");
    };
    let [bottom] = &middle.children[..] else {
        panic!("one session below the child");
    };
    assert_eq!(bottom.id, grandchild);
    assert_eq!(bottom.left.left_behind, [Reaped::Stopped { pid: 77 }]);
    assert!(bottom.interrupted);
    assert_eq!(
        middle.summary().children,
        [bottom.summary()],
        "what is below a session is what it is summarised with"
    );
}

/// Whoever holds a session owns it, and everything it started: this resume
/// does not take it, says who has it, and cannot claim what it was running was
/// stopped. It does not look below it either.
#[test]
fn a_session_another_process_holds_is_unsettled_and_not_looked_below() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let grandchild = logged(&store, Some(&child), vec![turn_started()]);
    link(&store, &child, &grandchild);
    leave(&store, &grandchild, vec![Reaped::Stopped { pid: 77 }]);
    let held = store.lock_only(&child).expect("another process holds it");

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);
    drop(held);

    let [node] = &below.nodes[..] else {
        panic!("it is still reported");
    };
    assert_eq!(
        node.summary(),
        servo_agent_core::Descendant {
            id: child.clone(),
            interrupted: false,
            reaped: Vec::new(),
            unsettled: true,
            children: Vec::new(),
        },
        "held elsewhere is an outcome that cannot be confirmed"
    );
    assert!(node.open.is_none(), "there is nothing here to repair");
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(
        recovery[0].message.contains(child.as_str())
            && recovery[0].message.contains("is held open")
            && recovery[0]
                .message
                .contains("its own work is settled there"),
        "{recovery:?}"
    );
    assert!(
        kept_pending(&store, &grandchild),
        "what is below it was not touched"
    );
}

/// A log can name a session below itself; a hand-edited one can name a session
/// above, and the walk ends rather than waiting on a lock this process holds.
#[test]
fn a_log_that_names_an_ancestor_does_not_loop() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    link(&store, &child, &root);
    link(&store, &child, &child);

    let below = settle_below(&store, &root, &mut Vec::new());

    let [node] = &below.nodes[..] else {
        panic!("the child is found once");
    };
    assert_eq!(node.id, child);
    assert!(node.children.is_empty(), "neither itself nor the root");
    assert!(
        !node.left.unsettled,
        "a session already visited is not a lock held"
    );
}

/// A session whose directory is gone has nothing left to settle, and that is
/// not a command that may still be running.
#[test]
fn a_session_that_is_gone_has_nothing_to_settle() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    link(
        &store,
        &root,
        &SessionId::from("20260101-120000-gone".to_owned()),
    );

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    assert!(below.nodes.is_empty());
    assert!(!below.unlisted);
    assert!(recovery.is_empty(), "{recovery:?}");
}

/// A child whose directory was made and never started ran nothing; it is not a
/// session, and nothing about the directory is deleted by passing through it.
#[test]
fn a_session_that_was_never_started_is_skipped_and_kept() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let unborn = SessionId::from("20260101-120000-unborn".to_owned());
    fs::create_dir_all(store.dir(&unborn).expect("a path")).expect("a directory");
    link(&store, &root, &unborn);

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    assert!(below.nodes.is_empty());
    assert!(recovery.is_empty(), "{recovery:?}");
    assert!(
        store.dir(&unborn).expect("a path").is_dir(),
        "a directory passed through is not one this took back"
    );
}

/// A child whose log will not read cannot be repaired, but what was stopped
/// in it is still the resumed session's to say, and the file that remembers it
/// stays for a resume that can read the log.
#[test]
fn a_session_whose_log_cannot_be_read_still_reports_what_it_left_running() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let grandchild = logged(&store, Some(&child), vec![turn_started()]);
    link(&store, &child, &grandchild);
    leave(&store, &child, vec![Reaped::Stopped { pid: 5 }]);
    leave(&store, &grandchild, vec![Reaped::Stopped { pid: 6 }]);
    let log = store
        .dir(&child)
        .expect("a path")
        .join(servo_agent_core::EVENTS_FILE);
    let mut written = fs::read(&log).expect("the log");
    written.extend_from_slice(b"{\"seq\":99,\"type\":\"user.message\"}\n");
    fs::write(&log, written).expect("corrupt it");

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    let [node] = &below.nodes[..] else {
        panic!("it is still reported");
    };
    assert_eq!(node.left.left_behind, [Reaped::Stopped { pid: 5 }]);
    assert!(node.left.unsettled, "its log could not be closed");
    assert!(!node.interrupted, "it could not be read to say");
    assert!(node.open.is_none());
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(recovery[0].message.contains(child.as_str()), "{recovery:?}");
    assert!(
        kept_pending(&store, &child),
        "its verdicts are not forgotten"
    );
    let [bottom] = &node.children[..] else {
        panic!("what is below it is still found: a corrupt line hides no child");
    };
    assert_eq!(bottom.left.left_behind, [Reaped::Stopped { pid: 6 }]);
}

/// A session whose log will not read has nothing to repair, so the resume gives
/// its lock back at once instead of holding a session it can never close until
/// the resume ends. What can be read below it is still held for its repair.
#[test]
fn a_session_whose_log_cannot_be_read_is_let_go_at_once() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let grandchild = logged(&store, Some(&child), vec![turn_started()]);
    link(&store, &child, &grandchild);
    let log = store
        .dir(&child)
        .expect("a path")
        .join(servo_agent_core::EVENTS_FILE);
    let mut written = fs::read(&log).expect("the log");
    written.extend_from_slice(b"{\"seq\":99,\"type\":\"user.message\"}\n");
    fs::write(&log, written).expect("corrupt it");

    let below = settle_below(&store, &root, &mut Vec::new());

    assert!(
        store.lock_only(&child).is_ok(),
        "nothing is left to repair in it, so another process may take it"
    );
    assert!(
        matches!(
            store.lock_only(&grandchild),
            Err(StoreError::SessionLocked { .. })
        ),
        "what can be read below it is held until it is closed"
    );
    drop(below);
}

/// Whoever settled a session holds it until the resume has written what it
/// found; a second resume in the meantime is told so.
#[test]
fn the_sessions_below_stay_locked_until_they_are_let_go() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);

    let below = settle_below(&store, &root, &mut Vec::new());
    assert!(matches!(
        store.lock_only(&child),
        Err(StoreError::SessionLocked { .. })
    ));
    drop(below);

    assert!(store.lock_only(&child).is_ok(), "it is free once let go");
}

/// The log that names the children is how they are found, so one that cannot
/// be read leaves whatever they were running unaccounted for.
#[test]
fn a_log_that_cannot_name_its_children_leaves_them_unaccounted_for() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let log = store
        .dir(&root)
        .expect("a path")
        .join(servo_agent_core::EVENTS_FILE);
    fs::remove_file(&log).expect("remove the log");
    fs::create_dir(&log).expect("a log that is a directory");

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    assert!(below.nodes.is_empty());
    assert!(below.unlisted);
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(recovery[0].message.contains(root.as_str()), "{recovery:?}");
}

/// An id comes out of a log file, and the line that names it is printed as it
/// is: one a hand-edited log filled with a terminal sequence is shown without it.
#[test]
fn a_session_id_in_a_line_the_pass_says_cannot_carry_a_terminal_escape() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    link(
        &store,
        &root,
        &SessionId::from("a/\u{1b}]0;owned\u{7}b".to_owned()),
    );

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    assert_eq!(
        below.nodes.len(),
        1,
        "an id that cannot be opened is reported"
    );
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(!recovery[0].message.contains('\u{1b}'), "{:?}", recovery[0]);
    assert!(!recovery[0].message.contains('\u{7}'), "{:?}", recovery[0]);
    assert!(
        recovery[0].message.contains("could not be opened"),
        "{recovery:?}"
    );
}

/// A line the pass could not act on names the session it is about, because the
/// person has to find it to look.
#[test]
fn what_could_not_be_settled_in_a_session_below_names_that_session() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let run = store
        .dir(&child)
        .expect("a path")
        .join(servo_agent_core::RUN_DIR);
    fs::create_dir_all(&run).expect("the run directory");
    fs::write(run.join("5000-0.guard"), b"not a record\n").expect("a record");

    let mut recovery = Vec::new();
    let below = settle_below(&store, &root, &mut recovery);

    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(
        recovery[0]
            .message
            .starts_with(&format!("session {}: ", child.as_str())),
        "{recovery:?}"
    );
    assert!(
        recovery[0].message.contains("could not be parsed"),
        "{recovery:?}"
    );
    assert!(below.nodes[0].left.unsettled);
}

/// No session is nested deeper than a byte can say, so a log that names
/// sessions past that is one that was edited: it is not followed, and what is
/// below it is not claimed settled.
#[test]
fn a_tree_deeper_than_a_session_can_be_is_not_followed() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);

    let mut recovery = Vec::new();
    let below = super::walk(
        &store,
        &root,
        super::DEEPEST + 1,
        &mut std::collections::BTreeSet::new(),
        &mut recovery,
    );

    assert!(below.nodes.is_empty(), "not followed");
    assert!(below.unlisted, "not claimed settled");
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(recovery[0].message.contains("255"), "{recovery:?}");
}

/// 255 is the deepest a session can be, and it starts no child: the session
/// there is settled like any other, and looking for what it started finds
/// nothing to refuse. Only a log that names a session below it is edited.
#[test]
fn a_session_at_the_deepest_level_that_started_nothing_is_settled_without_a_warning() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 5 }]);

    let mut recovery = Vec::new();
    let below = super::walk(
        &store,
        &root,
        super::DEEPEST,
        &mut std::collections::BTreeSet::new(),
        &mut recovery,
    );

    assert!(recovery.is_empty(), "{recovery:?}");
    assert!(!below.unlisted);
    let [node] = &below.nodes[..] else {
        panic!("the child is reported: {}", below.nodes.len());
    };
    assert_eq!(node.left.left_behind, [Reaped::Stopped { pid: 5 }]);
    assert!(
        !node.left.unsettled,
        "nothing it could have started is unknown"
    );
    assert!(node.children.is_empty());
}

/// A session whose own commands were stopped and whose log was read is still
/// not settled when the sessions it started cannot be looked for: it is the
/// one that has to say so, because the pass above it listed it without trouble.
#[test]
fn a_session_whose_children_could_not_be_looked_for_is_not_called_settled() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let grandchild = logged(&store, Some(&child), vec![turn_started()]);
    link(&store, &child, &grandchild);

    // The child sits at the deepest level, which cannot start a child, so
    // its log naming one is as far as the pass goes.
    let mut recovery = Vec::new();
    let below = super::walk(
        &store,
        &root,
        super::DEEPEST,
        &mut std::collections::BTreeSet::new(),
        &mut recovery,
    );

    assert!(!below.unlisted, "the root's own children were listed");
    let [node] = &below.nodes[..] else {
        panic!("the child is still reported: {}", below.nodes.len());
    };
    assert!(node.interrupted, "its own log was read");
    assert!(node.open.is_some(), "and is held for the repair");
    assert!(node.children.is_empty(), "what it names is not followed");
    assert!(node.left.unsettled, "what that left running is not known");
    assert_eq!(recovery.len(), 1, "{recovery:?}");
    assert!(recovery[0].message.contains(child.as_str()), "{recovery:?}");
}

#[test]
fn closing_a_session_below_keeps_its_saved_usage_up_to_date() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let root = logged(&store, None, Vec::new());
    let request = servo_agent_plugin_sdk::CommittedPayload::ModelSideRequest {
        req_id: servo_agent_plugin_sdk::ReqId::from("side_1"),
        purpose: "title".to_owned(),
        provider: "openai".to_owned(),
        model: "gpt-5".to_owned(),
        finish_reason: servo_agent_plugin_sdk::FinishReason::new("stop"),
        usage: servo_agent_plugin_sdk::Usage::new(10, 2, None, None),
        latency_ms: 1,
        cache_ttl: None,
    };
    let child = logged(&store, Some(&root), vec![turn_started(), request]);
    link(&store, &root, &child);
    let child_dir = store.dir(&child).expect("a path");
    assert!(!servo_agent_plugin_sdk::usage_file::path(&child_dir).exists());

    let below = settle_below(&store, &root, &mut Vec::new());
    settle_descendants(below.nodes);

    let log = child_dir.join(servo_agent_core::EVENTS_FILE);
    let saved = servo_agent_plugin_sdk::usage_file::read_for(&child_dir, &log)
        .expect("closing the descendant saved its usage");
    assert_eq!(saved.requests.len(), 1);
}

/// Once the resumed session has said what it found, the log of the session
/// below is closed the way a resume closes any log, and the file that kept its
/// verdicts is let go because the log now has them. The lock is released, and
/// the index it left says how it ended instead of reading `active` forever.
#[test]
fn the_log_of_a_session_below_is_closed_and_what_was_pending_is_forgotten() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);

    let below = settle_below(&store, &root, &mut Vec::new());
    settle_descendants(below.nodes);

    let events = events_of(&store, &child);
    let [.., closed, recorded] = &events[..] else {
        panic!("a closed turn and a record: {events:?}");
    };
    assert!(
        matches!(
            closed,
            servo_agent_plugin_sdk::EventPayload::TurnFinished {
                reason: servo_agent_plugin_sdk::TurnReason::Interrupted,
                ..
            }
        ),
        "{closed:?}"
    );
    assert!(
        matches!(
            recorded,
            servo_agent_plugin_sdk::EventPayload::CommandReaped {
                pid: 4242,
                outcome: servo_agent_plugin_sdk::ReapOutcome::Stopped,
                session_id: None,
                ..
            }
        ),
        "its own group is its own: {recorded:?}"
    );
    assert!(!kept_pending(&store, &child), "the log has it now");
    assert!(store.lock_only(&child).is_ok(), "and the lock is let go");
    let listed = store.list(Some("/work")).expect("a listing").entries;
    let meta = listed.iter().find(|meta| meta.id == child).expect("listed");
    assert_eq!(
        meta.status,
        servo_agent_plugin_sdk::SessionStatus::Interrupted,
        "a repaired child does not list as active forever"
    );
}

/// A file that could not be read may hold the only account of a group still
/// running, so it is not this run's to remove, whatever the log now says.
#[test]
fn a_file_that_could_not_be_rewritten_is_kept_when_the_log_is_closed() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let pending = store.dir(&child).expect("a path").join("reaped");
    fs::write(&pending, b"not an outcome list").expect("a file nothing can read");

    let below = settle_below(&store, &root, &mut Vec::new());
    assert!(!below.nodes[0].left.rewrite);
    assert!(below.nodes[0].left.unsettled);
    settle_descendants(below.nodes);

    assert_eq!(fs::read(&pending).expect("kept"), b"not an outcome list");
    let events = events_of(&store, &child);
    assert!(
        events.iter().any(|event| matches!(
            event,
            servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
        )),
        "the turn is still closed: {events:?}"
    );
}

/// A log that cannot take the repair is left as it was, open turn and
/// verdicts and all, so a later resume of the session above settles it again.
#[test]
fn a_log_that_could_not_be_written_keeps_its_turn_open_and_its_verdicts() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
    let log = store
        .dir(&child)
        .expect("a path")
        .join(servo_agent_core::EVENTS_FILE);
    let before = fs::read(&log).expect("the log");

    let below = settle_below(&store, &root, &mut Vec::new());
    fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o400))
        .expect("a log that takes no append");
    settle_descendants(below.nodes);
    fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("restore the log");

    assert_eq!(fs::read(&log).expect("the log"), before, "nothing landed");
    assert!(
        kept_pending(&store, &child),
        "so the verdicts are still owed"
    );

    // The next resume finds the same thing and finishes the job.
    let again = settle_below(&store, &root, &mut Vec::new());
    assert_eq!(
        again.nodes[0].left.left_behind,
        [Reaped::Stopped { pid: 4242 }]
    );
    assert!(again.nodes[0].interrupted);
    settle_descendants(again.nodes);
    assert!(!kept_pending(&store, &child));
}

/// A level is written before the one below it is forgotten: a crash between
/// them repeats a line on the next resume and loses none. A parent that could
/// not be written leaves its children alone, so what they left is not forgotten
/// by a session whose own log never took it.
#[test]
fn the_sessions_below_a_log_that_could_not_be_written_are_left_for_the_next_resume() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let grandchild = logged(&store, Some(&child), vec![turn_started()]);
    link(&store, &child, &grandchild);
    leave(&store, &grandchild, vec![Reaped::Stopped { pid: 77 }]);
    let log = store
        .dir(&child)
        .expect("a path")
        .join(servo_agent_core::EVENTS_FILE);

    let below = settle_below(&store, &root, &mut Vec::new());
    fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o400))
        .expect("a log that takes no append");
    settle_descendants(below.nodes);
    fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("restore the log");

    assert!(
        kept_pending(&store, &grandchild),
        "the grandchild is not forgotten before the level above it is written"
    );
    assert!(
        !events_of(&store, &grandchild).iter().any(|event| matches!(
            event,
            servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
        )),
        "and its turn is still open"
    );

    let again = settle_below(&store, &root, &mut Vec::new());
    settle_descendants(again.nodes);
    assert!(!kept_pending(&store, &grandchild));
    let events = events_of(&store, &grandchild);
    assert!(
        events.iter().any(|event| matches!(
            event,
            servo_agent_plugin_sdk::EventPayload::CommandReaped { pid: 77, .. }
        )),
        "the grandchild's verdict survived the crash between the levels: {events:?}"
    );
    assert!(
        events_of(&store, &child).iter().any(|event| matches!(
            event,
            servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
        )),
        "and the level above it was written first"
    );
}

/// What a resume settled is settled: the next one finds nothing open, nothing
/// pending, and writes nothing.
#[test]
fn a_second_pass_over_a_settled_tree_finds_nothing_and_writes_nothing() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
    settle_descendants(settle_below(&store, &root, &mut Vec::new()).nodes);
    let settled = events_of(&store, &child);

    let again = settle_below(&store, &root, &mut Vec::new());
    let [node] = &again.nodes[..] else {
        panic!("the child is still below the root");
    };
    assert!(!node.interrupted);
    assert!(node.left.left_behind.is_empty());
    assert!(!node.left.unsettled);
    settle_descendants(again.nodes);

    assert_eq!(
        events_of(&store, &child),
        settled,
        "nothing more was written"
    );
}

/// A session another process holds is not repaired by this resume, whatever
/// else is going on around it.
#[test]
fn a_session_that_could_not_be_taken_is_not_repaired() {
    let (_dir, store) = temp_store();
    let root = logged(&store, None, Vec::new());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    let before = events_of(&store, &child);
    let held = store.lock_only(&child).expect("another process holds it");

    let below = settle_below(&store, &root, &mut Vec::new());
    settle_descendants(below.nodes);
    drop(held);

    assert_eq!(events_of(&store, &child), before);
}

/// The log of a session a delegated child's command was running inside, as a
/// killed servo left it: a turn open in a bash call whose shim had asked the
/// session to run `delegate`.
fn killed_inside_delegate() -> Vec<servo_agent_plugin_sdk::CommittedPayload> {
    use servo_agent_plugin_sdk::{BlobRef, CallId, CommittedPayload, FinishReason, MsgId, ReqId};
    vec![
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from("msg_1"),
            content: Vec::new(),
            steered: false,
            queue_id: None,
        },
        turn_started(),
        CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_2"),
            msg_id: MsgId::from("msg_3"),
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
                    (vec![servo_agent_plugin_sdk::ToolCall::new(
                        CallId::from("call_a"),
                        "bash".to_owned(),
                        r#"{"command":"delegate it","description":"ask"}"#.to_owned(),
                    )])
                    .into_iter()
                    .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: servo_agent_plugin_sdk::Usage::default(),
            latency_ms: 5,
            thought_ms: None,
            reply_blob: Some(BlobRef::new("sha256:raw")),
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        },
        CommittedPayload::ToolStarted {
            call_id: CallId::from("call_a"),
            description: "ask".to_owned(),
            command: "delegate it".to_owned(),
            timeout_s: 30,
            shell: None,
            allowed: None,
        },
        CommittedPayload::CommandInvoked {
            call_id: Some(CallId::from("call_a")),
            invocation_id: servo_agent_plugin_sdk::InvocationId::from("inv_1"),
            name: "delegate".to_owned(),
            argv: Vec::new(),
        },
    ]
}

/// A resume of a session a kill left inside `delegate`, end to end through the
/// assembly: the session above says what the one below left, in its own log and
/// in the result of the call that was waiting on it, and then the session below
/// is closed.
#[tokio::test]
async fn a_resume_records_and_then_closes_the_sessions_it_settled() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, root) = stored(dir.path()).await;
    appended(&store, &root, killed_inside_delegate());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
    let locked = store.lock_only(&root).expect("the lock");
    let below = settle_below(&store, &root, &mut Vec::new());
    let (open, _) = scan(locked).unwrap_or_else(|error| panic!("{}", error.into_fail()));

    let built = build(Request {
        resuming: true,
        descendants: below.nodes,
        ..request(&store, prepared(dir.path()), Arc::new(open))
    })
    .await
    .expect("a resumed session");
    drop(built);
    settle().await;

    let above = events_of(&store, &root);
    let reaped = above
        .iter()
        .position(|event| {
            matches!(
                event,
                servo_agent_plugin_sdk::EventPayload::CommandReaped {
                    pid: 4242,
                    session_id: Some(session),
                    ..
                } if *session == child
            )
        })
        .unwrap_or_else(|| panic!("the group is named against the child: {above:?}"));
    let resumed = above
        .iter()
        .position(|event| {
            matches!(
                event,
                servo_agent_plugin_sdk::EventPayload::SessionResumed { .. }
            )
        })
        .expect("the resume is recorded");
    assert!(resumed < reaped, "after the resume, as a session's own are");
    let note = above
        .iter()
        .find_map(|event| match event {
            servo_agent_plugin_sdk::EventPayload::ToolFinished {
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } => Some(output_inline.clone()),
            _ => None,
        })
        .expect("the call that was waiting is answered");
    assert!(
        note.contains(&format!("waiting on session {}", child.as_str()))
            && note.contains("was stopped"),
        "{note}"
    );

    assert!(
        events_of(&store, &child).iter().any(|event| matches!(
            event,
            servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
        )),
        "the session below is closed after it"
    );
    assert!(!kept_pending(&store, &child));
}

/// The session above is written first, and a log that would not take it is
/// the reason the ones below are left exactly as they were: the verdicts in
/// their files are the only other account of it.
#[tokio::test]
async fn a_resume_whose_own_log_fails_leaves_the_sessions_below_for_the_next() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, root) = stored(dir.path()).await;
    appended(&store, &root, killed_inside_delegate());
    let child = logged(&store, Some(&root), vec![turn_started()]);
    link(&store, &root, &child);
    leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
    let before = events_of(&store, &child);
    let locked = store.lock_only(&root).expect("the lock");
    let below = settle_below(&store, &root, &mut Vec::new());
    let (open, _) = scan(locked).unwrap_or_else(|error| panic!("{}", error.into_fail()));
    let log = open.dir().join(servo_agent_core::EVENTS_FILE);
    fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o400))
        .expect("a log that takes no append");

    let built = build(Request {
        resuming: true,
        descendants: below.nodes,
        ..request(&store, prepared(dir.path()), Arc::new(open))
    })
    .await
    .expect("a session is built even when its log is not writable");
    assert!(built.session.log_failure().is_some(), "the log refused");
    drop(built);
    settle().await;
    fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("restore the log");

    assert_eq!(
        events_of(&store, &child),
        before,
        "the session below is not touched before the one above it is written"
    );
    assert!(kept_pending(&store, &child));
}

/// A fresh session gets a stored prompt but no log: a session that has not
/// said anything yet is not on disk, so nothing lists it and nothing resume
/// finds it, and the `session.created` its first message commits is what
/// brings it into being.
#[tokio::test]
async fn a_fresh_session_is_built_with_its_prompt_stored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let prepared = prepared(dir.path());
    let workspace = dir.path().to_string_lossy().into_owned();
    let built = build(Request {
        workspace: workspace.clone(),
        ..request(&store, prepared, open.clone())
    })
    .await
    .expect("a session");

    assert_eq!(built.session.id(), &open.meta().id);
    assert!(
        built.warnings.is_empty(),
        "nothing was wrong with it: {:?}",
        built.warnings
    );
    // More than one tool installs an `agent`, so whether that name shadows a program
    // is about the machine this runs on.
    let shadowed: Vec<_> = built
        .shadowed
        .iter()
        .filter(|warning| !warning.message.starts_with("the agent command "))
        .collect();
    assert!(shadowed.is_empty(), "{shadowed:?}");

    assert!(
        !open.dir().join(servo_agent_core::EVENTS_FILE).exists(),
        "a session with no message in it has no log"
    );
    // Settling a resume's outcomes syncs the session to disk, which a new one, having
    // none, would only pay for before its first prompt.
    assert!(
        !open.dir().join(servo_agent_core::META_FILE).exists(),
        "nothing was synced for a session that has nothing to settle"
    );
    let blobs: Vec<_> = fs::read_dir(open.dir().join(servo_agent_core::BLOBS_DIR))
        .expect("the blob directory")
        .collect();
    assert_eq!(blobs.len(), 1, "the system prompt is stored with the log");
}

/// The warning from a failed log initialization survives a build that fails
/// after resolving it, so shutdown can still print it.
#[tokio::test]
async fn a_failed_build_keeps_the_logging_warning_for_shutdown() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let mut prepared = prepared(dir.path());
    let home = dir.path().join("home");
    fs::write(&home, "blocker").expect("blocker");
    prepared.home = Some(home);
    prepared.config.sandbox.mode = "docker".to_owned();
    let logging = crate::logging::LoggingCell::new();
    let failed = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        logging: logging.clone(),
        ..request(&store, prepared, open)
    })
    .await
    .err()
    .expect("this build has no next sandbox");
    assert!(failed.message().contains("no executor"), "{failed}");
    assert_eq!(
        logging.take_pending_warning(),
        Some(servo_agent_core::LOGGING_WARNING_MESSAGE),
        "the dropped build must not consume the warning"
    );
    assert_eq!(logging.take_pending_warning(), None);
}

/// A successful build hands the missing-home warning to its frontend and
/// stops later resolves or shutdown from repeating it.
#[tokio::test]
async fn a_successful_build_acknowledges_the_missing_home_warning() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let mut prepared = prepared(dir.path());
    prepared.home = None;
    let logging = crate::logging::LoggingCell::new();
    let built = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        logging: logging.clone(),
        ..request(&store, prepared, open)
    })
    .await
    .expect("a session");
    assert_eq!(
        built
            .warnings
            .iter()
            .map(|warning| warning.message.as_str())
            .collect::<Vec<_>>(),
        [servo_agent_core::LOGGING_WARNING_MESSAGE]
    );
    assert_eq!(logging.take_pending_warning(), None);
}

/// An explicit effort is checked against the model's profile and reaches both
/// the session and the handle its commands and children see.
#[tokio::test]
async fn an_explicit_effort_is_wired_into_the_session_and_hosted_handle() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let built = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        effort: Some(ReasoningEffort::parse("high").expect("a valid level")),
        ..request(&store, prepared_with(dir.path(), LEVELS), open)
    })
    .await
    .expect("a session");
    let expected = ReasoningInfo::default()
        .with_effort(Some("high".to_owned()))
        .with_supported(vec![
            "low".to_owned(),
            "medium".to_owned(),
            "high".to_owned(),
        ])
        .with_source(Some("your config".to_owned()));
    assert_eq!(built.session.reasoning_info(), expected);
    assert_eq!(built.hosted.reasoning(), expected);
}

/// The handle a command and a surface hold names the session's own directory
/// in the store, which is what a plugin's per-session state is named under.
#[tokio::test]
async fn the_hosted_handle_names_the_directory_of_the_session_in_the_store() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let session_dir = open.dir().to_path_buf();
    let built = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        ..request(&store, prepared_with(dir.path(), LEVELS), open)
    })
    .await
    .expect("a session");
    assert_eq!(built.hosted.dir(), Some(session_dir.clone()));
    assert_eq!(
        built.hosted.plugin_dir("checkpoints"),
        Some(session_dir.join("plugins").join("checkpoints"))
    );
}

/// With no flag the model's declared default is the level in force, and the
/// model's levels are what the surface offers.
#[tokio::test]
async fn the_configured_default_effort_is_effective_without_a_flag() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let built = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        ..request(&store, prepared_with(dir.path(), LEVELS), open)
    })
    .await
    .expect("a session");
    let expected = ReasoningInfo::default()
        .with_effort(Some("medium".to_owned()))
        .with_supported(vec![
            "low".to_owned(),
            "medium".to_owned(),
            "high".to_owned(),
        ])
        .with_source(Some("your config".to_owned()));
    assert_eq!(built.session.reasoning_info(), expected);
    assert_eq!(built.hosted.reasoning(), expected);
}

/// Naming a level the model does not declare is refused before the session
/// exists, and the refusal names the model, the level, and what it does take.
#[tokio::test]
async fn an_explicit_effort_the_model_does_not_declare_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let failed = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        effort: Some(ReasoningEffort::parse("max").expect("a valid level")),
        ..request(&store, prepared_with(dir.path(), LEVELS), open)
    })
    .await
    .err()
    .expect("an unsupported level is refused");
    let message = failed.message();
    assert!(message.contains("openai"), "{message}");
    assert!(message.contains("gpt-5"), "{message}");
    assert!(message.contains("max"), "{message}");
    assert!(message.contains("low, medium, high"), "{message}");
    assert!(message.contains("--effort"), "{message}");
}

/// A model declared to have no levels cannot take an explicit effort, and the
/// refusal says where to declare some. One nothing is said about is sent it.
#[tokio::test]
async fn an_explicit_effort_without_declared_levels_points_at_the_config() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let failed = build(Request {
        workspace: dir.path().to_string_lossy().into_owned(),
        effort: Some(ReasoningEffort::parse("low").expect("a valid level")),
        ..request(
            &store,
            prepared_with(
                dir.path(),
                &LEVELS
                    .replace(r#"["low", "medium", "high"]"#, "[]")
                    .replace(r#""default_reasoning_effort": "medium""#, ""),
            ),
            open,
        )
    })
    .await
    .err()
    .expect("a model with no levels refuses an effort");
    let message = failed.message();
    assert!(
        message.contains("declares no reasoning levels"),
        "{message}"
    );
    assert!(
        message.contains("capabilities.reasoning.efforts"),
        "{message}"
    );
}

/// A resumed run's explicit flag overrides the override stored in its log.
#[tokio::test]
async fn a_resume_effort_flag_overrides_the_stored_override() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, id) = stored_with(dir.path(), LEVELS, Some("low")).await;
    let locked = store.lock_only(&id).expect("the lock");
    let (open, torn) = match scan(locked) {
        Ok(scanned) => scanned,
        Err(error) => panic!("the log reads: {}", error.into_fail()),
    };
    assert!(torn.is_none(), "the log is whole: {torn:?}");
    let built = build(Request {
        resuming: true,
        workspace: dir.path().to_string_lossy().into_owned(),
        effort: Some(ReasoningEffort::parse("high").expect("a valid level")),
        ..request(&store, prepared_with(dir.path(), LEVELS), Arc::new(open))
    })
    .await
    .expect("a resumed session");
    assert_eq!(
        built.session.reasoning_info().effort.as_deref(),
        Some("high")
    );
    assert_eq!(built.hosted.reasoning().effort.as_deref(), Some("high"));
}

/// A resume reads the log it locked through `scan`, and the events it commits
/// continue from where the stored ones stopped.
#[tokio::test]
async fn a_resumed_session_is_built_from_the_log_it_locked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, id) = stored(dir.path()).await;
    let prepared = prepared(dir.path());
    let locked = store.lock_only(&id).expect("the lock");
    let (open, torn) = match scan(locked) {
        Ok(scanned) => scanned,
        Err(error) => panic!("the log reads: {}", error.into_fail()),
    };
    assert!(torn.is_none(), "the log is whole: {torn:?}");
    let dir = open.dir().to_path_buf();

    let built = build(Request {
        resuming: true,
        ..request(&store, prepared, Arc::new(open))
    })
    .await
    .expect("a resumed session");

    assert_eq!(built.session.id(), &id);
    let log = fs::read_to_string(dir.join(servo_agent_core::EVENTS_FILE)).expect("the log");
    assert!(log.contains("session.resumed"), "{log}");
    assert!(
        log.contains("session.created"),
        "the earlier events are still there: {log}"
    );
}

/// `--resume` with no id means the newest session a person started in the
/// directory the command was typed in, and an id is resolved to the one it
/// names before anything is locked.
#[tokio::test]
async fn a_resume_resolves_the_session_it_names_before_locking_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, id) = stored(dir.path()).await;
    let mut skipped = Vec::new();

    let latest = match lock(&store, &Resume::Latest, "/work", &mut skipped) {
        Ok(locked) => locked,
        Err(error) => panic!("the newest session in the workspace: {}", error.into_fail()),
    };
    let opened = match latest.into_session() {
        Ok(opened) => opened,
        Err(error) => panic!("its index reads: {}", missing(error).into_fail()),
    };
    assert_eq!(opened.meta().id, id, "the newest one is the one resumed");
    drop(opened);

    // A prefix names the one id it matches, which is what a person typing
    // the first characters of an id expects.
    let prefix = id.as_str()[..8].to_owned();
    let by_prefix = match lock(&store, &Resume::Id(prefix), "/work", &mut skipped) {
        Ok(locked) => locked,
        Err(error) => panic!("a prefix of a stored id: {}", error.into_fail()),
    };
    let opened = match by_prefix.into_session() {
        Ok(opened) => opened,
        Err(error) => panic!("its index reads: {}", missing(error).into_fail()),
    };
    assert_eq!(opened.meta().id, id);
    assert!(
        skipped.is_empty(),
        "nothing had to be left out: {skipped:?}"
    );
}

/// A resume with no id takes the newest session a person started in this
/// directory, and what it had to bypass arrives as a warning rather than as a
/// refusal: one directory whose log cannot be read must not cost the person
/// the session the resume was actually after.
#[tokio::test]
async fn a_resume_with_no_id_takes_the_newest_session_and_reports_what_it_bypassed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, id) = stored(dir.path()).await;
    let broken = store.root().join("20260101-115900-dead");
    fs::create_dir_all(&broken).expect("a session directory");
    fs::write(broken.join("events.jsonl"), [0xff, 0xfe, b'\n']).expect("a log nothing can read");

    let mut skipped = Vec::new();
    let locked = lock(&store, &Resume::Latest, "/work", &mut skipped)
        .unwrap_or_else(|error| panic!("a session to resume: {}", error.into_fail().message()));
    let opened = locked.into_session().expect("the session it locked");
    assert_eq!(opened.meta().id, id, "the newest session in this directory");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].message.contains("20260101-115900-dead"),
        "{}",
        skipped[0].message
    );
}

/// A servo killed inside `delegate` leaves the child as the newest log in the
/// directory. `--resume` with no id continues the parent, which is the one
/// left unfinished; the child is still there to resume by its id.
#[tokio::test]
async fn a_resume_with_no_id_takes_the_parent_over_a_newer_child() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, parent) = stored(dir.path()).await;
    let child = stored_child(&store, &parent);
    let listed = store.list(Some("/work")).expect("a listing").entries;
    assert!(
        listed.iter().any(|meta| meta.id == child),
        "the child is listed: {listed:?}"
    );

    let mut skipped = Vec::new();
    let locked = lock(&store, &Resume::Latest, "/work", &mut skipped)
        .unwrap_or_else(|error| panic!("a session to resume: {}", error.into_fail().message()));
    let opened = locked.into_session().expect("the session it locked");
    assert_eq!(opened.meta().id, parent, "the one a person started");
    drop(opened);

    let by_id = lock(
        &store,
        &Resume::Id(child.as_str().to_owned()),
        "/work",
        &mut skipped,
    )
    .unwrap_or_else(|error| panic!("a child by its id: {}", error.into_fail().message()));
    let opened = by_id.into_session().expect("the child it locked");
    assert_eq!(opened.meta().id, child, "an id still names a child");
}

/// Nothing but children is not an empty directory, and the answer is not the
/// one a frontend gives an empty one: it has to say where the children went.
#[tokio::test]
async fn a_directory_with_only_children_is_refused_with_the_way_to_resume_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    stored_child(&store, &id());
    let refuse = || {
        lock(&store, &Resume::Latest, "/work", &mut Vec::new())
            .expect_err("a child is not what latest resumes")
    };

    let cli = refuse();
    assert!(
        !matches!(cli, super::OpenError::Absent(_)),
        "the phrase for an empty directory would hide the children"
    );
    let said = cli.into_fail();
    assert!(said.to_string().contains("child"), "{said}");
    assert!(said.message().contains("by its id"), "{}", said.message());

    // A surface built on the manager is told the same, in the one string it
    // is handed.
    let manager: Error = refuse().into();
    assert!(
        manager.to_string().contains("servo session ls"),
        "{manager}"
    );
}

/// A resume that names a session the store does not have is an absence, and a
/// session another process holds is a lock: a frontend says different things
/// about them, so the two cannot arrive as the same failure.
#[tokio::test]
async fn a_session_that_is_not_there_is_not_a_session_that_is_locked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, id) = stored(dir.path()).await;
    let mut skipped = Vec::new();

    let absent = lock(
        &store,
        &Resume::Id("nosuchid".to_owned()),
        "/work",
        &mut skipped,
    )
    .expect_err("an id the store never wrote");
    assert!(
        matches!(absent, super::OpenError::Absent(_)),
        "a session that is not there is an absence"
    );

    let held = store.lock_only(&id).expect("the lock this process holds");
    let locked = lock(
        &store,
        &Resume::Id(id.as_str().to_owned()),
        "/work",
        &mut skipped,
    )
    .expect_err("a session this process already holds");
    assert!(
        matches!(locked, super::OpenError::Locked(_)),
        "a lock that cannot be taken is not an absence"
    );
    drop(held);
}

/// The command line's answer is the store's own words, whatever class the
/// refusal was put in for a frontend.
#[test]
fn every_refusal_prints_the_failure_it_was_classified_from() {
    assert!(
        missing(StoreError::NotFound(id()))
            .into_fail()
            .to_string()
            .contains(id().as_str())
    );
    assert!(
        missing(StoreError::Corrupt {
            path: "/store/events.jsonl".into(),
            reason: "not json".to_owned(),
        })
        .into_fail()
        .to_string()
        .contains("not json")
    );
}

/// A `-m` flag is the session's model, and without one the stored model is,
/// spelled the way config parses an endpoint out of it.
#[test]
fn the_model_is_the_flag_or_the_one_the_log_was_written_with() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path());
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));

    assert_eq!(
        spec(None, Some(&open)).as_deref(),
        Some("openai/gpt-5"),
        "a resume keeps the endpoint the session was stored with"
    );
    assert_eq!(
        spec(Some("anthropic/claude"), Some(&open)).as_deref(),
        Some("anthropic/claude"),
        "a flag asked for a different model"
    );
    assert_eq!(spec(None, None), None, "a fresh run names no model");
}

/// A resumed session runs where it was stored; a fresh one runs where the
/// config was found, and a directory with no spelling falls back to the one
/// the store accepted.
#[test]
fn a_session_runs_in_the_directory_it_was_stored_in() {
    let dir = tempfile::tempdir().expect("temp dir");
    let prepared = prepared(dir.path());
    assert_eq!(
        workspace(Some("/stored".to_owned()), &prepared, "/here"),
        "/stored",
        "a resume keeps the directory its index was written with"
    );
    assert_eq!(
        workspace(None, &prepared, "/here"),
        dir.path().to_string_lossy(),
        "a fresh session runs where the config was read"
    );

    use std::os::unix::ffi::OsStringExt as _;
    let mut unreadable = prepared;
    unreadable.cwd = PathBuf::from(OsString::from_vec(b"/work/\xff".to_vec()));
    assert_eq!(
        workspace(None, &unreadable, "/accepted"),
        "/accepted",
        "a directory that has no spelling is not recorded lossily"
    );
}

/// A window or price the cache supplies is the one a refresh keeps current, so a
/// stale cache that lists the model is still refreshed; and an attempt that failed
/// is not repeated by every session that starts within the day.
#[tokio::test]
async fn a_cached_window_and_price_are_still_refreshed_and_a_failed_attempt_is_not_repeated() {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = "http://127.0.0.1:1/api.json";
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
    let mut prepared = prepared(dir.path());
    prepared
        .env
        .insert("SERVO_MODELS_DEV_URL".to_owned(), url.to_owned());
    prepared.config.catalog = servo_agent_core::ModelCatalog::from_catalog(
        r#"{"openai": {"models": {"gpt-5": {"limit": {"context": 1000},
                "cost": {"input": 1, "output": 2}}}}}"#,
        10_000_000 - 90_000,
    )
    .expect("an old catalog");
    assert_eq!(
        prepared
            .config
            .reasoning_profile(&prepared.config.model)
            .context_window,
        Some(1000),
        "the cache already gives the model a window"
    );
    assert!(
        prepared
            .config
            .price_table()
            .get("openai", "gpt-5")
            .is_some(),
        "and a price"
    );
    let (_, path) = models_dev_refresh(&prepared, now).expect("refreshed anyway");

    servo_agent_core::refresh_models_dev(url, &path, now)
        .await
        .expect_err("nothing listens there");
    prepared.config.catalog = servo_agent_core::ModelCatalog::load(&path);

    assert!(
        models_dev_refresh(&prepared, now + Duration::from_secs(60)).is_none(),
        "tried a minute ago"
    );
    assert!(
        models_dev_refresh(&prepared, now + Duration::from_secs(2 * 24 * 3600)).is_some(),
        "tried again two days later"
    );
}

/// A short `servo run` ends while the catalog is still downloading; the fetch
/// recorded its attempt on starting, so dropping it would leave nothing cached
/// and no retry for a day.
#[tokio::test]
async fn a_finished_run_waits_for_a_refresh_that_is_still_fetching() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let done = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&done);
    let refresh = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        flag.store(true, Ordering::SeqCst);
    });

    settle_refresh_within(Some(refresh), Duration::from_secs(5)).await;

    assert!(done.load(Ordering::SeqCst), "the fetch finished first");
}

#[tokio::test]
async fn a_refresh_that_outlasts_the_grace_is_not_waited_for_past_it() {
    let started = std::time::Instant::now();
    let refresh = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(30)).await;
    });

    settle_refresh_within(Some(refresh), Duration::from_millis(50)).await;

    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(50), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
}

#[tokio::test]
async fn no_refresh_and_one_that_failed_settle_at_once() {
    settle_refresh_within(None, Duration::from_secs(30)).await;

    let failed = tokio::spawn(async { panic!("the fetch task fell over") });
    settle_refresh_within(Some(failed), Duration::from_secs(30)).await;
}

/// The compaction plugin waits on a child session, so its manifest asks for
/// longer than the host's default; a configured `hook_timeout_s` still wins, and
/// a plugin that says nothing has none.
#[test]
fn a_plugin_declared_hook_timeout_is_the_default_and_the_config_overrides_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let prepared = prepared(dir.path());

    let defaults = effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins);
    assert_eq!(defaults.get("compaction"), Some(&Duration::from_secs(120)));
    assert_eq!(defaults.get("secrets"), None, "the host default applies");

    let settings: BTreeMap<String, serde_json::Map<String, serde_json::Value>> =
        serde_json::from_value(json!({"compaction": {"hook_timeout_s": 7}})).expect("settings");
    let overridden = effective_hook_timeouts(&prepared.plugins, &settings);
    assert_eq!(overridden.get("compaction"), Some(&Duration::from_secs(7)));
}

fn with_url(mut prepared: crate::app::Prepared, url: &str) -> crate::app::Prepared {
    prepared
        .env
        .insert("SERVO_MODELS_DEV_URL".to_owned(), url.to_owned());
    prepared
}

/// A model whose context window the config states, so the window is settled and
/// only the capability facts the catalog carries can still be missing.
fn with_configured_window(dir: &std::path::Path, url: &str) -> crate::app::Prepared {
    with_url(
        prepared_with(
            dir,
            r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": {
                    "base_url": "https://api.example.test/v1",
                    "api_key_env": "PATH",
                    "models": {"gpt-5": {"context_window": 200000}}
                }}
            }"#,
        ),
        url,
    )
}

const CATALOG_URL: &str = "http://catalog.test/api.json";

fn fetched_at(seconds_ago: u64) -> servo_agent_core::ModelCatalog {
    servo_agent_core::ModelCatalog::from_catalog(
        r#"{"other": {"models": {"m": {"limit": {"context": 1000},
            "cost": {"input": 1, "output": 2}}}}}"#,
        10_000_000 - seconds_ago,
    )
    .expect("a catalog")
}

/// The catalog is fetched while the config leaves anything it would supply to
/// it, once the cache is stale, and never with the fetch turned off, while the
/// cache is fresh, or when the config states all of it.
#[test]
fn the_catalog_is_fetched_only_for_an_unstated_value_with_a_stale_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);

    let unknown = with_url(prepared(dir.path()), CATALOG_URL);
    let (url, path) = models_dev_refresh(&unknown, now).expect("asked for");
    assert_eq!(url, CATALOG_URL);
    assert_eq!(path, dir.path().join("home/cache/models-dev.json"));

    assert!(
        models_dev_refresh(&prepared(dir.path()), now).is_none(),
        "no variable means no fetch under test"
    );
    assert!(
        models_dev_refresh(&with_url(prepared(dir.path()), ""), now).is_none(),
        "an empty variable turns it off"
    );

    let mut fresh = with_url(prepared(dir.path()), CATALOG_URL);
    let priced = r#"{"other": {"models": {"m": {"limit": {"context": 1000},
            "cost": {"input": 1, "output": 2}}}}}"#;
    fresh.config.catalog =
        servo_agent_core::ModelCatalog::from_catalog(priced, 10_000_000 - 60).expect("a catalog");
    assert!(
        models_dev_refresh(&fresh, now).is_none(),
        "a fresh cache is not asked again, even for a model it does not list"
    );

    // What a build that kept no prices wrote: windows fetched a minute ago,
    // and an attempt that has long since aged out.
    let old_cache = dir.path().join("old-cache.json");
    fs::write(
        &old_cache,
        json!({
            "fetched_at": 10_000_000 - 60,
            "attempted_at": 1,
            "windows": {"other": {"m": 1000}}
        })
        .to_string(),
    )
    .expect("an old cache");
    fresh.config.catalog = servo_agent_core::ModelCatalog::load(&old_cache);
    assert!(
        models_dev_refresh(&fresh, now).is_some(),
        "a fresh cache without prices, as an older build wrote it, is asked once more"
    );
}

/// A stated window and a stated price each settle one part of what the catalog
/// supplies; with the capabilities stated too, only both settle the fetch. A
/// cache rate is not a price, and a free price is one.
#[test]
fn a_stated_window_alone_or_a_stated_price_alone_still_asks_the_catalog() {
    let dir = tempfile::tempdir().expect("temp dir");
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
    let window = r#""context_window": 200000"#;
    let price = r#""pricing": {"input_per_mtok": 1, "output_per_mtok": 2}"#;
    let free = r#""pricing": {"input_per_mtok": 0, "output_per_mtok": 0}"#;
    let cache_rates = r#""caching": {"read_per_mtok": 0.1, "write_per_mtok": 1}"#;
    let config = |provider: &str, model: &str| {
        format!(
            r#"{{
                    "model": {{"default": "openai/gpt-5"}},
                    "providers": {{"openai": {{
                        "base_url": "https://api.example.test/v1",
                        "api_key_env": "PATH",
                        "capabilities": {{"reasoning": {{"echo": "none", "efforts": []}}, "parts": ["text"]}},
                        {provider}
                        "models": {{"gpt-5": {{{model}}}}}
                    }}}}
                }}"#
        )
    };

    for (provider, model, asks, why) in [
        ("", "", true, "neither is stated"),
        (
            "",
            window,
            true,
            "the window is stated and the price is not",
        ),
        ("", price, true, "the price is stated and the window is not"),
        (
            &format!("{price},"),
            window,
            false,
            "the window on the model and the price on its provider",
        ),
        (
            "",
            &format!("{window}, {price}"),
            false,
            "both on the model",
        ),
        ("", &format!("{window}, {free}"), false, "free is a price"),
        (
            &format!("{cache_rates},"),
            window,
            true,
            "cache rates alone price nothing",
        ),
    ] {
        let mut prepared = prepared_with(dir.path(), &config(provider, model));
        prepared.env.insert(
            "SERVO_MODELS_DEV_URL".to_owned(),
            "http://catalog.test/".to_owned(),
        );
        assert_eq!(models_dev_refresh(&prepared, now).is_some(), asks, "{why}");
    }
}

/// The catalog also carries capability facts, so a stated window and price do
/// not settle the fetch while a capability it has a fact for is undeclared.
#[test]
fn a_stated_window_and_price_still_ask_the_catalog_for_an_undeclared_capability() {
    let dir = tempfile::tempdir().expect("temp dir");
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
    let echo = r#""reasoning": {"echo": "reasoning", "efforts": ["low"]}"#;
    let parts = r#""parts": ["text"]"#;
    let knob = r#""request": {"tool_choice": "auto"}"#;
    let format = r#""request": {"response_format": "json_object"}"#;
    let seed = r#""request": {"seed": 7}"#;

    for (capabilities, request, asks, why) in [
        (String::new(), "", true, "nothing is declared"),
        (echo.to_owned(), "", true, "the parts are not"),
        (parts.to_owned(), "", true, "the echo is not"),
        (format!("{echo}, {parts}"), "", false, "both are"),
        (
            format!("{echo}, {parts}"),
            seed,
            false,
            "the catalog has no fact about a seed",
        ),
        (
            format!("{echo}, {parts}"),
            knob,
            true,
            "the catalog can refuse a tool knob",
        ),
        (
            format!("{echo}, {parts}"),
            format,
            true,
            "the catalog can refuse a response format",
        ),
        (
            format!(r#"{echo}, {parts}, "request_params": ["tool_choice"]"#),
            knob,
            false,
            "a declared knob is not checked against the catalog",
        ),
    ] {
        let request = match request {
            "" => String::new(),
            request => format!(", {request}"),
        };
        let config = format!(
            r#"{{
                "model": {{"default": "openai/gpt-5"}},
                "providers": {{"openai": {{
                    "base_url": "https://api.example.test/v1",
                    "api_key_env": "PATH",
                    "models": {{"gpt-5": {{
                        "context_window": 200000,
                        "pricing": {{"input_per_mtok": 1, "output_per_mtok": 2}},
                        "capabilities": {{{capabilities}}}{request}
                    }}}}
                }}}}
            }}"#
        );
        let prepared = with_url(prepared_with(dir.path(), &config), CATALOG_URL);
        assert_eq!(models_dev_refresh(&prepared, now).is_some(), asks, "{why}");
    }
}

/// Capability facts come from the same cache as windows, so a model whose window
/// is configured still needs the catalog: without a refresh its facts stay empty
/// or stale for as long as the config states that window.
#[test]
fn a_configured_window_does_not_stop_a_stale_cache_from_refreshing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);

    let mut stated = with_configured_window(dir.path(), CATALOG_URL);
    assert!(
        stated
            .config
            .configured_context_window(&stated.config.model)
            .is_some(),
        "the window is the config's"
    );
    let (url, path) = models_dev_refresh(&stated, now).expect("no cache at all is stale");
    assert_eq!(url, CATALOG_URL);
    assert_eq!(path, dir.path().join("home/cache/models-dev.json"));

    stated.config.catalog = fetched_at(2 * 24 * 3600);
    assert!(
        models_dev_refresh(&stated, now).is_some(),
        "a cache older than a day is stale whatever the config states"
    );
}

#[test]
fn a_configured_window_with_a_fresh_cache_of_facts_is_not_refreshed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
    let mut stated = with_configured_window(dir.path(), CATALOG_URL);
    stated.config.catalog = fetched_at(60);
    assert!(models_dev_refresh(&stated, now).is_none());
}

/// A catalog that cannot be reached is tried once a day, not by every session,
/// and the empty variable that turns the fetch off wins over everything else.
#[test]
fn a_configured_window_keeps_the_one_attempt_a_day_rule_and_the_opt_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);

    let off = with_configured_window(dir.path(), "");
    assert!(
        models_dev_refresh(&off, now).is_none(),
        "an empty variable turns it off for a stale cache too"
    );

    let mut tried = with_configured_window(dir.path(), CATALOG_URL);
    let cache = dir.path().join("home/cache/models-dev.json");
    std::fs::create_dir_all(cache.parent().expect("a parent")).expect("cache dir");
    std::fs::write(
        &cache,
        r#"{"fetched_at": 1, "attempted_at": 9999990, "attempted_version": 4, "windows": {}}"#,
    )
    .expect("a cache after a failed attempt");
    tried.config.catalog = servo_agent_core::ModelCatalog::load(&cache);
    assert!(
        models_dev_refresh(&tried, now).is_none(),
        "an attempt ten seconds ago is not repeated"
    );
    assert!(
        models_dev_refresh(&tried, now + Duration::from_secs(2 * 24 * 3600)).is_some(),
        "tried again two days later"
    );
}

/// A zero would switch every hook off, so the floor is one second.
#[test]
fn a_hook_timeout_is_never_shorter_than_a_second() {
    let settings = |value: serde_json::Value| {
        let map: BTreeMap<String, serde_json::Map<String, _>> =
            serde_json::from_value(json!({ "tui": value })).expect("settings");
        hook_timeouts(&map)
    };

    assert_eq!(
        settings(json!({ "hook_timeout_s": 30 })).get("tui"),
        Some(&Duration::from_secs(30))
    );
    assert_eq!(
        settings(json!({ "hook_timeout_s": 0 })).get("tui"),
        Some(&Duration::from_secs(1)),
        "a zero would time every hook out instantly"
    );
    assert!(
        settings(json!({ "other": true })).is_empty(),
        "a plugin that configured no timeout has none"
    );
    assert!(
        settings(json!({ "hook_timeout_s": "30" })).is_empty(),
        "a timeout that is not a number is not a timeout"
    );
}

#[test]
fn a_session_the_store_does_not_have_is_an_absence() {
    let errors = [
        StoreError::NotFound(id()),
        StoreError::NotInitialized(id()),
        StoreError::NothingToResume {
            cwd: "/work".to_owned(),
            only_children: false,
        },
    ];
    for error in errors {
        let refused: Error = missing(error).into();
        // The one spelling a frontend tells an empty workspace apart by, so it
        // is not reported as some failure.
        assert_eq!(refused.to_string(), format!("Invalid: {NO_SESSION}"));
    }
}

struct LeakyPrompt;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::PromptContribution for LeakyPrompt {
    fn id(&self) -> &'static str {
        "leak"
    }

    fn order(&self) -> i32 {
        50
    }

    async fn render(
        &self,
        _: &servo_agent_plugin_sdk::PromptEnv,
    ) -> Option<servo_agent_plugin_sdk::PromptBlock> {
        Some(servo_agent_plugin_sdk::PromptBlock::new(
            "A contributed block names cli-secret here.",
        ))
    }
}

struct LeakyRedactor;

impl servo_agent_plugin_sdk::Redactor for LeakyRedactor {
    fn id(&self) -> &str {
        "leaky"
    }

    fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let count = text.matches("cli-secret").count();
        servo_agent_plugin_sdk::Redaction::new(text.replace("cli-secret", "[redacted]"), count)
    }
}

struct LeakyPlugin;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::Plugin for LeakyPlugin {
    fn manifest(&self) -> servo_agent_plugin_sdk::Manifest {
        servo_agent_plugin_sdk::Manifest::new("leaky", "0.0.0", "only redaction and a prompt")
    }

    async fn register(
        &self,
        registry: &mut servo_agent_plugin_sdk::Registry,
        config: &servo_agent_plugin_sdk::PluginConfig,
    ) -> servo_agent_plugin_sdk::Result<()> {
        config.expect_no_settings()?;
        registry.prompt(Arc::new(LeakyPrompt));
        registry.service::<dyn servo_agent_plugin_sdk::Redactor>(Arc::new(LeakyRedactor));
        Ok(())
    }
}

fn prepared_with_leaky_redactor(dir: &std::path::Path) -> Prepared {
    let config_path = dir.join("config.json");
    fs::write(&config_path, CONFIG).expect("write the config");
    let user_config = config_path.clone();
    let sources = Sources::new(dir)
        .with_user_config(config_path)
        .with_env("PATH", "sk-test");
    let config = load(&sources, None).expect("a usable config");
    let mut builtins = plugins::builtins();
    builtins.retain(|plugin| plugin.manifest().id != "secrets");
    builtins.push(Arc::new(LeakyPlugin));
    let plugins = crate::blocking::block_on(PluginSet::load(
        &builtins,
        &config.plugins,
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the required plugins");
    let store = plugins.secret_store();
    let redaction = plugins
        .redaction()
        .with_seeds(config.credential_values_from_env(&sources.env));
    redaction.withhold(config.secret_env_names());
    Prepared {
        config,
        cwd: dir.to_path_buf(),
        plugins,
        home: Some(dir.join("home")),
        user_config: Some(user_config),
        env: sources.env,
        store,
        redaction,
        policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
        overrides: crate::app::Given::default(),
    }
}

/// A plugin that registers only a redactor still has it consumed: the prompt
/// the CLI stores and hashes is the redacted one, so the blob, the session's
/// prompt, and the later request cannot disagree.
#[tokio::test]
async fn a_contributed_redactor_redacts_the_prompt_before_it_is_stored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let prepared = prepared_with_leaky_redactor(dir.path());
    let workspace = dir.path().to_string_lossy().into_owned();
    let built = build(Request {
        workspace,
        ..request(&store, prepared, open.clone())
    })
    .await
    .expect("a session");

    let prompt = built.session.prompt().text();
    assert!(!prompt.contains("cli-secret"), "{prompt}");
    assert!(prompt.contains("A contributed block names [redacted] here."));
    let blobs: Vec<_> = fs::read_dir(open.dir().join(servo_agent_core::BLOBS_DIR))
        .expect("the blob directory")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    assert_eq!(blobs.len(), 1, "only the prompt is stored at assembly");
    let stored = fs::read_to_string(&blobs[0]).expect("the prompt blob is text");
    assert_eq!(stored, prompt, "the stored blob is the redacted prompt");
}

#[test]
fn a_resume_that_failed_for_another_reason_is_not_an_absence() {
    let locked: Error = missing(StoreError::SessionLocked {
        id: id(),
        pid: Some(4242),
    })
    .into();
    assert!(matches!(locked, Error::Locked(_)), "{locked}");
    let corrupt: Error = missing(StoreError::Corrupt {
        path: "/store/session.log".into(),
        reason: "not json".to_owned(),
    })
    .into();
    assert!(matches!(corrupt, Error::Hinted { .. }), "{corrupt}");
}

#[test]
fn a_session_needs_the_folder_it_runs_in() {
    let id = SessionId::from("01ABC".to_owned());
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let here = scratch.path().to_str().expect("utf8");
    assert!(super::has_its_folder(&id, here).is_ok());

    let gone = format!("{here}/gone");
    let refused = super::has_its_folder(&id, &gone).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!("this session runs in {gone}, which no longer exists")
    );
    assert!(refused.message().contains("servo session move 01ABC <dir>"));
    std::fs::write(&gone, "").expect("a file");
    let refused = super::has_its_folder(&id, &gone).unwrap_err();
    assert!(refused.to_string().ends_with("is not a folder any more"));
    // A path below a file is not missing, and is not readable either.
    let refused = super::has_its_folder(&id, &format!("{gone}/below")).unwrap_err();
    assert!(refused.to_string().contains("cannot be read"), "{refused}");
}

/// A plugin that waits for the owner from the start.
struct Locked;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::Plugin for Locked {
    fn manifest(&self) -> servo_agent_plugin_sdk::Manifest {
        servo_agent_plugin_sdk::Manifest::new("locked", "1.0.0", "waits for the owner")
    }

    async fn register(
        &self,
        registry: &mut servo_agent_plugin_sdk::Registry,
        _config: &servo_agent_plugin_sdk::PluginConfig,
    ) -> servo_agent_plugin_sdk::Result<()> {
        registry.status(Arc::new(Self));
        Ok(())
    }
}

impl servo_agent_plugin_sdk::StatusContribution for Locked {
    fn id(&self) -> &'static str {
        "locked"
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn needs_owner(&self) -> Option<servo_agent_plugin_sdk::OwnerNeed> {
        Some(servo_agent_plugin_sdk::OwnerNeed::Keychain)
    }
}

/// Passes on each line a session announces to its owner.
struct Announced(tokio::sync::mpsc::UnboundedSender<String>);

impl servo_agent_core::EventSink for Announced {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        use servo_agent_plugin_sdk::{EventPayload, TransientPayload};
        if let EventPayload::Transient(TransientPayload::Attention { line, .. }) = event.payload {
            let _ = self.0.send(line);
        }
        Ok(())
    }
}

/// What the owner is told first in the session `open`, with a plugin that waits for them.
async fn first_told(dir: &std::path::Path, store: &SessionStore, open: OpenSession) -> String {
    let mut prepared = prepared(dir);
    let mut with_one_that_waits = plugins::builtins();
    with_one_that_waits.push(Arc::new(Locked));
    prepared.plugins = PluginSet::load(
        &with_one_that_waits,
        &prepared.config.plugins,
        plugins::REQUIRED,
        "servo",
    )
    .await
    .expect("the plugins load");
    let (announce, mut announced) = tokio::sync::mpsc::unbounded_channel();
    let built = build(Request {
        workspace: dir.to_string_lossy().into_owned(),
        asks: true,
        forward: Arc::new(Announced(announce)),
        ..request(store, prepared, Arc::new(open))
    })
    .await
    .expect("a session");
    let _started =
        servo_agent_core::start(built.session, built.hosted, built.children, built.fanout);
    let line = tokio::time::timeout(Duration::from_secs(5), announced.recv()).await;
    line.expect("in time").expect("the session is open")
}

/// The session asks the plugins it was built with, so what one waits for is announced
/// to whoever has the session open.
#[tokio::test]
async fn a_plugin_that_waits_for_the_owner_is_announced_on_the_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = store.create(new_session("/work")).expect("a session");
    let told = first_told(dir.path(), &store, open).await;
    assert_eq!(told, "Needs you: keychain");
}

/// The owner can open an agent's session by its id, and then nothing else tells them.
#[tokio::test]
async fn a_plugin_that_waits_is_announced_on_an_agents_session_that_is_opened() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let parent = logged(&store, None, Vec::new());
    let agent = logged(&store, Some(&parent), Vec::new());
    let spawned = servo_agent_plugin_sdk::CommittedPayload::ChildSpawned {
        child_id: agent.clone(),
        kind: servo_agent_plugin_sdk::ChildKind::Child,
        spec: servo_agent_plugin_sdk::ChildSpawnSpec::new("look around"),
        agent_id: Some("1".to_owned()),
    };
    appended(&store, &parent, vec![spawned]);
    let open = store.open(&agent).expect("the agent's session");
    let told = first_told(dir.path(), &store, open).await;
    assert_eq!(told, "Needs you: keychain");
}

/// Writes down each time one of its statuses is asked, by the load that contributed it.
#[derive(Clone, Default)]
struct Loaded {
    loads: Arc<std::sync::atomic::AtomicUsize>,
    asked: Arc<std::sync::Mutex<Vec<usize>>>,
    load: usize,
}

impl Loaded {
    /// Every load whose status is asked over a time that is long enough to ask each once.
    async fn asked_now(&self) -> std::collections::BTreeSet<usize> {
        self.asked.lock().expect("asked").clear();
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        self.asked.lock().expect("asked").iter().copied().collect()
    }
}

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::Plugin for Loaded {
    fn manifest(&self) -> servo_agent_plugin_sdk::Manifest {
        servo_agent_plugin_sdk::Manifest::new("loaded", "1.0.0", "counts its loads")
    }

    async fn register(
        &self,
        registry: &mut servo_agent_plugin_sdk::Registry,
        _config: &servo_agent_plugin_sdk::PluginConfig,
    ) -> servo_agent_plugin_sdk::Result<()> {
        let load = self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        registry.status(Arc::new(Self {
            load,
            ..self.clone()
        }));
        Ok(())
    }
}

impl servo_agent_plugin_sdk::StatusContribution for Loaded {
    fn id(&self) -> &'static str {
        "loaded"
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn needs_owner(&self) -> Option<servo_agent_plugin_sdk::OwnerNeed> {
        self.asked.lock().expect("asked").push(self.load);
        None
    }
}

/// A reload loads the plugins again, and the ones it replaced know nothing of what happens
/// from then on.
#[test]
fn a_reload_asks_the_plugins_it_loaded_whether_they_wait_for_the_owner() {
    crate::tests::in_throwaway_home(
        "assemble::tests::a_reload_asks_the_plugins_it_loaded_whether_they_wait_for_the_owner",
        &[],
        |root| {
            let loaded = Loaded::default();
            plugins::install("servo", vec![Arc::new(loaded.clone())]);
            // Where the reload reads the config from as well.
            let prepared = prepared(&root.join("home/.servo"));
            let store = SessionStore::new(root.join("store"));
            let open = store.create(new_session("/work")).expect("a session");
            let runtime = tokio::runtime::Runtime::new().expect("a runtime");
            runtime.block_on(async {
                let built = build(Request {
                    workspace: root.join("project").to_string_lossy().into_owned(),
                    asks: true,
                    ..request(&store, prepared, Arc::new(open))
                })
                .await
                .expect("a session");
                let started = servo_agent_core::start(
                    built.session,
                    built.hosted,
                    built.children,
                    built.fanout,
                );
                let before = loaded.asked_now().await;
                assert_eq!(before.len(), 1, "{before:?}");
                started.session.reload().await.expect("reloaded");
                let after = loaded.asked_now().await;
                assert_eq!(after.len(), 1, "{after:?}");
                assert!(after > before, "{after:?} after {before:?}");
            });
        },
    );
}
