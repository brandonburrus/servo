use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::protocol::plugins::Adds;
use servo_agent_plugin_sdk::{
    API_VERSION, Command, CommandActivity, CommandIo, CommandSpec, Error, Frontend, FrontendHost,
    FrontendServices, FrontendStart, Invocation, MIN_API_VERSION, PromptBlock, PromptContribution,
    Redaction, Redactor, SecretEntry, SecretStore, SecretValue, SessionHandle, SlashCommand,
    StatusContribution,
};
use servo_agent_plugin_sdk::{ContentPart, Message, PromptEnv};

use super::*;
use servo_agent_plugin_sdk::SecretsHandle;

/// A plugin the tests write inline, so a validation rule can be broken one field
/// at a time.
struct TestPlugin {
    manifest: Manifest,
    /// `Err` makes `register` fail the way a plugin with bad settings does.
    fail: bool,
    blocks: Vec<(&'static str, i32)>,
    commands: Vec<(&'static str, &'static str)>,
    frontends: Vec<&'static str>,
    slash: Vec<(&'static str, &'static [&'static str])>,
    /// Slash commands that give way to another plugin's spelling.
    yielding: Vec<&'static str>,
    yielding_last: Vec<&'static str>,
    warnings: Vec<&'static str>,
    statuses: Vec<&'static str>,
    dictation: bool,
    reviewer: bool,
    store: bool,
    redactor: bool,
    provider: Option<&'static str>,
    executor: Option<&'static str>,
    policy: Option<&'static str>,
    policy_wraps: Option<&'static str>,
}

impl TestPlugin {
    fn new(id: &'static str) -> Self {
        Self {
            manifest: Manifest::new(id, "0.0.1", "a test plugin"),
            fail: false,
            blocks: Vec::new(),
            commands: Vec::new(),
            frontends: Vec::new(),
            slash: Vec::new(),
            yielding: Vec::new(),
            yielding_last: Vec::new(),
            warnings: Vec::new(),
            statuses: Vec::new(),
            dictation: false,
            reviewer: false,
            store: false,
            redactor: false,
            provider: None,
            executor: None,
            policy: None,
            policy_wraps: None,
        }
    }

    fn with_provider(mut self, api: &'static str) -> Self {
        self.provider = Some(api);
        self
    }

    fn with_executor(mut self, id: &'static str) -> Self {
        self.executor = Some(id);
        self
    }

    fn with_policy(mut self, id: &'static str) -> Self {
        self.policy = Some(id);
        self
    }

    fn with_policy_wrapping(mut self, id: &'static str, wraps: &'static str) -> Self {
        self.policy = Some(id);
        self.policy_wraps = Some(wraps);
        self
    }

    fn with_store(mut self) -> Self {
        self.store = true;
        self
    }

    fn with_redactor(mut self) -> Self {
        self.redactor = true;
        self
    }

    fn with_frontend(mut self, id: &'static str) -> Self {
        self.frontends.push(id);
        self
    }

    fn with_slash(mut self, name: &'static str, aliases: &'static [&'static str]) -> Self {
        self.slash.push((name, aliases));
        self
    }

    fn with_yielding_slash(mut self, name: &'static str) -> Self {
        self.yielding.push(name);
        self
    }

    fn with_slash_yielding_last(mut self, name: &'static str) -> Self {
        self.yielding_last.push(name);
        self
    }

    fn with_warning(mut self, message: &'static str) -> Self {
        self.warnings.push(message);
        self
    }

    fn with_status(mut self, id: &'static str) -> Self {
        self.statuses.push(id);
        self
    }

    fn with_block(mut self, text: &'static str, order: i32) -> Self {
        self.blocks.push((text, order));
        self
    }

    fn with_command(mut self, name: &'static str, summary: &'static str) -> Self {
        self.commands.push((name, summary));
        self
    }

    fn with_priority(mut self, priority: i32) -> Self {
        self.manifest.priority = priority.into();
        self
    }

    fn with_hook_timeout(mut self, seconds: u64) -> Self {
        self.manifest.hook_timeout_s = Some(seconds);
        self
    }

    fn with_dictation(mut self) -> Self {
        self.dictation = true;
        self
    }

    fn with_reviewer(mut self) -> Self {
        self.reviewer = true;
        self
    }

    fn failing(mut self) -> Self {
        self.fail = true;
        self
    }
}

#[async_trait]
impl Plugin for TestPlugin {
    fn manifest(&self) -> Manifest {
        self.manifest.clone()
    }

    async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
        if self.fail {
            return Err(Error::Invalid("bad settings".to_owned()));
        }
        for (text, order) in &self.blocks {
            registry.prompt(Arc::new(Block {
                text,
                order: *order,
            }));
        }
        for (name, summary) in &self.commands {
            registry.command(Arc::new(Echo { name, summary }));
        }
        for id in &self.frontends {
            registry.frontend(Arc::new(Surface { id }));
        }
        for (name, aliases) in &self.slash {
            registry.slash_command(Arc::new(Typed { name, aliases }));
        }
        for name in &self.yielding {
            registry.slash_command_with(
                Arc::new(Typed { name, aliases: &[] }),
                servo_agent_plugin_sdk::SlashCommandOptions::default().yielding(),
            );
        }
        for name in &self.yielding_last {
            registry.slash_command_with(
                Arc::new(Typed { name, aliases: &[] }),
                servo_agent_plugin_sdk::SlashCommandOptions::default().yielding_last(),
            );
        }
        for message in &self.warnings {
            registry.warning(*message, "test hint");
        }
        for id in &self.statuses {
            registry.status(Arc::new(TestStatus(id)));
        }
        if self.dictation {
            registry.service::<dyn servo_agent_plugin_sdk::Dictation>(Arc::new(TestDictation));
        }
        if self.reviewer {
            registry.reviewer(Arc::new(TestReviewer));
        }
        if self.store {
            registry.service::<dyn servo_agent_plugin_sdk::SecretStore>(Arc::new(TestStore));
        }
        if self.redactor {
            registry.service::<dyn servo_agent_plugin_sdk::Redactor>(Arc::new(TestRedactor));
        }
        if let Some(api) = self.provider {
            registry.provider(Arc::new(TestProviderFactory(api)));
        }
        if let Some(id) = self.executor {
            registry.executor(Arc::new(TestExecutorFactory(id)));
        }
        if let Some(id) = self.policy {
            registry.context_policy(Arc::new(TestPolicy(id, self.policy_wraps)));
        }
        Ok(())
    }
}

struct TestDictation;

impl servo_agent_plugin_sdk::Dictation for TestDictation {
    fn id(&self) -> &str {
        "voice"
    }

    fn start(&self) -> Result<servo_agent_plugin_sdk::Recording> {
        Err(Error::Other("the test never records".to_owned()))
    }
}

struct TestReviewer;

#[async_trait]
impl servo_agent_plugin_sdk::Reviewer for TestReviewer {
    async fn review(
        &self,
        _: &servo_agent_plugin_sdk::ReviewRequest,
        _: &dyn servo_agent_plugin_sdk::Decider,
    ) -> Result<servo_agent_plugin_sdk::Review> {
        Err(Error::Other("nobody asks it".to_owned()))
    }
}

struct TestStatus(&'static str);

impl StatusContribution for TestStatus {
    fn id(&self) -> &'static str {
        self.0
    }

    fn status(&self) -> Option<String> {
        None
    }
}

struct TestProviderFactory(&'static str);

impl servo_agent_plugin_sdk::ProviderFactory for TestProviderFactory {
    fn api(&self) -> &str {
        self.0
    }

    fn create(
        &self,
        _endpoint: &servo_agent_plugin_sdk::ProviderEndpoint,
        _model: &str,
    ) -> Result<Arc<dyn servo_agent_plugin_sdk::Provider>> {
        Err(Error::Other("the test never creates a provider".to_owned()))
    }
}

struct TestExecutorFactory(&'static str);

impl servo_agent_plugin_sdk::ExecutorFactory for TestExecutorFactory {
    fn id(&self) -> &str {
        self.0
    }

    fn availability(&self) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }

    fn create(
        &self,
        _context: &servo_agent_plugin_sdk::ExecutorContext,
    ) -> Result<Arc<dyn servo_agent_plugin_sdk::Executor>> {
        Err(Error::Other(
            "the test never creates an executor".to_owned(),
        ))
    }
}

struct TestPolicy(&'static str, Option<&'static str>);

impl servo_agent_plugin_sdk::ContextPolicy for TestPolicy {
    fn id(&self) -> &str {
        self.0
    }

    fn wraps(&self) -> Option<&str> {
        self.1
    }

    fn view(
        &self,
        snapshot: &servo_agent_plugin_sdk::SessionSnapshot,
    ) -> Vec<servo_agent_plugin_sdk::Message> {
        snapshot.messages.clone()
    }
}

struct TestStore;

impl SecretStore for TestStore {
    fn id(&self) -> &'static str {
        "test-store"
    }

    fn get(&self, name: &str) -> Result<Option<SecretValue>> {
        Ok((name == "known").then(|| SecretValue::new("stored-secret")))
    }

    fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        Ok(false)
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(vec![SecretEntry::new("known")])
    }

    fn known_values(&self) -> Vec<String> {
        vec!["stored-secret".to_owned()]
    }
}

struct TestRedactor;

impl Redactor for TestRedactor {
    fn id(&self) -> &'static str {
        "test-redactor"
    }

    fn redact(&self, text: &str, known: &[String]) -> Redaction {
        let mut output = text.to_owned();
        let mut count = 0;
        for needle in known.iter().map(String::as_str).chain(["pattern-secret"]) {
            if needle.is_empty() {
                continue;
            }
            let hits = output.matches(needle).count();
            if hits > 0 {
                count += hits;
                output = output.replace(needle, "[redacted]");
            }
        }
        if count > 0 {
            output.push_str(&format!("\n[redacted {count} secret(s)]"));
        }
        Redaction::new(output, count)
    }
}

/// A command that answers nothing, so a test can look at its spec alone.
struct Echo {
    name: &'static str,
    summary: &'static str,
}

#[async_trait]
impl Command for Echo {
    fn spec(&self) -> CommandSpec {
        let spec = CommandSpec::new(self.name, self.summary, format!("usage: {}", self.name));
        match self.name {
            "hush" => spec.unlisted(),
            _ => spec,
        }
    }

    fn purpose(&self) -> Option<&str> {
        (self.name == "reword").then_some("review")
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> Result<i32> {
        Ok(0)
    }
}

/// A frontend that never runs: a test only ever looks at its id.
struct Surface {
    id: &'static str,
}

#[async_trait]
impl Frontend for Surface {
    fn id(&self) -> &str {
        self.id
    }

    async fn run(&self, _host: FrontendHost, _start: FrontendStart) -> Result<u8> {
        Ok(0)
    }
}

/// A slash command that does nothing, so a test can look at its names alone.
struct Typed {
    name: &'static str,
    aliases: &'static [&'static str],
}

#[async_trait]
impl SlashCommand for Typed {
    fn name(&self) -> &str {
        self.name
    }

    fn aliases(&self) -> Vec<&str> {
        self.aliases.to_vec()
    }

    fn summary(&self) -> &str {
        "a test command"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

struct Block {
    text: &'static str,
    order: i32,
}

#[async_trait]
impl PromptContribution for Block {
    fn id(&self) -> &'static str {
        "block"
    }

    fn order(&self) -> i32 {
        self.order
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        Some(PromptBlock::new(self.text))
    }
}

/// A plugin whose settings type refuses keys it does not know, the way a real
/// one would.
struct StrictPlugin;

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Strict {
    mine: u32,
}

#[async_trait]
impl Plugin for StrictPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new("jobs", "0.0.1", "a plugin with strict settings")
    }

    async fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings: Strict = config.parse()?;
        assert_eq!(settings.mine, 7);
        Ok(())
    }
}

/// Loads and renders finish on their first poll here: no test plugin waits.
fn drive<T>(future: impl std::future::Future<Output = T>) -> T {
    futures::FutureExt::now_or_never(future).expect("nothing here waits on anything")
}

/// A top-level plugin table, built the way the config layer builds it: an entry
/// that is not an object is dropped, not reported.
fn settings(json: &str) -> PluginSettings {
    let value: Value = serde_json::from_str(json).expect("test settings are JSON");
    let Value::Object(table) = value else {
        panic!("test settings are an object");
    };
    table
        .into_iter()
        .filter_map(|(id, value)| match value {
            Value::Object(settings) => Some((id, settings)),
            _ => None,
        })
        .collect()
}

fn arced(plugins: Vec<TestPlugin>) -> Vec<Arc<dyn Plugin>> {
    plugins
        .into_iter()
        .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>)
        .collect()
}

