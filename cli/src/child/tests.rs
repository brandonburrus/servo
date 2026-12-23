use crate::version::VERSION as SERVO_VERSION;
use async_trait::async_trait;
use servo_agent_core::{EventSink, PluginSettings, SCHEMA_VERSION};
use servo_agent_sdk::{BlobRef, SessionId, Sha256Hex};
use servo_agent_sdk::{
    ChildSpec, Command, CommandFilter, CommandIo, CommandSpec, Invocation, Manifest, ModelRole,
    PluginConfig, RegisteredCommand, Registry,
};

use super::*;

#[derive(Default)]
struct RecordingSink(Mutex<Vec<Event>>);

struct TestRedactor;

impl servo_agent_sdk::Redactor for TestRedactor {
    fn id(&self) -> &'static str {
        "test-redactor"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_sdk::Redaction {
        let mut output = text.to_owned();
        let mut count = 0;
        for needle in known.iter().map(String::as_str) {
            if needle.is_empty() {
                continue;
            }
            let hits = output.matches(needle).count();
            if hits > 0 {
                count += hits;
                output = output.replace(needle, "[redacted]");
            }
        }
        servo_agent_sdk::Redaction::new(output, count)
    }
}

impl EventSink for RecordingSink {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(event);
        Ok(())
    }
}

#[test]
fn child_startup_warnings_are_redacted_warning_events() {
    let sink = Arc::new(RecordingSink::default());
    let emitter = Emitter::new(sink.clone());
    let redaction = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None)
        .with_seeds(["sk-child-startup-secret"]);
    commit_startup_warnings(
        &emitter,
        &redaction,
        vec![
            (
                "plugin",
                Warning::new(
                    "plugin said sk-child-startup-secret",
                    "fix sk-child-startup-secret",
                ),
            ),
            (
                TELEMETRY_WARNING_CODE,
                Warning::new(
                    "export sk-child-startup-secret",
                    "retry sk-child-startup-secret",
                ),
            ),
            (
                LOGGING_WARNING_CODE,
                Warning::new(
                    "log sk-child-startup-secret",
                    "check sk-child-startup-secret",
                ),
            ),
        ],
    );

    let events = sink
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let warnings: Vec<_> = events
        .iter()
        .map(|event| match &event.payload {
            EventPayload::Warning {
                code,
                message,
                hint,
            } => (
                code.as_str(),
                message.as_str(),
                hint.as_deref().expect("the hint is redacted too"),
            ),
            other => panic!("expected a warning, got {other:?}"),
        })
        .collect();
    assert_eq!(
        warnings
            .iter()
            .map(|(code, _, _)| *code)
            .collect::<Vec<_>>(),
        ["plugin", TELEMETRY_WARNING_CODE, LOGGING_WARNING_CODE]
    );
    for (_, message, hint) in warnings {
        assert!(!message.contains("sk-child-startup-secret"), "{message}");
        assert!(message.contains("[redacted]"), "{message}");
        assert!(!hint.contains("sk-child-startup-secret"), "{hint}");
        assert!(hint.contains("[redacted]"), "{hint}");
    }
}

/// A plugin that hosts two commands, so a filter has something to leave out.
#[derive(Debug)]
struct Hosts;

#[async_trait]
impl servo_agent_sdk::Plugin for Hosts {
    fn manifest(&self) -> Manifest {
        Manifest::new("hosts", "0.0.0", "hosts two commands, for a filter test")
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
        config.expect_no_settings()?;
        registry.command(Arc::new(Delegate));
        registry.command(Arc::new(Hello));
        Ok(())
    }
}

#[derive(Debug)]
struct Delegate;

#[async_trait]
impl Command for Delegate {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("delegate", "starts a child session", "delegate <task>")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> PluginResult<i32> {
        Ok(0)
    }
}

#[derive(Debug)]
struct Hello;

#[async_trait]
impl Command for Hello {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("hello", "greets", "hello")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> PluginResult<i32> {
        Ok(0)
    }
}

fn hosting() -> PluginSet {
    crate::blocking::block_on(PluginSet::load(
        &[Arc::new(Hosts)],
        &PluginSettings::default(),
        &[],
        "servo",
    ))
    .expect("registers")
}

