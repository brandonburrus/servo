use std::fs;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Command, CommandIo, CommandLevel, CommandSpec, Invocation, Manifest, PluginConfig, PriceTable,
    Pricing, Registry, Result as PluginResult, SubmitWhileRunning, TranscriptVerbosity,
};

use super::*;
use crate::checkouts::{Checkouts, has_project_skill};
use servo_agent_core::{ProjectContent, TrustStore, resolve_key};

fn prepare_from(
    sources: Sources,
    model: Option<&str>,
    inherited: Option<&str>,
) -> Result<Prepared, Fail> {
    let loaded = LoadedConfig::read(&sources).map_err(fail_from)?;
    super::prepare_from(&loaded, &Given::default(), model, inherited, None)
}

const NOBODY: Reader = Reader {
    owner: false,
    step: false,
    bare: false,
};

const USER_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K"
            }
        }
    }"#;

const NO_MODEL_CONFIG: &str = r#"{
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K"
            }
        }
    }"#;

/// The level is the workspace's, not the invocation directory's: a session
/// resumed from another project shows the project it belongs to.
#[test]
fn the_command_level_comes_from_the_workspace_that_asked_for_it() {
    let dir = tree(&[(".servo.json", r#"{"tui": {"bash_verbosity": "output"}}"#)]);
    assert_eq!(
        tui_of(&Sources::new(dir.path())).shown.commands,
        CommandLevel::Output
    );
    // A workspace with no setting of its own says nothing, and the level a
    // run with no flag shows is the one left over.
    let quiet = tree(&[]);
    assert_eq!(
        tui_of(&Sources::new(quiet.path())).shown.commands,
        CommandLevel::default()
    );
}

#[test]
fn the_transcript_verbosity_comes_from_the_workspace_that_asked_for_it() {
    let dir = tree(&[(
        ".servo.json",
        r#"{"tui": {"transcript_verbosity": "full"}}"#,
    )]);
    assert_eq!(
        tui_of(&Sources::new(dir.path())).shown.transcript,
        TranscriptVerbosity::Full
    );
    let quiet = tree(&[]);
    assert_eq!(
        tui_of(&Sources::new(quiet.path())).shown.transcript,
        TranscriptVerbosity::Condensed
    );
    let broken = tree(&[(
        ".servo.json",
        r#"{"tui": {"transcript_verbosity": "nope"}}"#,
    )]);
    assert_eq!(
        tui_of(&Sources::new(broken.path())).shown.transcript,
        TranscriptVerbosity::Condensed
    );
}

#[test]
fn the_submit_mode_comes_from_the_user_config_and_a_bad_one_leaves_the_default() {
    let queueing = tree(&[(
        "home/config.json",
        r#"{"tui": {"submit_while_running": "queue"}}"#,
    )]);
    let sources =
        Sources::new(queueing.path()).with_user_config(queueing.path().join("home/config.json"));
    assert_eq!(
        tui_of(&sources).shown.submit_while_running,
        SubmitWhileRunning::Queue
    );

    let quiet = tree(&[]);
    assert_eq!(
        tui_of(&Sources::new(quiet.path()))
            .shown
            .submit_while_running,
        SubmitWhileRunning::Steer,
        "a workspace with no setting of its own steers"
    );
    let broken = tree(&[(
        "home/config.json",
        r#"{"tui": {"submit_while_running": "nope"}}"#,
    )]);
    let sources =
        Sources::new(broken.path()).with_user_config(broken.path().join("home/config.json"));
    assert_eq!(
        tui_of(&sources).shown.submit_while_running,
        SubmitWhileRunning::Steer,
        "a config that will not load is a display setting's failure, not a refusal to open"
    );
}

#[test]
fn the_theme_comes_from_the_user_config_and_a_bad_one_leaves_the_default() {
    let chosen = tree(&[("home/config.json", r#"{"theme": "light-high-contrast"}"#)]);
    let sources =
        Sources::new(chosen.path()).with_user_config(chosen.path().join("home/config.json"));
    assert_eq!(tui_of(&sources).theme.name(), "light-high-contrast");

    let quiet = tree(&[]);
    assert_eq!(tui_of(&Sources::new(quiet.path())).theme.name(), "auto");

    let unknown = tree(&[("home/config.json", r#"{"theme": "solarized"}"#)]);
    let sources =
        Sources::new(unknown.path()).with_user_config(unknown.path().join("home/config.json"));
    assert_eq!(
        tui_of(&sources).theme.name(),
        "dark",
        "a config that will not load is reported where it loads, not by drawing"
    );
}

#[test]
fn the_environment_outranks_the_config_file_for_the_theme() {
    let chosen = tree(&[("home/config.json", r#"{"theme": "light"}"#)]);
    let sources = Sources::new(chosen.path())
        .with_user_config(chosen.path().join("home/config.json"))
        .with_env("SERVO_THEME", "ansi");
    assert_eq!(tui_of(&sources).theme.name(), "ansi");
}

/// A temp directory with the given files, each written at its own path.
fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        fs::write(&path, contents).expect("write");
    }
    dir
}

/// Sources whose user layer is `dir/home/config.json` and whose project
/// layers come from `dir/<name>`.
fn sources_in(dir: &Path, name: &str) -> Sources {
    Sources::new(dir.join(name))
        .with_user_config(dir.join("home/config.json"))
        .with_env("K", "sk-test")
}

#[test]
fn the_host_context_places_a_plugin_set_in_the_sessions_workspace() {
    let dir = tree(&[
        ("home/.keep", ""),
        ("repo/.git/HEAD", ""),
        ("repo/sub/.keep", ""),
    ]);
    let sources = Sources::new(dir.path().join("repo/sub"))
        .with_env("HOME", dir.path().join("home").to_str().expect("utf-8"))
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo").to_str().expect("utf-8"),
        );

    let host = host_context(&sources);

    assert_eq!(host.cwd(), Some(sources.cwd.as_path()));
    assert_eq!(host.home(), Some(dir.path().join("home").as_path()));
    assert_eq!(host.servo_home(), Some(dir.path().join("servo").as_path()));
    assert_eq!(
        host.project_root(),
        Some(
            dir.path()
                .join("repo")
                .canonicalize()
                .expect("a root")
                .as_path()
        ),
        "the project is the repository the working directory is in"
    );
    assert!(
        !host.project_trusted(),
        "nothing is trusted until it is granted"
    );
}

#[test]
fn a_plugin_is_told_which_files_the_config_closes() {
    let config = r#"{
        "permissions": { "files": {
            "**/*.pem": { "read": "deny" },
            "ask.md": { "read": "ask" },
            "kept.md": { "write": "deny" }
        } },
        "sandbox": { "read_deny": ["~/private"] }
    }"#;
    let dir = tree(&[
        ("home/config.json", config),
        ("home/private/a.md", ""),
        ("repo/.git/HEAD", ""),
    ]);
    let root = dir.path().canonicalize().expect("a root");
    let home = root.join("home");
    let sources = sources_in(&root, "repo").with_env("HOME", home.to_str().expect("utf-8"));
    let closed = |path: &str| {
        let host = host_context(&sources);
        let files = host.extension::<ClosedFiles>().expect("they are told");
        files.has(&root.join(path))
    };

    for path in ["repo/a/key.pem", "repo/ask.md", "home/private/a.md"] {
        assert!(closed(path), "{path}");
    }
    for path in ["repo/kept.md", "repo/README.md", "home/other.md"] {
        assert!(!closed(path), "{path}");
    }

    fs::write(root.join("home/config.json"), "{").expect("write");
    assert!(closed("repo/README.md"), "a config that cannot be read");
}

#[test]
fn a_granted_project_is_trusted_in_the_host_context() {
    let dir = tree(&[("repo/.git/HEAD", "")]);
    let servo_home = dir.path().join("servo");
    let sources = Sources::new(dir.path().join("repo"))
        .with_env("SERVO_HOME", servo_home.to_str().expect("utf-8"));
    let content = servo_agent_core::ProjectContent::resolve(&sources.cwd).expect("content");
    TrustStore::for_env(&sources.env)
        .expect("a store")
        .grant(&content)
        .expect("a grant");

    assert!(host_context(&sources).project_trusted());
    assert!(
        host_context(&sources).approvals().is_empty(),
        "trust alone approves no project-scoped entry"
    );
    let elsewhere = Sources::new(dir.path()).with_env("SERVO_HOME", servo_home.to_str().unwrap());
    assert!(
        !host_context(&elsewhere).project_trusted(),
        "trust is for the root it was given, not its parent"
    );
}

#[test]
fn approved_project_entries_are_carried_into_the_host_context() {
    let dir = tree(&[("repo/.git/HEAD", "")]);
    let servo_home = dir.path().join("servo");
    let sources = Sources::new(dir.path().join("repo"))
        .with_env("SERVO_HOME", servo_home.to_str().expect("utf-8"));
    let content = ProjectContent::resolve(&sources.cwd).expect("content");
    let store = TrustStore::for_env(&sources.env).expect("a store");
    store.grant(&content).expect("a grant");
    let hash = servo_agent_plugin_sdk::Sha256Hex::new("a".repeat(64));
    store
        .approve(&content, "mcp", "github", &hash)
        .expect("an approval");

    let host = host_context(&sources);
    assert!(host.project_trusted());
    assert_eq!(host.approvals().len(), 1);
    assert_eq!(host.approvals()[0].plugin(), "mcp");
    assert_eq!(host.approvals()[0].entry(), "github");
    assert!(host.approves("mcp", "github", &hash));
    assert!(!host.approves(
        "mcp",
        "github",
        &servo_agent_plugin_sdk::Sha256Hex::new("b".repeat(64))
    ));
    assert!(
        !host.approves("mcp", "other", &hash),
        "approvals are scoped to the exact entry"
    );
}

#[test]
fn malformed_approvals_leave_the_project_untrusted() {
    let dir = tree(&[("repo/.git/HEAD", "")]);
    let servo_home = dir.path().join("servo");
    let sources = Sources::new(dir.path().join("repo"))
        .with_env("SERVO_HOME", servo_home.to_str().expect("utf-8"));
    let content = ProjectContent::resolve(&sources.cwd).expect("content");
    let store = TrustStore::for_env(&sources.env).expect("a store");
    store.grant(&content).expect("a grant");
    std::fs::write(
        store.path(),
        r#"{"version":2,"trusted":[],"approvals":[{"plugin":"mcp"}]}"#,
    )
    .expect("malformed store");

    let host = host_context(&sources);
    assert!(!host.project_trusted());
    assert!(host.approvals().is_empty());
}

#[test]
fn an_unreadable_trust_store_is_no_trust() {
    let dir = tree(&[("repo/.git/HEAD", ""), ("servo/trust.json", "{ not json")]);
    let sources = Sources::new(dir.path().join("repo")).with_env(
        "SERVO_HOME",
        dir.path().join("servo").to_str().expect("utf-8"),
    );
    assert!(!host_context(&sources).project_trusted());
}

#[test]
fn an_unset_home_is_no_home_rather_than_the_accounts() {
    let dir = tree(&[("repo/.keep", "")]);
    let host = host_context(&Sources::new(dir.path().join("repo")));
    assert_eq!(
        host.home(),
        None,
        "a plugin must not read a home it was never told about"
    );
    assert_eq!(host.servo_home(), None);
    assert_eq!(
        host.project_root(),
        Some(
            dir.path()
                .join("repo")
                .canonicalize()
                .expect("a root")
                .as_path()
        ),
        "outside a repository the directory itself is the project"
    );
    let empty = Sources::new(dir.path().join("repo")).with_env("HOME", "");
    assert_eq!(host_context(&empty).home(), None, "an empty HOME is unset");
}

const PRICED_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "pricing": {"input_per_mtok": 1.25, "output_per_mtok": 10.0},
                "models": {"mini": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}
            }
        }
    }"#;

/// The prices a config states, as the host should hand them to a plugin.
fn priced() -> PriceTable {
    let paid = Pricing::per_mtok(1.25, 10.0).expect("a price");
    let free = Pricing::per_mtok(0.0, 0.0).expect("a price");
    PriceTable::new()
        .with_provider("openai", paid)
        .with_model("openai", "mini", free)
}

/// A plugin that keeps the price table its set was built with.
struct PriceSpy(Arc<std::sync::Mutex<Vec<PriceTable>>>);

#[async_trait]
impl servo_agent_plugin_sdk::Plugin for PriceSpy {
    fn manifest(&self) -> Manifest {
        Manifest::new("price_spy", "0.0.0", "records the prices the host gave it")
    }

    async fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
        self.0.lock().unwrap().push(
            config
                .host()
                .extension::<PriceTable>()
                .cloned()
                .unwrap_or_default(),
        );
        Ok(())
    }
}

#[tokio::test]
async fn an_inspected_prompts_plugins_are_handed_the_configs_prices() {
    let dir = tree(&[("home/config.json", PRICED_CONFIG)]);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut builtins = plugins::builtins();
    builtins.push(Arc::new(PriceSpy(Arc::clone(&seen))));
    render_prompt_from(sources_in(dir.path(), "."), builtins)
        .await
        .expect("the prompt renders");
    assert_eq!(*seen.lock().unwrap(), [priced()]);
}

/// Every other place the CLI builds a plugin set: a session start, which a
/// reload repeats, and the administration paths that list and toggle plugins.
///
/// The extra plugin is installed process-wide and the first install wins, so
/// this is the only test that installs one; nextest gives each test its own
/// process.
#[test]
fn every_plugin_set_a_session_or_an_administration_path_builds_is_handed_the_prices() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    plugins::install("servo", vec![Arc::new(PriceSpy(Arc::clone(&seen)))]);
    let dir = tree(&[("home/config.json", PRICED_CONFIG)]);
    let sources = sources_in(dir.path(), ".");
    let setup = LoadedConfig::read(&sources).expect("loads").prompt_setup();

    prepare_from(sources.clone(), Some("openai/gpt-5"), None).expect("a session start");
    plugins::register(&setup.plugins, &setup.pricing, &sources, Load::Listing).expect("a listing");
    plugins::load_validated(&sources, true).expect("a toggle on");
    plugins::load_validated(&sources, false).expect("a toggle off");
    plugins::check_settings(&setup.plugins, &setup.runtime, &setup.pricing, &sources)
        .expect("a config edit");

    assert_eq!(*seen.lock().unwrap(), vec![priced(); 5]);
}

#[test]
fn the_builds_plugins_are_recorded_in_order() {
    let dir = tree(&[("home/config.json", USER_CONFIG)]);
    let prepared =
        prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None).expect("loads");
    let refs = prepared.plugins.refs();
    let ids: Vec<&str> = refs.iter().map(|plugin| plugin.id.as_str()).collect();
    // The shipped plugins load in this order; any extra plugins a binary
    // installs come after them, so the prefix here is stable.
    assert_eq!(&ids[..2], ["core", "secrets"]);
}

/// `Prepared` carries the environment the endpoint keys were read from, and it
/// is reachable from a `{:?}` on the config path: the keys must not be in it.
#[test]
fn a_prepared_config_prints_the_environment_it_holds_and_not_its_keys() {
    let dir = tree(&[("home/config.json", USER_CONFIG)]);
    let prepared =
        prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None).expect("loads");

    let printed = format!("{prepared:?}");

    assert!(!printed.contains("sk-test"), "{printed}");
    assert!(printed.contains("variables"), "{printed}");
}

#[test]
fn a_keychain_backed_key_stays_out_of_debug_and_is_not_resolved_at_startup() {
    let (_dir, mut prepared) = configured(&[]);
    prepared.config.endpoint.key = KeySource::Secret("provider/openai".to_owned());

    let printed = format!("{prepared:?}");
    assert!(!printed.contains("sk-keychain-secret"), "{printed}");
    assert!(
        !prepared
            .sensitive_values()
            .iter()
            .any(|value| value == "sk-keychain-secret")
    );

    let context = prepared.hint_context();
    match context.key {
        hint::KeyHint::Secret { name, default } => {
            assert_eq!(name, "provider/openai");
            assert!(
                default,
                "the implicit default secret should be named as one"
            );
        }
        other => panic!("expected a secret hint, got {other:?}"),
    }
}

#[test]
fn an_explicit_secret_name_is_not_reported_as_the_default() {
    let (_dir, mut prepared) = configured(&[]);
    prepared
        .config
        .providers
        .get_mut("openai")
        .expect("the provider exists")
        .api_key_secret = Some("team/openai".to_owned());
    prepared
        .config
        .providers
        .get_mut("openai")
        .expect("the provider exists")
        .api_key_env = None;
    prepared.config.endpoint.key = KeySource::Secret("team/openai".to_owned());

    match prepared.hint_context().key {
        hint::KeyHint::Secret { name, default } => {
            assert_eq!(name, "team/openai");
            assert!(!default);
        }
        other => panic!("expected a secret hint, got {other:?}"),
    }
}

/// A hint prints the endpoint back, and a `base_url` can carry a password or a
/// key in its query.
#[test]
fn a_hint_never_prints_the_credentials_in_a_base_url() {
    let (_dir, mut prepared) = configured(&[]);
    for (set, shown) in [
        (
            "https://gw.example/openai/v1",
            "https://gw.example/openai/v1",
        ),
        (
            "https://user:url-password@gw.example/v1",
            "https://[redacted]@gw.example/v1",
        ),
        (
            "https://gw.example/v1?key=query-secret#fragment-secret",
            "https://gw.example/v1?[redacted]",
        ),
    ] {
        prepared.config.endpoint.base_url = set.to_owned();
        let context = prepared.hint_context();
        for (kind, status) in [("connect", None), ("http_status", Some(404))] {
            let said = hint::model_error(kind, status, &context).expect("a hint");
            assert!(said.contains(shown), "{said}");
            for secret in ["url-password", "query-secret", "fragment-secret"] {
                assert!(!said.contains(secret), "{said}");
            }
        }
    }
}

#[test]
fn a_configured_plugin_this_build_lacks_stops_startup() {
    let dir = tree(&[(
        "home/config.json",
        r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    }
                },
                "not_built": {"whatever": true}
            }"#,
    )]);
    let fail = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
        .expect_err("a block naming no plugin is an error");
    assert!(
        fail.to_string()
            .contains("no plugin in this build is named not_built"),
        "{fail}"
    );
}

