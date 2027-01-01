//! The mcp plugin against a real MCP server running as a real child process.
//!
//! Everything goes through the public API: the plugin is registered from config
//! layers, its commands are found where the host finds them and invoked with
//! captured streams, and the server is the `mcp_fixture` example, started the way a
//! user's `command` would be. Nothing here touches the network, and the only program
//! it relies on besides the fixture is `sh`.
#![cfg(unix)]
use servo_agent_plugin_sdk::host::SecretsSlot;
use servo_agent_plugin_sdk::host::SessionState;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use servo_agent_plugin_mcp::{Kind, Row, RowStatus, overview, plugin, resolve, tools};
use servo_agent_plugin_sdk::{
    Command, ConfigScope, Confinement, Contributions, EndReason, ExecutorInfo, HostContext,
    Invocation, PluginConfig, ProcessExecutor, ProjectApproval, Registry, SecretsHandle,
    SessionEndAnswer, SessionEndInput, SessionId, SessionInfo, SessionStartAnswer,
    SessionStartInput, SettingsLayer, Sha256Hex,
};

#[path = "fixture/capture.rs"]
mod capture;
#[path = "fixture/store.rs"]
mod store;

use store::MemoryStore;

const USER_FILE: &str = "/home/me/.servo/config.json";
const PROJECT_FILE: &str = "/repo/.servo.json";

/// The fixture server, built by cargo as an example of this crate.
///
/// The test binary is `target/<profile>/deps/stdio-<hash>` and the example is
/// `target/<profile>/examples/mcp_fixture`.
fn fixture_program() -> PathBuf {
    let test = std::env::current_exe().expect("the test binary has a path");
    let profile = test
        .parent()
        .and_then(Path::parent)
        .expect("the test binary sits in a deps directory");
    let program = profile.join("examples").join("mcp_fixture");
    assert!(
        program.is_file(),
        "the fixture server is not at {}; `cargo test` builds the example next to the tests",
        program.display()
    );
    program
}

/// A stdio server entry that runs the fixture, with `extra` keys merged in.
fn fixture(extra: Value) -> Value {
    let mut entry = json!({ "command": fixture_program().display().to_string() });
    let Value::Object(extra) = extra else {
        panic!("extra keys are an object");
    };
    entry.as_object_mut().expect("an object").extend(extra);
    entry
}

fn layer(scope: ConfigScope, file: &str, servers: Value) -> SettingsLayer {
    SettingsLayer::new(
        scope,
        PathBuf::from(file),
        json!({ "servers": servers })
            .as_object()
            .cloned()
            .expect("an object"),
    )
}

fn config(layers: Vec<SettingsLayer>) -> PluginConfig {
    let host = || {
        HostContext::new()
            .with_project("/repo", true)
            .with_servo_home(std::env::temp_dir())
    };
    let probe = PluginConfig::new(Map::new())
        .with_extension(layers.clone())
        .with_host(host());
    let host = resolve(&probe)
        .map(|resolved| {
            resolved
                .servers
                .values()
                .filter(|entry| entry.scope == ConfigScope::Project)
                .fold(host(), |host, entry| {
                    host.with_approval(ProjectApproval::new(
                        "mcp",
                        &entry.def.name,
                        entry.def.definition_sha256(),
                    ))
                })
        })
        .unwrap_or_else(|_| host());
    PluginConfig::new(Map::new())
        .with_extension(layers)
        .with_host(host)
}

/// What the model's commands have in their environment.
fn command_env() -> Vec<(String, String)> {
    let path = std::env::var("PATH").expect("a PATH");
    let own = [
        ("PATH", path.as_str()),
        ("FOR_COMMANDS", "yes"),
        ("SERVO_SESSION_ID", "sess_1"),
    ];
    own.map(|(name, value)| (name.to_owned(), value.to_owned()))
        .to_vec()
}

/// What the model's commands run in.
fn commands() -> Confinement {
    let info = ExecutorInfo::new(false, "none");
    Confinement::new(Arc::new(ProcessExecutor::new("none", info)), command_env())
}

/// [`project_config`] where the owner lets `fixture` run outside the sandbox.
fn outside_config(servers: Value) -> PluginConfig {
    let owner = json!({ "outside_sandbox": { "/repo": ["fixture"] } });
    let owner = owner.as_object().cloned().expect("an object");
    config(vec![
        SettingsLayer::new(ConfigScope::User, PathBuf::from(USER_FILE), owner),
        layer(ConfigScope::Project, PROJECT_FILE, servers),
    ])
}

fn user_config(servers: Value) -> PluginConfig {
    config(vec![layer(ConfigScope::User, USER_FILE, servers)])
}

fn project_config(servers: Value) -> PluginConfig {
    config(vec![layer(ConfigScope::Project, PROJECT_FILE, servers)])
}

/// What a command printed and how it ended.
#[derive(Debug)]
struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A registered plugin and the session it would run in.
struct Harness {
    contributions: Contributions,
    secrets: SecretsHandle,
    /// Where commands are run from, a directory that exists.
    caller: PathBuf,
}

