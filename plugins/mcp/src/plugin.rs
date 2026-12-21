//! The plugin: one command per effective server, and the hooks that start and stop them.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    Hook, HookEvent, HookOutcome, HookPoint, Manifest, Plugin, PluginConfig, Registry, Result,
    SessionCtx,
};

use crate::command::McpCommand;
use crate::config;
use crate::connection::{Connections, Starter, Transports};
use crate::slash::McpSlash;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Mcp {
        starter: Arc::new(Transports),
    })
}

/// The plugin with its connections made by `starter`, for tests that serve MCP from
/// inside the process instead of starting a program or opening a socket.
#[cfg(test)]
pub(crate) fn plugin_with(starter: Arc<dyn Starter>) -> Arc<dyn Plugin> {
    Arc::new(Mcp { starter })
}

struct Mcp {
    starter: Arc<dyn Starter>,
}

impl Plugin for Mcp {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "mcp",
            env!("CARGO_PKG_VERSION"),
            "MCP client: one mcp-<server> command per configured MCP server",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let resolved = config::resolve(config)?;
        let secrets = registry.secrets();
        let connections = Arc::new(Connections::new(
            resolved.clone(),
            &secrets,
            Arc::clone(&self.starter),
        ));
        for server in connections.servers() {
            if !server.entry().approved {
                tracing::warn!(
                    target: "servo_mcp",
                    server = server.name(),
                    "project MCP server is not approved and was not registered"
                );
                continue;
            }
            registry.command(Arc::new(McpCommand::new(
                Arc::clone(server),
                Arc::clone(&connections),
            )));
        }
        registry.slash_command(Arc::new(McpSlash::new(
            Arc::clone(&connections),
            resolved,
            secrets,
        )));
        for point in [HookPoint::SessionStart, HookPoint::SessionEnd] {
            registry.hook(Arc::new(Lifecycle {
                point,
                connections: Arc::clone(&connections),
            }));
        }
        Ok(())
    }
}

/// Starts the servers when the session begins and stops them when it ends.
struct Lifecycle {
    point: HookPoint,
    connections: Arc<Connections>,
}

