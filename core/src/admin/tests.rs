use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use servo_agent_plugin_sdk::{
    Command, CommandActivity, CommandIo, CommandSpec, ContextPolicy, Error, ExecChild, Executor,
    ExecutorContext, ExecutorFactory, ExecutorInfo, Frontend, FrontendHost, FrontendStart,
    Invocation, Manifest, Plugin, PluginConfig, Provider, ProviderEndpoint, ProviderFactory,
    Redaction, Redactor, Registry, Result, SecretEntry, SecretStore, SecretValue, SessionCtx,
    SessionHandle, SessionSnapshot, SlashCommand, SpawnSpec, Stdin,
};
use servo_agent_plugin_sdk::{ModelDelta, ModelRequest, WireRequest};

use super::*;
use crate::PluginSettings;
use crate::config::Sources;
use crate::plugins::CorePlugin;

struct CommandOne;
#[async_trait]
impl Command for CommandOne {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("alpha-cmd", "alpha command", "alpha")
    }
    async fn invoke(&self, _: Invocation, _: CommandIo) -> Result<i32> {
        Ok(0)
    }
}

struct HookOne;
#[async_trait]
impl servo_agent_plugin_sdk::SessionStartHook for HookOne {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::SessionStartInput,
        _: &SessionCtx,
    ) -> Result<servo_agent_plugin_sdk::SessionStartAnswer> {
        Ok(servo_agent_plugin_sdk::SessionStartAnswer::Continue)
    }
}

struct FrontendOne;
#[async_trait]
impl Frontend for FrontendOne {
    fn id(&self) -> &str {
        "alpha-frontend"
    }
    async fn run(&self, _: FrontendHost, _: FrontendStart) -> Result<u8> {
        Ok(0)
    }
}

struct SlashOne;
#[async_trait]
impl SlashCommand for SlashOne {
    fn name(&self) -> &str {
        "alpha-slash"
    }
    fn summary(&self) -> &str {
        "alpha slash"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }
    async fn run(
        &self,
        _: &str,
        _: &dyn servo_agent_plugin_sdk::FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

struct StoreOne;
impl SecretStore for StoreOne {
    fn id(&self) -> &str {
        "alpha-store"
    }
    fn get(&self, _: &str) -> Result<Option<SecretValue>> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
        Ok(())
    }
    fn remove(&self, _: &str) -> Result<bool> {
        Ok(false)
    }
    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(Vec::new())
    }
    fn known_values(&self) -> Vec<String> {
        Vec::new()
    }
}

struct RedactorOne;
impl Redactor for RedactorOne {
    fn id(&self) -> &str {
        "alpha-redactor"
    }
    fn redact(&self, text: &str, _: &[String]) -> Redaction {
        Redaction::new(text.to_owned(), 0)
    }
}

struct ProviderOne;
#[async_trait]
impl Provider for ProviderOne {
    fn id(&self) -> &str {
        "alpha_api"
    }
    fn encode(&self, _: &ModelRequest) -> Result<WireRequest> {
        Ok(WireRequest::new(Vec::new()))
    }
    fn encoder_version(&self) -> u32 {
        1
    }
    async fn send(
        &self,
        _: WireRequest,
        _: tokio_util::sync::CancellationToken,
    ) -> Result<futures::stream::BoxStream<'static, Result<ModelDelta>>> {
        Err(Error::Other("unused".to_owned()))
    }
}

struct ProviderFactoryOne;
impl ProviderFactory for ProviderFactoryOne {
    fn api(&self) -> &str {
        "alpha_api"
    }
    fn create(&self, _: &ProviderEndpoint, _: &str) -> Result<Arc<dyn Provider>> {
        Ok(Arc::new(ProviderOne))
    }
}

struct ExecutorOne;
impl Executor for ExecutorOne {
    fn id(&self) -> &str {
        "alpha_mode"
    }
    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(false, "alpha executor")
    }
    fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Other("unused".to_owned()))
    }
}

struct ExecutorFactoryOne;
impl ExecutorFactory for ExecutorFactoryOne {
    fn id(&self) -> &str {
        "alpha_mode"
    }
    fn availability(&self) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }
    fn create(&self, _: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        Ok(Arc::new(ExecutorOne))
    }
}

struct PolicyOne;
impl ContextPolicy for PolicyOne {
    fn id(&self) -> &str {
        "alpha_policy"
    }
    fn view(&self, snapshot: &SessionSnapshot) -> Vec<servo_agent_plugin_sdk::Message> {
        snapshot.messages.clone()
    }
}