/// What a session whose config loads `plugins` would host.
fn offered(plugins: PluginSet) -> Vec<RegisteredCommand> {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut prepared = crate::assemble::tests::prepared(dir.path());
    prepared.plugins = plugins;
    prepared.hosted_commands(
        Arc::new(servo_agent_core::LocalExecutor::new()),
        None,
        false,
    )
}

fn names(commands: &[RegisteredCommand]) -> Vec<&str> {
    commands
        .iter()
        .map(|registered| registered.spec().name.as_str())
        .collect()
}

fn resumed_names(resumed: &Resumed) -> Vec<&str> {
    resumed.allowed.iter().map(String::as_str).collect()
}

fn allowed_commands(
    hosted: Vec<RegisteredCommand>,
    spec: &ChildSpec,
    parent_commands: &[String],
) -> Vec<RegisteredCommand> {
    let role = crate::plan::Role::Child {
        base: spec.system_prompt.clone(),
        scope: crate::plan::Scope::Spawned {
            filter: spec.commands.clone(),
            parent: parent_commands.to_vec(),
        },
        no_tools: spec.no_tools,
    };
    hosted
        .into_iter()
        .filter(|registered| role.keeps(&registered.spec().name))
        .collect()
}

#[test]
fn a_child_is_given_no_command_its_parent_does_not_host() {
    // `All` is a filter like any other: it cannot hand over `delegate` from a
    // session that does not host it, which is what keeps a grandchild from
    // regaining what its own parent was stripped of.
    let plugins = offered(hosting());
    let parent: [String; 0] = [];
    assert!(allowed_commands(plugins.clone(), &ChildSpec::new("go"), &parent).is_empty());

    let parent = ["delegate".to_owned()];
    assert_eq!(
        names(&allowed_commands(plugins, &ChildSpec::new("go"), &parent)),
        ["delegate"]
    );
}

#[test]
fn a_childs_filter_can_only_narrow_what_its_parent_hosts() {
    let plugins = offered(hosting());
    let parent = ["delegate".to_owned()];

    let narrowed =
        ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["delegate".to_owned()]));
    assert_eq!(
        names(&allowed_commands(plugins.clone(), &narrowed, &parent)),
        ["delegate"]
    );

    let elsewhere =
        ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["hello".to_owned()]));
    assert!(allowed_commands(plugins, &elsewhere, &parent).is_empty());
}

/// A plugin that hosts an external executable beside the fixture commands.
#[derive(Debug)]
struct External;

#[async_trait]
impl servo_agent_sdk::Plugin for External {
    fn manifest(&self) -> Manifest {
        Manifest::new("external", "0.0.0", "hosts one external command")
    }

    async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> PluginResult<()> {
        registry.external_command(CommandSpec::new("ext", "external", "ext"), "/bin/sh".into());
        Ok(())
    }
}

fn with_external() -> PluginSet {
    crate::blocking::block_on(PluginSet::load(
        &[Arc::new(Hosts), Arc::new(External)],
        &PluginSettings::default(),
        &[],
        "servo",
    ))
    .expect("registers")
}

#[test]
fn a_child_is_given_the_external_commands_its_parent_hosts() {
    let parent = ["delegate".to_owned(), "ext".to_owned()];
    assert_eq!(
        names(&allowed_commands(
            offered(with_external()),
            &ChildSpec::new("go"),
            &parent
        )),
        ["delegate", "ext"]
    );
    let only = ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["ext".to_owned()]));
    assert_eq!(
        names(&allowed_commands(offered(with_external()), &only, &parent)),
        ["ext"]
    );
}

#[test]
fn a_child_is_given_no_external_command_its_parent_or_filter_leaves_out() {
    let parent = ["delegate".to_owned()];
    assert_eq!(
        names(&allowed_commands(
            offered(with_external()),
            &ChildSpec::new("go"),
            &parent
        )),
        ["delegate"],
        "the parent does not host `ext`"
    );
    let parent = ["delegate".to_owned(), "ext".to_owned()];
    let without =
        ChildSpec::new("go").with_commands(CommandFilter::Only(vec!["delegate".to_owned()]));
    assert_eq!(
        names(&allowed_commands(
            offered(with_external()),
            &without,
            &parent
        )),
        ["delegate"],
        "the filter does not name `ext`"
    );
}

