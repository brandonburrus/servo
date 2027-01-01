//! The plugins this build installs, in the order they register.
//!
//! This list is the composition root: `servo-agent-core` knows how to load plugins
//! but not which ones a surface links, and the desktop surface will never link
//! `servo-agent-tui`. Adding a plugin is a line here, gated by a feature if it is
//! not part of the default build. A downstream build links additional plugins
//! through the library entry point.
//!
//! The order is the load order, so contributions that do not care about
//! `Manifest::priority` still arrive in one predictable order.

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};
use servo_agent_core::{
    ConfigOverride, CorePlugin, LoadedConfig, PluginError, PluginSet, PluginSettings, Sources,
    admin,
};
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::{
    Dictation, Frontend, NameSource, OpeningText, Plugin, PluginConfig, PluginListing,
    PluginToggle, PriceTable, PromptAdornment, PromptAdornmentSlot, Registered,
    RegisteredPromptAdornment, RegisteredSlashCommand, RegisteredStatus, Registry, Result,
    SlashCommandEntry, SlashCommandSource, SnippetReader, StatusContribution,
};

use crate::args::Fail;
use crate::blocking::block_on;
use crate::out::Out;
use crate::packages;
use crate::table::{self, Gives};
use crate::verbs::{self, Load, Verb};

/// The ids this build cannot start a session without.
///
/// Configuring `<id>.disabled` for one of these is an error rather than a
/// silent no-op: a person who set it meant to turn something off, and the build
/// cannot do that.
pub(crate) const REQUIRED: &[&str] = &["core"];

/// The name the binary was started under, for reserving a command name it answers to.
static PROGRAM: OnceLock<String> = OnceLock::new();

/// Plugins supplied by a library caller. One whose id matches a shipped plugin
/// replaces that plugin in place; the rest are appended after the shipped ones.
static EXTRA: OnceLock<Vec<Arc<dyn Plugin>>> = OnceLock::new();

/// Record the library caller's program name and add its plugins to the built-in set.
///
/// The library entry point runs once per process, so the first list wins and a
/// later call in the same process is ignored.
pub(crate) fn install(program: &str, plugins: Vec<Arc<dyn Plugin>>) {
    let _ = PROGRAM.set(program.to_owned());
    let _ = EXTRA.set(plugins);
}

/// What a `--simple` start keeps, beside the plugin of each provider: what the person's
/// rules, keys, and limits are kept by, who reviews a command in the mode `auto`, and what
/// a stored session is read with.
const SIMPLE: [&str; 8] = [
    "core",
    "tui",
    "secrets",
    "sandbox",
    "budgeting",
    "compaction",
    "context",
    "reviewer",
];

/// What a surface says for as long as a `--simple` start lasts.
pub(crate) const SIMPLE_NOTICE: &str =
    "Simple start: skills, hooks, MCP servers, and instructions are off";

/// The settings of a `--simple` start: every plugin off but those of [`SIMPLE`], the ones
/// that register a provider, and those in `needed`, which another option uses.
pub(crate) fn simple(needed: &[&str]) -> Vec<ConfigOverride> {
    others(&[&SIMPLE, needed].concat())
}

/// The settings that turn every plugin off but those in `kept` and the ones that register a
/// provider.
pub(crate) fn others(kept: &[&str]) -> Vec<ConfigOverride> {
    builtins()
        .iter()
        .filter_map(|plugin| {
            let id = plugin.manifest().id.to_string();
            let kept = kept.contains(&id.as_str()) || registers_provider(plugin.as_ref(), &id);
            (!kept).then(|| ConfigOverride {
                key: vec![id, "disabled".to_owned()],
                value: Value::Bool(true),
            })
        })
        .collect()
}

/// Whether `plugin` registers a provider, asked with no settings, which need not be
/// readable for what a simple start turns off.
fn registers_provider(plugin: &dyn Plugin, id: &str) -> bool {
    let mut registry = Registry::new(id);
    block_on(plugin.register(&mut registry, &PluginConfig::new(Map::new()))).is_ok()
        && !registry.into_contributions().providers().is_empty()
}