struct FullPlugin {
    program: std::path::PathBuf,
    with_frontend: bool,
}

#[async_trait]
impl Plugin for FullPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new("alpha", "0.1.0", "full contribution test plugin")
    }
    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.command(Arc::new(CommandOne));
        registry.hook_session_start(Arc::new(HookOne));
        registry.frontend(Arc::new(FrontendOne));
        registry.slash_command(Arc::new(SlashOne));
        registry.service::<dyn servo_agent_plugin_sdk::SecretStore>(Arc::new(StoreOne));
        registry.service::<dyn servo_agent_plugin_sdk::Redactor>(Arc::new(RedactorOne));
        registry.provider(Arc::new(ProviderFactoryOne));
        registry.executor(Arc::new(ExecutorFactoryOne));
        registry.context_policy(Arc::new(PolicyOne));
        registry.external_command(
            CommandSpec::new("alpha-ext", "external", "help"),
            self.program.clone(),
        );
        let _ = self.with_frontend;
        Ok(())
    }
}

struct PlainPlugin;
#[async_trait]
impl Plugin for PlainPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new("plain", "0.2.0", "plain test plugin")
    }
    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> Result<()> {
        Ok(())
    }
}

fn plugin_list(program: std::path::PathBuf) -> Vec<Arc<dyn Plugin>> {
    vec![
        Arc::new(CorePlugin),
        Arc::new(FullPlugin {
            program,
            with_frontend: true,
        }),
        Arc::new(PlainPlugin),
    ]
}

fn executable(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("alpha-ext");
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    path
}

fn load(program: std::path::PathBuf, settings: PluginSettings) -> PluginSet {
    drive(PluginSet::load(
        &plugin_list(program),
        &settings,
        &["core"],
        "servo",
    ))
    .expect("loads")
}

fn runtime(
    active_frontend: Option<&str>,
    provider: Option<&str>,
    executor: Option<&str>,
    policy: Option<&str>,
) -> PluginRuntimeView {
    PluginRuntimeView::default()
        .with_active_frontend(active_frontend.map(str::to_owned))
        .with_provider_api(provider.map(str::to_owned))
        .with_executor(executor.map(str::to_owned))
        .with_context_policy(policy.map(str::to_owned))
}

#[test]
fn a_listing_attributes_every_contribution_kind_and_hides_disabled_rows() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    let set = load(program.clone(), PluginSettings::new());
    let rows = listing(&set, &["core"]);
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["core", "alpha", "plain"]
    );
    let alpha = rows.iter().find(|row| row.id == "alpha").unwrap();
    assert!(alpha.enabled);
    assert!(!alpha.required);
    assert_eq!(alpha.contributions.commands, ["alpha-cmd"]);
    assert_eq!(alpha.contributions.hooks.len(), 1);
    assert_eq!(alpha.contributions.frontends, ["alpha-frontend"]);
    assert_eq!(alpha.contributions.slash_commands, ["alpha-slash"]);
    assert_eq!(alpha.contributions.secret_stores, ["alpha-store"]);
    assert_eq!(alpha.contributions.redactors, ["alpha-redactor"]);
    assert_eq!(alpha.contributions.providers, ["alpha_api"]);
    assert_eq!(alpha.contributions.executors, ["alpha_mode"]);
    assert_eq!(alpha.contributions.context_policies, ["alpha_policy"]);
    assert_eq!(alpha.contributions.external_commands, ["alpha-ext"]);
    assert!(alpha.apply() == PluginApply::NextSession);
    assert!(row(&set, &["core"], "core").unwrap().required);
    assert!(row(&set, &["core"], "missing").is_none());

    let mut disabled = PluginSettings::new();
    disabled.insert(
        "alpha".to_owned(),
        serde_json::from_value::<serde_json::Map<String, Value>>(
            serde_json::json!({"disabled": true}),
        )
        .unwrap(),
    );
    let off = load(program, disabled);
    let alpha = row(&off, &["core"], "alpha").unwrap();
    assert!(!alpha.enabled);
    assert_eq!(
        alpha.contributions,
        servo_agent_plugin_sdk::PluginContributionsListing::default()
    );
    assert_eq!(alpha.apply(), PluginApply::Reload);
}