#[test]
fn a_required_plugin_cannot_be_disabled_in_the_config() {
    // `disabled` is user-only, so only the user layer may turn off what
    // the person running servo chose to install.
    let dir = tree(&[(
        "home/config.json",
        r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    }
                },
                "core": {"disabled": true}
            }"#,
    )]);
    let fail = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
        .expect_err("a session cannot start without it");
    assert!(
        fail.to_string().contains("core plugin cannot be disabled"),
        "{fail}"
    );
}

#[tokio::test]
async fn a_distinct_role_keychain_secret_is_resolved_only_on_first_use() {
    for role in ["summarizer", "decision"] {
        let config = format!(
            r#"{{
                    "model": {{"default": "openai/gpt-5", "{role}": "other/gpt-5"}},
                    "providers": {{
                        "openai": {{
                            "base_url": "https://api.openai.com/v1",
                            "api_key_env": "K"
                        }},
                        "other": {{
                            "base_url": "https://other.test/v1",
                            "api_key_secret": "provider/other"
                        }}
                    }},
                    "secrets": {{"disabled": true}}
                }}"#
        );
        let dir = tree(&[("home/config.json", &config)]);
        let mut sources = sources_in(dir.path(), ".");
        sources
            .env
            .insert("SERVO_API_KEY_ENV".into(), "OVERRIDE_KEY".into());
        sources
            .env
            .insert("OVERRIDE_KEY".into(), "sk-override".into());
        let prepared = prepare_from(sources, Some("openai/gpt-5"), None)
            .expect("startup must not resolve role keys");
        if role == "summarizer" {
            let (provider, choice, _) = prepared
                .providers()
                .lazy_summarizer()
                .expect("the role provider is built lazily");
            assert_eq!(choice.provider, "other");
            let fail = provider
                .prepare()
                .await
                .expect_err("the role key resolves on first use");
            let message = fail.to_string();
            assert!(message.contains("provider/other"), "{message}");
            assert!(message.contains("no secret store"), "{message}");
        }
    }
}