impl Harness {
    fn new(config: &PluginConfig) -> Self {
        Self::with_secrets(config, SecretsHandle::new())
    }

    fn with_secrets(config: &PluginConfig, secrets: SecretsHandle) -> Self {
        let config = config
            .clone()
            .with_host(config.host().clone().with_secrets(secrets.clone()));
        let mut registry = Registry::new("mcp");
        futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
            .expect("registration waits on nothing")
            .expect("the plugin registers");
        Self {
            contributions: registry.into_contributions(),
            secrets,
            caller: std::env::current_dir().expect("the test has a directory"),
        }
    }

    fn command(&self, name: &str) -> Arc<dyn Command> {
        self.contributions
            .commands()
            .iter()
            .find(|registered| registered.spec().name == name)
            .unwrap_or_else(|| panic!("no command called {name}"))
            .command()
    }

    async fn run_in(&self, name: &str, words: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Ran {
        let (io, stdout, stderr) = capture::io();
        let argv = words.iter().map(|word| (*word).to_owned()).collect();
        let mut invocation = Invocation::new(argv, cwd.to_path_buf());
        if let Some(stdin) = stdin {
            invocation = invocation.with_stdin(stdin.to_vec());
        }
        let code = self
            .command(name)
            .invoke(invocation, io)
            .await
            .expect("the command runs");
        Ran {
            code,
            stdout: stdout.text(),
            stderr: stderr.text(),
        }
    }

    /// Run `mcp-fixture` with `words`.
    async fn run(&self, words: &[&str]) -> Ran {
        self.run_in("mcp-fixture", words, &self.caller, None).await
    }

    /// Call `tool` on the fixture with `--json` arguments and return its stdout.
    async fn call(&self, tool: &str, arguments: Value) -> String {
        let arguments = arguments.to_string();
        let ran = self.run(&[tool, "--json", &arguments]).await;
        assert_eq!(ran.code, 0, "{tool} failed: {}", ran.stderr);
        ran.stdout.trim_end().to_owned()
    }

    fn ctx_and_info(&self, cwd: &Path) -> (SessionId, SessionInfo, SessionState) {
        let info = SessionInfo::new(
            SessionId::from("sess_1"),
            cwd.display().to_string(),
            "model".to_owned(),
            "provider".to_owned(),
            "api".to_owned(),
            "executor".to_owned(),
            "0.0.0".to_owned(),
            Sha256Hex::new("00"),
            None,
        );
        let state = SessionState::new();
        let model = Arc::new(ProcessExecutor::new(
            "none",
            ExecutorInfo::new(false, "none"),
        ));
        state.set_confinement(model, command_env());
        (SessionId::from("sess_1"), info, state)
    }

    async fn fire_start(&self, cwd: &Path) -> SessionStartAnswer {
        let hook = self
            .contributions
            .hooks()
            .iter()
            .find_map(servo_agent_plugin_sdk::RegisteredHook::session_start_hook)
            .expect("the session start hook is registered");
        let (id, info, state) = self.ctx_and_info(cwd);
        let ctx = state.ctx(&id, cwd, "mcp");
        hook.call(SessionStartInput::new(info), &ctx)
            .await
            .expect("the hook runs")
    }

    async fn fire_end(&self, cwd: &Path) -> SessionEndAnswer {
        let hook = self
            .contributions
            .hooks()
            .iter()
            .find_map(servo_agent_plugin_sdk::RegisteredHook::session_end_hook)
            .expect("the session end hook is registered");
        let (id, info, state) = self.ctx_and_info(cwd);
        let ctx = state.ctx(&id, cwd, "mcp");
        hook.call(SessionEndInput::new(info, EndReason::Completed), &ctx)
            .await
            .expect("the hook runs")
    }

    async fn start_session(&self, cwd: &Path) {
        assert_eq!(self.fire_start(cwd).await, SessionStartAnswer::Continue);
    }

    async fn end_session(&self) {
        assert_eq!(
            self.fire_end(&self.caller).await,
            SessionEndAnswer::Continue
        );
    }
}

/// Whether `pid` is a live process, a zombie not counting.
fn is_running(pid: u32) -> bool {
    let script = r#"state=$(ps -o stat= -p "$1" 2>/dev/null); case "$state" in ""|Z*) exit 1;; *) exit 0;; esac"#;
    std::process::Command::new("sh")
        .args(["-c", script, "is-running", &pid.to_string()])
        .status()
        .expect("sh runs")
        .success()
}

/// Poll until `check` holds, for at most `limit`; fail with `what` when it never does.
async fn eventually(what: &str, limit: Duration, mut check: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + limit;
    loop {
        if check().await {
            return;
        }
        assert!(Instant::now() < deadline, "gave up waiting until {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The line of a tool listing that is about `name`.
fn listing_line<'a>(listing: &'a str, name: &str) -> &'a str {
    listing
        .lines()
        .find(|line| line.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no line for {name} in:\n{listing}"))
}

fn pid_of(text: &str) -> u32 {
    text.trim().parse().expect("a process id")
}

#[tokio::test]
async fn a_configured_server_registers_as_one_command_named_after_it() {
    let harness = Harness::new(&user_config(json!({
        "fixture": fixture(json!({ "description": "A server for tests." }))
    })));

    let specs: Vec<(String, String)> = harness
        .contributions
        .commands()
        .iter()
        .map(|registered| {
            (
                registered.spec().name.clone(),
                registered.spec().summary.clone(),
            )
        })
        .collect();

    assert_eq!(
        specs,
        [("mcp-fixture".to_owned(), "A server for tests.".to_owned())]
    );
}

#[tokio::test]
async fn running_the_command_bare_lists_the_servers_tools() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout.starts_with("fixture: stdio server, "),
        "{}",
        ran.stdout
    );
    for (name, description) in [
        ("echo", "Return the text it is given."),
        ("add", "Add two integers."),
        ("structured", "Return structured content and no text."),
    ] {
        let line = listing_line(&ran.stdout, name);
        assert!(line.ends_with(&format!("  {description}")), "{line}");
    }
    harness.end_session().await;
}

#[tokio::test]
async fn a_tools_help_shows_its_flags_and_schema_from_the_real_server() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));

    let ran = harness.run(&["add", "--help"]).await;

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("Integer addition"), "{}", ran.stdout);
    assert!(
        ran.stdout.contains("--a <integer>  (required)"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.contains("--b <integer>  (required)"),
        "{}",
        ran.stdout
    );
    assert!(!ran.stdout.contains("Input schema:"), "{}", ran.stdout);
    harness.end_session().await;
}