/// Counts registrations, and refuses to register when `broken`.
struct Counted {
    registered: Arc<std::sync::atomic::AtomicUsize>,
    broken: bool,
}

#[async_trait]
impl Plugin for Counted {
    fn manifest(&self) -> Manifest {
        Manifest::new("counted", "0.1.0", "counts its registrations")
    }
    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        self.registered
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.broken {
            return Err(Error::Invalid("cannot register".to_owned()));
        }
        registry.frontend(Arc::new(FrontendOne));
        Ok(())
    }
}

fn disabled(ids: &[&str]) -> PluginSettings {
    ids.iter()
        .map(|id| {
            let off = serde_json::json!({"disabled": true});
            (
                (*id).to_owned(),
                off.as_object().expect("an object").clone(),
            )
        })
        .collect()
}

#[test]
fn a_disabled_frontend_plugin_still_applies_in_the_next_session() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = plugin_list(executable(dir.path()));
    let set = drive(PluginSet::load_for_administration(
        &plugins,
        &disabled(&["alpha", "plain"]),
        &["core"],
        "servo",
    ))
    .expect("loads");

    let alpha = row(&set, &["core"], "alpha").unwrap();
    assert!(!alpha.enabled);
    assert_eq!(
        alpha.contributions,
        servo_agent_plugin_sdk::PluginContributionsListing::default(),
        "what it owns is not listed as something it contributes"
    );
    assert_eq!(alpha.apply(), PluginApply::NextSession);
    let plain = row(&set, &["core"], "plain").unwrap();
    assert_eq!(plain.apply(), PluginApply::Reload);
}

#[test]
fn a_disabled_plugin_that_cannot_register_is_still_listed() {
    let registered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(Counted {
        registered: Arc::clone(&registered),
        broken: true,
    })];
    let set = drive(PluginSet::load_for_administration(
        &plugins,
        &disabled(&["counted"]),
        &[],
        "servo",
    ))
    .expect("a plugin that is off cannot stop a listing");
    let counted = row(&set, &[], "counted").unwrap();
    assert_eq!(counted.apply(), PluginApply::Reload);
}

#[test]
fn a_startup_load_never_asks_a_disabled_plugin_to_register() {
    let registered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(Counted {
        registered: Arc::clone(&registered),
        broken: false,
    })];
    drive(PluginSet::load(
        &plugins,
        &disabled(&["counted"]),
        &[],
        "servo",
    ))
    .expect("loads");
    assert_eq!(registered.load(std::sync::atomic::Ordering::SeqCst), 0);
}

/// Registers the one command `clash`, so only one of two can be enabled.
struct Clashing(&'static str);

#[async_trait]
impl Plugin for Clashing {
    fn manifest(&self) -> Manifest {
        Manifest::new(self.0, "0.1.0", "registers a command its twin does too")
    }
    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.command(Arc::new(CommandOne));
        Ok(())
    }
}

fn twins() -> Vec<Arc<dyn Plugin>> {
    vec![Arc::new(Clashing("one")), Arc::new(Clashing("two"))]
}

/// The plugin set the config on disk describes, with `enabled` turned on.
fn candidate(
    sources: &Sources,
    enabled: Option<&str>,
) -> std::result::Result<PluginSet, PluginError> {
    let mut settings = crate::config::LoadedConfig::read(sources)
        .expect("the config reads")
        .prompt_setup()
        .plugins;
    if let Some(entry) = enabled.and_then(|id| settings.get_mut(id)) {
        entry.remove("disabled");
    }
    drive(PluginSet::load(&twins(), &settings, &[], "servo"))
}

/// Enable `id`, running `validated` while its candidate is held valid.
fn enable(
    sources: &Sources,
    id: &str,
    validated: impl FnOnce(),
) -> std::result::Result<PluginToggle, PluginError> {
    let set = candidate(sources, None).expect("the config on disk loads");
    set_enabled(
        ToggleRequest {
            sources,
            set: &set,
            id,
            enabled: true,
            required: &[],
            runtime: &runtime(None, None, None, None),
            stored_key: None,
        },
        || {
            candidate(sources, Some(id))?;
            validated();
            Ok(())
        },
        || candidate(sources, None),
    )
}

fn twins_off(dir: &Path) -> Sources {
    let user = dir.join("config.json");
    std::fs::write(
        &user,
        r#"{"one": {"disabled": true}, "two": {"disabled": true}}"#,
    )
    .expect("a config");
    Sources::new(dir).with_user_config(user)
}