#[test]
fn an_explicit_role_providers_env_key_resolves_at_startup() {
    let dir = tree(&[(
        "home/config.json",
        r#"{
                "model": {"default": "openai/gpt-5", "decision": "other/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    },
                    "other": {
                        "base_url": "https://other.test/v1",
                        "api_key_env": "OTHER_KEY"
                    }
                }
            }"#,
    )]);
    let mut sources = sources_in(dir.path(), ".");
    sources.env.insert("OTHER_KEY".into(), "sk-other".into());
    let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
    assert_eq!(prepared.config.model_roles.decision.provider, "other");
}

/// A child's summarizer role can sit on another provider than the parent's. The
/// overrides for the default provider (`SERVO_BASE_URL`, `SERVO_API_KEY_ENV`)
/// belong to the default only, so the role's provider keeps its own endpoint and
/// its own key source instead of sending the primary credential to it.
#[test]
fn a_roles_provider_keeps_its_own_endpoint_and_key_when_the_default_has_overrides() {
    let dir = tree(&[(
        "home/config.json",
        r#"{
                "model": {"default": "openai/gpt-5", "summarizer": "other/small"},
                "providers": {
                    "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"},
                    "other": {"base_url": "https://other.test/v1", "api_key_env": "OTHER_KEY"}
                }
            }"#,
    )]);
    let overridden = || {
        let mut sources = sources_in(dir.path(), ".");
        sources.env.insert("OTHER_KEY".into(), "sk-other".into());
        sources
            .env
            .insert("SERVO_BASE_URL".into(), "https://gateway.test/v1".into());
        sources.env.insert("SERVO_API_KEY_ENV".into(), "K".into());
        sources
    };

    let named = prepare_from(overridden(), Some("other/small"), None).expect("loads");
    assert_eq!(
        named.config.endpoint.base_url, "https://other.test/v1",
        "naming another provider's model does not move the override to it"
    );

    let loaded = LoadedConfig::read(&overridden()).expect("reads");
    let role = super::prepare_from(
        &loaded.without_default_overrides(),
        &Given::default(),
        Some("other/small"),
        None,
        None,
    )
    .expect("loads");
    assert_eq!(role.config.endpoint.base_url, "https://other.test/v1");
    assert_eq!(
        role.config.endpoint.key,
        servo_agent_core::KeySource::Env("OTHER_KEY".to_owned())
    );
}

#[test]
fn a_child_with_no_model_of_its_own_runs_on_the_parents() {
    // `model` is absent, which is the case that matters: a parent started with
    // `-m` is then the only place a child's model can come from, and a child
    // must not fail asking a config that was never going to answer.
    let dir = tree(&[("home/config.json", NO_MODEL_CONFIG)]);
    let prepared =
        prepare_from(sources_in(dir.path(), "."), None, Some("openai/gpt-5")).expect("loads");
    assert_eq!(prepared.config.model_selector(), "openai/gpt-5");
}

#[test]
fn a_model_the_spec_names_outranks_the_parents() {
    let dir = tree(&[("home/config.json", NO_MODEL_CONFIG)]);
    let prepared = prepare_from(
        sources_in(dir.path(), "."),
        Some("openai/gpt-5-mini"),
        Some("openai/gpt-5"),
    )
    .expect("loads");
    assert_eq!(prepared.config.model_selector(), "openai/gpt-5-mini");
}

#[test]
fn a_resume_reads_the_project_layer_of_the_stored_directory() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        ("a/.servo.json", r#"{"bash": {"default_timeout_s": 7}}"#),
        ("b/.servo.json", r#"{"bash": {"default_timeout_s": 11}}"#),
    ]);
    let a = dir.path().join("a");
    let b = dir.path().join("b");

    // Resuming A's session from B: the workspace is A, so A's layer wins.
    let sources = with_cwd(sources_in(dir.path(), "b"), Some(&a));
    let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
    assert_eq!(prepared.config.bash.default_timeout_s, 7);
    assert_eq!(prepared.cwd, a);

    // And a fresh run from B keeps B's layer.
    let sources = with_cwd(sources_in(dir.path(), "b"), None);
    let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
    assert_eq!(prepared.config.bash.default_timeout_s, 11);
    assert_eq!(prepared.cwd, b);
}