#[tokio::test]
async fn a_tool_is_called_with_property_flags_json_or_json_from_stdin() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));

    let flags = harness.run(&["echo", "--text", "hi"]).await;
    let sum = harness.run(&["add", "--a", "2", "--b", "40"]).await;
    let json_arg = harness
        .run(&["echo", "--json", r#"{"text":"from json"}"#])
        .await;
    let stdin = harness
        .run_in(
            "mcp-fixture",
            &["echo", "--json", "-"],
            &harness.caller,
            Some(br#"{"text":"from stdin"}"#),
        )
        .await;

    assert_eq!((flags.code, flags.stdout.as_str()), (0, "hi\n"));
    assert_eq!((sum.code, sum.stdout.as_str()), (0, "42\n"));
    assert_eq!(
        (json_arg.code, json_arg.stdout.as_str()),
        (0, "from json\n")
    );
    assert_eq!((stdin.code, stdin.stdout.as_str()), (0, "from stdin\n"));
    harness.end_session().await;
}

#[tokio::test]
async fn results_other_than_text_print_as_the_spec_says() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));

    let structured = harness.run(&["structured"]).await;
    let image = harness.run(&["image"]).await;
    let failure = harness.run(&["fail"]).await;
    let refused = harness.run(&["echo"]).await;

    assert_eq!(structured.stdout, "{\n  \"answer\": 42\n}\n");
    let block: Value = serde_json::from_str(image.stdout.trim_end()).expect("one JSON line");
    assert_eq!(block["data"], "<67 bytes elided>");
    assert_eq!(block["mimeType"], "image/png");
    assert_eq!((failure.code, failure.stdout.as_str()), (1, ""));
    assert_eq!(failure.stderr, "the fixture failed on purpose\n");
    assert_eq!(refused.code, 1);
    assert!(
        refused.stderr.contains("`text` is required"),
        "{}",
        refused.stderr
    );
    harness.end_session().await;
}

#[tokio::test]
async fn an_unknown_tool_and_a_bad_flag_are_usage_errors_that_exit_2() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));

    let unknown = harness.run(&["nope"]).await;
    let bad_flag = harness.run(&["echo", "--colour", "red"]).await;

    assert_eq!(unknown.code, 2);
    assert!(
        unknown
            .stderr
            .contains("hint: run mcp-fixture to list its tools"),
        "{}",
        unknown.stderr
    );
    assert_eq!(bad_flag.code, 2);
    assert!(
        bad_flag.stderr.contains("--colour is not a flag"),
        "{}",
        bad_flag.stderr
    );
    harness.end_session().await;
}

#[tokio::test]
async fn a_whole_session_from_start_to_end_reaches_the_tools_and_stops_the_server() {
    let session = tempfile::tempdir().expect("a directory");
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));

    harness.start_session(session.path()).await;
    let listing = harness.run(&[]).await;
    let help = harness.run(&["echo", "--help"]).await;
    let echoed = harness.run(&["echo", "--text", "journey"]).await;
    let pid = pid_of(&harness.call("pid", json!({})).await);
    assert!(is_running(pid), "the server is running during the session");
    harness.end_session().await;

    assert_eq!(listing.code, 0, "{}", listing.stderr);
    assert!(listing.stdout.contains("echo"));
    assert!(help.stdout.contains("--text <string>"));
    assert_eq!(echoed.stdout, "journey\n");
    eventually(
        "the server process is gone",
        Duration::from_secs(10),
        async || !is_running(pid),
    )
    .await;
}