#[test]
fn two_concurrent_enables_cannot_together_make_an_unloadable_config() {
    let dir = tempfile::tempdir().unwrap();
    let sources = twins_off(dir.path());
    let (validating, first_validated) = std::sync::mpsc::channel();
    let first = {
        let sources = sources.clone();
        std::thread::spawn(move || {
            enable(&sources, "one", move || {
                validating.send(()).expect("the other is waiting");
                // Long enough for the second to validate and write, were
                // nothing holding it back.
                std::thread::sleep(std::time::Duration::from_millis(300));
            })
        })
    };
    first_validated.recv().expect("the first validates");

    let second = enable(&sources, "two", || {});

    first.join().expect("no panic").expect("the first is valid");
    let error = second.expect_err("the two cannot both be on");
    assert!(error.problem().contains("alpha-cmd"), "{error}");
    candidate(&sources, None).expect("the config still loads");
}

#[test]
fn a_refused_candidate_leaves_the_file_and_the_lock_free() {
    let dir = tempfile::tempdir().unwrap();
    let sources = twins_off(dir.path());
    enable(&sources, "one", || {}).expect("one alone is valid");
    let before = std::fs::read_to_string(dir.path().join("config.json")).unwrap();

    enable(&sources, "two", || {}).expect_err("it collides with one");

    let after = std::fs::read_to_string(dir.path().join("config.json")).unwrap();
    assert_eq!(after, before);
    // The next edit takes the lock the refusal let go of.
    let again = enable(&sources, "one", || {}).expect("already enabled");
    assert!(!again.changed);
}

#[test]
fn refusal_names_the_cost_of_disabling_a_dependency() {
    let dir = tempfile::tempdir().unwrap();
    let set = load(executable(dir.path()), PluginSettings::new());
    let core = runtime(None, None, None, None);
    let refused = refuse_disable(&set, "core", &["core"], &core, None).unwrap_err();
    assert!(
        refused.problem().contains("cannot be disabled"),
        "{refused}"
    );
    assert!(
        refuse_disable(&set, "plain", &["core"], &core, None).is_ok(),
        "an unused optional plugin can be disabled"
    );
    for view in [
        runtime(Some("alpha-frontend"), None, None, None),
        runtime(None, Some("alpha_api"), None, None),
        runtime(None, None, Some("alpha_mode"), None),
    ] {
        let refused = refuse_disable(&set, "alpha", &["core"], &view, None).unwrap_err();
        assert!(
            refused.problem().contains("alpha"),
            "the refusal names the plugin: {refused}"
        );
        assert!(
            !refused.hint().is_empty(),
            "the hint names what to change: {refused}"
        );
    }
    // A context policy is not held: the host falls back to the next one, so
    // turning off the plugin that supplies the policy in use loses a feature
    // and never leaves the session without a view.
    assert!(
        refuse_disable(
            &set,
            "alpha",
            &["core"],
            &runtime(None, None, None, Some("alpha_policy")),
            None
        )
        .is_ok()
    );
    // A view naming something else does not block alpha.
    let other = runtime(
        Some("headless"),
        Some("chat_completions"),
        Some("none"),
        Some("identity"),
    );
    assert!(refuse_disable(&set, "alpha", &["core"], &other, None).is_ok());
}

fn kept_key() -> StoredKey {
    StoredKey {
        provider: "kept".to_owned(),
        secret: "provider/kept".to_owned(),
    }
}

#[test]
fn disabling_the_store_a_provider_key_is_read_from_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    let config_path = dir.path().join("config.json");
    let sources = Sources::new(dir.path()).with_user_config(&config_path);
    let set = load(program, PluginSettings::new());
    let key = kept_key();
    let refused = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "alpha",
            enabled: false,
            required: &["core"],
            runtime: &runtime(None, None, None, None),
            stored_key: Some(&key),
        },
        || panic!("validation must not run after a refusal"),
        || panic!("reload must not run after a refusal"),
    )
    .unwrap_err();
    assert!(
        refused.problem().contains("secret store alpha-store"),
        "{refused}"
    );
    assert!(refused.problem().contains("provider kept"), "{refused}");
    assert!(refused.hint().contains("api_key_env"), "{refused}");
    assert!(!config_path.exists(), "nothing was written");
}