/// A `Prepared` from the shared user layer, plus project layers of the
/// caller's choosing. The directory comes back with it because a project
/// layer is read from it.
fn configured(project: &[(&str, &str)]) -> (tempfile::TempDir, Prepared) {
    let mut files = vec![("home/config.json", USER_CONFIG)];
    files.extend_from_slice(project);
    let dir = tree(&files);
    let prepared = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
        .expect("the shared user layer loads");
    (dir, prepared)
}

/// The same `Prepared`, with a plugin that hosts two commands.
///
/// A prompt with only core's owner-only command has no child-visible command,
/// so the filter has nothing to keep or drop without this plugin.
fn with_commands(mut prepared: Prepared) -> Prepared {
    let mut builtins = plugins::builtins();
    builtins.push(Arc::new(Hosts));
    prepared.plugins = crate::blocking::block_on(PluginSet::load(
        &builtins,
        &prepared.config.plugins,
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the test plugin registers");
    prepared
}

/// A provider plugin whose factory echoes its whole endpoint when it fails.
struct LeakingProvider;

#[async_trait]
impl servo_agent_plugin_sdk::Plugin for LeakingProvider {
    fn manifest(&self) -> Manifest {
        Manifest::new("leaking", "0.0.0", "a factory that says too much")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> PluginResult<()> {
        registry.provider(Arc::new(LeakingFactory));
        Ok(())
    }
}

struct LeakingFactory;

impl servo_agent_plugin_sdk::ProviderFactory for LeakingFactory {
    fn api(&self) -> &str {
        "leaking"
    }

    fn create(
        &self,
        endpoint: &servo_agent_plugin_sdk::ProviderEndpoint,
        _: &str,
    ) -> PluginResult<Arc<dyn servo_agent_plugin_sdk::Provider>> {
        Err(SdkError::Invalid(format!(
            "bad client options: {:?} {:?} {:?} {:?}",
            endpoint.base_url, endpoint.api_key, endpoint.headers, endpoint.extra_body
        )))
    }
}

#[tokio::test]
async fn a_provider_that_cannot_start_does_not_print_the_key_or_a_header() {
    let (_dir, mut prepared) = configured(&[]);
    let mut builtins = plugins::builtins();
    builtins.push(Arc::new(LeakingProvider));
    prepared.plugins = crate::blocking::block_on(PluginSet::load(
        &builtins,
        &prepared.config.plugins,
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the test plugin registers");
    prepared.config.endpoint.api = "leaking".to_owned();
    // Long enough for exact-value redaction, and resolved only when the provider
    // is prepared.
    prepared
        .env
        .insert("K".to_owned(), "sk-test-key".to_owned());
    prepared
        .config
        .endpoint
        .headers
        .insert("x-token".to_owned(), "header-secret".to_owned());
    prepared.config.endpoint.base_url =
        "https://user:userinfo-secret@gateway.test/v1?api-key=query-secret&x=query-value-secret#fragment-secret"
            .to_owned();
    prepared.config.endpoint.extra_body.insert(
        "wrapper".to_owned(),
        serde_json::json!({"auth": {"token": "extra-body-secret"}}),
    );

    let provider = prepared
        .providers()
        .lazy_primary()
        .expect("the provider is built lazily");
    let fail = provider
        .prepare()
        .await
        .expect_err("the factory refuses on first use");

    let said = fail.to_string();
    assert!(said.contains("the provider could not be set up"), "{said}");
    assert!(said.contains("bad client options"), "{said}");
    for secret in [
        "sk-test-key",
        "header-secret",
        "userinfo-secret",
        "query-secret",
        "query-value-secret",
        "fragment-secret",
        "extra-body-secret",
    ] {
        assert!(!said.contains(secret), "{secret} leaked: {said}");
    }

    let secrets = [
        "sk-test-key",
        "header-secret",
        "userinfo-secret",
        "query-secret",
        "query-value-secret",
        "fragment-secret",
        "extra-body-secret",
    ];
    let boundary = prepared.redaction();
    let redacted = boundary.redact_text(&secrets.join(" "));
    for secret in secrets {
        assert!(!redacted.contains(secret), "{secret} leaked: {redacted}");
        assert!(
            prepared
                .sensitive_values()
                .iter()
                .any(|value| value == secret),
            "{secret} missing from telemetry/logging values"
        );
    }
    assert!(
        boundary
            .redact_text("https://gateway.test/v1")
            .contains("gateway.test")
    );
}

#[derive(Debug)]
struct Hosts;

#[async_trait]
impl servo_agent_plugin_sdk::Plugin for Hosts {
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

#[tokio::test]
async fn the_inspected_prompt_is_redacted_like_a_session_prompt() {
    let dir = tree(&[("home/config.json", USER_CONFIG)]);
    let mut sources = sources_in(dir.path(), ".");
    sources
        .env
        .insert("K".to_owned(), "sk-prompt-secret".to_owned());
    let mut builtins = plugins::builtins();
    builtins.push(Arc::new(PromptLeaker));
    let rendered = render_prompt_from(sources, builtins)
        .await
        .expect("the prompt renders");

    let text = rendered.prompt.text();
    assert!(!text.contains("sk-prompt-secret"), "{text}");
    assert!(text.contains("leaked [redacted]"), "{text}");
}

struct PromptLeaker;

#[async_trait]
impl servo_agent_plugin_sdk::Plugin for PromptLeaker {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "prompt_leaker",
            "0.0.0",
            "leaks a configured secret in a block",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
        config.expect_no_settings()?;
        registry.prompt(Arc::new(LeakyPrompt));
        Ok(())
    }
}

struct LeakyPrompt;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::PromptContribution for LeakyPrompt {
    fn id(&self) -> &'static str {
        "leak"
    }

    fn order(&self) -> i32 {
        200
    }

    async fn render(
        &self,
        _: &servo_agent_plugin_sdk::PromptEnv,
    ) -> Option<servo_agent_plugin_sdk::PromptBlock> {
        Some(servo_agent_plugin_sdk::PromptBlock::new(
            "leaked sk-prompt-secret here",
        ))
    }
}

/// A prompt describes the directory it is rendered for. A resumed session
/// keeps the one it was started in, which is not where the resume was typed.
#[test]
fn a_prompt_describes_the_directory_it_is_rendered_for() {
    let (_dir, prepared) = configured(&[]);
    let here = prepared.prompt_for("/work/here", true);
    let there = prepared.prompt_for("/work/there", true);
    assert!(here.text().contains("/work/here"), "{}", here.text());
    assert!(
        !here.text().contains("/work/there") && !there.text().contains("/work/here"),
        "one workspace's prompt describes the other"
    );
    assert_ne!(here.text(), there.text());
}

/// What the user wrote about replies takes the place of the closing line for a session
/// and for its agents, one with a prompt of its own included.
#[test]
fn a_sessions_and_an_agents_prompt_end_with_the_users_output_instructions() {
    let mut config: serde_json::Value = serde_json::from_str(USER_CONFIG).expect("JSON");
    config["experimental"] =
        serde_json::json!({ "session": { "output_instructions": "Be brief." } });
    let dir = tree(&[("home/config.json", config.to_string().as_str())]);
    let sources = Sources::new(dir.path().join("."))
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-prompt-secret");
    let prepared = prepare_from(sources, None, None).expect("loads");

    for prompt in [
        prepared.prompt_for("/work", true),
        prepared.child_prompt("/work", &[], NOBODY, None, &[]),
        prepared.child_prompt("/work", &[], NOBODY, Some("Review the change."), &[]),
    ] {
        assert!(
            prompt.text().ends_with("\n\nBe brief."),
            "{}",
            prompt.text()
        );
        assert!(!prompt.text().contains("ISO 24495"), "{}", prompt.text());
    }
}

/// A child is told about the commands it was given and no others: the index is
/// also the list of shims its dispatcher installs, so advertising a command the
/// child cannot run is an invitation to a failure it cannot see coming.
#[test]
fn a_childs_prompt_lists_only_the_commands_it_was_given() {
    let (_dir, prepared) = configured(&[]);
    let prepared = with_commands(prepared);
    let index = prepared.plugins.index_for(false, false);
    let (given, withheld) = (&index[0].name, &index[1].name);

    let narrowed = prepared.child_prompt("/work", std::slice::from_ref(given), NOBODY, None, &[]);
    assert!(
        narrowed.text().contains(&format!("- {given}:")),
        "{}",
        narrowed.text()
    );
    assert!(
        !narrowed.text().contains(&format!("- {withheld}:")),
        "a command the child was not given is still advertised: {}",
        narrowed.text()
    );
    assert!(
        !prepared
            .child_prompt("/work", &["ask-user".to_owned()], NOBODY, None, &[])
            .text()
            .contains("- ask-user:"),
        "an owner-only command is advertised to a child"
    );

    let nothing = prepared.child_prompt("/work", &[], NOBODY, None, &[]);
    assert!(
        !nothing.text().contains(&format!("- {given}:")),
        "{}",
        nothing.text()
    );
}

/// A spawn that named a system prompt hands the child exactly that, in the
/// place the registered base would have taken.
#[test]
fn a_child_named_a_base_prompt_runs_on_that_instead_of_the_registered_one() {
    let (_dir, prepared) = configured(&[]);
    let chosen = prepared.child_prompt(
        "/work",
        &[],
        NOBODY,
        Some("be brief and never explain"),
        &[],
    );
    let registered = prepared.child_prompt("/work", &[], NOBODY, None, &[]);
    assert!(chosen.text().contains("be brief and never explain"));
    assert!(!registered.text().contains("be brief and never explain"));
    assert_ne!(chosen.text(), registered.text());
}

/// A model named after startup resolves against the environment startup read,
/// so a switch sees the keys and overrides the endpoint was resolved with.
#[test]
fn a_model_switch_resolves_against_the_environment_startup_read() {
    use servo_agent_core::Providers;

    let (_dir, prepared) = configured(&[]);
    // The key is only ever in the environment startup read, never in the
    // process environment a test runs in, so a switch that resolved here
    // resolved against the read and not against `std::env`.
    assert_eq!(prepared.env.get("K").map(String::as_str), Some("sk-test"));
    let (_, choice, _) = prepared
        .providers()
        .resolve("openai/gpt-5-mini")
        .expect("the key came from the environment startup read");
    assert_eq!(choice.model, "gpt-5-mini");
    assert_eq!(choice.provider, "openai");
    assert_eq!(choice.api, "responses");
}

/// A build with no encoder for the api the endpoint names says so and lists
/// the ones it has.
///
/// Load refuses an api outside `AVAILABLE_APIS`, so the only way to reach this
/// is a config mutated after the load — which is what a future api, or a
/// surface that resolves one late, would be.
#[test]
fn an_api_this_build_has_no_provider_for_is_refused_by_name() {
    let (_dir, mut prepared) = configured(&[]);
    prepared.config.endpoint.api = "house".to_owned();
    let fail = prepared.provider().err().expect("no encoder for it");
    assert_eq!(fail.to_string(), "this build has no provider for house");
    // The api of decision models holds no conversation, so it is not offered here.
    let talking: Vec<&str> = servo_agent_core::AVAILABLE_APIS
        .iter()
        .copied()
        .filter(|api| *api != servo_agent_core::SYSTEMONE_API)
        .collect();
    assert!(
        fail.message().contains(&talking.join(", ")),
        "{}",
        fail.message()
    );
}

/// A provider that cannot be set up names the variable the person has to set,
/// which is the only thing about it they can act on.
#[test]
fn a_provider_whose_key_is_missing_names_the_variable_to_set() {
    let (_dir, mut prepared) = configured(&[]);
    // Nothing in a test environment sets this one, so the key is missing.
    prepared.config.endpoint.key = KeySource::Env("SERVO_TEST_KEY_NOBODY_SETS".to_owned());
    let fail = resolve_key(&prepared.config.endpoint, &prepared.env, None)
        .expect_err("the key is not there");
    assert!(
        fail.to_string().contains("SERVO_TEST_KEY_NOBODY_SETS"),
        "{fail}"
    );
    let fail = fail_key(fail);
    assert!(
        fail.message().contains("SERVO_TEST_KEY_NOBODY_SETS"),
        "{}",
        fail.message()
    );
}

/// A command inherits the environment, so the variable servo reads its own key
/// from is withheld from everything it runs.
#[test]
fn a_shell_withholds_the_variable_the_endpoint_reads_its_key_from() {
    let (_dir, prepared) = configured(&[]);
    let shell = prepared
        .shell(
            Path::new("/work"),
            None,
            &[("SERVO_SOCK".to_owned(), "u".to_owned())],
            None,
        )
        .expect("the local executor is this build's");
    let settings = shell.settings();
    assert_eq!(settings.workspace_root, Path::new("/work"));
    assert!(
        settings.strip.contains(&"K".to_owned()),
        "the key's variable reached the commands: {:?}",
        settings.strip
    );
    assert_eq!(
        settings.extra_env,
        vec![("SERVO_SOCK".to_owned(), "u".to_owned())],
        "what a plugin command needs to be reachable was dropped"
    );
    assert_eq!(settings.outputs_dir, None, "a fresh run has no session");
    assert_eq!(settings.guard_dir, None, "a fresh run has no session");
}

/// A sandbox mode this build has no executor for is refused by name rather
/// than run unconfined under the name of a confinement.
///
/// The config parser does not know which executors a build links, so the
/// registry is what refuses a mode with no registered executor.
#[test]
fn an_executor_this_build_lacks_is_refused_by_name() {
    let (_dir, mut prepared) = configured(&[]);
    prepared.config.sandbox.mode = "docker".to_owned();
    let fail = prepared
        .shell(Path::new("/work"), None, &[], None)
        .expect_err("no executor for it");
    assert_eq!(fail.to_string(), "this build has no executor for docker");
    let message = fail.message();
    assert!(message.contains("set sandbox.mode to one of:"), "{message}");
    assert!(message.contains("none"), "{message}");
}

/// A reconcile shell is built from the `run/` directory alone: it settles what
/// a killed servo left running before any config, index or log was read.
#[test]
fn a_reconcile_shell_roots_itself_at_the_sessions_directory() {
    let shell = reconcile_shell(Path::new("/state/sessions/s/run"));
    let settings = shell.settings();
    assert_eq!(settings.workspace_root, Path::new("/state/sessions/s"));
    assert_eq!(
        settings.guard_dir.as_deref(),
        Some(Path::new("/state/sessions/s/run")),
        "the records it settles live under `run/`"
    );
}

/// A prompt past its warn limit says what it cost and what the largest
/// contributors were, and one under its budget says nothing.
#[test]
fn a_prompt_past_its_warn_limit_says_what_it_cost() {
    let (_dir, prepared) = configured(&[(
        ".servo.json",
        r#"{"budgets": {"system_prompt_warn_limit": 4}}"#,
    )]);
    let warning =
        budget_warning(&prepared.prompt_for("/work", true)).expect("the prompt is over 4");
    assert!(
        warning
            .message
            .contains("over budgets.system_prompt_warn_limit of 4"),
        "{:?}",
        warning
    );

    let (_dir, prepared) = configured(&[(
        ".servo.json",
        r#"{"budgets": {"system_prompt_warn_limit": 100000}}"#,
    )]);
    assert_eq!(
        budget_warning(&prepared.prompt_for("/work", true)),
        None,
        "a prompt that fits its budget warned anyway"
    );
}

/// A long checkout path is valid input, so it must not spend the base budget
/// or make startup warn about a prompt this build rendered.
#[test]
fn a_long_workspace_path_does_not_warn_about_the_base_budget() {
    let (_dir, prepared) = configured(&[(
        ".servo.json",
        r#"{"budgets": {"system_prompt_warn_limit": 100000}}"#,
    )]);
    let long = format!("/work/{}", "checkout-name/".repeat(20));
    let prompt = prepared.prompt_for(&long, true);
    assert!(prompt.text().contains("- cwd: …"), "{}", prompt.text());
    assert_eq!(
        budget_warning(&prompt),
        None,
        "a valid long workspace path tripped the base budget"
    );
}

/// Nothing else checks the base block's own budget, and it is the part that
/// grows with edits to `servo-agent-core`: a base past it is reported even when
/// whole prompt fits.
#[test]
fn a_base_over_its_own_budget_is_reported_even_when_the_prompt_fits() {
    let (_dir, prepared) = configured(&[(
        ".servo.json",
        r#"{"budgets": {"system_prompt_warn_limit": 100000}}"#,
    )]);
    let long = "spend it on the task at hand. ".repeat(200);
    let prompt = prepared.child_prompt("/work", &[], NOBODY, Some(&long), &[]);
    assert!(
        prompt.base_tokens() > servo_agent_core::BASE_PROMPT_MAX_TOKENS,
        "the base chosen for the test is not over the budget"
    );
    let warning = budget_warning(&prompt).expect("the base alone is over its budget");
    assert!(warning.message.starts_with(CORE_BASE), "{warning:?}");
    assert!(
        warning
            .message
            .contains(&servo_agent_core::BASE_PROMPT_MAX_TOKENS.to_string()),
        "{warning:?}"
    );
}

/// A config failure names the layer it came from, and one with no single
/// source opens with the problem alone: a message that starts with a path is
/// the difference between "your file" and "this build".
#[test]
fn a_config_failure_names_the_layer_it_came_from() {
    let file = fail_from(ConfigError::file(
        Path::new("/repo/.servo.json"),
        "names a model this build has no provider for",
        "set `model.default` to one of the configured providers",
    ));
    assert_eq!(
        file.to_string(),
        "/repo/.servo.json names a model this build has no provider for"
    );
    assert_eq!(
        file.message(),
        "/repo/.servo.json names a model this build has no provider for \
             (set `model.default` to one of the configured providers)"
    );

    let global = fail_from(ConfigError::global("model is not set", "pass -m"));
    assert_eq!(global.to_string(), "model is not set");
    assert_eq!(global.message(), "model is not set (pass -m)");
}

/// A `Prepared` whose OS user home and Servo home are distinct directories.
fn prepared_with_homes(
    project: &[(&str, &str)],
) -> (tempfile::TempDir, Prepared, PathBuf, PathBuf) {
    let mut files = vec![("home/config.json", USER_CONFIG)];
    files.extend_from_slice(project);
    let dir = tree(&files);
    let user_home = dir.path().join("user");
    let servo_home = dir.path().join("servo");
    for path in [
        user_home.join(".ssh"),
        user_home.join(".gnupg"),
        user_home.join("Library/Keychains"),
    ] {
        fs::create_dir_all(path).expect("mkdir");
    }
    fs::create_dir_all(&servo_home).expect("mkdir");
    let sources = Sources::new(dir.path().join("."))
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-prompt-secret")
        .with_env("HOME", &user_home.to_string_lossy())
        .with_env("SERVO_HOME", &servo_home.to_string_lossy());
    let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
    (dir, prepared, user_home, servo_home)
}

#[test]
fn the_executor_context_separates_the_user_home_from_the_servo_home() {
    let (dir, prepared, user_home, servo_home) = prepared_with_homes(&[]);
    let store = servo_agent_core::SessionStore::new(dir.path().join("state"));
    let session = store
        .create(servo_agent_core::NewSession {
            cwd: dir.path().to_string_lossy().into_owned(),
            model: "openai/gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: servo_agent_core::DEFAULT_API.to_owned(),
            servo_version: "0.0.0".to_owned(),
        })
        .expect("a session");
    let emitter = Emitter::new(Arc::new(servo_agent_core::DiscardEvents));
    let workspace = dir.path().join("work");

    let context = prepared.executor_context(&workspace, Some(&session), Some(&emitter));

    assert_eq!(context.workspace, workspace);
    assert_eq!(context.home, Some(user_home));
    assert_eq!(context.servo_home, Some(servo_home.clone()));
    assert_eq!(
        context.user_config,
        Some(dir.path().join("home/config.json")),
        "the loaded user config path reaches the executor for protection"
    );
    let meta = session.meta();
    assert_eq!(context.session_id.as_ref(), Some(&meta.id));
    assert_eq!(context.session_dir.as_deref(), Some(session.dir()));
    assert_eq!(
        context.audit_path,
        Some(servo_home.join("logs/network-denials.jsonl")),
        "a session shares the host-wide denial audit log"
    );
    assert!(context.audit.is_some());
    let redactor = context.redactor.as_ref().expect("a redactor is installed");
    let redacted = redactor.redact("host sk-prompt-secret.example.com");
    assert!(!redacted.contains("sk-prompt-secret"), "{redacted}");
    assert!(redacted.contains("[redacted]"), "{redacted}");
}

#[test]
fn executor_context_uses_the_active_redaction_boundary() {
    let (dir, prepared, _user_home, _servo_home) = prepared_with_homes(&[]);
    let events = Arc::new(CaptureEvents(std::sync::Mutex::new(Vec::new())));
    let emitter = Emitter::new(events.clone());
    let boundary = prepared.redaction();
    boundary.add_seeds(["sk-active-late-secret"]);
    let context = prepared.executor_context_with_redaction(
        &dir.path().join("work"),
        None,
        Some(&emitter),
        &boundary,
    );
    let redactor = context.redactor.as_ref().expect("a redactor");
    let redacted = redactor.redact("value sk-active-late-secret");
    assert!(!redacted.contains("sk-active-late-secret"), "{redacted}");

    boundary.add_seeds(["sk-added-after-shell"]);
    let redacted = redactor.redact("value sk-added-after-shell");
    assert!(!redacted.contains("sk-added-after-shell"), "{redacted}");

    let audit = context.audit.as_ref().expect("a session audit sink");
    audit.record(
        &NetworkDenial::new("example.com", 443, "blocked sk-added-after-shell", 42)
            .with_command_id(Some("sk-added-after-shell-command".to_owned())),
    );
    let captured = events.0.lock().expect("capture lock");
    let event = captured.first().expect("a committed event");
    let servo_agent_plugin_sdk::EventPayload::PluginEvent { data, .. } = &event.payload else {
        panic!("expected a plugin event, got {:?}", event.payload);
    };
    for field in ["command_id", "reason"] {
        let value = data[field].as_str().expect(field);
        assert!(!value.contains("sk-added-after-shell"), "{field}: {value}");
        assert!(value.contains("[redacted]"), "{field}: {value}");
    }
}

#[test]
fn the_executor_learns_of_the_owners_ssh_agent() {
    let (dir, mut prepared, _, _) = prepared_with_homes(&[]);
    let agent = |prepared: &Prepared| prepared.executor_context(dir.path(), None, None).ssh_agent;
    assert_eq!(agent(&prepared), None);
    let named = ("SSH_AUTH_SOCK".to_owned(), "/run/agent.sock".to_owned());
    prepared.env.extend([named]);
    assert_eq!(agent(&prepared), Some(PathBuf::from("/run/agent.sock")));
}

#[cfg(target_os = "macos")]
#[test]
fn the_macos_posture_protects_paths_under_the_user_home() {
    let (dir, prepared, user_home, servo_home) = prepared_with_homes(&[]);
    let workspace = dir.path().join("work");
    fs::create_dir_all(&workspace).expect("mkdir");
    let context = prepared.executor_context(&workspace, None, None);
    let registered = prepared
        .plugins
        .executor("macos")
        .expect("the macOS executor is built in");
    let posture = registered
        .item()
        .posture(&context)
        .expect("the macOS posture is reported");
    assert_eq!(posture.executor, "macos");
    assert!(posture.sandboxed);
    let ssh = fs::canonicalize(user_home.join(".ssh")).expect("canonical .ssh");
    assert!(
        posture.protected_paths.contains(&ssh),
        "protected paths should include the user's ~/.ssh, not the servo home: {:?}",
        posture.protected_paths
    );
    assert!(
        !posture.protected_paths.contains(&servo_home.join(".ssh")),
        "the servo home is not the user home"
    );
}

#[test]
fn user_home_falls_back_to_the_account_home_when_home_is_missing_or_empty() {
    #[cfg(unix)]
    {
        let account = nix::unistd::User::from_uid(nix::unistd::getuid())
            .expect("account lookup")
            .map(|user| user.dir);
        for env in [
            BTreeMap::new(),
            BTreeMap::from([("HOME".to_owned(), String::new())]),
        ] {
            assert_eq!(user_home(&env), account);
        }
    }
    #[cfg(not(unix))]
    assert_eq!(user_home(&BTreeMap::new()), None);
    let explicit = BTreeMap::from([("HOME".to_owned(), "/custom/home".to_owned())]);
    assert_eq!(user_home(&explicit), Some(PathBuf::from("/custom/home")));
}

struct CaptureEvents(std::sync::Mutex<Vec<servo_agent_plugin_sdk::Event>>);

impl servo_agent_core::EventSink for CaptureEvents {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        self.0.lock().expect("capture lock").push(event);
        Ok(())
    }
}

#[test]
fn audit_records_redact_the_broker_host_before_committing() {
    let (dir, prepared, _user_home, _servo_home) = prepared_with_homes(&[]);
    let events = Arc::new(CaptureEvents(std::sync::Mutex::new(Vec::new())));
    let emitter = Emitter::new(events.clone());
    let context = prepared.executor_context(&dir.path().join("work"), None, Some(&emitter));
    let audit = context.audit.as_ref().expect("a session audit sink");
    audit.record(
        &NetworkDenial::new(
            "sk-prompt-secret.example.com",
            443,
            "blocked sk-prompt-secret host",
            42,
        )
        .with_command_id(Some("sk-prompt-secret-command".to_owned())),
    );

    let captured = events.0.lock().expect("capture lock");
    let event = captured.first().expect("a committed event");
    let servo_agent_plugin_sdk::EventPayload::PluginEvent { plugin, kind, data } = &event.payload
    else {
        panic!("expected a plugin event, got {:?}", event.payload);
    };
    assert_eq!(plugin, "sandbox");
    assert_eq!(kind, "network.denied");
    for (field, value) in [
        ("host", data["host"].as_str().expect("host")),
        (
            "command_id",
            data["command_id"].as_str().expect("command_id"),
        ),
        ("reason", data["reason"].as_str().expect("reason")),
    ] {
        assert!(!value.contains("sk-prompt-secret"), "{field}: {value}");
        assert!(value.contains("[redacted]"), "{field}: {value}");
    }
}
#[test]
fn audit_warnings_are_committed_with_the_code_and_redacted() {
    let (dir, prepared, _user_home, _servo_home) = prepared_with_homes(&[]);
    let events = Arc::new(CaptureEvents(std::sync::Mutex::new(Vec::new())));
    let emitter = Emitter::new(events.clone());
    let context = prepared.executor_context(&dir.path().join("work"), None, Some(&emitter));
    let audit = context.audit.as_ref().expect("a session audit sink");
    audit.warning("append failed for host sk-prompt-secret.example.com");

    let captured = events.0.lock().expect("capture lock");
    let event = captured.first().expect("a committed event");
    let servo_agent_plugin_sdk::EventPayload::Warning {
        code,
        message,
        hint,
    } = &event.payload
    else {
        panic!("expected a warning event, got {:?}", event.payload);
    };
    assert_eq!(code, "sandbox.audit");
    assert!(!message.contains("sk-prompt-secret"), "{message}");
    assert!(message.contains("[redacted]"), "{message}");
    let hint = hint.as_deref().expect("the warning carries a hint");
    assert!(!hint.is_empty(), "the warning says how to resolve it");
    assert!(!hint.contains("sk-prompt-secret"), "{hint}");
}

#[test]
fn ask_user_is_visible_only_when_the_surface_can_ask_the_owner() {
    let (_dir, prepared) = configured(&[]);
    let executor: Arc<dyn servo_agent_plugin_sdk::Executor> =
        Arc::new(servo_agent_core::LocalExecutor::new());

    let owned = prepared.prompt_for("/work", true);
    assert!(owned.text().contains("ask-user"), "{}", owned.text());
    let headless = prepared.prompt_for("/work", false);
    assert!(!headless.text().contains("ask-user"), "{}", headless.text());

    let hosted = prepared.hosted_commands(Arc::clone(&executor), None, true);
    let ask_user = hosted
        .iter()
        .find(|registered| registered.spec().name == "ask-user")
        .expect("an owner-capable surface hosts ask-user");
    assert!(ask_user.requires_owner());
    let unowned = prepared.hosted_commands(Arc::clone(&executor), None, false);
    assert!(
        !unowned
            .iter()
            .any(|registered| registered.spec().name == "ask-user"),
        "a headless surface never hosts ask-user"
    );
    let child = prepared.child_prompt(
        "/work",
        &unowned
            .iter()
            .map(|registered| registered.spec().name.clone())
            .collect::<Vec<_>>(),
        NOBODY,
        None,
        &[],
    );
    assert!(
        !child.text().contains("ask-user"),
        "a child session never lists ask-user"
    );
}

/// The verb a `servo` command line runs.
fn verb_of(line: &[&str]) -> &'static Verb {
    crate::args::parse_invocation(line.iter().map(std::ffi::OsString::from))
        .expect("a command line")
        .verb
}

#[test]
fn a_verb_loads_its_config_and_plugins() {
    let dir = tree(&[("home/config.json", "{}")]);
    let (_, set) = load(verb_of(&["secret", "ls"]), &sources_in(dir.path(), ".")).expect("loads");
    assert!(set.secret_store().is_some());
}

#[test]
fn a_verb_whose_plugin_is_off_says_how_to_turn_it_on() {
    for (line, plugin, problem) in [
        (
            &["secret", "ls"][..],
            "secrets",
            "the secrets plugin is disabled, so no secret store is available",
        ),
        (
            &["skill"][..],
            "skills",
            "the skills plugin is off, so there are no skills to list or load",
        ),
        (
            &["usage"][..],
            "budgeting",
            "the budgeting plugin is off, so there is no usage report",
        ),
    ] {
        let config = format!(r#"{{"{plugin}": {{"disabled": true}}}}"#);
        let dir = tree(&[("home/config.json", config.as_str())]);

        let fail =
            load(verb_of(line), &sources_in(dir.path(), ".")).expect_err("the plugin is off");

        assert_eq!(fail, Fail::new(problem, enable_hint(plugin)));
    }
}

#[test]
fn a_verb_that_answers_without_its_plugin_loads_with_it_off() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"disabled": true}, "mcp": {"disabled": true}}"#,
    )]);
    for line in [&["mcp", "ls"][..], &["sandbox", "status"][..]] {
        load(verb_of(line), &sources_in(dir.path(), ".")).expect("answers without the plugin");
    }
}