#[test]
fn an_enabled_plugin_contributes_with_its_id_attached() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_block("base", 0),
        TestPlugin::new("jobs").with_block("jobs", 120),
    ]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap();
    let ids: Vec<&str> = set
        .contributions()
        .prompts()
        .iter()
        .map(servo_agent_plugin_sdk::RegisteredPrompt::plugin)
        .collect();
    assert_eq!(ids, ["core", "jobs"]);
}

#[test]
fn a_disabled_plugin_is_not_asked_to_register() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").failing(),
    ]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"jobs": {"disabled": true}}"#),
        &["core"],
        "servo",
    ))
    .expect("a disabled plugin does not register");
    let ids: Vec<&str> = set.enabled().map(|manifest| &*manifest.id).collect();
    assert_eq!(ids, ["core"]);
}

#[test]
fn the_enabled_set_is_the_static_list_order() {
    let plugins = arced(vec![TestPlugin::new("zeta"), TestPlugin::new("alpha")]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    let ids: Vec<&str> = set.enabled().map(|manifest| &*manifest.id).collect();
    assert_eq!(ids, ["zeta", "alpha"], "priority does not reorder plugins");
}

#[test]
fn the_log_records_id_and_version() {
    let plugins = arced(vec![TestPlugin::new("core")]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    let refs: Vec<(String, String)> = set
        .refs()
        .into_iter()
        .map(|plugin| (plugin.id, plugin.version))
        .collect();
    assert_eq!(refs, [("core".to_owned(), "0.0.1".to_owned())]);
}

#[test]
fn a_required_plugin_cannot_be_disabled() {
    let plugins = arced(vec![TestPlugin::new("core")]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"core": {"disabled": true}}"#),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error.problem().contains("core plugin cannot be disabled"),
        "{error}"
    );
    assert!(error.hint().contains("core.disabled"), "{error}");
}

#[test]
fn disabling_a_plugin_that_is_not_required_is_allowed() {
    let plugins = arced(vec![TestPlugin::new("core"), TestPlugin::new("jobs")]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"jobs": {"disabled": true}}"#),
        &["core"],
        "servo",
    ))
    .unwrap();
    assert_eq!(set.enabled().count(), 1);
}

#[test]
fn a_disabled_plugin_is_still_installed() {
    let plugins = arced(vec![TestPlugin::new("core"), TestPlugin::new("jobs")]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"jobs": {"disabled": true}}"#),
        &["core"],
        "servo",
    ))
    .unwrap();
    let installed: Vec<(&str, bool)> = set
        .installed()
        .iter()
        .map(|installed| (&*installed.manifest.id, installed.enabled))
        .collect();
    assert_eq!(
        installed,
        [("core", true), ("jobs", false)],
        "a listing can name what the build has and the settings turned off"
    );
}

#[test]
fn a_false_disable_leaves_the_plugin_on() {
    let plugins = arced(vec![TestPlugin::new("jobs")]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"jobs": {"disabled": false}}"#),
        &[],
        "servo",
    ))
    .unwrap();
    assert_eq!(set.enabled().count(), 1);
}

#[test]
fn an_unknown_plugin_block_is_refused() {
    let plugins = arced(vec![TestPlugin::new("core")]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"seats": {}}"#),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(error.problem().contains("no plugin"), "{error}");
    assert!(error.hint().contains("core"), "{error}");
}

#[test]
fn plugin_ids_cannot_collide_with_current_planned_or_legacy_roots() {
    for id in [
        "model",
        "permissions",
        "session",
        "theme",
        "prompt",
        "executor",
        "keybinds",
        "plugin",
        "plugins",
    ] {
        let plugins = arced(vec![TestPlugin::new(id)]);
        let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
        assert!(
            error
                .problem()
                .contains("collides with a reserved core config key"),
            "{id}: {error}"
        );
    }

    for id in ["tui", "sandbox"] {
        drive(PluginSet::load(
            &arced(vec![TestPlugin::new(id)]),
            &settings("{}"),
            &[],
            "servo",
        ))
        .unwrap_or_else(|error| panic!("`{id}` is a documented shared-root exception: {error}"));
    }
}

#[test]
fn host_tui_settings_are_refused_when_the_tui_plugin_is_absent() {
    let plugins = arced(vec![TestPlugin::new("core")]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"tui": {"disabled": true, "bash_verbosity": "command"}}"#),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error
            .problem()
            .contains("no plugin in this build is named tui"),
        "{error}"
    );

    let with_tui = arced(vec![TestPlugin::new("core"), TestPlugin::new("tui")]);
    drive(PluginSet::load(
        &with_tui,
        &settings(r#"{"tui": {"disabled": true, "hook_timeout_s": 5}}"#),
        &[],
        "servo",
    ))
    .expect("a build that links tui owns the host settings");
}

#[test]
fn host_sandbox_settings_are_refused_when_the_sandbox_plugin_is_absent() {
    let plugins = arced(vec![TestPlugin::new("core")]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"sandbox": {"disabled": true, "mode": "none"}}"#),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error
            .problem()
            .contains("no plugin in this build is named sandbox"),
        "{error}"
    );

    let with_sandbox = arced(vec![TestPlugin::new("core"), TestPlugin::new("sandbox")]);
    drive(PluginSet::load(
        &with_sandbox,
        &settings(r#"{"sandbox": {"disabled": true, "mode": "none"}}"#),
        &[],
        "servo",
    ))
    .expect("a build that links sandbox owns the host settings without receiving policy keys");
}

#[test]
fn an_empty_build_names_no_plugins_to_configure() {
    let error = drive(PluginSet::load(
        &[],
        &settings(r#"{"seats": {}}"#),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error.hint().contains("plugins in this build: none"),
        "{error}"
    );
}

#[test]
fn a_malformed_id_is_refused() {
    let plugins = arced(vec![TestPlugin::new("Bad_Id")]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("not a usable plugin id"),
        "{error}"
    );
}

#[test]
fn two_plugins_with_one_id_are_refused() {
    let plugins = arced(vec![TestPlugin::new("jobs"), TestPlugin::new("jobs")]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(error.problem().contains("named jobs"), "{error}");
    assert_eq!(
        error.hint(),
        "a plugin id is how the config and the log name a plugin, so it has to be unique; this is a bug in the build"
    );
}

#[test]
fn a_plugin_from_another_api_major_is_refused() {
    let mut newer = TestPlugin::new("jobs");
    newer.manifest.api_version = API_VERSION + 1;
    let error = drive(PluginSet::load(
        &arced(vec![newer]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error.problem().contains("targets servo-agent-plugin-sdk")
            && error.problem().contains("newer than this servo"),
        "{error}"
    );
    assert!(error.hint().contains("upgrade servo"), "{error}");

    let mut older = TestPlugin::new("jobs");
    older.manifest.api_version = MIN_API_VERSION - 1;
    let error = drive(PluginSet::load(
        &arced(vec![older]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error.problem().contains("targets servo-agent-plugin-sdk")
            && error.problem().contains("requires at least"),
        "{error}"
    );
    assert!(error.hint().contains("rebuild the plugin"), "{error}");
}

#[test]
fn a_register_failure_names_the_plugin() {
    let plugins = arced(vec![TestPlugin::new("jobs").failing()]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("jobs plugin could not register"),
        "{error}"
    );
    assert!(error.hint().contains("jobs entry"), "{error}");
}

#[test]
fn two_plugins_cannot_install_one_command_name() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("job", "run a command"),
        TestPlugin::new("shell").with_command("job", "wait for one"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert_eq!(
        error.problem(),
        "the jobs and shell plugins both install a command named job"
    );
    assert!(error.hint().contains("has to be unique"), "{error}");
}

#[test]
fn a_command_cannot_take_the_harness_own_name() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("servo", "be the harness"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert_eq!(
        error.problem(),
        "the jobs plugin installs a command named servo, which the harness answers to \
             itself"
    );
    assert!(
        error.hint().contains("where the harness binary is"),
        "{error}"
    );
}

/// A downstream binary has its own name, and a command taking that name would
/// be read as starting the CLI instead of running.
#[test]
fn a_command_cannot_take_a_downstream_programs_own_name() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("servo-fixture", "be the test binary"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo-fixture",
    ))
    .unwrap_err();
    assert_eq!(
        error.problem(),
        "the jobs plugin installs a command named servo-fixture, which the harness answers \
             to itself"
    );
    assert!(
        error
            .hint()
            .contains("harness binary is named servo-fixture"),
        "{error}"
    );
    assert!(error.hint().contains("start the CLI"), "{error}");
}

/// Every `bash` call is looked up on the `PATH` that has the shims on it, so a
/// command called `bash` would make the harness run itself.
#[test]
fn a_command_cannot_be_named_bash() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("bash", "run a shell"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert!(error.problem().contains("named bash"), "{error}");
    assert!(error.hint().contains("looked up by name"), "{error}");
}

/// A builtin resolves before `PATH`, so the shim is installed and never reached:
/// worth saying, since the command looks installed and does not run.
/// A keyword is not a builtin: `if` never reaches a lookup at all, so the
/// warning has to name the reason the call does not arrive.
#[test]
fn a_command_named_after_a_shell_keyword_warns() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("if", "branch on a condition"),
    ]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .expect("a warning only");
    assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
    assert!(
        set.warnings()[0].message.contains("shell keyword"),
        "{:?}",
        set.warnings()
    );
    assert!(
        set.warnings()[0].message.contains("never reaches the shim"),
        "{:?}",
        set.warnings()
    );
}

#[test]
fn a_command_named_after_a_shell_builtin_warns() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("printf", "print something"),
    ]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .expect("a warning only");
    assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
    assert!(
        set.warnings()[0].message.contains("shell builtin"),
        "{:?}",
        set.warnings()
    );
    assert!(
        set.warnings()[0].message.contains("printf"),
        "{:?}",
        set.warnings()
    );
}

#[test]
fn a_command_name_path_cannot_hold_fails_the_load() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_command("Job_List", "run a command"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert_eq!(
        error.problem(),
        "the jobs plugin installs a command named Job_List, which is not a shape PATH \
             can hold"
    );
}

#[test]
fn a_status_id_follows_the_command_shape_and_fails_the_load() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs").with_status("Wait_Now"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert_eq!(
        error.problem(),
        "the jobs plugin installs a status identified as Wait_Now, which is not a shape a \
             status id can take"
    );
    assert!(
        error.hint().contains("a status id is lower case letters"),
        "{error}"
    );
}

#[test]
fn one_plugin_cannot_install_the_same_status_twice() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs")
            .with_status("waiting")
            .with_status("waiting"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert_eq!(
        error.problem(),
        "the jobs plugin installs the waiting status twice"
    );
    assert!(
        error.hint().contains("unique id inside the plugin"),
        "{error}"
    );
}

#[test]
fn two_plugins_may_each_report_a_status_with_the_same_id() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs")
            .with_priority(5)
            .with_status("waiting"),
        TestPlugin::new("shell")
            .with_priority(-5)
            .with_status("waiting"),
    ]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap();
    let statuses = set.contributions().statuses();
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0].plugin(), "jobs");
    assert_eq!(statuses[0].priority(), 5);
    assert_eq!(statuses[1].plugin(), "shell");
    assert_eq!(statuses[1].priority(), -5);
}