#[test]
fn a_session_is_told_why_it_needs_a_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let set = load(executable(dir.path()), PluginSettings::new());
    let key = kept_key();
    let needed = |view: &PluginRuntimeView, key: Option<&StoredKey>, id: &str| {
        let rows = session_listing(&set, &["core"], view, key);
        rows.into_iter().find(|row| row.id == id).unwrap().needed
    };
    let nothing = runtime(None, None, None, None);

    assert_eq!(
        needed(&nothing, None, "core").as_deref(),
        Some("Servo does not start without it.")
    );
    assert_eq!(needed(&nothing, None, "alpha"), None);
    for (view, key, why) in [
        (
            runtime(Some("alpha-frontend"), None, None, None),
            None,
            "You are looking at it, so it can't be turned off here.",
        ),
        (
            runtime(None, Some("alpha_api"), None, None),
            None,
            "It reaches the model this session uses.",
        ),
        (
            runtime(None, None, Some("alpha_mode"), None),
            None,
            "This session runs its commands through it.",
        ),
        (
            nothing,
            Some(&key),
            "It holds the key of the provider kept.",
        ),
    ] {
        assert_eq!(needed(&view, key, "alpha").as_deref(), Some(why));
        assert_eq!(needed(&view, key, "plain"), None);
    }
}

#[test]
fn a_plugin_without_the_store_can_be_disabled_while_a_key_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let set = load(executable(dir.path()), PluginSettings::new());
    let view = runtime(None, None, None, None);
    let key = kept_key();
    assert!(refuse_disable(&set, "plain", &["core"], &view, Some(&key)).is_ok());
    assert!(
        refuse_disable(&set, "alpha", &["core"], &view, None).is_ok(),
        "a key from the environment leaves the store unused"
    );
}

#[test]
fn set_enabled_writes_the_user_config_and_reloads_the_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    let config_path = dir.path().join("config.json");
    std::fs::write(&config_path, "{\n  \"alpha\": { \"note\": 1 }\n}\n").unwrap();
    let sources = Sources::new(dir.path()).with_user_config(&config_path);
    let set = load(program.clone(), PluginSettings::new());
    let view = runtime(None, None, None, None);
    let mut rebuilt_disabled = false;
    let toggle = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "alpha",
            enabled: false,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || Ok(()),
        || {
            rebuilt_disabled = true;
            let mut settings = PluginSettings::new();
            settings.insert(
                "alpha".to_owned(),
                serde_json::from_value(serde_json::json!({"disabled": true})).unwrap(),
            );
            Ok(load(program.clone(), settings))
        },
    )
    .expect("disable succeeds");
    assert!(rebuilt_disabled);
    assert!(toggle.changed);
    assert!(!toggle.plugin.enabled);
    assert_eq!(toggle.apply, PluginApply::NextSession);
    let text = std::fs::read_to_string(&config_path).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["alpha"]["disabled"], true);
    assert_eq!(value["alpha"]["note"], 1);
    assert!(
        toggle
            .config_path
            .as_deref()
            .unwrap()
            .ends_with("config.json")
    );

    // A candidate validation refusal leaves the file untouched.
    let before = std::fs::read_to_string(&config_path).unwrap();
    let failed = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "alpha",
            enabled: true,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || {
            Err(PluginError::new(
                "the candidate is invalid",
                "fix the config",
            ))
        },
        || panic!("reload must not run after a validation failure"),
    )
    .unwrap_err();
    assert!(failed.problem().contains("candidate"));
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), before);

    // A post-write reload failure names the file that was written.
    let failed = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "alpha",
            enabled: true,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || Ok(()),
        || Err(PluginError::new("broken after write", "check it")),
    )
    .unwrap_err();
    assert!(failed.problem().contains("broken after write"), "{failed}");
    assert!(
        failed.hint().contains("config.json") && failed.hint().contains("check it"),
        "{failed}"
    );

    // An unknown plugin is refused before validation or writing.
    let unknown = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "nothing",
            enabled: false,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || panic!("validation must not run for an unknown plugin"),
        || panic!("reload must not run for an unknown plugin"),
    )
    .unwrap_err();
    assert!(unknown.problem().contains("no plugin named nothing"));
    assert!(unknown.hint().contains("core"), "{}", unknown.hint());
}