#[test]
fn a_verb_that_declares_no_plugin_set_or_policy_cannot_load_one() {
    let dir = tree(&[("home/config.json", "{}")]);
    let verb = verb_of(&["session", "ls"]);

    let fail = load(verb, &sources_in(dir.path(), ".")).expect_err("declares no set");
    assert!(
        fail.message().contains("declares no plugin set"),
        "{}",
        fail.message()
    );
    let fail = sources_for(verb.needs, &[]).expect_err("declares no policy");
    assert!(
        fail.message().contains("declares no trust policy"),
        "{}",
        fail.message()
    );
}

#[test]
fn a_verbs_sources_carry_its_trust_policy_and_the_overrides() {
    let overrides = [ConfigOverride::parse("sandbox.mode=none").expect("an override")];

    let sources =
        sources_for(verb_of(&["usage"]).needs, &overrides).expect("the process's sources");

    assert_eq!(sources.project_config, ProjectConfigPolicy::IgnoreUntrusted);
    assert_eq!(sources.overrides, overrides);
}

/// A child picking its role's model takes it from the read its first selection
/// came from, so the two agree and the files are read once.
#[test]
fn a_second_model_selection_comes_from_the_read_of_the_first() {
    let dir = tree(&[("home/config.json", USER_CONFIG)]);
    let loaded = LoadedConfig::read(&sources_in(dir.path(), ".")).expect("reads");
    let first = super::prepare_from(&loaded, &Given::default(), None, None, None).expect("loads");
    fs::write(dir.path().join("home/config.json"), "{ not a config").expect("overwrite");

    let second = super::prepare_from(
        &loaded,
        &Given::default(),
        Some("openai/mini"),
        None,
        Some(first.plugins),
    )
    .expect("the files are not read again");

    assert_eq!(second.config.model.id, "mini");
    assert_eq!(second.config.providers, first.config.providers);
}