#[test]
fn a_path_is_resolved_without_touching_the_filesystem() {
    assert_eq!(
        resolved(Path::new("/work/repo/sub/../..")),
        Path::new("/work")
    );
    assert_eq!(resolved(Path::new("/../work")), Path::new("/work"));
    assert_eq!(resolved(Path::new("./a/./b")), Path::new("a/b"));
    // A `..` a relative path starts with names the directory above the one it
    // is resolved against, so it has to survive.
    assert_eq!(resolved(Path::new("../a")), Path::new("../a"));
    // Nothing is canonicalized, so a symlink stays the name it was written as.
    assert_eq!(resolved(Path::new("/link/../a")), Path::new("/a"));
}

/// A `session.created` record, so a log a test writes by hand is one the store
/// will open.
fn created(id: &SessionId, parent_id: Option<SessionId>, depth: u8) -> CommittedPayload {
    CommittedPayload::SessionCreated {
        schema_version: SCHEMA_VERSION,
        session_id: id.clone(),
        parent_id,
        depth,
        cwd: "/work".to_owned(),
        model: "m".to_owned(),
        provider: "p".to_owned(),
        api: "a".to_owned(),
        executor: "local".to_owned(),
        servo_version: SERVO_VERSION.to_owned(),
        plugins: Vec::new(),
        system_prompt_sha256: Sha256Hex::new("00"),
        system_prompt_blob: BlobRef::new("sha256:00"),
        reasoning_effort: None,
        forked_from: None,
    }
}

fn new_session(cwd: &str) -> NewSession {
    NewSession {
        cwd: cwd.to_owned(),
        model: "m".to_owned(),
        provider: "p".to_owned(),
        api: "a".to_owned(),
        servo_version: SERVO_VERSION.to_owned(),
    }
}

/// A store holding a session, and a child of it spawned under `filter`.
///
/// Both logs are written by hand the way the two paths write them, so a test
/// can leave out the record it wants to be missing: the parent's log gets the
/// `session.created` a resume of it needs, and the argument is the `spec` its
/// `child.spawned` carries (or `None` for a spawn it never recorded).
/// A store holding one root session and a chain of spawns under it.
///
/// The root comes back still open, and it holds its lock for as long as the
/// value is alive: that is the state a running servo leaves behind, and what a
/// read that opened the root instead of reading its log would trip over. Each
/// spec is recorded by the session that spawned the one below it, `None`
/// recording no spawn at all.
fn lineage(
    specs: Vec<Option<servo_agent_sdk::ChildSpawnSpec>>,
) -> (
    tempfile::TempDir,
    SessionStore,
    SessionMeta,
    Arc<servo_agent_core::OpenSession>,
) {
    let root = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::at(root.path());
    let open = Arc::new(store.create(new_session("/work")).expect("parent"));
    let mut parent = open.meta().id.clone();
    let mut spawner = Emitter::new(open.sink(Arc::new(DiscardEvents)));
    spawner.commit(created(&parent, None, 0));
    let mut meta = open.meta();
    for (depth, spec) in specs.into_iter().enumerate() {
        let depth = depth as u8 + 1;
        let child = store
            .create_child(&parent, depth, new_session(&format!("/work/{depth}")))
            .expect("child");
        let id = child.meta().id.clone();
        meta = child.meta();
        if let Some(spec) = spec {
            spawner.commit(CommittedPayload::ChildSpawned {
                child_id: id.clone(),
                kind: servo_agent_sdk::ChildKind::Child,
                spec,
                agent_id: None,
            });
        }
        spawner = Emitter::new(Arc::new(child).sink(Arc::new(DiscardEvents)));
        spawner.commit(created(&id, Some(parent), depth));
        parent = id;
    }
    (root, store, meta, open)
}

fn spawned(
    spec: Option<servo_agent_sdk::ChildSpawnSpec>,
) -> (tempfile::TempDir, SessionStore, SessionMeta) {
    let (root, store, meta, open) = lineage(vec![spec]);
    drop(open);
    (root, store, meta)
}

#[test]
fn a_resumed_child_keeps_the_filter_it_was_spawned_under() {
    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        ),
    ));
    assert_eq!(
        resumed_names(
            &resumed_child(&store, &child, &hosting())
                .expect("the parent's log records the spawn")
                .expect("a spawned session was narrowed")
        ),
        ["delegate"],
        "the child comes back with what it was spawned with, not what the config hosts now"
    );
}