#[test]
fn a_plugin_that_disappears_after_the_write_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.json");
    let sources = Sources::new(dir.path()).with_user_config(&config_path);
    let plain: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(PlainPlugin)];
    let set = drive(PluginSet::load(
        &plain,
        &PluginSettings::new(),
        &["core"],
        "servo",
    ))
    .unwrap();
    let view = runtime(None, None, None, None);
    let failed = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "plain",
            enabled: false,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || Ok(()),
        || {
            let only_core: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin)];
            drive(PluginSet::load(
                &only_core,
                &PluginSettings::new(),
                &["core"],
                "servo",
            ))
        },
    )
    .unwrap_err();
    assert!(failed.problem().contains("disappeared"), "{failed}");
    assert!(failed.hint().contains("config.json"), "{failed}");
}

#[test]
fn runtime_view_parts_carries_the_selected_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    let set = load(program, PluginSettings::new());
    let view = runtime_view_parts(
        Some("alpha_api"),
        Some("alpha_mode"),
        &set,
        Some("headless"),
    );
    assert_eq!(view.active_frontend.as_deref(), Some("headless"));
    assert_eq!(view.provider_api.as_deref(), Some("alpha_api"));
    assert_eq!(view.executor.as_deref(), Some("alpha_mode"));
    assert_eq!(view.context_policy.as_deref(), Some("alpha_policy"));
    let none = runtime_view_parts(None, None, &set, None);
    assert!(
        none.active_frontend.is_none() && none.provider_api.is_none() && none.executor.is_none()
    );
}

#[test]
fn runtime_view_reads_the_loaded_config_and_set() {
    let sources = crate::config::Sources::new(std::env::temp_dir())
        .with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1")
        .with_env("SERVO_API_KEY_ENV", "K")
        .with_env("K", "v");
    let config = crate::config::load(&sources, Some("local/x")).expect("loads");
    let set = load(
        executable(tempfile::tempdir().unwrap().path()),
        PluginSettings::new(),
    );
    let view = runtime_view(&config, &set, Some("headless"));
    assert_eq!(view.provider_api.as_deref(), Some("chat_completions"));
    assert_eq!(
        view.executor.as_deref(),
        Some(crate::config::default_sandbox_mode())
    );
    assert_eq!(view.active_frontend.as_deref(), Some("headless"));
    assert_eq!(view.context_policy.as_deref(), Some("alpha_policy"));
}

#[test]
fn a_missing_user_config_is_reported_as_a_write_failure() {
    let dir = tempfile::tempdir().unwrap();
    let sources = Sources::new(dir.path());
    let button: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(PlainPlugin)];
    let set = drive(PluginSet::load(
        &button,
        &PluginSettings::new(),
        &["core"],
        "servo",
    ))
    .unwrap();
    let view = runtime(None, None, None, None);
    let failed = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "plain",
            enabled: false,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || Ok(()),
        || panic!("reload must not run when the config cannot be written"),
    )
    .unwrap_err();
    assert!(failed.to_string().contains("user config"), "{failed}");
    assert!(failed.hint().contains("SERVO_CONFIG"), "{failed}");
}

#[test]
fn a_plain_toggle_reports_after_reload() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.json");
    let sources = Sources::new(dir.path()).with_user_config(&config_path);
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(PlainPlugin)];
    let set = drive(PluginSet::load(
        &plugins,
        &PluginSettings::new(),
        &["core"],
        "servo",
    ))
    .unwrap();
    let view = runtime(None, None, None, None);
    let toggle = set_enabled(
        ToggleRequest {
            sources: &sources,
            set: &set,
            id: "plain",
            enabled: false,
            required: &["core"],
            runtime: &view,
            stored_key: None,
        },
        || Ok(()),
        || {
            let mut settings = PluginSettings::new();
            settings.insert(
                "plain".to_owned(),
                serde_json::from_value(serde_json::json!({"disabled": true})).unwrap(),
            );
            drive(PluginSet::load(&plugins, &settings, &["core"], "servo"))
        },
    )
    .expect("plain toggles");
    assert_eq!(toggle.apply, PluginApply::Reload);
}