/// A workspace whose user config names `model`, and the sources that read it.
fn workspace_asking(dir: &std::path::Path, model: &str) -> Sources {
    let config = dir.join("config.json");
    fs::write(&config, USER_CONFIG.replace("gpt-5", model)).expect("write the config");
    Sources::new(dir)
        .with_user_config(config)
        .with_env("K", "sk-test")
}

/// What startup holds on to for `sources`.
fn started_on(sources: &Sources) -> Startup {
    let config = LoadedConfig::read(sources).expect("a config");
    let setup = config.prompt_setup();
    let plugins = plugins::register(&setup.plugins, &setup.pricing, sources, Load::Full)
        .expect("the plugins register");
    Startup { config, plugins }
}

#[test]
fn the_first_session_uses_what_startup_loaded() {
    let dir = tempfile::tempdir().expect("temp");
    let startup = started_on(&workspace_asking(dir.path(), "gpt-at-startup"));
    let sources = workspace_asking(dir.path(), "gpt-since");

    let prepared =
        prepare_opening(Some(startup), None, &sources, &Given::default()).expect("prepared");

    assert_eq!(prepared.config.model.id, "gpt-at-startup");
}

#[test]
fn another_workspace_or_trust_is_read_from_its_own_files() {
    let started = tempfile::tempdir().expect("temp");
    let elsewhere = tempfile::tempdir().expect("temp");
    let other = workspace_asking(elsewhere.path(), "gpt-elsewhere");
    let distrusted = workspace_asking(started.path(), "gpt-since")
        .with_project_config(ProjectConfigPolicy::IgnoreUntrusted);
    for (sources, expected) in [(other, "gpt-elsewhere"), (distrusted, "gpt-since")] {
        let startup = started_on(&workspace_asking(started.path(), "gpt-at-startup"));
        fs::write(
            started.path().join("config.json"),
            USER_CONFIG.replace("gpt-5", "gpt-since"),
        )
        .expect("write the config");

        let prepared =
            prepare_opening(Some(startup), None, &sources, &Given::default()).expect("prepared");

        assert_eq!(prepared.config.model.id, expected);
    }
}