#[test]
fn a_command_over_the_summary_limit_warns_instead_of_failing() {
    let summary = "word ".repeat(SUMMARY_MAX_WORDS + 1);
    let summary: &'static str = Box::leak(summary.trim_end().to_owned().into_boxed_str());
    let plugins = arced(vec![TestPlugin::new("jobs").with_command("job", summary)]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo"))
        .expect("a warning is not a failure");
    assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
    assert!(
        set.warnings()[0].message.contains("over the 60"),
        "{:?}",
        set.warnings()
    );
    assert!(
        set.warnings()[0].message.contains("job"),
        "{:?}",
        set.warnings()
    );
}

#[test]
fn a_command_with_no_summary_warns() {
    let plugins = arced(vec![TestPlugin::new("jobs").with_command("job", "  ")]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
    assert!(
        set.warnings()[0]
            .message
            .contains("job command has no summary"),
        "{:?}",
        set.warnings()
    );
}

#[test]
fn a_wrapped_summary_is_one_index_line() {
    let plugins = arced(vec![
        TestPlugin::new("jobs").with_command("job", "run\n  a  command\tin the background"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(set.index()[0].summary, "run a command in the background");
}

/// A command that something else tells the model about is still there to run.
#[test]
fn an_unlisted_command_is_in_no_index() {
    let plugins = arced(vec![
        TestPlugin::new("jobs").with_command("job", "run it"),
        TestPlugin::new("quiet").with_command("hush", "say nothing"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    let names: Vec<String> = set.index().into_iter().map(|entry| entry.name).collect();
    assert_eq!(names, ["job"]);
    assert_eq!(set.contributions().commands().len(), 2);
}

/// Only a session that hosts it, for what it was opened for, lists it.
#[test]
fn a_command_with_a_purpose_is_only_in_the_index_of_a_session_that_hosts_it() {
    let plugins = arced(vec![
        TestPlugin::new("jobs").with_command("job", "run it"),
        TestPlugin::new("reviews").with_command("reword", "say it anew"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    let names = |index: Vec<IndexEntry>| -> Vec<String> {
        index.into_iter().map(|entry| entry.name).collect()
    };
    assert_eq!(names(set.index()), ["job"]);
    let hosted = ["job".to_owned(), "reword".to_owned()];
    assert_eq!(names(set.index_of(true, &hosted)).len(), 2);
    assert_eq!(names(set.index_of(true, &hosted[1..])), ["reword"]);
}

#[test]
fn a_summary_at_the_limit_is_accepted() {
    let summary = "word ".repeat(SUMMARY_MAX_WORDS);
    let summary: &'static str = Box::leak(summary.trim_end().to_owned().into_boxed_str());
    let plugins = arced(vec![TestPlugin::new("jobs").with_command("job", summary)]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert!(set.warnings().is_empty(), "{:?}", set.warnings());
}

#[test]
fn the_index_orders_by_plugin_priority_then_name() {
    let plugins = arced(vec![
        TestPlugin::new("core"),
        TestPlugin::new("jobs")
            .with_priority(10)
            .with_command("job", "background work"),
        TestPlugin::new("shell")
            .with_priority(10)
            .with_command("watch", "follow a session")
            .with_command("attach", "join one"),
        TestPlugin::new("agents")
            .with_priority(-10)
            .with_command("sessions", "list sessions"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    let index = set.index();
    let names: Vec<&str> = index.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        names,
        ["sessions", "attach", "job", "watch"],
        "lowest priority first, then names within one priority"
    );
}

#[test]
fn the_core_plugin_registers_the_base_prompt() {
    let set = drive(PluginSet::load(
        &arced(vec![TestPlugin::new("core")]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap();
    assert!(set.contributions().prompts().is_empty());

    let mut registry = Registry::new("core");
    drive(CorePlugin.register(&mut registry, &PluginConfig::new(Map::new()))).unwrap();
    assert_eq!(
        registry.into_contributions().prompts()[0].item().id(),
        "base"
    );
}

#[test]
fn the_reserved_keys_do_not_reach_the_plugin() {
    let plugins = vec![Arc::new(StrictPlugin) as Arc<dyn Plugin>];
    drive(PluginSet::load(
        &plugins,
        &settings(r#"{"jobs": {"disabled": false, "hook_timeout_s": 5, "mine": 7}}"#),
        &[],
        "servo",
    ))
    .expect("the keys core reserved are not the plugin's to parse");
}

#[test]
fn a_required_plugin_is_reported_off_before_anything_registers() {
    // `bad` is first in the list and its `register` fails, so a load that
    // registered as it decided would report that instead of the real problem:
    // this config turns off a plugin the build cannot run without.
    let plugins = arced(vec![
        TestPlugin::new("bad").failing(),
        TestPlugin::new("core"),
    ]);
    let error = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"core": {"disabled": true}}"#),
        &["core"],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error.problem().contains("core plugin cannot be disabled"),
        "{error}"
    );
}

#[test]
fn a_plugin_with_no_settings_refuses_a_table() {
    let plugins = vec![Arc::new(CorePlugin) as Arc<dyn Plugin>];
    let error = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"core": {"disabeld": true}}"#),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        error.problem().contains("core plugin could not register"),
        "{error}"
    );
    assert!(
        error
            .problem()
            .contains("takes none, but was given disabeld"),
        "{error}"
    );
    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo"))
        .expect("no settings is the normal case");
}

#[test]
fn a_secret_store_and_redactor_are_exposed_from_the_enabled_set() {
    let plugins = arced(vec![TestPlugin::new("core").with_store().with_redactor()]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");
    assert_eq!(set.secret_store().expect("store").id(), "test-store");
    assert_eq!(set.redactor().expect("redactor").id(), "test-redactor");
}

#[test]
fn the_host_boundary_consumes_a_contributed_redactor_and_store() {
    let plugins = arced(vec![TestPlugin::new("core").with_store().with_redactor()]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");
    let boundary = set.redaction();
    assert!(boundary.is_active());
    assert_eq!(
        boundary.redact_text("stored-secret and pattern-secret"),
        "[redacted] and [redacted]\n[redacted 2 secret(s)]"
    );
}

#[test]
fn a_boundary_with_no_contributed_redactor_is_inert() {
    let plugins = arced(vec![TestPlugin::new("core")]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");
    let boundary = set.redaction();
    assert!(!boundary.is_active());
    assert_eq!(boundary.redact_text("anything at all"), "anything at all");
}

#[tokio::test]
async fn the_boundary_uses_only_already_resolved_store_values() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MutableStore {
        values: Mutex<BTreeMap<String, String>>,
        gets: AtomicUsize,
        lists: AtomicUsize,
        known_reads: AtomicUsize,
    }

    impl MutableStore {
        fn new() -> Self {
            Self {
                values: Mutex::new(BTreeMap::new()),
                gets: AtomicUsize::new(0),
                lists: AtomicUsize::new(0),
                known_reads: AtomicUsize::new(0),
            }
        }
    }

    impl SecretStore for MutableStore {
        fn id(&self) -> &'static str {
            "mutable"
        }

        fn get(&self, name: &str) -> Result<Option<SecretValue>> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .values
                .lock()
                .expect("no test poisons the lock")
                .get(name)
                .map(|value| SecretValue::new(value.clone())))
        }

        fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
            self.values
                .lock()
                .expect("no test poisons the lock")
                .insert(name.to_owned(), value.expose_secret().to_owned());
            Ok(())
        }

        fn remove(&self, name: &str) -> Result<bool> {
            Ok(self
                .values
                .lock()
                .expect("no test poisons the lock")
                .remove(name)
                .is_some())
        }

        fn list(&self) -> Result<Vec<SecretEntry>> {
            self.lists.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .values
                .lock()
                .expect("no test poisons the lock")
                .keys()
                .map(|name| SecretEntry::new(name.clone()))
                .collect())
        }

        fn known_values(&self) -> Vec<String> {
            self.known_reads.fetch_add(1, Ordering::SeqCst);
            self.values
                .lock()
                .expect("no test poisons the lock")
                .values()
                .cloned()
                .collect()
        }
    }

    let store = Arc::new(MutableStore::new());
    let boundary = RedactionBoundary::new(
        Some(Arc::new(TestRedactor)),
        Some(Arc::clone(&store) as Arc<dyn SecretStore>),
    );
    assert_eq!(boundary.redact_text("later-secret"), "later-secret");

    store
        .set("late", &SecretValue::new("later-secret"))
        .expect("the store accepts a value");
    let known_reads = store.known_reads.load(Ordering::SeqCst);
    boundary.refresh().await;
    assert_eq!(
        store.known_reads.load(Ordering::SeqCst),
        known_reads,
        "refresh is a compatibility no-op"
    );
    assert_eq!(
        boundary.redact_text("later-secret"),
        "[redacted]\n[redacted 1 secret(s)]"
    );

    store.remove("late").expect("the store removes it");
    assert_eq!(boundary.redact_text("later-secret"), "later-secret");
    assert_eq!(store.gets.load(Ordering::SeqCst), 0);
    assert_eq!(store.lists.load(Ordering::SeqCst), 0);
}

#[test]
fn a_child_boundary_inherits_the_parent_resolved_values() {
    let parent = RedactionBoundary::new(
        Some(Arc::new(TestRedactor)),
        Some(Arc::new(TestStore) as Arc<dyn SecretStore>),
    )
    .with_seeds(["seed-secret"]);
    let child = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    child.add_known_values_from(&parent);
    assert_eq!(
        child.redact_text("stored-secret and seed-secret"),
        "[redacted] and [redacted]\n[redacted 2 secret(s)]"
    );
}

#[test]
fn joining_a_family_updates_handles_built_before_reload_or_child_start() {
    let parent = RedactionBoundary::new(
        Some(Arc::new(TestRedactor)),
        Some(Arc::new(TestStore) as Arc<dyn SecretStore>),
    )
    .with_seeds(["parent-seed"]);
    parent.withhold(["PARENT_KEY"]);
    let telemetry = parent.clone();
    let log = parent.clone();

    let reloaded = RedactionBoundary::new(
        Some(Arc::new(TestRedactor)),
        Some(Arc::new(TestStore) as Arc<dyn SecretStore>),
    )
    .with_seeds(["reload-seed"]);
    reloaded.withhold(["RELOAD_KEY"]);
    let executor = reloaded.clone();
    reloaded.inherit_from(&parent);

    reloaded.add_seeds(["resolved-after-join"]);

    assert_eq!(
        telemetry.redact_text("parent-seed reload-seed resolved-after-join"),
        "[redacted] [redacted] [redacted]\n[redacted 3 secret(s)]"
    );
    assert_eq!(
        log.redact_text("reload-seed"),
        "[redacted]\n[redacted 1 secret(s)]"
    );
    assert_eq!(
        executor.redact_text("parent-seed"),
        "[redacted]\n[redacted 1 secret(s)]"
    );
    let both = vec!["PARENT_KEY".to_owned(), "RELOAD_KEY".to_owned()];
    assert_eq!(parent.withheld(), both);
    assert_eq!(reloaded.withheld(), both);
    assert_eq!(telemetry.withheld(), both);
    assert_eq!(executor.withheld(), both);
}

#[test]
fn a_store_failure_falls_back_to_the_redactor_patterns() {
    struct FailingStore;
    impl SecretStore for FailingStore {
        fn id(&self) -> &'static str {
            "failing"
        }
        fn get(&self, _: &str) -> Result<Option<SecretValue>> {
            Err(Error::Other("store unavailable".to_owned()))
        }
        fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
            Err(Error::Other("store unavailable".to_owned()))
        }
        fn remove(&self, _: &str) -> Result<bool> {
            Err(Error::Other("store unavailable".to_owned()))
        }
        fn list(&self) -> Result<Vec<SecretEntry>> {
            Err(Error::Other("store unavailable".to_owned()))
        }
    }

    let boundary =
        RedactionBoundary::new(Some(Arc::new(TestRedactor)), Some(Arc::new(FailingStore)));
    assert_eq!(
        boundary.redact_text("pattern-secret"),
        "[redacted]\n[redacted 1 secret(s)]"
    );
}

#[test]
fn json_arguments_keep_key_context_for_every_string_value() {
    struct NamedRedactor;
    impl Redactor for NamedRedactor {
        fn id(&self) -> &'static str {
            "named"
        }

        fn redact(&self, text: &str, _known: &[String]) -> Redaction {
            if text.contains("password") && text.contains("hunterhunter2") {
                Redaction::new(text.replace("hunterhunter2", "[redacted]"), 1)
            } else {
                Redaction::unchanged(text)
            }
        }
    }

    let boundary = RedactionBoundary::new(Some(Arc::new(NamedRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut arguments =
        r#"{"command":"password","password":"hunterhunter2","other":42,"nested":{"note":"keep"}}"#
            .to_owned();
    assert!(pass.arguments(&mut arguments));
    assert_eq!(
        arguments,
        r#"{"command":"password","password":"[redacted]","other":42,"nested":{"note":"keep"}}"#
    );
    serde_json::from_str::<serde_json::Value>(&arguments).expect("valid JSON");
}

#[test]
fn redacting_an_error_preserves_its_status_and_retry_metadata() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let error = boundary.redact_error(Error::Status {
        status: 429,
        message: "rate limited with pattern-secret".to_owned(),
        retry_after_ms: Some(1500),
        api_error: Some(Box::new(api_error(Some("rate_limit_error"), None, None))),
    });
    match error {
        Error::Status {
            status,
            message,
            retry_after_ms,
            api_error,
        } => {
            let api_error = api_error.expect("the envelope is kept");
            assert_eq!(api_error.kind.as_deref(), Some("rate_limit_error"));
            assert_eq!(api_error.code, None);
            assert_eq!(api_error.param, None);
            assert_eq!(status, 429);
            assert_eq!(retry_after_ms, Some(1500));
            assert!(!message.contains("pattern-secret"), "{message}");
            assert!(message.contains("[redacted]"), "{message}");
        }
        other => panic!("expected status error, got {other:?}"),
    }
}

#[test]
fn json_arguments_are_redacted_without_touching_keys_or_invalidating_the_document() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut arguments = r#"{"command":"echo pattern-secret","description":"keep"}"#.to_owned();
    assert!(pass.arguments(&mut arguments));
    assert_eq!(
        arguments,
        r#"{"command":"echo [redacted]","description":"keep"}"#
    );
    let mut malformed = r#"{"command":"pattern-secret""#.to_owned();
    assert!(pass.arguments(&mut malformed));
    assert!(!malformed.contains("pattern-secret"));
}

#[test]
fn a_developer_message_is_redacted_by_the_host_boundary() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut message = Message::developer("job settled with pattern-secret");
    assert!(pass.message(&mut message));
    let text = message.text();
    assert!(text.contains("job settled with [redacted]"), "{text}");
    assert!(!text.contains("pattern-secret"), "{text}");
}

/// An answer an agent gave is text from elsewhere like any other, so a secret in
/// it is scrubbed before it is stored or sent.
#[test]
fn what_agents_answered_is_redacted_by_the_host_boundary() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut message = Message::report("the key was pattern-secret");
    assert!(pass.message(&mut message));
    let text = message.text();
    assert!(text.contains("the key was [redacted]"), "{text}");
    assert!(!text.contains("pattern-secret"), "{text}");
}

#[test]
fn text_from_elsewhere_and_its_name_are_redacted_by_the_host_boundary() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let words = |text: &str| ContentPart::Text {
        text: text.to_owned(),
    };
    let mut message = Message::outside("pattern-secret", vec![words("it is pattern-secret")]);
    assert!(pass.message(&mut message));
    assert_eq!(
        message,
        Message::outside(
            "[redacted]",
            vec![words("it is [redacted]\n[redacted 1 secret(s)]")]
        )
    );
}

#[test]
fn two_plugins_cannot_install_one_secret_store() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_store(),
        TestPlugin::new("jobs").with_store(),
    ]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error
            .problem()
            .contains("the core and jobs plugins both install a secret store"),
        "{error}"
    );
}

#[test]
fn two_plugins_cannot_install_one_redactor() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_redactor(),
        TestPlugin::new("jobs").with_redactor(),
    ]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error
            .problem()
            .contains("the core and jobs plugins both install a redactor"),
        "{error}"
    );
}