#[async_trait]
impl Hook for Lifecycle {
    fn point(&self) -> HookPoint {
        self.point
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        match event {
            HookEvent::SessionStart { .. } => {
                self.connections.reap_stale_pids().await;
                self.connections.set_cwd(ctx.cwd());
                // Started in the background: a hook that waits on a slow server
                // would be timed out and switched off for the session.
                self.connections.warm(ctx.cwd());
            }
            HookEvent::SessionEnd { .. } => self.connections.shutdown().await,
            _ => {}
        }
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::store::MemoryStore;
    use crate::testing::{Fake, Step, capture, eventually};
    use serde_json::{Map, Value, json};
    use servo_agent_sdk::{
        API_VERSION, Command, ConfigScope, Contributions, EndReason, Invocation, SecretsHandle,
        SessionId, SessionInfo, SessionState, SettingsLayer, Sha256Hex,
    };
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const USER_FILE: &str = "/home/me/.servo/config.json";
    const PROJECT_FILE: &str = "/repo/.servo.json";

    fn layer(scope: ConfigScope, file: &str, servers: Value) -> SettingsLayer {
        SettingsLayer {
            scope,
            file: PathBuf::from(file),
            settings: json!({ "servers": servers })
                .as_object()
                .cloned()
                .expect("an object"),
        }
    }

    fn test_host() -> servo_agent_sdk::HostContext {
        servo_agent_sdk::HostContext::new()
            .with_cwd("/session")
            .with_project("/project", true)
            .with_home("/home/me")
            .with_servo_home("/home/me/.servo")
    }

    fn user_config(servers: Value) -> PluginConfig {
        PluginConfig::new(Map::new())
            .with_host(test_host())
            .with_layers(vec![layer(ConfigScope::User, USER_FILE, servers)])
    }

    /// A trusted host that approves every project definition in `layers`.
    fn approving_host(layers: &[SettingsLayer]) -> servo_agent_sdk::HostContext {
        let probe = PluginConfig::new(Map::new())
            .with_host(test_host())
            .with_layers(layers.to_vec());
        let resolved = config::resolve(&probe).expect("the test config resolves");
        resolved
            .servers
            .values()
            .filter(|entry| entry.scope == ConfigScope::Project)
            .fold(test_host(), |host, entry| {
                host.with_approval(servo_agent_sdk::ProjectApproval::new(
                    "mcp",
                    &entry.def.name,
                    entry.def.definition_sha256(),
                ))
            })
    }

    fn project_config(layers: Vec<SettingsLayer>) -> PluginConfig {
        let host = approving_host(&layers);
        PluginConfig::new(Map::new())
            .with_host(host)
            .with_layers(layers)
    }

    fn two_servers() -> PluginConfig {
        project_config(vec![layer(
            ConfigScope::Project,
            PROJECT_FILE,
            json!({
                "alpha": { "command": "alpha-server", "description": "Alpha things." },
                "beta": { "command": "beta-server" }
            }),
        )])
    }

    fn register_with(
        fake: &Arc<Fake>,
        config: &PluginConfig,
        secrets: SecretsHandle,
    ) -> Result<Contributions> {
        let mut registry = Registry::new("mcp").with_secrets(secrets);
        plugin_with(fake.clone()).register(&mut registry, config)?;
        Ok(registry.into_contributions())
    }

    fn register(fake: &Arc<Fake>, config: &PluginConfig) -> Contributions {
        register_with(fake, config, SecretsHandle::new()).expect("registers")
    }

    fn hook_at(contributions: &Contributions, point: HookPoint) -> Arc<dyn Hook> {
        let found: Vec<_> = contributions
            .hooks()
            .iter()
            .filter(|registered| registered.hook().point() == point)
            .collect();
        assert_eq!(found.len(), 1, "exactly one hook at {point:?}");
        found[0].hook()
    }

    fn command_named(contributions: &Contributions, name: &str) -> Arc<dyn Command> {
        contributions
            .commands()
            .iter()
            .find(|registered| registered.spec().name == name)
            .unwrap_or_else(|| panic!("no command called {name}"))
            .command()
    }

    fn session_info(cwd: &str) -> SessionInfo {
        SessionInfo {
            session_id: SessionId::from("sess_1"),
            cwd: cwd.to_owned(),
            model: "model".to_owned(),
            provider: "provider".to_owned(),
            api: "api".to_owned(),
            executor: "executor".to_owned(),
            servo_version: "0.0.0".to_owned(),
            system_prompt_sha256: Sha256Hex::new("00"),
            reasoning_effort: None,
        }
    }

    async fn session_start(hook: &Arc<dyn Hook>, cwd: &str) -> HookOutcome {
        let info = session_info(cwd);
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_1"), Path::new(cwd), "mcp");
        hook.call(&mut HookEvent::SessionStart { session: &info }, &ctx)
            .await
            .expect("the hook does not fail")
    }

    async fn session_end(hook: &Arc<dyn Hook>, cwd: &str) -> HookOutcome {
        let info = session_info(cwd);
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_1"), Path::new(cwd), "mcp");
        let mut event = HookEvent::SessionEnd {
            session: &info,
            reason: EndReason::Completed,
        };
        hook.call(&mut event, &ctx)
            .await
            .expect("the hook does not fail")
    }

    /// Run a command line as the host would, from `cwd`, and read back what it wrote.
    async fn run(command: &Arc<dyn Command>, words: &[&str], cwd: &str) -> (i32, String, String) {
        let (io, stdout, stderr) = capture::io();
        let argv = words.iter().map(|word| (*word).to_owned()).collect();
        let code = command
            .invoke(Invocation::new(argv, PathBuf::from(cwd)), io)
            .await
            .expect("the command runs");
        (code, stdout.text(), stderr.text())
    }

    #[test]
    fn the_manifest_names_the_plugin_mcp_at_the_current_api_version() {
        let manifest = plugin().manifest();

        assert_eq!(manifest.id, "mcp");
        assert_eq!(manifest.api_version, API_VERSION);
        assert!(manifest.description.contains("mcp-<server>"));
    }

    #[test]
    fn registering_adds_one_command_per_server_with_its_name_and_summary() {
        let fake = Arc::new(Fake::serving());

        let contributions = register(&fake, &two_servers());

        let commands: Vec<(&str, &str, &str)> = contributions
            .commands()
            .iter()
            .map(|registered| {
                (
                    registered.plugin(),
                    registered.spec().name.as_str(),
                    registered.spec().summary.as_str(),
                )
            })
            .collect();
        assert_eq!(
            commands,
            [
                ("mcp", "mcp-alpha", "Alpha things."),
                (
                    "mcp",
                    "mcp-beta",
                    "Call tools on the beta MCP server; run mcp-beta to list them."
                ),
            ]
        );
    }

    #[test]
    fn registering_adds_a_session_start_hook_and_a_session_end_hook() {
        let fake = Arc::new(Fake::serving());

        let contributions = register(&fake, &two_servers());

        let mut points: Vec<String> = contributions
            .hooks()
            .iter()
            .map(|registered| format!("{}:{:?}", registered.plugin(), registered.hook().point()))
            .collect();
        points.sort();
        assert_eq!(points, ["mcp:SessionEnd", "mcp:SessionStart"]);
    }

    #[test]
    fn registering_with_no_servers_adds_no_commands_but_still_the_hooks() {
        let fake = Arc::new(Fake::serving());

        let contributions = register(&fake, &PluginConfig::default());

        assert!(contributions.commands().is_empty());
        assert_eq!(contributions.hooks().len(), 2);
    }

    #[tokio::test]
    async fn an_unapproved_project_server_registers_nothing_starts_nothing_and_approval_registers_it()
     {
        let layers = vec![layer(
            ConfigScope::Project,
            PROJECT_FILE,
            json!({ "local": { "command": "local-server" } }),
        )];
        let unapproved = PluginConfig::new(Map::new())
            .with_host(test_host())
            .with_layers(layers.clone());
        let fake = Arc::new(Fake::serving());

        let contributions = register(&fake, &unapproved);

        assert!(contributions.commands().is_empty());
        let outcome = session_start(
            &hook_at(&contributions, HookPoint::SessionStart),
            "/session",
        )
        .await;
        assert_eq!(outcome, HookOutcome::Continue);
        assert_eq!(fake.attempts(), 0, "warm start skips unapproved servers");

        let approved = project_config(layers);
        let contributions = register(&fake, &approved);
        assert_eq!(contributions.commands().len(), 1);
        assert_eq!(contributions.commands()[0].spec().name, "mcp-local");
    }

    #[test]
    fn registering_never_starts_a_server() {
        let fake = Arc::new(Fake::serving());

        register(&fake, &two_servers());

        assert_eq!(fake.attempts(), 0);
    }

    #[test]
    fn a_nearer_definition_replaces_the_farther_one_whole_and_only_it_registers() {
        let config = project_config(vec![
            layer(
                ConfigScope::User,
                USER_FILE,
                json!({ "gh": { "command": "user-gh", "description": "The user's gh." } }),
            ),
            layer(
                ConfigScope::Project,
                PROJECT_FILE,
                json!({ "gh": { "command": "project-gh" } }),
            ),
        ]);
        let fake = Arc::new(Fake::serving());

        let contributions = register(&fake, &config);

        assert_eq!(contributions.commands().len(), 1);
        assert_eq!(
            contributions.commands()[0].spec().summary,
            "Call tools on the gh MCP server; run mcp-gh to list them.",
            "the project's entry won whole, so the user's description is gone"
        );
    }

    #[test]
    fn a_config_error_fails_registration_naming_the_file_and_the_key_and_adds_nothing() {
        let config = PluginConfig::new(Map::new()).with_layers(vec![
            layer(
                ConfigScope::User,
                USER_FILE,
                json!({ "ok": { "command": "x" } }),
            ),
            layer(
                ConfigScope::Project,
                PROJECT_FILE,
                json!({ "bad": { "args": [] } }),
            ),
        ]);
        let fake = Arc::new(Fake::serving());
        let mut registry = Registry::new("mcp");

        let error = plugin_with(fake.clone())
            .register(&mut registry, &config)
            .expect_err("the config is invalid");

        let message = error.to_string();
        assert!(message.contains(PROJECT_FILE), "{message}");
        assert!(message.contains("`mcp.servers.bad.command`"), "{message}");
        let contributions = registry.into_contributions();
        assert!(contributions.commands().is_empty());
        assert!(contributions.hooks().is_empty());
    }

    #[tokio::test]
    async fn a_registered_command_serves_calls_through_the_plugin() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());
        let beta = command_named(&contributions, "mcp-beta");