/// The binary's own name, which a plugin command cannot take.
pub(crate) fn program() -> &'static str {
    PROGRAM.get().map_or("servo", String::as_str)
}

/// The secrets plugin for this build: the OS keychain in production and an
/// isolated in-memory store under `cfg(test)`.
fn secrets_plugin() -> Arc<dyn Plugin> {
    #[cfg(not(test))]
    {
        servo_agent_plugin_secrets::plugin()
    }
    #[cfg(test)]
    {
        static NEXT_INDEX: AtomicU64 = AtomicU64::new(0);
        static TEST_DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
        let dir = TEST_DIR.get_or_init(|| {
            tempfile::Builder::new()
                .prefix("servo-agent-test-secrets-")
                .tempdir()
                .expect("a temporary directory for the in-memory secret index")
        });
        let path = dir.path().join(format!(
            "secrets-{}.json",
            NEXT_INDEX.fetch_add(1, Ordering::Relaxed)
        ));
        servo_agent_plugin_secrets::fixture_memory_plugin(path)
    }
}

/// The plugins this build installs, in load order.
pub(crate) fn builtins() -> Vec<Arc<dyn Plugin>> {
    let mut plugins: Vec<Arc<dyn Plugin>> = vec![
        Arc::new(CorePlugin),
        secrets_plugin(),
        servo_agent_plugin_copilot::plugin(),
        servo_agent_plugin_context::plugin(),
        servo_agent_plugin_compaction::plugin(),
        servo_agent_plugin_worktree::plugin(),
        servo_agent_plugin_checkpoints::plugin(),
        servo_agent_plugin_jobs::plugin(),
        servo_agent_plugin_agents::plugin(),
        servo_agent_plugin_btw::plugin(),
    ];
    plugins.extend(voice());
    plugins.extend(tui());
    plugins.push(servo_agent_plugin_commands::plugin());
    plugins.push(servo_agent_plugin_sandbox::sandbox_plugin());
    plugins.push(servo_agent_plugin_context_files::plugin());
    plugins.push(servo_agent_plugin_skills::plugin());
    // After the skills, which keep a name that both have.
    plugins.push(servo_agent_plugin_workflows::plugin());
    plugins.push(servo_agent_plugin_memory::plugin());
    plugins.push(servo_agent_plugin_reflection::plugin());
    plugins.push(servo_agent_plugin_search::plugin());
    plugins.push(servo_agent_plugin_canvas::plugin());
    plugins.push(servo_agent_plugin_github::plugin());
    plugins.push(servo_agent_plugin_auto_merge::plugin());
    plugins.push(servo_agent_plugin_goals::plugin());
    plugins.push(servo_agent_plugin_plan::plugin());
    plugins.push(servo_agent_plugin_mcp::plugin());
    plugins.push(servo_agent_plugin_budgeting::plugin());
    plugins.push(servo_agent_plugin_hooks::plugin());
    plugins.push(servo_agent_plugin_reviewer::plugin());
    plugins.push(servo_agent_plugin_automations::plugin(Arc::new(
        crate::automation::host::Runs,
    )));
    plugins.push(servo_agent_plugin_widgets::plugin(Arc::new(
        crate::widgets::Host::default(),
    )));
    let shipped = plugins.len();
    if let Some(extra) = EXTRA.get() {
        for plugin in extra {
            let id = plugin.manifest().id;
            match plugins[..shipped]
                .iter_mut()
                .find(|builtin| builtin.manifest().id == id)
            {
                Some(slot) => *slot = Arc::clone(plugin),
                None => plugins.push(Arc::clone(plugin)),
            }
        }
    }
    plugins
}

/// Voice input, when this build has the `voice` feature. The default build has it.
#[cfg(feature = "voice")]
fn voice() -> Vec<Arc<dyn Plugin>> {
    vec![servo_agent_plugin_voice::plugin()]
}