#[test]
fn a_disabled_plugin_contributes_no_secret_store() {
    let plugins = arced(vec![TestPlugin::new("core").with_store()]);
    let set = drive(PluginSet::load(
        &plugins,
        &settings(r#"{"core": {"disabled": true}}"#),
        &[],
        "servo",
    ))
    .expect("loads without core");
    assert!(set.secret_store().is_none());
}

/// What a plugin saw while it registered, and kept for after.
#[derive(Default)]
struct Seen {
    settings: std::sync::Mutex<Option<Map<String, Value>>>,
    layers: std::sync::Mutex<Vec<SettingsLayer>>,
    kept: std::sync::Mutex<Option<SecretsHandle>>,
    store_while_registering: std::sync::Mutex<Option<bool>>,
}

impl Seen {
    fn settings(&self) -> Map<String, Value> {
        self.settings
            .lock()
            .unwrap()
            .clone()
            .expect("the plugin registered")
    }

    fn layers(&self) -> Vec<SettingsLayer> {
        self.layers.lock().unwrap().clone()
    }

    fn kept(&self) -> SecretsHandle {
        self.kept
            .lock()
            .unwrap()
            .clone()
            .expect("the plugin registered")
    }
}

/// A plugin that writes down what the host handed it, the way one that reads a
/// stored credential later has to keep the handle from `register`.
struct Watcher {
    id: &'static str,
    seen: Arc<Seen>,
}

impl Watcher {
    fn new(id: &'static str) -> (Self, Arc<Seen>) {
        let seen = Arc::new(Seen::default());
        (
            Self {
                id,
                seen: Arc::clone(&seen),
            },
            seen,
        )
    }
}

#[async_trait]
impl Plugin for Watcher {
    fn manifest(&self) -> Manifest {
        Manifest::new(self.id, "0.0.1", "a plugin that watches what it is given")
    }

    async fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        *self.seen.settings.lock().unwrap() = Some(config.settings().clone());
        *self.seen.layers.lock().unwrap() = config
            .extension::<Vec<SettingsLayer>>()
            .cloned()
            .unwrap_or_default();
        let handle = config.host().secrets();
        *self.seen.store_while_registering.lock().unwrap() = Some(handle.store().is_some());
        *self.seen.kept.lock().unwrap() = Some(handle);
        Ok(())
    }
}

fn watcher(id: &'static str) -> (Arc<dyn Plugin>, Arc<Seen>) {
    let (plugin, seen) = Watcher::new(id);
    (Arc::new(plugin), seen)
}

fn test_plugin(plugin: TestPlugin) -> Arc<dyn Plugin> {
    Arc::new(plugin)
}

/// The case the handle exists for: the plugin that reads secrets registers
/// before the plugin that owns the store, and still ends up able to read them.
#[test]
fn a_plugin_registered_before_the_store_reaches_it_through_its_handle_afterwards() {
    let (mcp, seen) = watcher("mcp");
    let plugins = vec![mcp, test_plugin(TestPlugin::new("core").with_store())];

    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");

    assert_eq!(
        *seen.store_while_registering.lock().unwrap(),
        Some(false),
        "nothing is behind the handle while the set is still registering"
    );
    let store = seen
        .kept()
        .store()
        .expect("the host filled the handle after registration");
    assert_eq!(store.id(), "test-store");
    assert_eq!(
        store
            .get("known")
            .unwrap()
            .expect("the entry exists")
            .expose_secret(),
        "stored-secret",
        "it is the contributed store, not a stand-in"
    );
}

#[test]
fn a_build_without_a_secret_store_leaves_every_handle_empty() {
    let (first, first_seen) = watcher("mcp");
    let (second, second_seen) = watcher("other_mcp");
    let plugins = vec![first, second, test_plugin(TestPlugin::new("core"))];

    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");

    assert!(first_seen.kept().store().is_none());
    assert!(second_seen.kept().store().is_none());
}

#[test]
fn a_disabled_secrets_plugin_gives_the_handle_no_store() {
    let (mcp, seen) = watcher("mcp");
    let plugins = vec![mcp, test_plugin(TestPlugin::new("core").with_store())];

    drive(PluginSet::load(
        &plugins,
        &settings(r#"{"core": {"disabled": true}}"#),
        &[],
        "servo",
    ))
    .expect("loads without core");

    assert!(
        seen.kept().store().is_none(),
        "a plugin that is off contributes no store, so there is none to read"
    );
}

#[test]
fn every_registered_plugin_is_handed_the_same_handle() {
    let (first, first_seen) = watcher("mcp");
    let (second, second_seen) = watcher("other_mcp");
    let plugins = vec![
        test_plugin(TestPlugin::new("core").with_store()),
        first,
        second,
    ];

    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");

    // Registered after the store's plugin, so they could have seen it already:
    // the handle is still empty then, because it is filled after all of them.
    assert_eq!(
        *first_seen.store_while_registering.lock().unwrap(),
        Some(false)
    );
    assert_eq!(
        *second_seen.store_while_registering.lock().unwrap(),
        Some(false)
    );
    assert_eq!(first_seen.kept().store().unwrap().id(), "test-store");
    assert_eq!(second_seen.kept().store().unwrap().id(), "test-store");
}

/// A reload builds a new set, and the old set's plugins keep the old handle:
/// what a session was built with is not changed by the next load.
#[test]
fn each_load_gets_its_own_handle() {
    let (first, first_seen) = watcher("mcp");
    drive(PluginSet::load(
        &[first, test_plugin(TestPlugin::new("core").with_store())],
        &settings("{}"),
        &[],
        "servo",
    ))
    .expect("the first load");
    let (second, second_seen) = watcher("mcp");
    drive(PluginSet::load(
        &[second, test_plugin(TestPlugin::new("core").with_store())],
        &settings(r#"{"core": {"disabled": true}}"#),
        &[],
        "servo",
    ))
    .expect("the second load");

    assert!(
        first_seen.kept().store().is_some(),
        "the first set keeps its store"
    );
    assert!(
        second_seen.kept().store().is_none(),
        "the second set has none"
    );
}

/// A load that is refused is a set nobody runs, so its handle is never filled.
#[test]
fn a_load_that_is_refused_never_fills_the_handle() {
    let (mcp, seen) = watcher("mcp");
    let plugins = vec![
        mcp,
        test_plugin(TestPlugin::new("core").with_store()),
        test_plugin(TestPlugin::new("jobs").with_store()),
    ];

    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();

    assert!(
        error.problem().contains("both install a secret store"),
        "{error}"
    );
    assert!(seen.kept().store().is_none());
}

#[test]
fn a_plugin_sees_its_layers_and_never_the_hosts_layers_key() {
    let (mcp, seen) = watcher("mcp");
    let entries = settings(
        r#"{"mcp": {
                "mode": "fast",
                "disabled": false,
                "hook_timeout_s": 3,
                "$layers": [
                    {"scope": "user", "file": "/home/u/.servo/config.json",
                     "settings": {"mode": "slow", "disabled": false, "hook_timeout_s": 9,
                                  "command": "x", "args": ["y"], "kept": 1}},
                    {"scope": "project", "file": "/repo/.servo.json",
                     "settings": {"mode": "fast"}}
                ]
            }}"#,
    );

    drive(PluginSet::load(&[mcp], &entries, &[], "servo")).expect("loads");

    assert_eq!(
        Value::Object(seen.settings()),
        json!({"mode": "fast"}),
        "the merged block lost the host's reserved keys and the layers"
    );
    assert_eq!(
        seen.layers(),
        vec![
            SettingsLayer::new(
                ConfigScope::User,
                "/home/u/.servo/config.json",
                json!({"mode": "slow", "kept": 1})
                    .as_object()
                    .cloned()
                    .unwrap()
            ),
            SettingsLayer::new(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({"mode": "fast"}).as_object().cloned().unwrap()
            ),
        ],
        "each layer lost the reserved keys too, and kept its own order"
    );
}

#[test]
fn a_plugin_with_no_layers_key_or_no_block_gets_no_layers() {
    let (mcp, seen) = watcher("mcp");
    drive(PluginSet::load(
        &[mcp],
        &settings(r#"{"mcp": {"mode": "fast"}}"#),
        &[],
        "servo",
    ))
    .expect("loads");
    assert!(seen.layers().is_empty());
    assert_eq!(Value::Object(seen.settings()), json!({"mode": "fast"}));

    let (bare, bare_seen) = watcher("mcp");
    drive(PluginSet::load(&[bare], &settings("{}"), &[], "servo")).expect("loads");
    assert!(bare_seen.layers().is_empty());
    assert!(bare_seen.settings().is_empty());
}

#[test]
fn layers_that_are_not_an_array_are_ignored() {
    for layers in ["\"forged\"", "5", "null", "{\"scope\": \"user\"}"] {
        let (mcp, seen) = watcher("mcp");
        let entries = settings(&format!(r#"{{"mcp": {{"mode": 1, "$layers": {layers}}}}}"#));

        drive(PluginSet::load(&[mcp], &entries, &[], "servo")).expect("loads");

        assert!(seen.layers().is_empty(), "{layers}");
        assert_eq!(
            Value::Object(seen.settings()),
            json!({"mode": 1}),
            "{layers}"
        );
    }
}

/// A layer the host did not write well is skipped alone: the ones around it
/// still arrive, in order.
#[test]
fn a_malformed_layer_is_skipped_and_the_others_are_kept() {
    let (mcp, seen) = watcher("mcp");
    let entries = settings(
        r#"{"mcp": {"$layers": [
                {"scope": "global", "file": "/a", "settings": {"x": 1}},
                {"scope": "user", "file": "/b", "settings": {"x": 2}},
                {"file": "/c", "settings": {"x": 3}},
                {"scope": "project", "settings": {"x": 4}},
                {"scope": "project", "file": 5, "settings": {"x": 5}},
                {"scope": "project", "file": "/f"},
                {"scope": "project", "file": "/g", "settings": [1]},
                {"scope": 7, "file": "/h", "settings": {"x": 8}},
                "not an object",
                null,
                {"scope": "project", "file": "/i", "settings": {}}
            ]}}"#,
    );

    drive(PluginSet::load(&[mcp], &entries, &[], "servo")).expect("loads");

    let kept: Vec<(ConfigScope, String)> = seen
        .layers()
        .iter()
        .map(|layer| (layer.scope, layer.file.display().to_string()))
        .collect();
    assert_eq!(
        kept,
        vec![
            (ConfigScope::User, "/b".to_owned()),
            (ConfigScope::Project, "/i".to_owned())
        ]
    );
    assert!(
        seen.layers()[1].settings.is_empty(),
        "an empty block is still a layer"
    );
}