#[test]
fn a_resumed_grandchild_keeps_what_its_ancestors_withheld() {
    // `all` here is what the grandchild asked for. What it was *given* is that
    // asked-for set narrowed by the `only delegate` its parent was spawned
    // under, so restoring the one filter would hand it back `hello`.
    let (_root, store, grandchild, _open) = lineage(vec![
        Some(servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        )),
        Some(servo_agent_sdk::ChildSpawnSpec::new("go")),
    ]);
    assert_eq!(
        resumed_names(
            &resumed_child(&store, &grandchild, &hosting())
                .expect("the lineage records every spawn")
                .expect("a spawned session was narrowed")
        ),
        ["delegate"],
        "a resume reaches no further than the narrowest spawn above it"
    );
}

#[test]
fn a_resumed_child_keeps_the_grant_its_spawn_settled_on() {
    // The spawner ran where the config hosts nothing, so an `all` filter handed
    // the child nothing and the spawn recorded that. This resume runs where the
    // config hosts both, and reading the filter instead of the grant would give
    // the child everything the workspace it was started in refused it.
    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_granted(Vec::new()),
    ));
    assert_eq!(
        resumed_names(
            &resumed_child(&store, &child, &hosting())
                .expect("the parent's log records the spawn")
                .expect("a spawned session was narrowed")
        ),
        Vec::<&str>::new(),
        "the grant, not the filter, is what the child was given"
    );

    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_granted(vec!["delegate".to_owned()]),
    ));
    assert_eq!(
        resumed_names(
            &resumed_child(&store, &child, &hosting())
                .expect("the parent's log records the spawn")
                .expect("a spawned session was narrowed")
        ),
        ["delegate"],
        "an `all` that a narrower config settled on comes back narrow"
    );
}

#[test]
fn a_resumed_child_is_read_while_the_session_that_spawned_it_is_running() {
    // The root is still open, so it holds the lock a running servo holds. Its
    // log is the only thing the resume needs, and reading it must not go
    // through that lock: a child resuming on its own, with its parent up, is
    // the ordinary case, not a race to win.
    let (_root, store, child, open) = lineage(vec![Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        ),
    )]);
    assert!(
        store.open(&open.meta().id).is_err(),
        "the parent is held, so anything that opens it has to wait"
    );
    assert_eq!(
        resumed_names(
            &resumed_child(&store, &child, &hosting())
                .expect("the parent's log is readable without its lock")
                .expect("a spawned session was narrowed")
        ),
        ["delegate"],
    );
}

#[test]
fn a_resumed_child_keeps_the_base_prompt_it_was_spawned_with() {
    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go")
            .with_commands(servo_agent_sdk::CommandFilter::Only(vec![
                "delegate".to_owned(),
            ]))
            .with_system_prompt("be brief"),
    ));
    let resumed = resumed_child(&store, &child, &hosting())
        .expect("the parent's log records the spawn")
        .expect("a spawned session keeps its base");
    assert_eq!(
        resumed.base.as_deref(),
        Some("be brief"),
        "the role the child was started with is not replaced by `core.base`"
    );
}

/// A child spawned without tools is resumed without them: the resume reads the
/// spec back, so it cannot widen what the spawn withheld.
#[test]
fn a_resumed_child_spawned_without_tools_comes_back_without_them() {
    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go")
            .with_commands(servo_agent_sdk::CommandFilter::Only(Vec::new()))
            .without_tools(),
    ));
    let resumed = resumed_child(&store, &child, &hosting())
        .expect("the parent's log records the spawn")
        .expect("a spawned session was narrowed");
    assert!(resumed.no_tools);

    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        ),
    ));
    let resumed = resumed_child(&store, &child, &hosting()).unwrap().unwrap();
    assert!(!resumed.no_tools, "tools stay on unless the spawn said no");
}

#[test]
fn a_resumed_child_spawned_without_a_base_prompt_takes_the_registered_one() {
    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        ),
    ));
    let resumed = resumed_child(&store, &child, &hosting())
        .expect("the parent's log records the spawn")
        .expect("a spawned session was narrowed");
    assert_eq!(resumed.base, None, "nothing replaced `core.base`");
}