#[cfg(not(feature = "voice"))]
fn voice() -> Vec<Arc<dyn Plugin>> {
    Vec::new()
}

/// The terminal frontend, when this build has the `tui` feature.
///
/// The default build has it. A build configured without it still starts: what it
/// loses is the surface, not the session, and `servo run` is still there to run a
/// turn.
#[cfg(feature = "tui")]
fn tui() -> Vec<Arc<dyn Plugin>> {
    vec![servo_agent_tui::plugin()]
}

#[cfg(not(feature = "tui"))]
fn tui() -> Vec<Arc<dyn Plugin>> {
    Vec::new()
}

/// A surface this build can start, and the slash commands it can offer.
pub(crate) struct Surface {
    /// The frontend registered under the requested id.
    pub(crate) frontend: Arc<dyn Frontend>,
    /// Every slash command the build's plugins registered, in load order.
    pub(crate) commands: Vec<Arc<SlashCommandEntry>>,
    /// Every prompt adornment the build's plugins registered, in load order.
    pub(crate) prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    /// What knows a kind of code, in load order.
    pub(crate) snippet_readers: Vec<Arc<dyn SnippetReader>>,
    /// Every live status the build's plugins registered, in load order.
    pub(crate) statuses: Vec<Arc<dyn StatusContribution>>,
    /// The source of spoken text a plugin registered, when one did.
    pub(crate) dictations: Vec<Arc<dyn Dictation>>,
}

/// The surface this build has under `id`, when it linked one.
///
/// Read from the set the configuration produced, not from the static list: a plugin
/// the config disables registers nothing, and a command only the disabled plugin
/// contributes would otherwise stay executable through a surface that no longer
/// has it. A config that will not load is reported as a config problem rather than
/// as a missing frontend.
///
/// The commands are gathered from every plugin rather than from the one that
/// registered the frontend, because a command belongs to whichever plugin
/// contributes it: `/jobs` reaching the terminal surface is the point of a
/// registry that outlives the frontend that shows it.
pub(crate) fn surface(id: &str, plugins: &PluginSet) -> Option<Surface> {
    let contributions = plugins.contributions();
    let commands = commands(plugins);
    let prompt_adornments = adornments(plugins);
    let snippet_readers = contributions.snippet_readers().iter();
    let snippet_readers = snippet_readers.map(Registered::item_arc).collect();
    let statuses = statuses(plugins);
    let dictations = dictations(plugins);
    contributions
        .frontends()
        .iter()
        .find(|registered| registered.item().id() == id)
        .cloned()
        .map(|registered| Surface {
            frontend: registered.into_item(),
            commands,
            prompt_adornments,
            snippet_readers,
            statuses,
            dictations,
        })
}

/// Every slash command the loaded plugins registered, in load order.
pub(crate) fn commands(plugins: &PluginSet) -> Vec<Arc<SlashCommandEntry>> {
    plugins
        .contributions()
        .slash_commands()
        .iter()
        .cloned()
        .map(RegisteredSlashCommand::into_item)
        .collect()
}

/// Every source of slash commands the loaded plugins registered, in load order.
pub(crate) fn command_sources(plugins: &PluginSet) -> Vec<Arc<dyn SlashCommandSource>> {
    let sources = plugins.contributions().slash_command_sources();
    sources.iter().map(Registered::item_arc).collect()
}

/// Every source of names after an `@` the loaded plugins registered, in load order.
pub(crate) fn name_sources(plugins: &PluginSet) -> Vec<Arc<dyn NameSource>> {
    let sources = plugins.contributions().name_sources();
    sources.iter().map(Registered::item_arc).collect()
}

/// Every text a conversation starts with that the loaded plugins registered, in load order.
pub(crate) fn opening_texts(plugins: &PluginSet) -> Vec<Arc<dyn OpeningText>> {
    let texts = plugins.contributions().opening_texts();
    texts.iter().map(Registered::item_arc).collect()
}