/// A configuration file to the plugin that reads it: what `load_sandbox_config`
/// embeds is what `register` is handed, as scopes and files, by way of the real
/// loader rather than hand-built layers.
#[test]
fn a_forged_layers_key_inside_a_layer_is_stripped_like_the_reserved_keys() {
    let layers = json!([{
        "scope": "user",
        "file": "/home/me/config.json",
        "settings": { "keep": 1, "$layers": "forged", "disabled": true }
    }]);

    let parsed = settings_layers(&layers);

    assert_eq!(parsed.len(), 1);
    assert_eq!(
        Value::Object(parsed[0].settings.clone()),
        json!({ "keep": 1 })
    );
}

#[test]
fn a_plugin_is_handed_the_layers_of_the_files_that_were_really_read() {
    use crate::config::{Sources, load_sandbox_config};
    use crate::trust::{ProjectContent, TRUST_FILE, TrustStore};

    let dir = tempfile::tempdir().expect("temp dir");
    let user = dir.path().join("home/config.json");
    let project = dir.path().join(".servo.json");
    std::fs::create_dir_all(dir.path().join("home")).unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    std::fs::write(
        &user,
        r#"{"mcp": {"servers": {"a": {"url": "user"}}, "disabled": false}}"#,
    )
    .unwrap();
    std::fs::write(
        &project,
        r#"{"mcp": {"servers": {"a": {"url": "project"}, "b": {"url": "b"}}}}"#,
    )
    .unwrap();
    TrustStore::at(dir.path().join("servo-home").join(TRUST_FILE))
        .grant(&ProjectContent::resolve(dir.path()).expect("content"))
        .expect("grant");
    let sources = Sources::new(dir.path()).with_user_config(&user).with_env(
        "SERVO_HOME",
        dir.path().join("servo-home").to_str().expect("utf8"),
    );
    let setup = load_sandbox_config(&sources).expect("the config loads");
    let (mcp, seen) = watcher("mcp");

    drive(PluginSet::load(&[mcp], &setup.plugins, &[], "servo")).expect("loads");

    assert_eq!(
        Value::Object(seen.settings()),
        json!({"servers": {"a": {"url": "project"}, "b": {"url": "b"}}}),
        "the merged answer"
    );
    let layers = seen.layers();
    assert_eq!(layers.len(), 2);
    assert_eq!(
        (layers[0].scope, layers[0].file.clone()),
        (ConfigScope::User, user)
    );
    assert_eq!(
        Value::Object(layers[0].settings.clone()),
        json!({"servers": {"a": {"url": "user"}}}),
        "the user's own words, without the host's `disabled`"
    );
    assert_eq!(
        (layers[1].scope, layers[1].file.clone()),
        (ConfigScope::Project, project)
    );
    assert_eq!(
        Value::Object(layers[1].settings.clone()),
        json!({"servers": {"a": {"url": "project"}, "b": {"url": "b"}}})
    );
}

#[test]
fn two_plugins_cannot_install_one_frontend_id() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_frontend("tui"),
        TestPlugin::new("jobs").with_frontend("tui"),
    ]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("both install a tui frontend"),
        "{error}"
    );
}

#[test]
fn a_frontend_id_has_to_be_one_the_config_can_name() {
    let plugins = arced(vec![TestPlugin::new("core").with_frontend("Tui")]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("not a shape the config can name"),
        "{error}"
    );
}

#[test]
fn a_slash_command_and_an_alias_are_one_namespace() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_slash("resume", &[]),
        TestPlugin::new("jobs").with_slash("continue", &["resume"]),
    ]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("/resume reaches a command"),
        "{error}"
    );
}

fn slash_names(set: &PluginSet) -> Vec<String> {
    set.contributions()
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name().to_owned())
        .collect()
}

#[test]
fn a_yielding_command_that_is_not_in_the_way_is_installed() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_slash("help", &[]),
        TestPlugin::new("skills").with_yielding_slash("review"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(slash_names(&set), ["help", "review"]);
    assert!(set.warnings().is_empty(), "{:?}", set.warnings());
}

#[test]
fn a_yielding_command_gives_way_to_a_name_and_says_so() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_slash("help", &[]),
        TestPlugin::new("skills")
            .with_yielding_slash("help")
            .with_yielding_slash("review"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo"))
        .expect("a yielded name is not a conflict");
    assert_eq!(slash_names(&set), ["help", "review"]);
    let said: Vec<_> = set
        .warnings()
        .iter()
        .map(|warning| warning.message.as_str())
        .collect();
    assert!(
        said.iter()
            .any(|line| line.contains("/help from the skills plugin yields to the core plugin")),
        "{said:?}"
    );
    assert!(
        set.warnings()
            .iter()
            .all(|warning| !warning.hint.is_empty())
    );
}

#[test]
fn a_yielding_command_gives_way_to_an_alias_too() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_slash("quit", &["q"]),
        TestPlugin::new("skills").with_yielding_slash("q"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(slash_names(&set), ["quit"]);
    assert!(
        set.warnings()
            .iter()
            .any(|warning| warning.message.contains("/q"))
    );
}

#[test]
fn a_yielding_command_does_not_win_when_it_registers_first() {
    let plugins = arced(vec![
        TestPlugin::new("skills").with_yielding_slash("help"),
        TestPlugin::new("core").with_slash("help", &[]),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(
        slash_names(&set),
        ["help"],
        "the command the build owns is the one that stays, whatever the load order"
    );
}

/// A skill is only typed by its name, and a workflow can be started in another way.
#[test]
fn a_command_that_yields_last_gives_way_to_one_that_yields() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_slash("help", &[]),
        TestPlugin::new("workflows")
            .with_slash_yielding_last("help")
            .with_slash_yielding_last("review")
            .with_slash_yielding_last("convert"),
        TestPlugin::new("skills").with_yielding_slash("review"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(slash_names(&set), ["help", "convert", "review"]);
    for said in [
        "/help from the workflows plugin yields to the core plugin",
        "/review from the workflows plugin yields to the skills plugin",
    ] {
        let mut warnings = set.warnings().iter();
        assert!(warnings.any(|it| it.message.contains(said)), "{said}");
    }
}

#[test]
fn two_commands_that_both_yield_are_still_a_conflict() {
    let plugins = arced(vec![
        TestPlugin::new("skills").with_yielding_slash("review"),
        TestPlugin::new("other").with_yielding_slash("review"),
    ]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("/review reaches a command"),
        "{error}"
    );
}

#[test]
fn two_commands_that_do_not_yield_are_still_a_conflict() {
    let plugins = arced(vec![
        TestPlugin::new("core").with_slash("help", &[]),
        TestPlugin::new("jobs").with_slash("help", &[]),
    ]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("/help reaches a command"),
        "{error}"
    );
}

#[test]
fn a_plugin_warning_is_reported_with_its_plugin_named() {
    let plugins = arced(vec![
        TestPlugin::new("skills").with_warning("skipped `/tmp/x`: no description"),
    ]);
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(
        set.warnings()
            .iter()
            .map(|warning| (warning.message.as_str(), warning.hint.as_str()))
            .collect::<Vec<_>>(),
        [(
            "skills plugin: skipped `/tmp/x`: no description",
            "test hint"
        )]
    );
}

/// A plugin that keeps the context it was registered with, so a test can see
/// what the host handed it.
struct Spy(Arc<std::sync::Mutex<Vec<HostContext>>>);

#[async_trait]
impl Plugin for Spy {
    fn manifest(&self) -> Manifest {
        Manifest::new("spy", "0.0.1", "records its host context")
    }

    async fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        self.0.lock().unwrap().push(config.host().clone());
        Ok(())
    }
}

#[test]
fn a_plugin_registers_with_the_context_the_set_was_built_for() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(Spy(Arc::clone(&seen)))];
    let host = HostContext::new()
        .with_cwd("/work/sub")
        .with_project("/work", true);
    drive(PluginSet::load_in(
        &plugins,
        &settings("{}"),
        &[],
        "servo",
        &host,
    ))
    .unwrap();
    drive(PluginSet::load_for_administration_in(
        &plugins,
        &settings("{}"),
        &[],
        "servo",
        &host,
    ))
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for context in seen.iter() {
        assert_eq!(context.cwd(), host.cwd());
        assert_eq!(context.project_root(), host.project_root());
        assert_eq!(context.project_trusted(), host.project_trusted());
        assert_eq!(context.home(), host.home());
        assert_eq!(context.servo_home(), host.servo_home());
        assert_eq!(context.approvals(), host.approvals());
        assert_eq!(context.build_info(), host.build_info());
        assert!(context.secrets().store().is_none());
    }
}

#[test]
fn a_plugin_config_is_the_block_without_the_hosts_keys_and_with_the_context() {
    let host = HostContext::new().with_cwd("/work");
    let config = plugin_config(
        &settings(r#"{"seats": {"disabled": false, "hook_timeout_s": 3, "rows": 4}}"#),
        "seats",
        &host,
    );
    assert_eq!(
        Value::Object(config.settings().clone()),
        serde_json::json!({ "rows": 4 })
    );
    assert_eq!(config.host(), &host);
}

#[test]
fn a_plugin_with_no_block_gets_empty_settings() {
    let config = plugin_config(&settings("{}"), "seats", &HostContext::default());
    assert!(config.settings().is_empty());
}

#[test]
fn a_set_loaded_without_a_context_gives_plugins_an_empty_one() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(Spy(Arc::clone(&seen)))];
    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].cwd(), None);
    assert_eq!(seen[0].project_root(), None);
    assert_eq!(seen[0].home(), None);
    assert_eq!(seen[0].servo_home(), None);
    assert!(seen[0].secrets().store().is_none());
}

#[test]
fn a_slash_command_can_carry_aliases_of_its_own() {
    let plugins = arced(vec![TestPlugin::new("core").with_slash("model", &["mode"])]);
    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo"))
        .expect("`/mode` collides with nothing");
}

#[test]
fn a_name_is_held_to_the_length_a_slash_can_carry() {
    let short = arced(vec![TestPlugin::new("core").with_slash("model", &["m"])]);
    drive(PluginSet::load(&short, &settings("{}"), &[], "servo"))
        .expect("`/m` is a spelling `/model` carries");

    let long = "mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm";
    assert_eq!(long.chars().count(), 32);
    let fits = arced(vec![TestPlugin::new("core").with_slash(long, &[])]);
    drive(PluginSet::load(&fits, &settings("{}"), &[], "servo")).expect("32 characters is a name");

    let too_long = arced(vec![
        TestPlugin::new("core").with_slash("mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm", &[]),
    ]);
    let error = drive(PluginSet::load(&too_long, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("cannot be typed as one"),
        "{error}"
    );
}

#[test]
fn a_slash_command_name_has_to_be_typeable() {
    let plugins = arced(vec![TestPlugin::new("core").with_slash("Resume", &[])]);
    let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
    assert!(
        error.problem().contains("cannot be typed as one"),
        "{error}"
    );
}

#[test]
fn the_core_plugin_is_the_loop_and_cannot_guess_at_a_surface() {
    let manifest = CorePlugin.manifest();
    assert_eq!(manifest.id, "core");
    assert_eq!(manifest.api_version, API_VERSION);
    assert!(Manifest::is_valid_id(&manifest.id));
}

#[test]
fn provider_factories_are_validated_and_selected_by_api() {
    let set = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core")
                .with_provider("chat_completions")
                .with_executor("none"),
        ]),
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .expect("loads");
    assert!(set.provider("chat_completions").is_some());
    assert!(set.provider("missing").is_none());
    assert!(set.executor("none").is_some());
    assert!(set.executor("missing").is_none());

    let duplicate = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core").with_provider("chat_completions"),
            TestPlugin::new("jobs").with_provider("chat_completions"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        duplicate.problem().contains("core and jobs")
            && duplicate.problem().contains("chat_completions"),
        "{duplicate}"
    );

    let empty = drive(PluginSet::load(
        &arced(vec![TestPlugin::new("core").with_provider("")]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(empty.problem().contains("empty api"), "{empty}");

    let duplicate_executor = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core").with_executor("none"),
            TestPlugin::new("jobs").with_executor("none"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        duplicate_executor.problem().contains("core and jobs")
            && duplicate_executor
                .problem()
                .contains("none sandbox executor"),
        "{duplicate_executor}"
    );
}

#[test]
fn configured_selections_are_checked_against_registered_ids() {
    let set = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core")
                .with_provider("chat_completions")
                .with_executor("none"),
        ]),
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap();
    set.validate_selection([("local", "chat_completions")], "none")
        .expect("the selected ids are registered");

    let bad_api = set
        .validate_selection([("x", "messages")], "none")
        .unwrap_err();
    assert!(
        bad_api.problem().contains("x")
            && bad_api.problem().contains("messages")
            && bad_api.hint().contains("registered apis: chat_completions"),
        "{bad_api}"
    );
    let bad_executor = set
        .validate_selection(std::iter::empty::<(&str, &str)>(), "docker")
        .unwrap_err();
    assert!(
        bad_executor.problem().contains("docker")
            && bad_executor.hint().contains("registered executors: none"),
        "{bad_executor}"
    );

    let empty = drive(PluginSet::load(
        &arced(vec![TestPlugin::new("core")]),
        &settings("{}"),
        &["core"],
        "servo",
    ))
    .unwrap();
    let none_api = empty
        .validate_selection([("x", "chat_completions")], "none")
        .unwrap_err();
    assert!(
        none_api.hint().contains("no provider plugins are enabled"),
        "{none_api}"
    );
    let none_executor = empty
        .validate_selection(std::iter::empty::<(&str, &str)>(), "none")
        .unwrap_err();
    assert!(none_executor.problem().contains("none"), "{none_executor}");
}