/// A fork is nobody's child, so it would run on whatever its config hosts.
/// That is safe only because a child, which runs on the narrower grant its
/// spawn recorded, is never forked: the fork of a root session comes back
/// with exactly what its source comes back with, and a child is refused.
#[test]
fn a_fork_resumes_on_its_sources_commands_and_a_child_is_not_forked() {
    let (_root, store, child, open) = lineage(vec![Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        ),
    )]);
    let source = open.meta();
    let blob = open.write_blob(b"the prompt").expect("a prompt blob");
    let root = Emitter::resume_from(open.sink(Arc::new(DiscardEvents)), 2);
    let turn = servo_agent_sdk::TurnId::from("turn_1");
    root.commit(CommittedPayload::UserMessage {
        msg_id: servo_agent_sdk::MsgId::from("msg_1"),
        content: vec![servo_agent_sdk::ContentPart::Text {
            text: "hello".to_owned(),
        }],
        steered: false,
    });
    root.commit(CommittedPayload::TurnStarted {
        turn_id: turn.clone(),
    });
    root.commit(CommittedPayload::TurnFinished {
        turn_id: turn,
        reason: servo_agent_sdk::TurnReason::Completed,
        stopped_by: None,
    });
    drop(root);
    // The hand-written `session.created` cites a name no blob has; point it
    // at the one just stored so the fork has every file its log cites.
    let path = store.dir(&source.id).expect("dir").join("events.jsonl");
    let text = std::fs::read_to_string(&path).expect("the root log");
    std::fs::write(&path, text.replace("sha256:00", blob.as_str())).expect("rewrite");

    let forked = store.fork(&source.id, None).expect("the root forks");
    let fork = store
        .list(None)
        .expect("a listing")
        .entries
        .into_iter()
        .find(|meta| meta.id == forked.id)
        .expect("the fork is listed");
    assert_eq!((fork.parent_id.clone(), fork.depth), (None, 0));
    assert!(
        resumed_child(&store, &fork, &hosting())
            .expect("nothing to read")
            .is_none(),
        "the fork is narrowed exactly as its source is: not at all"
    );
    assert!(
        resumed_child(&store, &source, &hosting())
            .expect("nothing to read")
            .is_none()
    );
    assert!(
        matches!(
            store.fork(&child.id, None),
            Err(servo_agent_core::StoreError::Fork {
                refusal: servo_agent_core::ForkRefusal::Child,
                ..
            })
        ),
        "a child, which runs on a narrower grant, is never forked"
    );
    drop(open);
}

#[test]
fn a_resumed_session_nobody_spawned_keeps_every_command() {
    let root = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::at(root.path());
    let open = Arc::new(store.create(new_session("/work")).expect("session"));
    Emitter::new(open.sink(Arc::new(DiscardEvents))).commit(created(&open.meta().id, None, 0));
    let meta = open.meta();
    drop(open);
    assert!(
        resumed_child(&store, &meta, &hosting())
            .expect("nothing to read")
            .is_none(),
        "a session nobody spawned was not narrowed"
    );
}

#[test]
fn a_resumed_child_whose_spawn_is_not_recorded_refuses_to_widen() {
    // A parent that died before it logged the spawn leaves a child it cannot
    // vouch for. Reading that as `all` is the escalation this read prevents.
    let (_root, store, child) = spawned(None);
    let error = resumed_child(&store, &child, &hosting()).expect_err("an unrecorded spawn refuses");
    assert!(
        error.message().contains("does not record starting"),
        "{}",
        error.message()
    );
}

#[test]
fn a_resumed_child_whose_spec_names_no_filter_refuses() {
    let (_root, store, child) = spawned(Some(
        servo_agent_sdk::ChildSpawnSpec::new("go").with_commands(
            servo_agent_sdk::CommandFilter::Only(vec!["delegate".to_owned()]),
        ),
    ));
    let parent = child.parent_id.clone().expect("spawned child");
    let path = store.dir(&parent).expect("dir").join("events.jsonl");
    let text = std::fs::read_to_string(&path).expect("the parent log");
    let bad = text.replace(
        "\"commands\":{\"only\":[\"delegate\"]}",
        "\"commands\":{\"only\":\"delegate\"}",
    );
    assert_ne!(text, bad, "the spawn recorded its filter");
    std::fs::write(&path, bad).expect("rewrite");
    assert!(
        resumed_child(&store, &child, &hosting()).is_err(),
        "a filter this build does not read is not read as `all`"
    );
}