#[tokio::test]
async fn environment_values_from_config_reach_the_server_beside_the_inherited_environment() {
    let harness = Harness::new(&user_config(json!({
        "fixture": fixture(json!({ "env": { "FIXTURE_GREETING": "hello" } }))
    })));

    let configured = harness
        .call("env", json!({ "name": "FIXTURE_GREETING" }))
        .await;
    let inherited = harness.call("env", json!({ "name": "PATH" })).await;
    let absent = harness
        .call("env", json!({ "name": "FIXTURE_NEVER_SET" }))
        .await;

    assert_eq!(configured, "hello");
    assert_eq!(
        inherited,
        std::env::var("PATH").expect("the test has a PATH")
    );
    assert_eq!(absent, "<unset>");
    harness.end_session().await;
}

#[tokio::test]
async fn a_secret_reference_in_env_is_resolved_from_the_store_the_host_provides_later() {
    let slot = SecretsSlot::new();
    let secrets = slot.handle();
    let harness = Harness::with_secrets(
        &user_config(json!({
            "fixture": fixture(json!({ "env": { "FIXTURE_TOKEN": { "secret": "fixture-token" } } }))
        })),
        secrets.clone(),
    );
    // The host fills the handle after every plugin has registered.
    slot.provide(Some(Arc::new(
        MemoryStore::new().with("fixture-token", "s3cr3t-value"),
    )));

    let value = harness
        .call("env", json!({ "name": "FIXTURE_TOKEN" }))
        .await;

    assert_eq!(value, "s3cr3t-value");
    harness.end_session().await;
}

#[tokio::test]
async fn a_secret_that_is_not_stored_fails_the_command_naming_the_secret_and_how_to_store_it() {
    let slot = SecretsSlot::new();
    let secrets = slot.handle();
    let harness = Harness::with_secrets(
        &user_config(json!({
            "fixture": fixture(json!({ "env": { "FIXTURE_TOKEN": { "secret": "fixture-token" } } }))
        })),
        secrets.clone(),
    );
    slot.provide(Some(Arc::new(MemoryStore::new())));

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 1);
    assert_eq!(ran.stdout, "");
    assert_eq!(
        ran.stderr,
        "error: mcp server fixture refers to the secret fixture-token, which is not stored\n\
         hint: store it with servo secret set fixture-token, or fix the entry\n"
    );
}

#[tokio::test]
async fn a_secret_reference_in_a_build_without_a_store_fails_saying_so() {
    let harness = Harness::new(&user_config(json!({
        "fixture": fixture(json!({ "env": { "FIXTURE_TOKEN": { "secret": "fixture-token" } } }))
    })));

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr.contains("this build has no secret store"),
        "{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("hint: enable the secrets plugin"),
        "{}",
        ran.stderr
    );
}

#[tokio::test]
async fn a_secret_store_that_cannot_be_read_fails_the_command_with_its_reason() {
    let slot = SecretsSlot::new();
    let secrets = slot.handle();
    let harness = Harness::with_secrets(
        &user_config(json!({
            "fixture": fixture(json!({ "env": { "FIXTURE_TOKEN": { "secret": "fixture-token" } } }))
        })),
        secrets.clone(),
    );
    slot.provide(Some(Arc::new(MemoryStore::broken(
        "the keychain is locked",
    ))));

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr.contains("the keychain is locked"),
        "{}",
        ran.stderr
    );
}

#[tokio::test]
async fn a_server_that_fails_to_start_exits_1_with_what_it_wrote_to_stderr_and_is_not_retried() {
    let log_dir = tempfile::tempdir().expect("a temporary directory");
    let start_log = log_dir.path().join("starts");
    let harness = Harness::new(&user_config(json!({
        "fixture": fixture(json!({ "env": {
            "FIXTURE_FAIL_START": "1",
            "FIXTURE_START_LOG": start_log.display().to_string(),
        } }))
    })));

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 1);
    assert_eq!(ran.stdout, "");
    assert!(
        ran.stderr
            .starts_with("error: mcp server fixture could not be reached"),
        "{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains(
            "The server wrote:\nfixture: refusing to start because FIXTURE_FAIL_START is set"
        ),
        "the program's own words are missing from:\n{}",
        ran.stderr
    );
    assert!(ran.stderr.contains("\nhint: "), "{}", ran.stderr);
    // Counted rather than timed: a retry would add 3.5 seconds, but how long one start
    // takes depends on the machine.
    let starts = std::fs::read_to_string(&start_log).expect("the program ran");
    assert_eq!(
        starts.lines().count(),
        1,
        "a program that exits at once is not worth retrying"
    );
}