/// A plugin that needs longer than the host's default says so in its manifest;
/// a plugin that is off, or that says nothing, adds nothing.
#[test]
fn a_manifest_that_declares_a_hook_timeout_sets_the_default_for_its_plugin_only() {
    let set = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("plain"),
            TestPlugin::new("slow").with_hook_timeout(120),
            TestPlugin::new("off").with_hook_timeout(60),
        ]),
        &settings(r#"{"off": {"disabled": true}}"#),
        &[],
        "servo",
    ))
    .unwrap();

    let defaults = set.default_hook_timeouts();

    assert_eq!(
        defaults,
        BTreeMap::from([("slow".to_owned(), std::time::Duration::from_secs(120))])
    );
}

#[test]
fn context_policies_compose_by_explicit_wrapping_not_priority() {
    let identity_alone = drive(PluginSet::load(
        &arced(vec![TestPlugin::new("core").with_policy("identity")]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap();
    assert_eq!(identity_alone.context_policy().id(), "identity");

    let beats_identity = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core").with_policy("identity"),
            TestPlugin::new("custom").with_policy("custom"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap();
    assert_eq!(beats_identity.context_policy().id(), "custom");

    let wrapped = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core").with_policy("identity"),
            TestPlugin::new("edits").with_policy("edits"),
            TestPlugin::new("compact")
                .with_policy_wrapping("compact", "edits")
                .with_priority(100),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap();
    assert_eq!(wrapped.context_policy().id(), "compact");

    let builtin_wrap = drive(PluginSet::load(
        &arced(vec![TestPlugin::new("compact").with_policy_wrapping(
            "compact",
            servo_agent_plugin_sdk::EDIT_CONTEXT_POLICY_ID,
        )]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap();
    assert_eq!(
        builtin_wrap.context_policy().id(),
        "compact",
        "the SDK edit policy is available as a base even without the context plugin"
    );

    let disabled = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("core").with_policy("identity"),
            TestPlugin::new("compact")
                .with_policy_wrapping("compact", "identity")
                .with_priority(100),
        ]),
        &settings(r#"{"compact": {"disabled": true}}"#),
        &[],
        "servo",
    ))
    .unwrap();
    assert_eq!(
        disabled.context_policy().id(),
        "identity",
        "a policy whose plugin is off is not a candidate"
    );

    let empty = drive(PluginSet::load(&[], &settings("{}"), &[], "servo")).unwrap();
    assert_eq!(empty.context_policy().id(), "identity");

    let conflict = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("first").with_policy("first-policy"),
            TestPlugin::new("second").with_policy("second-policy"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        conflict.problem().contains("unrelated context policies")
            && conflict.problem().contains("first and second"),
        "{conflict}"
    );

    let unknown = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("first").with_policy_wrapping("outer", "missing"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        unknown.problem().contains("unknown policy missing"),
        "{unknown}"
    );

    let cycle = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("first").with_policy_wrapping("a", "b"),
            TestPlugin::new("second").with_policy_wrapping("b", "a"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(cycle.problem().contains("wrapping cycle"), "{cycle}");

    let self_wrap = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("first").with_policy_wrapping("a", "a"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        self_wrap.problem().contains("wrapping itself"),
        "{self_wrap}"
    );

    let duplicate = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("first").with_policy("same"),
            TestPlugin::new("second").with_policy("same"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        duplicate.problem().contains("first and second")
            && duplicate.problem().contains("context policy same"),
        "{duplicate}"
    );
    let empty = drive(PluginSet::load(
        &arced(vec![TestPlugin::new("core").with_policy("")]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(empty.problem().contains("empty id"), "{empty}");
}

struct ExternalPlugin {
    id: &'static str,
    specs: Vec<CommandSpec>,
    program: std::path::PathBuf,
}

#[async_trait]
impl Plugin for ExternalPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(self.id, "0.0.1", "hosts an external executable")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        for spec in &self.specs {
            registry.external_command(spec.clone(), self.program.clone());
        }
        Ok(())
    }
}

fn executable(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("external-test-bin");
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    path
}

fn ext_plugins(
    id: &'static str,
    specs: Vec<CommandSpec>,
    program: std::path::PathBuf,
) -> Vec<Arc<dyn Plugin>> {
    vec![Arc::new(ExternalPlugin { id, specs, program })]
}

fn spec(name: &str) -> CommandSpec {
    CommandSpec::new(name, "external command", "external help")
}

#[test]
fn an_external_command_registers_with_its_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    let plugins = ext_plugins(
        "ext",
        vec![spec("probe-ext").with_env_allowlist(["HOME", "MY_VAR"])],
        program,
    );
    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");
    let external = set.external_commands();
    assert_eq!(external.len(), 1);
    assert_eq!(external[0].plugin(), "ext");
    assert_eq!(external[0].item().spec.name, "probe-ext");
    assert_eq!(external[0].item().spec.env_allowlist, ["HOME", "MY_VAR"]);
}

struct HostedPlugin(Vec<&'static str>);

#[async_trait]
impl Plugin for HostedPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new("hosted", "0.0.1", "hosts a command in process")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.command(Arc::new(Allowing(self.0.clone())));
        Ok(())
    }
}

struct Allowing(Vec<&'static str>);

#[async_trait]
impl Command for Allowing {
    fn spec(&self) -> CommandSpec {
        spec("probe-env").with_env_allowlist(self.0.clone())
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> Result<i32> {
        Ok(0)
    }
}

fn hosted(allow: &[&'static str]) -> std::result::Result<PluginSet, PluginError> {
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(HostedPlugin(allow.to_vec()))];
    drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo"))
}

#[test]
fn a_hosted_command_registers_with_a_valid_allowlist() {
    hosted(&["HOME", "_private", "MY_VAR2"]).expect("loads");
    hosted(&[]).expect("no allowlist is valid");
}

#[test]
fn a_hosted_command_with_an_invalid_allowlist_stops_startup() {
    for allow in [
        &["BAD-NAME"][..],
        &["1ST"][..],
        &[""][..],
        &["HOME", "HOME"][..],
        &["SERVO_TOKEN"][..],
    ] {
        let error = hosted(allow).expect_err("refused");
        assert!(
            error
                .problem()
                .contains("command probe-env has an invalid env allowlist"),
            "{allow:?}: {error}"
        );
        assert!(error.problem().contains("hosted"), "{error}");
    }
}

#[test]
fn external_command_names_and_programs_are_validated() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    let invalid_name = drive(PluginSet::load(
        &ext_plugins("ext", vec![spec("Bad Name")], program.clone()),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        invalid_name.problem().contains("not a valid command name"),
        "{invalid_name}"
    );

    let reserved = drive(PluginSet::load(
        &ext_plugins("ext", vec![spec("bash")], program.clone()),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        reserved.problem().contains("harness answers to itself"),
        "{reserved}"
    );

    let harness = drive(PluginSet::load(
        &ext_plugins("ext", vec![spec("harness-test")], program.clone()),
        &settings("{}"),
        &[],
        "harness-test",
    ))
    .unwrap_err();
    assert!(
        harness
            .problem()
            .contains("collides with the harness binary"),
        "{harness}"
    );

    let duplicate = drive(PluginSet::load(
        &[
            Arc::new(ExternalPlugin {
                id: "one",
                specs: vec![spec("dup-ext")],
                program: program.clone(),
            }) as Arc<dyn Plugin>,
            Arc::new(ExternalPlugin {
                id: "two",
                specs: vec![spec("dup-ext")],
                program: program.clone(),
            }) as Arc<dyn Plugin>,
        ],
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        duplicate.problem().contains("one and two") && duplicate.problem().contains("dup-ext"),
        "{duplicate}"
    );

    let collides = drive(PluginSet::load(
        &[
            Arc::new(TestPlugin::new("normal").with_command("taken", "normal command"))
                as Arc<dyn Plugin>,
            Arc::new(ExternalPlugin {
                id: "ext",
                specs: vec![spec("taken")],
                program: program.clone(),
            }) as Arc<dyn Plugin>,
        ],
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        collides.problem().contains("both register a command"),
        "{collides}"
    );
}

#[test]
fn external_command_program_and_environment_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let program = executable(dir.path());
    for allow in [
        vec!["lower-case"],
        vec!["SERVO_TOKEN"],
        vec!["DUP", "DUP"],
        vec![""],
    ] {
        let plugins = ext_plugins(
            "ext",
            vec![spec("probe-ext").with_env_allowlist(allow.clone())],
            program.clone(),
        );
        let error = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).unwrap_err();
        assert!(
            error.problem().contains("invalid env allowlist"),
            "{allow:?}: {error}"
        );
    }

    let relative = drive(PluginSet::load(
        &ext_plugins(
            "ext",
            vec![spec("probe-ext")],
            std::path::PathBuf::from("probe"),
        ),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        relative.problem().contains("relative program path"),
        "{relative}"
    );

    let missing = drive(PluginSet::load(
        &ext_plugins("ext", vec![spec("probe-ext")], dir.path().join("absent")),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        missing.problem().contains("not an executable file"),
        "{missing}"
    );

    let plain = dir.path().join("plain");
    std::fs::write(&plain, "not executable").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let not_executable = drive(PluginSet::load(
        &ext_plugins("ext", vec![spec("probe-ext")], plain),
        &settings("{}"),
        &[],
        "servo",
    ))
    .unwrap_err();
    assert!(
        not_executable.problem().contains("not an executable file"),
        "{not_executable}"
    );
}

#[test]
fn administration_loads_a_set_whose_program_cannot_run() {
    let dir = tempfile::tempdir().unwrap();
    let absent = dir.path().join("absent");
    let load = |specs, program: std::path::PathBuf| {
        drive(PluginSet::load_for_administration(
            &ext_plugins("ext", specs, program),
            &settings("{}"),
            &[],
            "servo",
        ))
    };
    let set = load(vec![spec("probe-ext")], absent).expect("a missing program loads");
    assert_eq!(set.external_commands().len(), 1);

    // Only the program's presence is forgiven.
    let relative = load(vec![spec("probe-ext")], "probe".into()).unwrap_err();
    assert!(
        relative.problem().contains("relative program path"),
        "{relative}"
    );
    let reserved = load(vec![spec("bash")], dir.path().join("absent")).unwrap_err();
    assert!(
        reserved.problem().contains("harness answers to itself"),
        "{reserved}"
    );
}

#[test]
fn command_spec_environment_names_are_validated() {
    assert!(CommandSpec::is_valid_env_name("HOME"));
    assert!(CommandSpec::is_valid_env_name("_A1"));
    assert!(!CommandSpec::is_valid_env_name(""));
    assert!(!CommandSpec::is_valid_env_name("1A"));
    assert!(!CommandSpec::is_valid_env_name("A-B"));
}

/// `ApiError` is non-exhaustive, so a test builds one the way a provider
/// outside the SDK crate has to: from its default.
fn api_error(
    kind: Option<&str>,
    code: Option<&str>,
    param: Option<&str>,
) -> servo_agent_plugin_sdk::ApiError {
    let mut api_error = servo_agent_plugin_sdk::ApiError::default();
    api_error.kind = kind.map(str::to_owned);
    api_error.code = code.map(str::to_owned);
    api_error.param = param.map(str::to_owned);
    api_error
}

#[test]
fn redacting_an_error_carries_the_api_error_and_scrubs_its_strings() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let error = boundary.redact_error(Error::Status {
        status: 400,
        message: "bad".to_owned(),
        retry_after_ms: None,
        api_error: Some(Box::new(api_error(
            Some("invalid_request_error"),
            Some("context_length_exceeded"),
            Some("pattern-secret"),
        ))),
    });
    assert!(error.is_context_length(), "{error:?}");
    let Error::Status {
        api_error: Some(api_error),
        ..
    } = error
    else {
        panic!("a status error keeps its api error");
    };
    assert_eq!(api_error.kind.as_deref(), Some("invalid_request_error"));
    assert!(
        !api_error
            .param
            .as_deref()
            .unwrap()
            .contains("pattern-secret"),
        "{api_error:?}"
    );
}

/// The kind is an open string a provider plugin writes, and it goes into the log.
#[test]
fn a_stated_error_kind_survives_redaction_without_a_secret_in_it() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let redacted = |kind: &str| {
        let mut said = api_error(None, None, None);
        said.error_kind = Some(servo_agent_plugin_sdk::ErrorKind::new(kind));
        let error = boundary.redact_error(Error::Status {
            status: 503,
            message: String::new(),
            retry_after_ms: None,
            api_error: Some(Box::new(said)),
        });
        error.error_kind().expect("a kind").as_str().to_owned()
    };
    assert_eq!(redacted("overloaded"), "overloaded");
    assert!(!redacted("pattern-secret").contains("pattern-secret"));
}

#[test]
fn an_error_without_an_api_error_stays_without_one_when_redacted() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let error = boundary.redact_error(Error::Status {
        status: 500,
        message: "boom".to_owned(),
        retry_after_ms: None,
        api_error: None,
    });
    assert!(matches!(
        error,
        Error::Status {
            api_error: None,
            ..
        }
    ));
}

#[test]
fn a_quota_error_is_still_a_quota_error_after_redaction() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let error = boundary.redact_error(Error::Status {
        status: 429,
        message: "pattern-secret".to_owned(),
        retry_after_ms: None,
        api_error: Some(Box::new(api_error(None, Some("insufficient_quota"), None))),
    });
    assert!(!error.is_retryable());
}

#[test]
fn a_message_redaction_reaches_the_strings_of_its_reasoning_details() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut message = Message::Assistant {
        blocks: vec![],
        reasoning_details: Some(vec![serde_json::json!({
            "type": "reasoning.text",
            "index": 0,
            "text": "uses pattern-secret",
        })]),
        reasoning_field: None,
        name: None,
    };
    assert!(pass.message(&mut message));
    let details = message.reasoning_details().expect("details kept");
    assert_eq!(details[0]["index"], 0);
    assert!(
        !details[0]["text"]
            .as_str()
            .unwrap()
            .contains("pattern-secret"),
        "{details:?}"
    );

    let mut clean = Message::Assistant {
        blocks: vec![],
        reasoning_details: Some(vec![serde_json::json!({"text": "fine"})]),
        reasoning_field: None,
        name: None,
    };
    assert!(!pass.message(&mut clean));
}

/// An endpoint writes the entries, so it chooses the keys as much as the
/// values: a secret sent back as a key is the same secret.
#[test]
fn redacting_reasoning_details_reaches_the_object_keys_and_loses_no_entry() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    boundary.add_seeds(["stored-secret"]);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut details = Some(vec![serde_json::json!({
        "type": "reasoning.text",
        "nested": [{"pattern-secret": 1, "stored-secret": 2, "kept": true}],
    })]);

    assert!(pass.details(&mut details), "a key alone counts as a change");

    let written = serde_json::to_string(&details).unwrap();
    assert!(!written.contains("pattern-secret"), "{written}");
    assert!(!written.contains("stored-secret"), "{written}");
    let entry = &details.as_ref().unwrap()[0];
    assert_eq!(entry["type"], "reasoning.text");
    let nested = entry["nested"][0].as_object().unwrap();
    assert_eq!(
        nested.len(),
        3,
        "two keys redacted alike both stay: {written}"
    );
    assert_eq!(nested["kept"], true);
    let mut values: Vec<u64> = nested
        .values()
        .filter_map(serde_json::Value::as_u64)
        .collect();
    values.sort_unstable();
    assert_eq!(values, [1, 2]);

    let mut clean = Some(vec![serde_json::json!({"a": {"b": "c"}})]);
    assert!(!pass.details(&mut clean));
    assert_eq!(clean, Some(vec![serde_json::json!({"a": {"b": "c"}})]));
}

/// A participant name goes to the endpoint like any other field of the
/// message, so it crosses the same boundary.
#[test]
fn a_message_redaction_reaches_the_speaker_name() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let pass = boundary.pass().expect("a redactor is installed");
    let named = |name: &str| {
        [
            Message::User {
                content: Vec::new(),
                name: Some(name.to_owned()),
            },
            Message::Assistant {
                blocks: vec![],
                reasoning_details: None,
                reasoning_field: None,
                name: Some(name.to_owned()),
            },
        ]
    };

    for mut message in named("pattern-secret") {
        assert!(
            pass.message(&mut message),
            "a name alone counts as a change"
        );
        let name = message.name().expect("the speaker is still named");
        assert!(!name.contains("pattern-secret"), "{name}");
    }
    for mut message in named("ada") {
        assert!(!pass.message(&mut message));
        assert_eq!(message.name(), Some("ada"));
    }
    let mut nameless = Message::user("hi");
    assert!(!pass.message(&mut nameless));
    assert_eq!(nameless.name(), None);
}

fn diagnose(plugins: Vec<TestPlugin>, config: &str, required: &[&str]) -> PluginDiagnosis {
    drive(diagnose_plugins(
        &arced(plugins),
        &settings(config),
        required,
        "servo",
        &HostContext::default(),
    ))
}

fn messages(errors: &[PluginError]) -> String {
    errors
        .iter()
        .map(|error| error.problem.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn diagnosing_a_clean_set_reports_no_issues_and_names_the_secret_store() {
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha")
                .with_store()
                .with_warning("heads up"),
            TestPlugin::new("beta").with_command("greet", "say hello"),
        ],
        "{}",
        &[],
    );

    assert_eq!(
        diagnosis
            .plugins
            .iter()
            .map(|entry| (entry.id.as_str(), entry.enabled, entry.issues.len()))
            .collect::<Vec<_>>(),
        [("alpha", true, 0), ("beta", true, 0)]
    );
    assert!(diagnosis.errors.is_empty(), "{:?}", diagnosis.errors);
    assert_eq!(
        diagnosis
            .warnings
            .iter()
            .map(|warning| warning.message.as_str())
            .collect::<Vec<_>>(),
        ["alpha plugin: heads up"]
    );
    assert_eq!(diagnosis.secret_store_id.as_deref(), Some("test-store"));
}

#[test]
fn diagnosing_reports_every_bad_manifest_and_still_checks_the_good_one() {
    let mut old = TestPlugin::new("ancient");
    old.manifest.api_version = MIN_API_VERSION - 1;
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("Bad-Id"),
            TestPlugin::new("session"),
            TestPlugin::new("alpha"),
            TestPlugin::new("alpha"),
            old,
            TestPlugin::new("beta").with_command("greet", "say hello"),
        ],
        "{}",
        &[],
    );

    let by_entry: Vec<(String, String)> = diagnosis
        .plugins
        .iter()
        .map(|entry| (entry.id.clone(), messages(&entry.issues)))
        .collect();
    assert_eq!(by_entry.len(), 6, "{by_entry:?}");
    assert!(by_entry[0].1.contains("not a usable plugin id"));
    assert!(by_entry[1].1.contains("reserved core config key"));
    assert_eq!(by_entry[2].1, "");
    assert!(by_entry[3].1.contains("two plugins in this build"));
    assert!(by_entry[4].1.contains("ancient"), "{by_entry:?}");
    assert_eq!(by_entry[5].1, "", "a later plugin is still validated");
}