#[test]
fn a_dot_dot_after_a_symlink_names_its_targets_parent() {
    let root = tempfile::tempdir().expect("temp dir");
    let repo = root.path().join("repo");
    let nested = root.path().join("outside/nested");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::create_dir_all(&nested).expect("nested");
    std::os::unix::fs::symlink(&nested, repo.join("link")).expect("symlink");

    // `link/..` is where the link points, and up from there: `/outside`, not
    // the directory the link is written in.
    assert_eq!(
        resolved(&repo.join("link/..")),
        root.path().join("outside").canonicalize().expect("outside")
    );
    // A name that is not a symlink is still only text.
    assert_eq!(resolved(&repo.join("sub/..")), repo);
}

const FACTORY_CONFIG: &str = r#"{
  "model": {"default": "local/m", "summarizer": "other/small"},
  "providers": {
    "local": {"base_url": "http://127.0.0.1:9", "api": "chat_completions",
              "api_key_env": "CHILD_TEST_KEY"},
    "other": {"base_url": "http://127.0.0.1:9", "api": "chat_completions",
              "api_key_env": "CHILD_TEST_KEY"}
  }
}"#;

/// The factory, a parent session, and the runtime it builds children on, over the
/// throwaway home rooted at `root`.
struct Factory {
    runtime: tokio::runtime::Runtime,
    store: SessionStore,
    host: Arc<ChildSessions>,
    parent: Arc<servo_agent_core::OpenSession>,
    project: PathBuf,
}

impl Factory {
    fn new(root: &Path) -> Self {
        let home = root.join("home/.servo");
        std::fs::write(home.join("config.json"), FACTORY_CONFIG).expect("config");
        let project = std::fs::canonicalize(root.join("project")).expect("project");
        let store = SessionStore::new(&home);
        let parent = Arc::new(
            store
                .create(new_session(project.to_str().expect("utf8")))
                .expect("parent"),
        );
        let host = ChildSessions::new(
            store.clone(),
            Children::new(),
            Map::new(),
            TelemetryCell::default(),
            LoggingCell::default(),
            ProjectConfigPolicy::default(),
            Vec::new(),
            Arc::new(Mutex::new(
                ApprovalReport::new(servo_agent_sdk::protocol::ApprovalPolicy::Never)
                    .with_asks(true),
            )),
        );
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        Self {
            runtime,
            store,
            host,
            parent,
            project,
        }
    }

    /// Build a child from `spec` and return what the store recorded for it.
    fn build(&self, spec: &ChildSpec) -> PluginResult<SessionMeta> {
        let parent = self.parent.meta().id;
        let redaction = RedactionBoundary::new(None, None);
        self.runtime.block_on(async {
            let session = self
                .host
                .clone()
                .build(ChildRequest {
                    parent: parent.clone(),
                    parent_cwd: &self.project,
                    depth: 1,
                    parent_commands: &[],
                    parent_model: "local/m",
                    parent_redaction: &redaction,
                    spec,
                })
                .await?;
            drop(session);
            Ok::<_, Error>(())
        })?;
        let listed = self.store.list(None).expect("listed");
        Ok(listed
            .entries
            .into_iter()
            .find(|meta| meta.parent_id.as_ref() == Some(&parent))
            .expect("a child was stored"))
    }

    /// Build a child and return the `provider/model` it was stored with.
    fn built_model(&self, spec: &ChildSpec) -> String {
        let before = self.children_stored();
        self.build(spec).expect("built");
        let child = self
            .children_stored()
            .into_iter()
            .find(|child| before.iter().all(|old| old.id != child.id))
            .expect("a new child was stored");
        format!("{}/{}", child.provider, child.model)
    }

    fn children_stored(&self) -> Vec<SessionMeta> {
        let parent = self.parent.meta().id;
        let mut entries = self.store.list(None).expect("listed").entries;
        entries.retain(|meta| meta.parent_id.as_ref() == Some(&parent));
        entries
    }
}