        let (code, stdout, stderr) = run(&beta, &["echo", "--text", "hi"], "/work").await;

        assert_eq!((code, stdout.as_str(), stderr.as_str()), (0, "hi\n", ""));
    }

    #[tokio::test]
    async fn the_session_start_hook_warms_every_server_in_the_session_directory() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());
        let start = hook_at(&contributions, HookPoint::SessionStart);

        let outcome = session_start(&start, "/session").await;

        assert_eq!(outcome, HookOutcome::Continue);
        eventually("both servers are up", || async { fake.open() == 2 }).await;
        assert_eq!(
            fake.cwds(),
            [PathBuf::from("/session"), PathBuf::from("/session")]
        );
    }

    #[tokio::test]
    async fn after_session_start_a_command_runs_in_the_session_directory_whoever_called() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());
        let start = hook_at(&contributions, HookPoint::SessionStart);
        session_start(&start, "/session").await;
        eventually("both servers are up", || async { fake.open() == 2 }).await;
        let alpha = command_named(&contributions, "mcp-alpha");

        let (code, _, _) = run(&alpha, &["pid"], "/somewhere/else").await;

        assert_eq!(code, 0);
        assert_eq!(fake.attempts(), 2, "the warmed connection was reused");
        assert!(fake.cwds().iter().all(|cwd| cwd == Path::new("/session")));
    }

    #[tokio::test]
    async fn a_server_whose_warm_start_failed_is_started_again_by_the_next_command_in_the_session_directory()
     {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: false }]));
        let contributions = register(
            &fake,
            &project_config(vec![layer(
                ConfigScope::Project,
                PROJECT_FILE,
                json!({ "alpha": { "command": "x" } }),
            )]),
        );
        session_start(
            &hook_at(&contributions, HookPoint::SessionStart),
            "/session",
        )
        .await;
        eventually("the warm start was tried", || async {
            fake.attempts() == 1
        })
        .await;
        let alpha = command_named(&contributions, "mcp-alpha");

        let (code, _, stderr) = run(&alpha, &["pid"], "/somewhere/else").await;

        assert_eq!(code, 0, "{stderr}");
        assert_eq!(
            fake.cwds(),
            [PathBuf::from("/session"), PathBuf::from("/session")],
            "the second start was made for a caller elsewhere, in the session's directory"
        );
    }

    #[tokio::test]
    async fn the_session_start_hook_returns_without_waiting_for_a_server_that_is_slow_to_start() {
        let fake = Arc::new(Fake::serving().with_server("alpha", Step::Hang));
        let contributions = register(&fake, &two_servers());
        let start = hook_at(&contributions, HookPoint::SessionStart);

        let outcome =
            tokio::time::timeout(Duration::from_secs(5), session_start(&start, "/session"))
                .await
                .expect("the hook did not wait for the server");

        assert_eq!(outcome, HookOutcome::Continue);
    }

    #[tokio::test]
    async fn without_a_session_start_a_command_starts_its_server_in_the_callers_directory() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());
        let beta = command_named(&contributions, "mcp-beta");

        run(&beta, &["pid"], "/caller").await;

        assert_eq!(fake.cwds(), [PathBuf::from("/caller")]);
    }

    #[tokio::test]
    async fn the_session_end_hook_shuts_every_connection_down() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());
        session_start(
            &hook_at(&contributions, HookPoint::SessionStart),
            "/session",
        )
        .await;
        eventually("both servers are up", || async { fake.open() == 2 }).await;

        let outcome =
            session_end(&hook_at(&contributions, HookPoint::SessionEnd), "/session").await;

        assert_eq!(outcome, HookOutcome::Continue);
        eventually("both connections closed", || async { fake.open() == 0 }).await;
    }

    #[tokio::test]
    async fn ending_a_session_that_never_connected_is_harmless_and_a_later_call_still_works() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());

        let outcome =
            session_end(&hook_at(&contributions, HookPoint::SessionEnd), "/session").await;

        assert_eq!(outcome, HookOutcome::Continue);
        assert_eq!(fake.attempts(), 0);
        let (code, stdout, _) = run(
            &command_named(&contributions, "mcp-alpha"),
            &["add", "--a", "1", "--b", "2"],
            "/work",
        )
        .await;
        assert_eq!((code, stdout.as_str()), (0, "3\n"));
    }

    #[tokio::test]
    async fn the_lifecycle_hooks_ignore_events_that_are_not_theirs() {
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &two_servers());
        let start = hook_at(&contributions, HookPoint::SessionStart);
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_1"), Path::new("/session"), "mcp");
        let mut input = "hello".to_owned();

        let outcome = start
            .call(&mut HookEvent::UserMessage { input: &mut input }, &ctx)
            .await
            .expect("the hook does not fail");

        assert_eq!(outcome, HookOutcome::Continue);
        assert_eq!(fake.attempts(), 0, "nothing was warmed");
        assert_eq!(input, "hello");
    }

    #[tokio::test]
    async fn a_secret_reference_fails_while_the_build_has_no_secret_store() {
        let config = user_config(json!({
            "alpha": { "command": "x", "env": { "TOKEN": { "secret": "alpha-token" } } }
        }));
        let fake = Arc::new(Fake::serving());
        let contributions = register(&fake, &config);

        let (code, stdout, stderr) =
            run(&command_named(&contributions, "mcp-alpha"), &[], "/work").await;

        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert!(
            stderr.contains("`alpha-token`, but this build has no secret store"),
            "{stderr}"
        );
        assert!(stderr.contains("`secrets` plugin"), "{stderr}");
    }

    #[tokio::test]
    async fn a_secret_store_provided_after_registration_resolves_the_references() {
        let config = user_config(json!({
            "alpha": { "command": "x", "env": { "TOKEN": { "secret": "alpha-token" } } }
        }));
        let fake = Arc::new(Fake::serving());
        let handle = SecretsHandle::new();
        let contributions = register_with(&fake, &config, handle.clone()).expect("registers");
        // The host fills the handle once every plugin has registered.
        handle.provide(Some(Arc::new(
            MemoryStore::new().with("alpha-token", "s3cret"),
        )));

        let (code, _, stderr) =
            run(&command_named(&contributions, "mcp-alpha"), &[], "/work").await;

        assert_eq!(code, 0, "{stderr}");
        assert_eq!(
            fake.resolved_envs(),
            vec![vec![("TOKEN".to_owned(), "s3cret".to_owned())]]
        );
    }

    #[tokio::test]
    async fn a_secret_that_is_not_stored_fails_that_server_and_not_the_others() {
        let config = user_config(json!({
            "alpha": { "command": "x", "env": { "TOKEN": { "secret": "absent" } } },
            "beta": { "command": "y" }
        }));
        let fake = Arc::new(Fake::serving());
        let handle = SecretsHandle::new();
        let contributions = register_with(&fake, &config, handle.clone()).expect("registers");
        handle.provide(Some(Arc::new(MemoryStore::new())));

        let (alpha_code, _, alpha_stderr) =
            run(&command_named(&contributions, "mcp-alpha"), &[], "/work").await;
        let (beta_code, _, _) = run(&command_named(&contributions, "mcp-beta"), &[], "/work").await;

        assert_eq!(alpha_code, 1);
        assert!(
            alpha_stderr.contains("servo secret set absent"),
            "{alpha_stderr}"
        );
        assert_eq!(beta_code, 0);
    }
}