#[test]
fn diagnosing_names_the_known_plugins_for_an_unknown_settings_key() {
    let diagnosis = diagnose(vec![TestPlugin::new("alpha")], r#"{"ghost":{}}"#, &[]);
    assert!(messages(&diagnosis.errors).contains("no plugin in this build is named ghost"));
    assert!(diagnosis.errors[0].hint.contains("alpha"));

    let empty = diagnose(Vec::new(), r#"{"ghost":{}}"#, &[]);
    assert!(
        empty.errors[0]
            .hint
            .ends_with("plugins in this build: none")
    );
}

#[test]
fn diagnosing_a_disabled_plugin_skips_registration_and_flags_a_required_one() {
    let disabled = r#"{"alpha":{"disabled":true},"beta":{"disabled":true}}"#;
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha").failing(),
            TestPlugin::new("beta").failing(),
        ],
        disabled,
        &["beta"],
    );

    assert!(diagnosis.plugins.iter().all(|entry| !entry.enabled));
    assert!(diagnosis.plugins[0].issues.is_empty());
    assert!(messages(&diagnosis.plugins[1].issues).contains("cannot be disabled"));
}

#[test]
fn diagnosing_a_register_failure_disables_only_that_plugin() {
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha").failing(),
            TestPlugin::new("beta").with_command("greet", "say hello"),
        ],
        "{}",
        &[],
    );

    assert!(!diagnosis.plugins[0].enabled);
    let issue = messages(&diagnosis.plugins[0].issues);
    assert!(issue.contains("alpha plugin could not register"), "{issue}");
    assert!(issue.contains("bad settings"), "{issue}");
    assert!(diagnosis.plugins[1].enabled);
    assert!(diagnosis.plugins[1].issues.is_empty());
}

#[test]
fn diagnosing_collects_every_contribution_conflict_at_once() {
    let clash = |id| {
        TestPlugin::new(id)
            .with_command("greet", "say hello")
            .with_executor("vm")
            .with_frontend("web")
            .with_slash("wave", &[])
            .with_store()
            .with_redactor()
            .with_provider("same-api")
            .with_policy("trim")
    };

    let diagnosis = diagnose(vec![clash("alpha"), clash("beta")], "{}", &[]);

    let text = messages(&diagnosis.errors);
    for expected in [
        "greet",
        "vm",
        "web",
        "wave",
        "secret store",
        "redactor",
        "same-api",
        "trim",
    ] {
        assert!(text.contains(expected), "missing `{expected}` in:\n{text}");
    }
    assert!(diagnosis.errors.len() >= 8, "{text}");
}

#[test]
fn diagnosing_reports_a_yielding_slash_command_as_a_warning_not_an_error() {
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha").with_slash("wave", &[]),
            TestPlugin::new("beta").with_yielding_slash("wave"),
        ],
        "{}",
        &[],
    );

    assert!(diagnosis.errors.is_empty(), "{:?}", diagnosis.errors);
    assert!(
        diagnosis.warnings[0]
            .message
            .starts_with("/wave from the beta plugin yields to the alpha"),
        "{:?}",
        diagnosis.warnings
    );
}

#[test]
fn redacting_an_error_scrubs_the_text_of_every_variant_and_keeps_the_variant() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let secret = || "leaked pattern-secret".to_owned();
    let errors = [
        Error::Connect(secret()),
        Error::Timeout(secret()),
        Error::Stream(secret()),
        Error::Decode(secret()),
        Error::Process(secret()),
        Error::Invalid(secret()),
        Error::Reentrant(secret()),
        Error::Locked(secret()),
        Error::Other(secret()),
        Error::Secret {
            problem: secret(),
            hint: secret(),
        },
        Error::Plugin {
            plugin: "alpha".to_owned(),
            point: Some(secret()),
            message: secret(),
        },
    ];

    for error in errors {
        let variant = std::mem::discriminant(&error);
        let redacted = boundary.redact_error(error);
        assert_eq!(std::mem::discriminant(&redacted), variant, "{redacted:?}");
        let debug = format!("{redacted:?}");
        assert!(!debug.contains("pattern-secret"), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");
    }
}

#[test]
fn an_error_is_untouched_when_no_redactor_is_installed() {
    let boundary = RedactionBoundary::new(None, None);
    let error = boundary.redact_error(Error::Connect("pattern-secret".to_owned()));
    assert!(matches!(error, Error::Connect(message) if message == "pattern-secret"));
}

/// A store that learns values as the test goes, the way the keychain store does
/// when the session resolves one.
#[derive(Default)]
struct LearningStore(std::sync::Mutex<Vec<String>>);

impl LearningStore {
    fn learn(&self, value: &str) {
        self.0.lock().expect("the values").push(value.to_owned());
    }
}

impl SecretStore for LearningStore {
    fn id(&self) -> &'static str {
        "learning-store"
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
        self.0.lock().expect("the values").clone()
    }
}

fn learning() -> (Arc<LearningStore>, RedactionBoundary) {
    let store = Arc::new(LearningStore::default());
    let redactor = servo_agent_plugin_sdk::redaction::PatternRedactor::new();
    let boundary = RedactionBoundary::new(
        Some(Arc::new(redactor)),
        Some(Arc::clone(&store) as Arc<dyn SecretStore>),
    );
    (store, boundary)
}