/// Every prompt adornment the loaded plugins registered, in load order.
pub(crate) fn adornments(plugins: &PluginSet) -> Vec<Arc<dyn PromptAdornment>> {
    plugins
        .contributions()
        .prompt_adornments()
        .iter()
        .cloned()
        .map(RegisteredPromptAdornment::into_item)
        .collect()
}

/// Every live status the loaded plugins registered, in load order.
pub(crate) fn statuses(plugins: &PluginSet) -> Vec<Arc<dyn StatusContribution>> {
    let mut registered = plugins.contributions().statuses().to_vec();
    registered.sort_by_key(RegisteredStatus::priority);
    registered
        .into_iter()
        .map(RegisteredStatus::into_item)
        .collect()
}

/// The source of spoken text the loaded plugins registered, when one did.
pub(crate) fn dictations(plugins: &PluginSet) -> Vec<Arc<dyn Dictation>> {
    plugins.contributed().into_iter().collect()
}

/// The plugin that registers the frontend under `id`, read from the static list.
///
/// Asked only when the loaded set has no such surface, so a plugin the settings
/// turned off is named rather than reported as a surface the build never linked.
pub(crate) fn owner(id: &str) -> Result<Option<String>> {
    for plugin in builtins() {
        let manifest = plugin.manifest();
        let mut registry = Registry::new(&*manifest.id);
        block_on(plugin.register(&mut registry, &PluginConfig::new(Map::new())))?;
        let contributions = registry.into_contributions();
        if contributions
            .frontends()
            .iter()
            .any(|registered| registered.item().id() == id)
        {
            return Ok(Some(manifest.id.to_string()));
        }
    }
    Ok(None)
}

/// One plugin as a listing shows it.
#[derive(Debug)]
struct Row {
    id: String,
    version: String,
    description: String,
    enabled: bool,
    required: bool,
    /// Whether it reads the project's other sessions.
    reads_sessions: bool,
    /// Command names, in registration order.
    commands: Vec<String>,
    /// Hook point and phase, in registration order.
    hooks: Vec<(String, String)>,
    /// Prompt block id and order.
    prompts: Vec<(String, i32)>,
    /// Slash-command names, in registration order.
    slash_commands: Vec<String>,
    /// Prompt-adornment id, slot and order, in registration order.
    prompt_adornments: Vec<(String, PromptAdornmentSlot, i32)>,
    /// Status ids and owner priority, in registration order.
    statuses: Vec<(String, i32)>,
    /// Ids of the sources of spoken text.
    dictations: Vec<String>,
    /// Ids of the sources of what changed in the files.
    change_sources: Vec<String>,
    /// Ids of the sources of what was spent.
    spending_sources: Vec<String>,
    /// Frontend ids.
    frontends: Vec<String>,
    /// Secret-store ids.
    secret_stores: Vec<String>,
    /// Redactor ids.
    redactors: Vec<String>,
    /// Executor ids.
    executors: Vec<String>,
    /// Provider apis.
    providers: Vec<String>,
    /// Context-policy ids.
    context_policies: Vec<String>,
    /// External command names.
    external_commands: Vec<String>,
}

impl From<PluginListing> for Row {
    fn from(plugin: PluginListing) -> Self {
        let contributions = plugin.contributions;
        Self {
            id: plugin.id,
            version: plugin.version,
            description: plugin.description,
            enabled: plugin.enabled,
            required: plugin.required,
            reads_sessions: plugin.reads_sessions,
            commands: contributions.commands,
            hooks: contributions
                .hooks
                .into_iter()
                .map(|hook| (hook.point, hook.phase))
                .collect(),
            prompts: contributions
                .prompts
                .into_iter()
                .map(|prompt| (prompt.id, prompt.order))
                .collect(),
            slash_commands: contributions.slash_commands,
            prompt_adornments: contributions
                .prompt_adornments
                .into_iter()
                .map(|adornment| (adornment.id, adornment.slot, adornment.order))
                .collect(),
            statuses: contributions
                .statuses
                .into_iter()
                .map(|status| (status.id, status.priority))
                .collect(),
            dictations: contributions.dictations,
            change_sources: contributions.change_sources,
            spending_sources: contributions.spending_sources,
            frontends: contributions.frontends,
            secret_stores: contributions.secret_stores,
            redactors: contributions.redactors,
            executors: contributions.executors,
            providers: contributions.providers,
            context_policies: contributions.context_policies,
            external_commands: contributions.external_commands,
        }
    }
}