#[tokio::test]
async fn the_test_contributions_are_callable() {
    let dir = tempfile::tempdir().unwrap();
    let command = CommandOne;
    assert_eq!(command.spec().name, "alpha-cmd");
    let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
    assert_eq!(
        command
            .invoke(Invocation::new(Vec::new(), dir.path().to_path_buf()), io)
            .await
            .unwrap(),
        0
    );
    let store = StoreOne;
    assert_eq!(store.id(), "alpha-store");
    assert!(store.get("x").unwrap().is_none());
    store.set("x", &SecretValue::new("v")).unwrap();
    assert!(!store.remove("x").unwrap());
    assert!(store.list().unwrap().is_empty());
    assert!(store.known_values().is_empty());
    let redactor = RedactorOne;
    assert_eq!(redactor.redact("text", &[]).text, "text");
    let policy = PolicyOne;
    assert_eq!(policy.id(), "alpha_policy");
    let snapshot = SessionSnapshot::default();
    assert!(policy.view(&snapshot).is_empty());
    let provider = ProviderOne;
    assert_eq!(provider.id(), "alpha_api");
    assert_eq!(provider.encoder_version(), 1);
    assert!(
        provider
            .encode(&ModelRequest::new(
                String::new(),
                Vec::new(),
                servo_agent_plugin_sdk::ToolDefinition::bash(),
                serde_json::Map::new(),
                None,
                false,
                servo_agent_plugin_sdk::Media::default()
            ))
            .is_ok()
    );
    assert!(
        provider
            .send(
                WireRequest::new(Vec::new()),
                servo_agent_plugin_sdk::CancellationToken::new(),
            )
            .await
            .is_err()
    );
    let factory = ProviderFactoryOne;
    assert_eq!(factory.api(), "alpha_api");
    assert!(
        factory
            .create(&ProviderEndpoint::new("alpha_api"), "model")
            .is_ok()
    );
    let executor = ExecutorOne;
    assert_eq!(executor.id(), "alpha_mode");
    assert!(!executor.info().sandboxed);
    let mut spec = SpawnSpec::new("true", dir.path());
    spec.stdin = Stdin::Null;
    assert!(executor.spawn(spec).is_err());
    let executor_factory = ExecutorFactoryOne;
    assert_eq!(executor_factory.id(), "alpha_mode");
    assert!(executor_factory.availability().is_ok());
    let context = ExecutorContext::new(dir.path(), None, None, None, std::env::temp_dir());
    assert!(executor_factory.create(&context).is_ok());
}

struct Decorations;

struct Ribbon;
impl servo_agent_plugin_sdk::PromptAdornment for Ribbon {
    fn id(&self) -> &str {
        "ribbon"
    }
    fn slot(&self) -> servo_agent_plugin_sdk::PromptAdornmentSlot {
        servo_agent_plugin_sdk::PromptAdornmentSlot::BelowRight
    }
    fn order(&self) -> i32 {
        7
    }
    fn render(
        &self,
        _: &servo_agent_plugin_sdk::PromptAdornmentEnv<'_>,
    ) -> Option<Vec<servo_agent_plugin_sdk::PromptAdornmentSpan>> {
        None
    }
}

struct Gauge;
impl servo_agent_plugin_sdk::StatusContribution for Gauge {
    fn id(&self) -> &'static str {
        "gauge"
    }
    fn status(&self) -> Option<String> {
        None
    }
}

#[async_trait]
impl Plugin for Decorations {
    fn manifest(&self) -> Manifest {
        Manifest::new("decor", "0.1.0", "adornments and statuses")
    }
    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.prompt_adornment(Arc::new(Ribbon));
        registry.status(Arc::new(Gauge));
        Ok(())
    }
}

#[test]
fn a_listing_names_each_adornment_and_status_a_plugin_contributes() {
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(Decorations)];
    let set = drive(PluginSet::load(
        &plugins,
        &PluginSettings::default(),
        &[],
        "servo",
    ))
    .expect("loads");

    let row = row(&set, &[], "decor").expect("a row");

    let adornments = &row.contributions.prompt_adornments;
    assert_eq!(adornments.len(), 1);
    assert_eq!(
        (adornments[0].id.as_str(), adornments[0].order),
        ("ribbon", 7)
    );
    assert_eq!(
        adornments[0].slot,
        servo_agent_plugin_sdk::PromptAdornmentSlot::BelowRight
    );
    assert_eq!(row.contributions.statuses.len(), 1);
    assert_eq!(row.contributions.statuses[0].id, "gauge");
    let listed = listing(&set, &[]);
    assert_eq!(listed[0].contributions.statuses[0].id, "gauge");
}

/// Loads and renders finish on their first poll here: no test plugin waits.
fn drive<T>(future: impl std::future::Future<Output = T>) -> T {
    futures::FutureExt::now_or_never(future).expect("nothing here waits on anything")
}