#[tokio::test]
async fn a_program_that_does_not_exist_fails_naming_it_without_retrying() {
    let harness = Harness::new(&user_config(json!({
        "fixture": { "command": "/no/such/dir/mcp-server" }
    })));
    let started = Instant::now();

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr
            .contains("/no/such/dir/mcp-server was not found on PATH"),
        "{}",
        ran.stderr
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_file_that_is_not_executable_fails_saying_so() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("a directory");
    let program = dir.path().join("not-a-program");
    std::fs::write(&program, "#!/bin/sh\n").expect("writes");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let harness = Harness::new(&user_config(json!({
        "fixture": { "command": program.display().to_string() }
    })));

    let ran = harness.run(&[]).await;

    assert_eq!(ran.code, 1);
    assert!(ran.stderr.contains("is not executable"), "{}", ran.stderr);
}

#[tokio::test]
async fn a_server_that_dies_mid_call_fails_that_call_and_the_next_one_gets_a_new_process() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));
    let before = pid_of(&harness.call("pid", json!({})).await);

    let died = harness.run(&["die"]).await;
    let after = pid_of(&harness.call("pid", json!({})).await);

    assert_eq!(died.code, 1);
    assert!(
        died.stderr
            .contains("the connection closed during the request"),
        "{}",
        died.stderr
    );
    assert!(
        died.stderr.contains("run the command again to reconnect"),
        "{}",
        died.stderr
    );
    assert_ne!(before, after, "the second call ran in a new process");
    assert!(!is_running(before), "the first process is gone");
    harness.end_session().await;
}

#[tokio::test]
async fn a_tool_the_server_adds_later_shows_up_in_the_listing() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));
    let before = harness.run(&[]).await;
    assert!(
        before
            .stdout
            .lines()
            .all(|line| line.split_whitespace().next() != Some("grown")),
        "{}",
        before.stdout
    );

    harness.call("grow", json!({})).await;

    // The server's notification is handled on its own task, a moment after the reply.
    eventually(
        "the listing shows the new tool",
        Duration::from_secs(5),
        async || {
            let listing = harness.run(&[]).await.stdout;
            listing.lines().any(|line| {
                line.starts_with("grown ") && line.ends_with("  A tool that appeared after `grow`.")
            })
        },
    )
    .await;
    let called = harness.run(&["grown"]).await;
    assert_eq!(called.code, 0, "{}", called.stderr);
    harness.end_session().await;
}

#[tokio::test]
async fn calls_to_one_real_server_overlap() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));
    harness.run(&[]).await;
    let started = Instant::now();

    let (first, second) = tokio::join!(
        harness.run(&["slow", "--ms", "500"]),
        harness.run(&["slow", "--ms", "500"]),
    );

    assert_eq!((first.code, second.code), (0, 0));
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "two half-second calls took {:?}, so they ran one after the other",
        started.elapsed()
    );
    harness.end_session().await;
}

#[tokio::test]
async fn ending_the_session_stops_the_servers_whole_process_group() {
    let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));
    let server = pid_of(&harness.call("pid", json!({})).await);
    let grandchild = pid_of(&harness.call("sleeper", json!({})).await);
    assert!(
        is_running(server) && is_running(grandchild),
        "both run during the session"
    );

    harness.end_session().await;

    eventually(
        "the server and its grandchild are gone",
        Duration::from_secs(10),
        async || !is_running(server) && !is_running(grandchild),
    )
    .await;
}

#[tokio::test]
async fn the_server_runs_in_the_directory_the_session_announced_at_start() {
    let session = tempfile::tempdir().expect("a directory");
    let elsewhere = tempfile::tempdir().expect("a directory");
    let harness = Harness::new(&project_config(json!({ "fixture": fixture(json!({})) })));
    harness.start_session(session.path()).await;

    let ran = harness
        .run_in("mcp-fixture", &["cwd"], elsewhere.path(), None)
        .await;

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(
        PathBuf::from(ran.stdout.trim_end())
            .canonicalize()
            .expect("exists"),
        session.path().canonicalize().expect("exists"),
        "the caller's directory does not move the server"
    );
    harness.end_session().await;
}

#[tokio::test]
async fn without_a_session_the_server_runs_in_the_callers_directory() {
    let caller = tempfile::tempdir().expect("a directory");
    let harness = Harness::new(&outside_config(json!({ "fixture": fixture(json!({})) })));

    let ran = harness
        .run_in("mcp-fixture", &["cwd"], caller.path(), None)
        .await;

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(
        PathBuf::from(ran.stdout.trim_end())
            .canonicalize()
            .expect("exists"),
        caller.path().canonicalize().expect("exists")
    );
    harness.end_session().await;
}

#[tokio::test]
async fn a_projects_server_runs_as_the_models_commands_do() {
    let harness = Harness::new(&project_config(json!({ "fixture": fixture(json!({
        "env": { "GIVEN": "by its definition" }
    })) })));
    harness.start_session(&harness.caller).await;

    let read = async |name: &str| harness.call("env", json!({ "name": name })).await;
    assert_eq!(read("FOR_COMMANDS").await, "yes");
    assert_eq!(read("GIVEN").await, "by its definition");
    assert_eq!(read("CARGO_MANIFEST_DIR").await, "<unset>", "it is Servo's");
    assert_eq!(read("SERVO_SESSION_ID").await, "<unset>");
    harness.end_session().await;
}