/// `servo plugin ls`: every plugin this build links, in load order.
///
/// A plugin the settings turned off is listed too, with nothing under it: "this
/// build has jobs and you turned it off" is the answer someone debugging a
/// missing command is looking for, and leaving the row out would read as "this
/// build has no jobs".
pub(crate) fn ls(json: bool, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = crate::app::sources_for(verb.needs, overrides)?;
    let (_, set) = crate::app::load(verb, &sources)?;
    let rows = rows(&set);
    let installed = packages::listing(&sources, json);
    let mut out = Out::stdout();
    if json {
        for row in rows
            .iter()
            .map(Row::json)
            .chain(installed.unwrap_or_else(warned))
        {
            out.line(row)?;
            if out.is_closed() {
                break;
            }
        }
    } else {
        out.text(render_table(&rows))?;
        for table in installed.unwrap_or_else(warned) {
            out.text(format!("\n{table}"))?;
        }
    }
    Ok(0)
}

/// Say on stderr why the installed packages could not be listed. The plugins of this build
/// are listed all the same.
fn warned(fail: Fail) -> Vec<String> {
    fail.print();
    Vec::new()
}

/// Whether `name` is the id of a plugin that this build installs.
pub(crate) fn is_builtin(name: &str) -> bool {
    let mut plugins = builtins().into_iter();
    plugins.any(|plugin| plugin.manifest().id == name)
}

/// `servo plugin enable|disable <name>`.
pub(crate) fn set(name: &str, enabled: bool, json: bool) -> Result<u8, Fail> {
    if let Some(code) = packages::set(name, enabled, json)? {
        return Ok(code);
    }
    let toggle = toggle(name, enabled)?;
    let mut out = Out::stdout();
    if json {
        out.line(toggle_json(&toggle))?;
    } else {
        out.text(render_toggle(&toggle, enabled))?;
    }
    Ok(0)
}

/// Enable or disable one plugin in the user config, refused as
/// `servo plugin enable|disable` refuses it, without printing anything.
pub(crate) fn toggle(name: &str, enabled: bool) -> Result<PluginToggle, Fail> {
    let sources = crate::app::sources_for(verbs::PLUGIN_ADMIN, &[])?;
    let (sources, setup, set) = crate::app::load_from(&sources, verbs::PLUGIN_ADMIN.plugin_set()?)?;
    // One command searches the project once. Each read below still reads the files.
    let walk = sources.walk();
    let sources = sources.with_walk(walk);
    let runtime = admin::runtime_view_parts(
        setup.runtime.default_provider_api().as_deref(),
        Some(setup.runtime.sandbox_mode()),
        &set,
        None,
    );
    let stored_key = setup.runtime.stored_key(None);
    let reload_sources = sources.clone();
    let toggle = admin::set_enabled(
        admin::ToggleRequest {
            sources: &sources,
            set: &set,
            id: name,
            enabled,
            required: REQUIRED,
            runtime: &runtime,
            stored_key: stored_key.as_ref(),
        },
        || validate_candidate(&sources, name, enabled),
        || {
            let (_, set) = load_validated(&reload_sources, enabled)?;
            Ok(set)
        },
    )
    .map_err(crate::app::fail_plugin)?;
    Ok(toggle)
}