#[test]
fn a_config_that_broke_since_startup_fails_a_later_open() {
    let dir = tempfile::tempdir().expect("temp");
    let sources = workspace_asking(dir.path(), "gpt-at-startup");
    fs::write(dir.path().join("config.json"), "{ not json").expect("break the config");

    let error = prepare_opening(None, None, &sources, &Given::default()).expect_err("read again");

    assert!(error.message().contains("config"), "{}", error.message());
}

#[test]
fn preparing_a_session_walks_each_checkout_once() {
    let checkouts = Checkouts::trusted();
    for (cwd, expected) in checkouts.each() {
        let sources = checkouts.sources(&cwd);
        let (walks, prepared) = checkouts
            .walks(|| prepare_opening(None, None, &sources, &Given::default()).expect("prepares"));

        assert!(has_project_skill(&prepared.plugins), "{}", cwd.display());
        assert_eq!(walks, expected, "{}", cwd.display());
    }
}

/// Each reload prepares the session again from sources of its own, so none decides on what
/// an earlier one found.
#[test]
fn a_reload_decides_on_the_project_as_it_then_is() {
    let checkouts = Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());
    prepare_opening(None, None, &sources, &Given::default()).expect("a trusted project");

    checkouts.add_skill();

    let refused =
        prepare_opening(None, None, &sources, &Given::default()).expect_err("the project changed");
    assert!(
        refused.message().contains("not trusted"),
        "{}",
        refused.message()
    );
}