#[tokio::test]
async fn the_owner_lets_a_projects_server_run_outside() {
    let harness = Harness::new(&outside_config(json!({ "fixture": fixture(json!({})) })));
    harness.start_session(&harness.caller).await;

    let read = async |name: &str| harness.call("env", json!({ "name": name })).await;
    assert_eq!(read("FOR_COMMANDS").await, "<unset>");
    assert_ne!(read("CARGO_MANIFEST_DIR").await, "<unset>");
    harness.end_session().await;
}

#[tokio::test]
async fn a_projects_server_does_not_start_with_nothing_to_run_it_in() {
    let harness = Harness::new(&project_config(json!({ "fixture": fixture(json!({})) })));

    let ran = harness.run(&["cwd"]).await;

    assert_ne!(ran.code, 0);
    assert!(ran.stderr.contains("nothing to run"), "{}", ran.stderr);
}

#[tokio::test]
async fn a_look_at_a_projects_server_confines_it_and_ends_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let pid_file = dir.path().join("server.pid");
    let resolved = resolve(&project_config(
        json!({ "fixture": recording_fixture(&pid_file) }),
    ))
    .expect("resolves");
    let boxed = Arc::new(ProcessExecutor::new(
        "box",
        ExecutorInfo::new(true, "a box"),
    ));
    let confinement = Confinement::new(boxed, command_env());

    let look = async |confinement| {
        let secrets = SecretsHandle::new();
        overview(&resolved, &secrets, dir.path(), confinement).await
    };
    let rows = look(Some(confinement)).await;

    let Row { status, .. } = &rows[0];
    assert!(matches!(status, RowStatus::Ready { .. }), "{status:?}");
    let pid = pid_of(&std::fs::read_to_string(&pid_file).expect("the server recorded its pid"));
    eventually(
        "the probed server is gone",
        Duration::from_secs(10),
        async || !is_running(pid),
    )
    .await;
    let rows = look(None).await;
    assert!(
        matches!(&rows[0].status, RowStatus::Failed(problem) if problem.contains("nothing to run")),
        "{:?}",
        rows[0]
    );
}

#[tokio::test]
async fn a_server_that_the_sandbox_stops_says_how_to_let_it_out() {
    let broken = fixture(json!({ "env": { "FIXTURE_FAIL_START": "1" } }));
    let resolved = resolve(&project_config(json!({ "fixture": broken }))).expect("resolves");
    let problem = async |sandboxed| {
        let info = ExecutorInfo::new(sandboxed, "for a test");
        let confinement =
            Confinement::new(Arc::new(ProcessExecutor::new("box", info)), command_env());
        let secrets = SecretsHandle::new();
        let cwd = std::env::current_dir().expect("cwd");
        let rows = overview(&resolved, &secrets, &cwd, Some(confinement)).await;
        match &rows[0].status {
            RowStatus::Failed(problem) => problem.clone(),
            other => panic!("it cannot start: {other:?}"),
        }
    };

    let held = problem(true).await;
    assert!(held.contains("refusing to start"), "{held}");
    assert!(held.contains("in mcp.outside_sandbox"), "{held}");
    let free = problem(false).await;
    assert!(free.contains("refusing to start"), "{free}");
    assert!(!free.contains("outside_sandbox"), "{free}");
}

#[tokio::test]
async fn a_user_scope_server_stays_in_the_neutral_directory_whatever_the_session_says() {
    let neutral = tempfile::tempdir().expect("a directory");
    let session = tempfile::tempdir().expect("a directory");
    let config = config(vec![layer(
        ConfigScope::User,
        USER_FILE,
        json!({ "fixture": fixture(json!({})) }),
    )])
    .with_host(HostContext::new().with_servo_home(neutral.path()));
    let harness = Harness::new(&config);
    harness.start_session(session.path()).await;

    let ran = harness
        .run_in("mcp-fixture", &["cwd"], session.path(), None)
        .await;

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(
        PathBuf::from(ran.stdout.trim_end())
            .canonicalize()
            .expect("exists"),
        neutral.path().canonicalize().expect("exists"),
        "a project directory does not move a user-scope server"
    );
    harness.end_session().await;
}