fn lift_config(error: servo_agent_core::ConfigError) -> PluginError {
    let mut lifted = PluginError::new(error.problem(), error.hint());
    if let Some(source) = error.source() {
        lifted = lifted.with_source(source);
    }
    lifted
}

/// Register `builtins` from a workspace's settings. Every plugin set the command
/// line builds comes through here, so each is handed the workspace's host context
/// and the configured prices.
///
/// Neither kind of [`Load`] checks the selected provider and executor: a listing
/// and a toggle have to work when the configuration names an unregistered one, so
/// that enabling the plugin which supplies it can repair the config.
pub(crate) fn register_from(
    builtins: &[Arc<dyn Plugin>],
    settings: &PluginSettings,
    pricing: &PriceTable,
    sources: &Sources,
    load: Load,
) -> Result<PluginSet, PluginError> {
    let host = crate::app::host_context(sources).with_extension(pricing.clone());
    let workflows = crate::workflows::support(settings, &host, sources);
    let host = host.with_extension(workflows);
    let host = match load {
        Load::Again(registering) => host.with_extension(registering),
        Load::Full | Load::Listing => host,
    };
    match load {
        Load::Full | Load::Again(_) => block_on(PluginSet::load_in(
            builtins,
            settings,
            REQUIRED,
            program(),
            &host,
        )),
        Load::Listing => block_on(PluginSet::load_for_administration_in(
            builtins,
            settings,
            REQUIRED,
            program(),
            &host,
        )),
    }
}

/// [`register_from`] over the plugins this build installs.
pub(crate) fn register(
    settings: &PluginSettings,
    pricing: &PriceTable,
    sources: &Sources,
    load: Load,
) -> Result<PluginSet, PluginError> {
    register_from(&installed(sources), settings, pricing, sources, load)
}

/// The plugins of this build, with what a program said of its agent.
pub(crate) fn installed(sources: &Sources) -> Vec<Arc<dyn Plugin>> {
    let mut plugins = builtins();
    // First, so that the program's own commands lead the list.
    if let Some(agent) = &sources.agent {
        plugins.insert(0, crate::described::plugin(agent));
    }
    plugins
}

/// Check plugin settings a config edit would produce: every plugin's own
/// settings, and the provider and executor selections against what registers.
///
/// An external program that cannot run is not refused here, as for a disable:
/// an edit that leaves such a plugin alone must still be writable.
///
/// A provider that reads its key from the secret store needs an enabled store,
/// whichever key the edit touched: `secrets: { "disabled": true }` is as much a
/// disable as `servo plugin disable secrets`, and gets the same refusal.
pub(crate) fn check_settings(
    settings: &servo_agent_core::PluginSettings,
    runtime: &servo_agent_core::RuntimeSelection,
    pricing: &PriceTable,
    sources: &Sources,
) -> Result<(), PluginError> {
    let set = load_settings(settings, runtime, pricing, sources, false)?;
    match runtime.stored_key(None) {
        Some(key) if set.secret_store().is_none() => Err(PluginError::new(
            format!(
                "no plugin provides a secret store, which provider {} reads its key from",
                key.provider
            ),
            format!(
                "replace the secret {} with providers.{}.api_key_env, or keep the plugin that \
                 provides the store enabled",
                key.secret, key.provider
            ),
        )),
        _ => Ok(()),
    }
}

/// Whether every plugin takes the settings of `setup`, for what a config sets under
/// `experimental`.
pub(crate) fn takes(setup: &servo_agent_core::PromptSetup, sources: &Sources) -> bool {
    check_settings(&setup.plugins, &setup.runtime, &setup.pricing, sources).is_ok()
}

/// The set a toggle produces, validated. Turning a plugin off has to work while
/// an external program is missing, so only turning one on insists that every
/// program can run.
fn load_settings(
    settings: &PluginSettings,
    runtime: &servo_agent_core::RuntimeSelection,
    pricing: &PriceTable,
    sources: &Sources,
    enabling: bool,
) -> Result<PluginSet, PluginError> {
    let load = if enabling { Load::Full } else { Load::Listing };
    let set = register(settings, pricing, sources, load)?
        .with_other_apis(crate::outside::provider_apis(sources));
    set.validate_runtime(runtime)?;
    Ok(set)
}