#[test]
fn a_child_is_stored_under_its_parent_with_the_parents_model_and_directory() {
    crate::tests::in_throwaway_home(
        "child::tests::a_child_is_stored_under_its_parent_with_the_parents_model_and_directory",
        &[("CHILD_TEST_KEY", "k")],
        |root| {
            let factory = Factory::new(root);

            let child = factory
                .build(&ChildSpec::new("look around"))
                .expect("built");

            assert_eq!(child.depth, 1);
            assert_eq!(child.model, "m");
            assert_eq!(child.provider, "local");
            assert_eq!(Path::new(&child.cwd), factory.project);
        },
    );
}

#[test]
fn a_childs_relative_directory_is_resolved_against_its_parents() {
    crate::tests::in_throwaway_home(
        "child::tests::a_childs_relative_directory_is_resolved_against_its_parents",
        &[("CHILD_TEST_KEY", "k")],
        |root| {
            let factory = Factory::new(root);
            std::fs::create_dir(factory.project.join("sub")).expect("sub");
            std::fs::create_dir(factory.project.join("other")).expect("other");

            let child = factory
                .build(&ChildSpec::new("t").with_cwd("sub/../other"))
                .expect("built");

            assert_eq!(Path::new(&child.cwd), factory.project.join("other"));
        },
    );
}

#[test]
fn a_child_asks_the_model_it_named_or_the_model_of_its_role() {
    crate::tests::in_throwaway_home(
        "child::tests::a_child_asks_the_model_it_named_or_the_model_of_its_role",
        &[("CHILD_TEST_KEY", "k")],
        |root| {
            let named = Factory::new(root);
            let child = named
                .build(&ChildSpec::new("t").with_model("local/named"))
                .expect("built");
            assert_eq!(
                (child.provider.as_str(), child.model.as_str()),
                ("local", "named")
            );

            let role = Factory::new(root);
            let child = role
                .build(&ChildSpec::new("t").with_model_role(ModelRole::Summarizer))
                .expect("built");
            assert_eq!(
                (child.provider.as_str(), child.model.as_str()),
                ("other", "small")
            );
        },
    );
}

#[test]
fn a_child_asks_what_the_config_says_when_it_is_spawned() {
    crate::tests::in_throwaway_home(
        "child::tests::a_child_asks_what_the_config_says_when_it_is_spawned",
        &[("CHILD_TEST_KEY", "k")],
        |root| {
            let factory = Factory::new(root);
            let summarizer = ChildSpec::new("t").with_model_role(ModelRole::Summarizer);
            assert_eq!(factory.built_model(&summarizer), "other/small");

            // What a `/reload` in the parent would pick up, a later child does too.
            std::fs::write(
                root.join("home/.servo/config.json"),
                FACTORY_CONFIG.replace("other/small", "other/edited"),
            )
            .expect("edited");
            assert_eq!(factory.built_model(&summarizer), "other/edited");

            // Another workspace has its own settings.
            let elsewhere = factory.project.join("elsewhere");
            std::fs::create_dir(&elsewhere).expect("workspace");
            std::fs::write(
                elsewhere.join(".servo.json"),
                r#"{"model": {"summarizer": "local/theirs"}}"#,
            )
            .expect("project config");
            let theirs = summarizer.clone().with_cwd("elsewhere");
            assert_eq!(factory.built_model(&theirs), "local/theirs");

            // And the parent's workspace keeps its own afterwards.
            assert_eq!(factory.built_model(&summarizer), "other/edited");
        },
    );
}

#[test]
fn a_child_naming_an_unknown_provider_is_refused_and_nothing_is_stored() {
    crate::tests::in_throwaway_home(
        "child::tests::a_child_naming_an_unknown_provider_is_refused_and_nothing_is_stored",
        &[("CHILD_TEST_KEY", "k")],
        |root| {
            let factory = Factory::new(root);

            let error = factory
                .build(&ChildSpec::new("t").with_model("nowhere/m"))
                .expect_err("refused");

            assert!(error.to_string().contains("nowhere"), "{error}");
            let sessions = std::fs::read_dir(factory.store.root()).expect("sessions");
            assert_eq!(sessions.count(), 1, "only the parent");
        },
    );
}