#[tokio::test]
async fn a_relative_command_and_cwd_are_anchored_to_the_configuration_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("a directory");
    let bin = dir.path().join("bin");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&bin).expect("creates bin");
    std::fs::create_dir_all(&work).expect("creates work");
    let program = bin.join("server");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nexec \"{}\" \"$@\"\n",
            fixture_program().display()
        ),
    )
    .expect("writes");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let file = dir.path().join(".servo.json");
    let config = config(vec![layer(
        ConfigScope::Project,
        file.to_str().expect("utf-8"),
        json!({
            "fixture": {
                "command": "./bin/server",
                "cwd": "./work",
            }
        }),
    )]);
    let harness = Harness::new(&config);
    let caller = tempfile::tempdir().expect("a directory");
    harness.start_session(caller.path()).await;

    let ran = harness
        .run_in("mcp-fixture", &["cwd"], caller.path(), None)
        .await;

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(
        PathBuf::from(ran.stdout.trim_end())
            .canonicalize()
            .expect("exists"),
        work.canonicalize().expect("exists")
    );
    harness.end_session().await;
}

/// A server entry that records its own pid in `pid_file` and then becomes the fixture,
/// so the test can tell whether, and when, the server was started and stopped.
fn recording_fixture(pid_file: &Path) -> Value {
    json!({
        "command": "sh",
        "args": [
            "-c",
            "echo $$ > \"$0\"; exec \"$1\"",
            pid_file.display().to_string(),
            fixture_program().display().to_string(),
        ]
    })
}

#[tokio::test]
async fn starting_the_session_leaves_a_lazy_server_for_its_first_command() {
    let dir = tempfile::tempdir().expect("a directory");
    let pid_file = dir.path().join("server.pid");
    let harness = Harness::new(&user_config(
        json!({ "fixture": recording_fixture(&pid_file) }),
    ));
    assert!(!pid_file.exists(), "registering starts nothing");

    harness.start_session(dir.path()).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        !pid_file.exists(),
        "a lazy server waits for a command that needs it"
    );

    let listed = harness.run(&[]).await;
    assert_eq!(listed.code, 0, "{}", listed.stderr);
    eventually(
        "the server was started for its first command",
        Duration::from_secs(10),
        async || {
            std::fs::read_to_string(&pid_file).is_ok_and(|text| text.trim().parse::<u32>().is_ok())
        },
    )
    .await;
    harness.end_session().await;
}

#[tokio::test]
async fn starting_the_session_starts_an_eager_server_before_any_command_runs() {
    let dir = tempfile::tempdir().expect("a directory");
    let pid_file = dir.path().join("server.pid");
    let mut fixture = recording_fixture(&pid_file);
    fixture["start"] = json!("eager");
    let harness = Harness::new(&user_config(json!({ "fixture": fixture })));
    assert!(!pid_file.exists(), "registering starts nothing");

    harness.start_session(dir.path()).await;

    let ran = harness.run(&["cwd"]).await;
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    eventually(
        "the server was started in the background",
        Duration::from_secs(10),
        async || {
            std::fs::read_to_string(&pid_file).is_ok_and(|text| text.trim().parse::<u32>().is_ok())
        },
    )
    .await;
    harness.end_session().await;
}

#[tokio::test]
async fn the_nearest_definition_wins_whole_and_the_overview_reports_the_one_that_lost() {
    let config = config(vec![
        layer(
            ConfigScope::User,
            USER_FILE,
            json!({ "fixture": fixture(json!({
                "env": { "ONLY_IN_USER": "yes" },
                "description": "From the user."
            })) }),
        ),
        layer(
            ConfigScope::Project,
            PROJECT_FILE,
            json!({ "fixture": fixture(json!({ "description": "From the project." })) }),
        ),
    ]);
    let harness = Harness::new(&config);
    harness.start_session(&harness.caller).await;

    let summary = harness.command("mcp-fixture").spec().summary;
    let leaked = harness.call("env", json!({ "name": "ONLY_IN_USER" })).await;
    let resolved = resolve(&config).expect("resolves");
    let rows = overview(
        &resolved,
        &harness.secrets,
        &harness.caller,
        Some(commands()),
    )
    .await;

    assert_eq!(summary, "From the project.");
    assert_eq!(
        leaked, "<unset>",
        "no field of the user's definition survives in the project's"
    );
    let summary: Vec<(&str, &str, ConfigScope, &Path)> = rows
        .iter()
        .map(|row| {
            (
                row.name.as_str(),
                row.status.word(),
                row.scope,
                row.file.as_path(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "fixture",
                "ready",
                ConfigScope::Project,
                Path::new(PROJECT_FILE)
            ),
            (
                "fixture",
                "shadowed",
                ConfigScope::User,
                Path::new(USER_FILE)
            ),
        ]
    );
    assert_eq!(
        rows[1].status,
        RowStatus::Shadowed {
            by: PathBuf::from(PROJECT_FILE)
        }
    );
    harness.end_session().await;
}

#[tokio::test]
async fn the_overview_probes_every_server_and_reports_each_ones_state() {
    let config = user_config(json!({
        "good": fixture(json!({})),
        "broken": fixture(json!({ "env": { "FIXTURE_FAIL_START": "1" } })),
        "missing": { "command": "/no/such/dir/mcp-server" },
    }));
    let resolved = resolve(&config).expect("resolves");

    let rows = overview(
        &resolved,
        &SecretsHandle::new(),
        &std::env::current_dir().expect("cwd"),
        None,
    )
    .await;

    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["broken", "good", "missing"]);
    assert!(
        matches!(&rows[0].status, RowStatus::Failed(problem) if problem.contains("refusing to start")),
        "{:?}",
        rows[0]
    );
    assert!(
        matches!(rows[1].status, RowStatus::Ready { tools } if tools >= 10),
        "{:?}",
        rows[1]
    );
    assert!(
        matches!(&rows[2].status, RowStatus::Failed(problem) if problem.contains("was not found on PATH")),
        "{:?}",
        rows[2]
    );
    assert!(rows.iter().all(|row| row.transport == "stdio"));
}