/// Load a config from disk and validate its plugin set against its provider and
/// executor selections, deciding on the project's trust after that read as
/// [`validate_candidate`] does.
pub(crate) fn load_validated(
    sources: &Sources,
    enabling: bool,
) -> Result<(servo_agent_core::PromptSetup, PluginSet), PluginError> {
    let loaded = LoadedConfig::read_reviewed(&mut sources.clone()).map_err(lift_config)?;
    let setup = loaded.prompt_setup();
    let set = load_settings(
        &setup.plugins,
        &setup.runtime,
        &setup.pricing,
        loaded.sources(),
        enabling,
    )?;
    Ok((setup, set))
}

/// Validate the plugin set a toggle would produce before the config is written.
///
/// The config is read here and not taken from the caller: the toggle runs this
/// under the config lock, after any edit another process made in the meantime. The
/// project's trust is decided after that read, whatever review `sources` hold.
pub(crate) fn validate_candidate(
    sources: &Sources,
    id: &str,
    enabled: bool,
) -> Result<(), PluginError> {
    let loaded = LoadedConfig::read_reviewed(&mut sources.clone()).map_err(lift_config)?;
    let setup = loaded.prompt_setup();
    let mut settings = setup.plugins.clone();
    if enabled {
        if let Some(entry) = settings.get_mut(id) {
            entry.remove("disabled");
        }
    } else {
        settings
            .entry(id.to_owned())
            .or_default()
            .insert("disabled".to_owned(), serde_json::Value::Bool(true));
    }
    load_settings(
        &settings,
        &setup.runtime,
        &setup.pricing,
        loaded.sources(),
        enabled,
    )
    .map(|_| ())
}

fn toggle_json(toggle: &PluginToggle) -> String {
    let row = Row::from(toggle.plugin.clone());
    let mut value: serde_json::Value =
        serde_json::from_str(&row.json()).expect("a listing row is a JSON object");
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "config_path".to_owned(),
            serde_json::json!(toggle.config_path),
        );
        object.insert("changed".to_owned(), serde_json::json!(toggle.changed));
        object.insert("apply".to_owned(), serde_json::json!(toggle.apply.as_str()));
    }
    sorted(value).to_string()
}

fn render_toggle(toggle: &PluginToggle, enabled: bool) -> String {
    let verb = if enabled { "enabled" } else { "disabled" };
    let state = if toggle.changed {
        format!("{verb} {}", toggle.plugin.id)
    } else if enabled {
        format!("{} is already enabled", toggle.plugin.id)
    } else {
        format!("{} is already disabled", toggle.plugin.id)
    };
    let mut text = state;
    if let Some(path) = &toggle.config_path {
        text.push_str(&format!(" in {path}"));
    }
    text.push_str(&format!("; takes effect {}\n", toggle.apply.as_str()));
    if toggle.changed {
        text.push_str(&render_table(&[Row::from(toggle.plugin.clone())]));
    }
    text
}

/// What each installed plugin contributes, attributed back to it.
fn rows(set: &PluginSet) -> Vec<Row> {
    admin::listing(set, REQUIRED)
        .into_iter()
        .map(Row::from)
        .collect()
}