#[test]
fn a_value_learned_while_a_stream_is_open_is_scrubbed_from_what_follows() {
    let (store, boundary) = learning();
    let pass = boundary.pass().expect("a redactor");
    let mut stream = pass.bounded_stream();
    let mut out = stream.push("before the lookup ");

    store.learn("correct horse battery");
    out.push_str(&stream.push("then correct hor"));
    out.push_str(&stream.push("se battery and more"));
    out.push_str(&stream.finish());

    assert!(!out.contains("correct"), "{out}");
    assert!(!out.contains("battery"), "{out}");
    assert!(
        out.starts_with("before the lookup then [redacted] and more"),
        "{out}"
    );
    assert!(stream.changed());
}

#[test]
fn a_value_split_across_the_moment_another_is_learned_is_still_scrubbed() {
    let (store, boundary) = learning();
    store.learn("first secret value");
    let pass = boundary.pass().expect("a redactor");
    let mut stream = pass.bounded_stream();
    let mut out = stream.push("first sec");

    store.learn("second secret value");
    out.push_str(&stream.push("ret value, second secret value"));
    out.push_str(&stream.finish());

    assert!(!out.contains("first sec"), "{out}");
    assert!(!out.contains("value"), "{out}");
    assert_eq!(out.matches("[redacted]").count(), 2, "{out}");
}

#[test]
fn a_pass_made_before_a_value_was_learned_scrubs_it_too() {
    let (store, boundary) = learning();
    let pass = boundary.pass().expect("a redactor");

    store.learn("correct horse battery");
    let mut text = "it was correct horse battery".to_owned();

    assert!(pass.text(&mut text));
    assert!(!text.contains("horse"), "{text}");
}

#[test]
fn a_redactor_that_cannot_stream_holds_text_until_it_can_redact_it_whole() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let mut stream = boundary.pass().expect("a redactor").bounded_stream();

    assert_eq!(stream.push("a pattern-"), "");
    assert!(stream.holding());
    assert_eq!(stream.push("secret here"), "");
    let out = stream.finish();

    assert!(out.starts_with("a [redacted] here"), "{out}");
    assert!(stream.changed());
    assert!(!stream.holding());
}

#[test]
fn a_held_stream_past_its_limit_withholds_everything_after_one_marker() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None);
    let mut stream = boundary.pass().expect("a redactor").bounded_stream();

    assert_eq!(stream.push(&"x".repeat(MAX_HOLD_STREAM)), "");
    assert!(!stream.changed());
    assert_eq!(stream.push("y"), "[redacted]");
    assert_eq!(stream.push("pattern-secret"), "");
    assert_eq!(stream.finish(), "");
    assert!(stream.changed());
    assert!(stream.holding(), "withheld text stays reported as held");
}

#[test]
fn a_boundary_is_debugged_by_ids_and_never_by_secret_values() {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), Some(Arc::new(TestStore)))
        .with_seeds(["seeded-credential-value"]);

    let debug = format!("{boundary:?}");

    assert!(debug.contains("test-redactor"), "{debug}");
    assert!(debug.contains("test-store"), "{debug}");
    assert!(!debug.contains("seeded-credential-value"), "{debug}");
}

#[test]
fn a_context_policy_cannot_wrap_over_identity_or_wrap_nothing() {
    for (id, wraps, wanted) in [
        ("identity", "edits", "wrapping identity context policy"),
        ("compact", "", "wrapping an empty id"),
    ] {
        let error = drive(PluginSet::load(
            &arced(vec![
                TestPlugin::new("first").with_policy_wrapping(id, wraps),
            ]),
            &settings("{}"),
            &[],
            "servo",
        ))
        .expect_err("refused");
        assert!(error.problem().contains(wanted), "{error}");
    }
}

#[test]
fn a_config_naming_an_api_or_executor_nothing_implements_is_refused_before_a_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let set = drive(PluginSet::load(
        &arced(vec![
            TestPlugin::new("alpha")
                .with_provider("served-api")
                .with_executor("vm"),
        ]),
        &settings("{}"),
        &[],
        "servo",
    ))
    .expect("loads");
    let runtime = |api: &str, sandbox: &str| {
        let user = dir.path().join("config.json");
        std::fs::write(
            &user,
            json!({
                "providers": {"p": {"api": api, "base_url": "u", "api_key_env": "K"}},
                "sandbox": {"mode": sandbox},
            })
            .to_string(),
        )
        .expect("write");
        let mut sources = crate::config::Sources::new(dir.path());
        sources.user_config = Some(user);
        crate::config::LoadedConfig::read(&sources)
            .expect("a prompt setup")
            .prompt_setup()
            .runtime
    };

    set.validate_runtime(&runtime("served-api", "vm"))
        .expect("both are implemented");

    let error = set
        .validate_runtime(&runtime("other", "vm"))
        .expect_err("no provider");
    assert!(error.problem().contains("api other"), "{error}");
    assert!(
        error.hint().contains("registered apis: served-api"),
        "{error}"
    );
    let mut adds = Adds::default();
    adds.providers.push("other".to_owned());
    adds.sandboxes.push("box".to_owned());
    let set = set.with_outside(vec![adds]);
    set.validate_runtime(&runtime("other", "box"))
        .expect("a plugin that is not loaded here has both");

    let error = set
        .validate_runtime(&runtime("served-api", "jail"))
        .expect_err("no executor");
    assert!(
        error.problem().contains("jail") && error.hint().contains("registered executors: vm"),
        "{error}"
    );
}

#[test]
fn an_external_command_is_listed_in_the_index_beside_hosted_ones_in_priority_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut plugins = ext_plugins("ext", vec![spec("zz-external")], executable(dir.path()));
    plugins.extend(arced(vec![
        TestPlugin::new("late")
            .with_priority(900)
            .with_command("aaa", "say hello"),
    ]));

    let set = drive(PluginSet::load(&plugins, &settings("{}"), &[], "servo")).expect("loads");

    let index = set.index();
    assert_eq!(
        index
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["zz-external", "aaa"]
    );
    assert_eq!(index[0].summary, "external command");
}

/// Notes when it starts and finishes registering, giving up its thread in
/// between the way a plugin reading from a slow source would.
struct Slow {
    id: &'static str,
    yields: usize,
    seen: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait]
impl Plugin for Slow {
    fn manifest(&self) -> Manifest {
        Manifest::new(self.id, "0.0.1", "a plugin that takes its time")
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> Result<()> {
        self.seen
            .lock()
            .unwrap()
            .push(format!("{} started", self.id));
        for _ in 0..self.yields {
            tokio::task::yield_now().await;
        }
        self.seen
            .lock()
            .unwrap()
            .push(format!("{} finished", self.id));
        Ok(())
    }
}

#[tokio::test]
async fn each_plugin_finishes_registering_before_the_next_starts() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let slow = |id, yields| {
        Arc::new(Slow {
            id,
            yields,
            seen: Arc::clone(&seen),
        }) as Arc<dyn Plugin>
    };

    PluginSet::load(
        &[slow("first", 3), slow("second", 0)],
        &settings("{}"),
        &[],
        "servo",
    )
    .await
    .unwrap();

    assert_eq!(
        *seen.lock().unwrap(),
        [
            "first started",
            "first finished",
            "second started",
            "second finished"
        ]
    );
}

/// A store that hands a secret out and remembers nothing, and whose value is
/// replaced after each read.
#[derive(Default)]
struct Forgetful(std::sync::Mutex<usize>);

impl SecretStore for Forgetful {
    fn id(&self) -> &'static str {
        "forgetful"
    }

    fn get(&self, _: &str) -> Result<Option<SecretValue>> {
        let mut reads = self.0.lock().expect("reads");
        *reads += 1;
        Ok(Some(SecretValue::new(format!("plum orchard {reads}"))))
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
}

#[tokio::test]
async fn a_learned_value_is_scrubbed_whether_or_not_the_store_remembers_it() {
    let boundary = RedactionBoundary::new(
        Some(Arc::new(
            servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
        )),
        Some(Arc::new(Forgetful::default())),
    );

    boundary.learn_secret("plum").await.expect("read");
    boundary.learn_secret("plum").await.expect("read again");

    let shown = boundary.redact_text("plum orchard 1, then plum orchard 2");
    assert!(!shown.contains("orchard"), "{shown}");
}

/// The text of a reply as [`RedactionPass::reply_text`] leaves it, when it changed any.
fn redacted_reply(blocks: &[&str]) -> Option<Vec<String>> {
    let boundary = RedactionBoundary::new(Some(Arc::new(TestRedactor)), None)
        .with_seeds(["a\"quoted\"\nsecret"]);
    let pass = boundary.pass().expect("a redactor is installed");
    let mut blocks: Vec<String> = blocks.iter().map(|&block| block.to_owned()).collect();
    pass.reply_text(blocks.iter_mut().collect())
        .then_some(blocks)
}

#[test]
fn a_secret_spelled_with_escapes_is_redacted_in_a_reply() {
    let cases = [
        // Spelled with an escape it did not need, and one it did.
        (r#"{"k":"p\u0061ttern-secret"}"#, r#"{"k":"[redacted]"}"#),
        (r#"{"k":"a\"quoted\"\nsecret"}"#, r#"{"k":"[redacted]"}"#),
        // A name, and a member a parser drops for the one after it.
        (r#"{"p\u0061ttern-secret":1}"#, r#"{"[redacted]":1}"#),
        (
            r#"{"k":"p\u0061ttern-secret", "k":"x\ty", "n":[1]}"#,
            r#"{"k":"[redacted]", "k":"x\ty", "n":[1]}"#,
        ),
        // Words around it, with a quote that opens nothing.
        (
            r#"a 5" one: {"k":"p\u0061ttern-secret"} and "p\u0061ttern-secret""#,
            r#"a 5" one: {"k":"[redacted]"} and "[redacted]""#,
        ),
    ];
    for (said, kept) in cases {
        assert_eq!(redacted_reply(&[said]), Some(vec![kept.to_owned()]));
    }
}

#[test]
fn an_escaped_secret_across_two_blocks_is_redacted() {
    let kept = redacted_reply(&[r#"{"k":"p\u0061tt"#, r#"ern-secret"}"#]);
    let whole = r#"{"k":"[redacted]"}"#.to_owned();
    assert_eq!(kept, Some(vec![whole, String::new()]));
}

#[test]
fn a_reply_without_a_secret_is_left_as_it_is() {
    for said in ["", "\\", "\"\\", r#"{"k":"a\"b\\"}"#, r#""\ud800""#] {
        assert_eq!(redacted_reply(&[said]), None, "{said}");
    }
    let plain = redacted_reply(&["pattern-secret"]).expect("changed");
    assert!(plain[0].starts_with("[redacted]"), "{plain:?}");
}

/// Commands that lose their names to one plugin are one warning, and those that lose them to
/// another are a second.
#[test]
fn yielding_slash_commands_are_told_of_by_the_plugin_they_yield_to() {
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha").with_slash("wave", &["hello"]),
            TestPlugin::new("gamma").with_slash("bow", &[]),
            TestPlugin::new("beta")
                .with_yielding_slash("wave")
                .with_yielding_slash("hello")
                .with_yielding_slash("bow"),
        ],
        "{}",
        &[],
    );

    let said: Vec<_> = diagnosis.warnings.iter().map(|it| &*it.message).collect();
    let yielded: Vec<_> = said.iter().filter(|it| it.contains("yield")).collect();
    assert_eq!(yielded.len(), 2, "{said:?}");
    assert_eq!(
        *yielded[0],
        "/wave and /hello from the beta plugin yield to the alpha plugin's commands of those \
         names, so they are not available as slash commands"
    );
    assert!(yielded[1].starts_with("/bow from the beta plugin yields to the gamma"));
}

/// The checks a start makes are the doctor's too.
#[test]
fn diagnosing_reports_what_would_stop_a_start() {
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha")
                .with_status("busy")
                .with_status("busy")
                .with_dictation(),
            TestPlugin::new("beta").with_dictation(),
        ],
        "{}",
        &[],
    );

    let errors = messages(&diagnosis.errors);
    assert!(
        errors.contains("installs the busy status twice"),
        "{errors}"
    );
    assert!(errors.contains("a source of spoken text"), "{errors}");
}

#[test]
fn diagnosing_reports_a_reviewer_problem_beside_a_provider_problem() {
    let diagnosis = diagnose(
        vec![
            TestPlugin::new("alpha")
                .with_provider("same")
                .with_reviewer(),
            TestPlugin::new("beta")
                .with_provider("same")
                .with_reviewer(),
        ],
        "{}",
        &[],
    );

    let errors = messages(&diagnosis.errors);
    assert!(errors.contains("provider api same"), "{errors}");
    assert!(errors.contains("register a reviewer"), "{errors}");
}