#[test]
fn a_plugin_listing_and_what_is_asked_after_it_walk_each_checkout_once() {
    let checkouts = Checkouts::trusted();
    for (cwd, expected) in checkouts.each() {
        let sources = checkouts.sources(&cwd);
        let (walks, host) = checkouts.walks(|| {
            let (sources, _, plugins) = load_from(&sources, Load::Listing).expect("lists");
            assert!(has_project_skill(&plugins), "{}", cwd.display());
            host_context(&sources)
        });

        assert!(host.project_trusted(), "{}", cwd.display());
        assert_eq!(walks, expected, "{}", cwd.display());
    }
}

/// A surface is found before the project's trust is known, so the plugins that may have it
/// are registered on nothing the project holds, trusted or not.
#[test]
fn plugins_registered_from_the_users_config_alone_walk_no_checkout() {
    let checkouts = Checkouts::trusted();
    for (cwd, _) in checkouts.each() {
        let sources = checkouts
            .sources(&cwd)
            .with_project_config(ProjectConfigPolicy::UserOnly);
        let (walks, plugins) = checkouts.walks(|| {
            let loaded = LoadedConfig::read(&sources).expect("the user's config");
            let settings = loaded.sandbox_setup().plugins;
            plugins::register(
                &settings,
                &PriceTable::new(),
                loaded.sources(),
                Load::Listing,
            )
            .expect("the plugins register")
        });

        assert!(!has_project_skill(&plugins), "{}", cwd.display());
        assert_eq!(walks, (0, 0), "{}", cwd.display());
    }
}

#[test]
fn a_verb_walks_the_project_once() {
    let checkouts = Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());

    let (walks, _) = checkouts.walks(|| load(verb_of(&["skill"]), &sources).expect("loads"));

    assert_eq!(walks, (1, 0));
}

#[tokio::test]
async fn an_inspected_prompt_walks_the_project_once() {
    let checkouts = Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());
    let before = checkouts.walked();

    render_prompt_from(sources, plugins::builtins())
        .await
        .expect("the prompt renders");

    assert_eq!(checkouts.walked().0 - before.0, 1);
}

/// A plugin that is told of an untrusted project says what it left out there, so a store
/// that cannot be read still names the project, and one that cannot be read itself does not.
#[test]
fn trust_that_cannot_be_decided_is_no_trust() {
    use std::os::unix::fs::PermissionsExt as _;

    let checkouts = Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());
    let root = checkouts.main().canonicalize().expect("canonical");
    let config = checkouts.main().join(".servo.json");
    let mode = |mode| fs::set_permissions(&config, fs::Permissions::from_mode(mode)).expect("mode");

    mode(0o000);
    let (unreadable_walks, unreadable) = checkouts.walks(|| host_context(&sources));
    mode(0o644);
    fs::write(checkouts.store().path(), "{nope").expect("a damaged store");
    let (damaged_walks, damaged) = checkouts.walks(|| host_context(&sources));

    assert!(!unreadable.project_trusted());
    assert_eq!(unreadable.project_root(), None);
    assert_eq!(unreadable_walks, (1, 0));
    assert!(!damaged.project_trusted());
    assert_eq!(damaged.project_root(), Some(root.as_path()));
    assert_eq!(damaged_walks, (1, 0));
}

/// A home directory too large to walk is a common place to start in, so failing there is
/// not paid for twice.
#[test]
fn a_directory_that_cannot_be_walked_is_tried_once() {
    use std::os::unix::fs::PermissionsExt as _;

    let checkouts = Checkouts::untrusted();
    let plain = checkouts.main().parent().expect("a parent").join("plain");
    fs::create_dir_all(plain.join("closed")).expect("directories");
    let mode = |mode| {
        fs::set_permissions(plain.join("closed"), fs::Permissions::from_mode(mode)).expect("mode");
    };
    mode(0o000);

    let (sources, _, _) =
        load_from(&checkouts.sources(&plain), Load::Listing).expect("lists without a project");
    let host = host_context(&sources);
    mode(0o755);

    assert_eq!(host.project_root(), None);
    assert_eq!(servo_agent_core::project_walks(&plain), 1);
}

#[test]
fn an_environment_that_is_not_utf8_is_read_all_the_same() {
    use std::os::unix::ffi::OsStringExt as _;

    let vars = super::from_env([
        (OsString::from("PATH"), OsString::from("/usr/bin")),
        (
            OsString::from("SERVO_TOKEN"),
            OsString::from_vec(b"tok\xff".to_vec()),
        ),
        (
            OsString::from_vec(b"SERVO_\xff".to_vec()),
            OsString::from("x"),
        ),
    ]);
    assert_eq!(
        vars.get("SERVO_TOKEN").map(String::as_str),
        Some("tok\u{fffd}"),
        "a variable is there even when its value is not text"
    );
    assert_eq!(
        vars.get("PATH").map(String::as_str),
        Some("/usr/bin"),
        "every other one is as it was"
    );
    assert_eq!(
        vars.len(),
        2,
        "a non-UTF-8 name is left out, and nothing panics"
    );
}