fn render_table(rows: &[Row]) -> String {
    let headers = [
        "ID",
        "VERSION",
        "STATE",
        "COMMANDS",
        "HOOKS",
        "PROMPTS",
        "SLASH",
        "ADORNMENTS",
        "STATUSES",
        "DICTATION",
        "CHANGES",
        "SPENDING",
        "FRONTENDS",
        "STORES",
        "REDACTORS",
        "PROVIDERS",
        "EXECUTORS",
        "POLICIES",
        "EXTERNAL",
        "READS",
        "DESCRIPTION",
    ]
    .map(|header| match header {
        "ID" | "VERSION" | "STATE" => table::column(header, Gives::Nothing),
        "DESCRIPTION" => table::column(header, Gives::TwoLines),
        parts => table::column(parts, Gives::Nothing).extra(),
    })
    .to_vec();
    let body = rows
        .iter()
        .map(|row| {
            vec![
                row.id.clone(),
                row.version.clone(),
                row.state(),
                column(&row.commands),
                column(
                    &row.hooks
                        .iter()
                        .map(|(point, _)| point.as_str())
                        .collect::<Vec<_>>(),
                ),
                column(
                    &row.prompts
                        .iter()
                        .map(|(id, order)| format!("{id}@{order}"))
                        .collect::<Vec<_>>(),
                ),
                column(&row.slash_commands),
                column(
                    &row.prompt_adornments
                        .iter()
                        .map(|(id, slot, order)| format!("{id}@{slot}:{order}"))
                        .collect::<Vec<_>>(),
                ),
                column(
                    &row.statuses
                        .iter()
                        .map(|(id, priority)| format!("{id}@{priority}"))
                        .collect::<Vec<_>>(),
                ),
                column(&row.dictations),
                column(&row.change_sources),
                column(&row.spending_sources),
                column(&row.frontends),
                column(&row.secret_stores),
                column(&row.redactors),
                column(&row.providers),
                column(&row.executors),
                column(&row.context_policies),
                column(&row.external_commands),
                column(if row.reads_sessions {
                    &["sessions"]
                } else {
                    &[]
                }),
                row.description.clone(),
            ]
        })
        .collect();
    crate::table::render(headers, body)
}

/// An empty list as the one character that says so, so a blank column cannot be
/// mistaken for one that lost its values.
fn column<S: AsRef<str>>(items: &[S]) -> String {
    if items.is_empty() {
        return "-".to_owned();
    }
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    items.join(", ")
}

impl Row {
    fn state(&self) -> String {
        let mut state = if self.enabled { "on" } else { "off" }.to_owned();
        if self.required {
            state.push_str(" (required)");
        }
        state
    }

    /// The row as one JSON object, on one line.
    fn json(&self) -> String {
        let hooks: Vec<serde_json::Value> = self
            .hooks
            .iter()
            .map(|(point, phase)| serde_json::json!({ "point": point, "phase": phase }))
            .collect();
        let prompts: Vec<serde_json::Value> = self
            .prompts
            .iter()
            .map(|(id, order)| serde_json::json!({ "id": id, "order": order }))
            .collect();
        let prompt_adornments: Vec<serde_json::Value> = self
            .prompt_adornments
            .iter()
            .map(|(id, slot, order)| {
                serde_json::json!({ "id": id, "slot": slot.as_str(), "order": order })
            })
            .collect();
        let statuses: Vec<serde_json::Value> = self
            .statuses
            .iter()
            .map(|(id, priority)| serde_json::json!({ "id": id, "priority": priority }))
            .collect();
        sorted(serde_json::json!({
            "kind": "builtin",
            "id": self.id,
            "version": self.version,
            "description": self.description,
            "enabled": self.enabled,
            "required": self.required,
            "commands": self.commands,
            "hooks": hooks,
            "prompts": prompts,
            "slash_commands": self.slash_commands,
            "prompt_adornments": prompt_adornments,
            "statuses": statuses,
            "dictations": self.dictations,
            "change_sources": self.change_sources,
            "spending_sources": self.spending_sources,
            "frontends": self.frontends,
            "secret_stores": self.secret_stores,
            "redactors": self.redactors,
            "executors": self.executors,
            "providers": self.providers,
            "context_policies": self.context_policies,
            "external_commands": self.external_commands,
            "reads_sessions": self.reads_sessions,
        }))
        .to_string()
    }
}

#[cfg(test)]
mod config_schema_tests;
#[cfg(test)]
mod tests;