#[tokio::test]
async fn the_overview_does_not_leave_the_programs_it_started_running() {
    let dir = tempfile::tempdir().expect("a directory");
    let pid_file = dir.path().join("server.pid");
    let resolved = resolve(&user_config(
        json!({ "fixture": recording_fixture(&pid_file) }),
    ))
    .expect("resolves");

    let rows = overview(&resolved, &SecretsHandle::new(), dir.path(), None).await;

    let Row { status, .. } = &rows[0];
    assert!(matches!(status, RowStatus::Ready { .. }), "{status:?}");
    let pid = pid_of(&std::fs::read_to_string(&pid_file).expect("the server recorded its pid"));
    eventually(
        "the probed server is gone",
        Duration::from_secs(10),
        async || !is_running(pid),
    )
    .await;
}

#[tokio::test]
async fn the_tools_of_a_server_are_listed_sorted_with_their_titles_and_schemas() {
    let resolved =
        resolve(&user_config(json!({ "fixture": fixture(json!({})) }))).expect("resolves");

    let listed = tools(
        &resolved,
        "fixture",
        &SecretsHandle::new(),
        &std::env::current_dir().expect("cwd"),
        None,
    )
    .await
    .expect("lists");

    let names: Vec<&str> = listed.iter().map(|tool| tool.name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    let add = listed
        .iter()
        .find(|tool| tool.name == "add")
        .expect("add is listed");
    assert_eq!(add.title.as_deref(), Some("Integer addition"));
    assert_eq!(add.description.as_deref(), Some("Add two integers."));
    assert_eq!(add.input_schema["properties"]["a"]["type"], "integer");
    assert_eq!(add.input_schema["required"], json!(["a", "b"]));
    let echo = listed
        .iter()
        .find(|tool| tool.name == "echo")
        .expect("echo is listed");
    assert_eq!(echo.title, None);
}

#[tokio::test]
async fn the_tools_of_a_server_that_will_not_start_are_an_error_naming_it() {
    let resolved = resolve(&user_config(json!({
        "broken": fixture(json!({ "env": { "FIXTURE_FAIL_START": "1" } }))
    })))
    .expect("resolves");

    let error = tools(
        &resolved,
        "broken",
        &SecretsHandle::new(),
        &std::env::current_dir().expect("cwd"),
        None,
    )
    .await
    .expect_err("it will not start");

    assert_eq!(error.kind(), Kind::Connect);
    assert!(
        error.problem().contains("mcp server broken"),
        "{}",
        error.problem()
    );
    assert!(
        error.problem().contains("refusing to start"),
        "{}",
        error.problem()
    );
}

#[tokio::test]
async fn registering_a_bad_entry_reports_the_file_and_the_key() {
    let config = config(vec![layer(
        ConfigScope::Project,
        PROJECT_FILE,
        json!({ "broken": { "args": ["x"] } }),
    )]);
    let mut registry = Registry::new("mcp");

    let error = plugin()
        .register(&mut registry, &config)
        .await
        .expect_err("the entry has no command");

    let message = error.to_string();
    assert!(message.contains(PROJECT_FILE), "{message}");
    assert!(message.contains("mcp.servers.broken.command"), "{message}");
}

/// The host exits as soon as the session-end hooks return, taking its runtime with it,
/// so whatever the plugin has not finished by then is never finished.
#[test]
fn a_grandchild_of_the_server_does_not_outlive_the_process_that_ends_the_session() {
    let (server, grandchild) = {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let pids = runtime.block_on(async {
            let harness = Harness::new(&user_config(json!({ "fixture": fixture(json!({})) })));
            let server = pid_of(&harness.call("pid", json!({})).await);
            let grandchild = pid_of(&harness.call("sleeper", json!({})).await);
            harness.end_session().await;
            (server, grandchild)
        });
        drop(runtime);
        pids
    };

    let deadline = Instant::now() + Duration::from_secs(8);
    while is_running(grandchild) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survivor = is_running(grandchild);
    if survivor {
        // Do not leave a `sleep 300` behind for the rest of the day.
        let _ = std::process::Command::new("sh")
            .args(["-c", &format!("kill {grandchild}")])
            .status();
    }
    assert!(!is_running(server), "the server itself is gone");
    assert!(
        !survivor,
        "the server's grandchild {grandchild} is still running"
    );
}
