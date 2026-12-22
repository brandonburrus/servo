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

use serde_json::Map;
use servo_agent_core::{CorePlugin, PluginError, PluginSet, Sources, admin};
use servo_agent_sdk::{
    Frontend, Manifest, Plugin, PluginConfig, PluginListing, PluginToggle, PriceTable,
    PromptAdornment, PromptAdornmentSlot, RegisteredPromptAdornment, RegisteredSlashCommand,
    RegisteredStatus, Registry, Result, SlashCommand, StatusContribution,
};

use crate::args::Fail;
#[cfg(test)]
use servo_agent_core::PluginSettings;

/// The ids this build cannot start a session without.
///
/// Configuring `<id>.disabled` for one of these is an error rather than a
/// silent no-op: a person who set it meant to turn something off, and the build
/// cannot do that.
pub(crate) const REQUIRED: &[&str] = &["core", "headless"];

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
        Arc::new(Headless),
        secrets_plugin(),
        servo_agent_plugin_context::plugin(),
        servo_agent_plugin_compaction::plugin(),
        servo_agent_plugin_worktree::plugin(),
        servo_agent_plugin_checkpoints::plugin(),
        servo_agent_plugin_jobs::plugin(),
        servo_agent_plugin_btw::plugin(),
    ];
    plugins.extend(tui());
    plugins.push(servo_agent_plugin_sandbox::sandbox_plugin());
    plugins.push(servo_agent_plugin_context_files::plugin());
    plugins.push(servo_agent_plugin_skills::plugin());
    plugins.push(servo_agent_plugin_mcp::plugin());
    plugins.push(servo_agent_plugin_budgeting::plugin());
    plugins.push(servo_agent_plugin_hooks::plugin());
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

/// The terminal frontend, when this build has the `tui` feature.
///
/// The default build has it. A build configured without it still starts: what it
/// loses is the surface, not the session, and the headless surface is still there
/// to run a turn.
#[cfg(feature = "tui")]
fn tui() -> Vec<Arc<dyn Plugin>> {
    vec![servo_agent_tui::plugin()]
}

#[cfg(not(feature = "tui"))]
fn tui() -> Vec<Arc<dyn Plugin>> {
    Vec::new()
}

/// The non-interactive surface: one turn, the answer, and out.
///
/// A plugin for the same reason the TUI is one: the surfaces a build can start are
/// contributions, and a build that links no terminal frontend still has this one.
#[derive(Clone, Copy, Debug, Default)]
struct Headless;

impl Plugin for Headless {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "headless",
            env!("CARGO_PKG_VERSION"),
            "The non-interactive surface: runs a session and prints the answer",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.frontend(Arc::new(crate::headless::Headless));
        Ok(())
    }
}

/// A surface this build can start, and the slash commands it can offer.
pub(crate) struct Surface {
    /// The frontend id the surface started under.
    pub(crate) id: String,
    /// The frontend registered under the requested id.
    pub(crate) frontend: Arc<dyn Frontend>,
    /// Every slash command the build's plugins registered, in load order.
    pub(crate) commands: Vec<Arc<dyn SlashCommand>>,
    /// Every prompt adornment the build's plugins registered, in load order.
    pub(crate) prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    /// Every live status the build's plugins registered, in load order.
    pub(crate) statuses: Vec<Arc<dyn StatusContribution>>,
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
    let statuses = statuses(plugins);
    contributions
        .frontends()
        .iter()
        .find(|registered| registered.frontend().id() == id)
        .cloned()
        .map(|registered| Surface {
            id: id.to_owned(),
            frontend: registered.into_frontend(),
            commands,
            prompt_adornments,
            statuses,
        })
}

/// Every slash command the loaded plugins registered, in load order.
pub(crate) fn commands(plugins: &PluginSet) -> Vec<Arc<dyn SlashCommand>> {
    plugins
        .contributions()
        .slash_commands()
        .iter()
        .cloned()
        .map(RegisteredSlashCommand::into_command)
        .collect()
}

/// Every prompt adornment the loaded plugins registered, in load order.
pub(crate) fn adornments(plugins: &PluginSet) -> Vec<Arc<dyn PromptAdornment>> {
    plugins
        .contributions()
        .prompt_adornments()
        .iter()
        .cloned()
        .map(RegisteredPromptAdornment::into_adornment)
        .collect()
}

/// Every live status the loaded plugins registered, in load order.
pub(crate) fn statuses(plugins: &PluginSet) -> Vec<Arc<dyn StatusContribution>> {
    let mut registered = plugins.contributions().statuses().to_vec();
    registered.sort_by_key(RegisteredStatus::priority);
    registered
        .into_iter()
        .map(RegisteredStatus::into_status)
        .collect()
}

/// The plugin that registers the frontend under `id`, read from the static list.
///
/// Asked only when the loaded set has no such surface, so a plugin the settings
/// turned off is named rather than reported as a surface the build never linked.
pub(crate) fn owner(id: &str) -> Result<Option<&'static str>> {
    for plugin in builtins() {
        let manifest = plugin.manifest();
        let mut registry = Registry::new(manifest.id);
        plugin.register(&mut registry, &PluginConfig::new(Map::new()))?;
        let contributions = registry.into_contributions();
        if contributions
            .frontends()
            .iter()
            .any(|registered| registered.frontend().id() == id)
        {
            return Ok(Some(manifest.id));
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
    /// Command names, in registration order.
    commands: Vec<String>,
    /// Hook point and priority, in registration order.
    hooks: Vec<(String, i32)>,
    /// Prompt block id and order.
    prompts: Vec<(String, i32)>,
    /// Slash-command names, in registration order.
    slash_commands: Vec<String>,
    /// Prompt-adornment id, slot and order, in registration order.
    prompt_adornments: Vec<(String, PromptAdornmentSlot, i32)>,
    /// Status ids and owner priority, in registration order.
    statuses: Vec<(String, i32)>,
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
            commands: contributions.commands,
            hooks: contributions
                .hooks
                .into_iter()
                .map(|hook| (hook.point, hook.priority))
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
pub(crate) fn ls(json: bool) -> Result<u8, Fail> {
    let set = crate::app::load_plugins_to_list(
        None,
        servo_agent_core::ProjectConfigPolicy::RequireTrust,
    )?;
    let rows = rows(&set);
    if json {
        for row in &rows {
            println!("{}", row.json());
        }
    } else {
        print!("{}", render_table(&rows));
    }
    Ok(0)
}

/// `servo plugin enable|disable <name>`.
pub(crate) fn set(name: &str, enabled: bool, json: bool) -> Result<u8, Fail> {
    let toggle = toggle(name, enabled)?;
    if json {
        println!("{}", toggle_json(&toggle));
    } else {
        print!("{}", render_toggle(&toggle, enabled));
    }
    Ok(0)
}

/// Enable or disable one plugin in the user config, refused as
/// `servo plugin enable|disable` refuses it, without printing anything.
pub(crate) fn toggle(name: &str, enabled: bool) -> Result<PluginToggle, Fail> {
    let sources = Sources::from_process()
        .map_err(crate::app::fail_from)?
        .with_project_config(servo_agent_core::ProjectConfigPolicy::RequireTrust);
    let setup = servo_agent_core::load_prompt_config(&sources).map_err(crate::app::fail_from)?;
    let set = load_unvalidated(&setup, &sources).map_err(crate::app::fail_plugin)?;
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
    .map_err(|error| Fail::new(error.problem(), error.hint()))?;
    Ok(toggle)
}

/// Load the plugin set without checking the selected provider and executor.
///
/// A listing and a toggle have to work even when the configuration names an
/// unregistered provider or executor, so enabling the plugin that supplies it can
/// repair the config. Validation happens on the candidate and after the write.
pub(crate) fn load_unvalidated(
    setup: &servo_agent_core::PromptSetup,
    sources: &Sources,
) -> Result<PluginSet, PluginError> {
    PluginSet::load_for_administration_in(
        &builtins(),
        &setup.plugins,
        REQUIRED,
        program(),
        &crate::app::host_context(sources).with_pricing(setup.pricing.clone()),
    )
}

/// Load and validate the plugin set for a config read without a model.
pub(crate) fn load_set(
    setup: &servo_agent_core::PromptSetup,
    sources: &Sources,
    enabling: bool,
) -> Result<PluginSet, PluginError> {
    load_settings(
        &setup.plugins,
        &setup.runtime,
        &setup.pricing,
        sources,
        enabling,
    )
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
        Some(key) if set.contributions().secret_stores().is_empty() => Err(PluginError::new(
            format!(
                "no plugin provides a secret store, which provider `{}` reads its key from",
                key.provider
            ),
            format!(
                "replace the secret `{}` with providers.{}.api_key_env, or keep the plugin that \
                 provides the store enabled",
                key.secret, key.provider
            ),
        )),
        _ => Ok(()),
    }
}

/// The set a toggle produces, validated. Turning a plugin off has to work while
/// an external program is missing, so only turning one on insists that every
/// program can run.
fn load_settings(
    settings: &servo_agent_core::PluginSettings,
    runtime: &servo_agent_core::RuntimeSelection,
    pricing: &PriceTable,
    sources: &Sources,
    enabling: bool,
) -> Result<PluginSet, PluginError> {
    let load = if enabling {
        PluginSet::load_in
    } else {
        PluginSet::load_for_administration_in
    };
    let host = crate::app::host_context(sources).with_pricing(pricing.clone());
    let set = load(&builtins(), settings, REQUIRED, program(), &host)?;
    set.validate_runtime(runtime)?;
    Ok(set)
}

/// Load a config from disk and validate its plugin set against its provider and
/// executor selections.
pub(crate) fn load_validated(
    sources: &Sources,
    enabling: bool,
) -> Result<(servo_agent_core::PromptSetup, PluginSet), PluginError> {
    let setup = servo_agent_core::load_prompt_config(sources)
        .map_err(|error| PluginError::new(error.problem(), error.hint()))?;
    let set = load_set(&setup, sources, enabling)?;
    Ok((setup, set))
}

/// Validate the plugin set a toggle would produce before the config is written.
///
/// The config is read here and not taken from the caller: the toggle runs this
/// under the config lock, after any edit another process made in the meantime.
pub(crate) fn validate_candidate(
    sources: &Sources,
    id: &str,
    enabled: bool,
) -> Result<(), PluginError> {
    let setup = servo_agent_core::load_prompt_config(sources)
        .map_err(|error| PluginError::new(error.problem(), error.hint()))?;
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
    load_settings(&settings, &setup.runtime, &setup.pricing, sources, enabled).map(|_| ())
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
    value.to_string()
}

fn render_toggle(toggle: &PluginToggle, enabled: bool) -> String {
    let verb = if enabled { "enabled" } else { "disabled" };
    let state = if toggle.changed {
        format!("{verb} `{}`", toggle.plugin.id)
    } else if enabled {
        format!("`{}` is already enabled", toggle.plugin.id)
    } else {
        format!("`{}` is already disabled", toggle.plugin.id)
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
        "FRONTENDS",
        "STORES",
        "REDACTORS",
        "PROVIDERS",
        "EXECUTORS",
        "POLICIES",
        "EXTERNAL",
        "DESCRIPTION",
    ]
    .map(str::to_owned)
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
                column(&row.frontends),
                column(&row.secret_stores),
                column(&row.redactors),
                column(&row.providers),
                column(&row.executors),
                column(&row.context_policies),
                column(&row.external_commands),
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
            .map(|(point, priority)| serde_json::json!({ "point": point, "priority": priority }))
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
        serde_json::json!({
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
            "frontends": self.frontends,
            "secret_stores": self.secret_stores,
            "redactors": self.redactors,
            "executors": self.executors,
            "providers": self.providers,
            "context_policies": self.context_policies,
            "external_commands": self.external_commands,
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::Hook;

    fn ids() -> Vec<&'static str> {
        builtins()
            .iter()
            .map(|plugin| plugin.manifest().id)
            .collect()
    }

    #[test]
    fn every_builtin_has_a_usable_unique_id() {
        let ids = ids();
        for id in &ids {
            assert!(Manifest::is_valid_id(id), "`{id}` is not a usable id");
        }
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "ids are unique: {ids:?}");
    }

    #[test]
    fn the_required_ids_are_what_the_build_installs() {
        for id in REQUIRED {
            assert!(ids().contains(id), "`{id}` is required but not installed");
        }
    }

    /// The worktree plugin is linked like the other shipped plugins, so its
    /// settings are validated and its slash commands registered in every build.
    #[test]
    fn the_build_links_the_worktree_plugin() {
        assert!(
            ids().contains(&servo_agent_plugin_worktree::ID),
            "{:?}",
            ids()
        );
    }

    /// The checkpoints plugin is linked like the other shipped plugins, so `/undo`
    /// exists and its settings are validated in every build, and it loads right
    /// after the worktree plugin whose checkouts it snapshots.
    #[test]
    fn the_build_links_the_checkpoints_plugin_after_the_worktree_plugin() {
        let ids = ids();
        let worktree = ids
            .iter()
            .position(|id| *id == servo_agent_plugin_worktree::ID)
            .expect("worktree is linked");
        assert_eq!(
            ids.get(worktree + 1),
            Some(&servo_agent_plugin_checkpoints::ID),
            "{ids:?}"
        );
    }

    /// The jobs plugin is linked like the other shipped plugins, so the `job`
    /// command and `/jobs` exist in every build and `jobs.disabled` works.
    #[test]
    fn the_build_links_the_jobs_plugin() {
        assert!(ids().contains(&servo_agent_plugin_jobs::ID), "{:?}", ids());
    }

    /// The side-question plugin is linked like the other shipped plugins, so
    /// `/btw` exists in every build and `servo plugin` can switch it off.
    #[test]
    fn the_build_links_the_btw_plugin() {
        assert!(ids().contains(&servo_agent_plugin_btw::ID), "{:?}", ids());
    }

    #[test]
    fn the_static_list_leads_with_core() {
        assert_eq!(ids().first(), Some(&"core"), "core sets the prompt base");
    }

    /// A frontend is chosen from what the build links, so a surface that is not
    /// linked is reported missing rather than silently replaced.
    #[test]
    fn the_build_selects_the_surfaces_it_links() {
        let set = loaded(&PluginSettings::default());
        let headless =
            surface("headless", &set).expect("the headless frontend is what this build has");
        assert_eq!(headless.frontend.id(), "headless");
        let tui = surface("tui", &set).expect("this build links the terminal surface");
        assert_eq!(tui.frontend.id(), "tui");
    }

    /// A turned-off surface is absent from the loaded set, so the plugin behind it
    /// is asked of the static list and named instead of the surface reading missing.
    #[test]
    fn the_plugin_behind_a_turned_off_surface_is_still_named() {
        let settings = PluginSettings::from([(
            "tui".to_owned(),
            serde_json::from_str(r#"{"disabled": true}"#).expect("a settings object"),
        )]);
        let set =
            PluginSet::load(&builtins(), &settings, REQUIRED, "servo").expect("the build loads");
        assert!(
            surface("tui", &set).is_none(),
            "a turned-off plugin registers no surface to start"
        );
        assert_eq!(
            owner("tui").expect("the build loads"),
            Some("tui"),
            "the plugin that would register it is named"
        );
        assert_eq!(
            owner("nothing"),
            Ok(None),
            "an id no plugin registers is a surface this build does not link"
        );
    }

    /// A disabled plugin registers nothing, so nothing it contributed is reachable
    /// through the surface either: a command that is off is off everywhere.
    #[test]
    fn a_disabled_plugin_contributes_no_commands_to_a_surface() {
        let on = surface("tui", &loaded(&PluginSettings::default())).expect("the surface starts");
        assert!(
            on.commands.iter().any(|command| command.name() == "model"),
            "the terminal surface brings `/model`"
        );
        let off = PluginSettings::from([(
            "tui".to_owned(),
            serde_json::json!({ "disabled": true })
                .as_object()
                .cloned()
                .expect("a settings object"),
        )]);
        assert!(
            surface("tui", &loaded(&off)).is_none(),
            "a disabled surface registers nothing and cannot be started"
        );
    }

    fn loaded(settings: &PluginSettings) -> PluginSet {
        PluginSet::load(&builtins(), settings, REQUIRED, "servo").expect("the build loads")
    }

    fn rows_of(settings: &PluginSettings) -> Vec<Row> {
        rows(&loaded(settings))
    }

    fn row<'a>(rows: &'a [Row], id: &str) -> &'a Row {
        rows.iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("`{id}` is not listed: {:?}", ids()))
    }

    /// Attribution is the whole point of the listing: a contribution belongs to
    /// the plugin that registered it, not to whichever plugin happened to load
    /// first.
    #[test]
    fn a_plugin_lists_its_own_contributions() {
        let rows = rows_of(&PluginSettings::default());
        let core = row(&rows, "core");
        assert!(core.enabled);
        assert!(core.required);
        assert_eq!(core.state(), "on (required)");
        assert_eq!(core.prompts, [("base".to_owned(), 0)]);
        assert_eq!(core.commands, ["ask-user"]);

        let headless = row(&rows, "headless");
        assert!(
            headless.commands.is_empty()
                && headless.hooks.is_empty()
                && headless.prompts.is_empty(),
            "a plugin that registers nothing still gets a row"
        );
    }

    #[test]
    fn the_table_says_which_column_is_empty() {
        let text = render_table(&rows_of(&PluginSettings::default()));
        assert_eq!(
            text.lines()
                .next()
                .expect("a header")
                .split_whitespace()
                .collect::<Vec<_>>(),
            [
                "ID",
                "VERSION",
                "STATE",
                "COMMANDS",
                "HOOKS",
                "PROMPTS",
                "SLASH",
                "ADORNMENTS",
                "STATUSES",
                "FRONTENDS",
                "STORES",
                "REDACTORS",
                "PROVIDERS",
                "EXECUTORS",
                "POLICIES",
                "EXTERNAL",
                "DESCRIPTION"
            ]
        );
        assert!(text.ends_with('\n'), "one row per line: {text}");
        let headless = text
            .lines()
            .find(|line| line.starts_with("headless"))
            .expect("headless is listed");
        assert_eq!(
            headless.split_whitespace().take(6).collect::<Vec<_>>(),
            [
                "headless",
                env!("CARGO_PKG_VERSION"),
                "on",
                "(required)",
                "-",
                "-"
            ],
            "a column with nothing in it reads as `-`"
        );
    }

    /// The cells of `id`'s line under the STORES and REDACTORS headers.
    fn store_cells(rows: &[Row], id: &str) -> (String, String) {
        let text = render_table(rows);
        let header = text.lines().next().expect("a header");
        let line = text
            .lines()
            .find(|line| line.starts_with(id))
            .expect("the plugin is listed");
        let cell = |name: &str| {
            let at = header
                .find(name)
                .unwrap_or_else(|| panic!("no {name}: {header}"));
            line[at..]
                .split("  ")
                .next()
                .expect("a cell")
                .trim()
                .to_owned()
        };
        (cell("STORES"), cell("REDACTORS"))
    }

    #[test]
    fn the_table_shows_the_secret_store_and_redactor_a_plugin_contributes() {
        let rows = rows_of(&PluginSettings::default());
        let secrets = row(&rows, "secrets");
        assert!(!secrets.secret_stores.is_empty() && !secrets.redactors.is_empty());
        assert_eq!(
            store_cells(&rows, "secrets"),
            (
                secrets.secret_stores.join(", "),
                secrets.redactors.join(", ")
            )
        );
    }

    #[test]
    fn the_table_shows_no_store_or_redactor_for_a_plugin_without_one() {
        let none = ("-".to_owned(), "-".to_owned());
        assert_eq!(
            store_cells(&rows_of(&PluginSettings::default()), "core"),
            none
        );
        let off = PluginSettings::from([(
            "secrets".to_owned(),
            serde_json::from_str(r#"{"disabled": true}"#).expect("a settings object"),
        )]);
        assert_eq!(store_cells(&rows_of(&off), "secrets"), none);
    }

    #[test]
    fn the_json_line_carries_what_a_script_needs() {
        let line = row(&rows_of(&PluginSettings::default()), "core").json();
        let value: serde_json::Value = serde_json::from_str(&line).expect("one JSON object");
        assert_eq!(value["id"], "core");
        assert_eq!(value["enabled"], true);
        assert_eq!(value["required"], true);
        assert_eq!(value["commands"], serde_json::json!(["ask-user"]));
        assert_eq!(
            value["prompts"],
            serde_json::json!([{ "id": "base", "order": 0 }])
        );
    }

    /// A plugin the settings turned off contributes nothing, so the only place it
    /// can still be named is the installed list. Naming it is the difference
    /// between "turn jobs back on" and "this build has no jobs".
    #[test]
    fn a_disabled_plugin_is_listed_with_nothing_under_it() {
        let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Hooked)];
        let settings = PluginSettings::from([(
            "hooked".to_owned(),
            serde_json::from_str(r#"{"disabled": true}"#).expect("a settings object"),
        )]);
        let set = PluginSet::load(&plugins, &settings, &["core"], "servo").expect("the list loads");
        let rows = rows(&set);
        let hooked = row(&rows, "hooked");
        assert!(!hooked.enabled);
        assert_eq!(hooked.state(), "off");
        assert!(hooked.hooks.is_empty(), "{hooked:?}");
    }

    /// A plugin that registers a hook and nothing else, so the hook column has
    /// something in it and the priority is not the default one.
    struct Hooked;

    impl Plugin for Hooked {
        fn manifest(&self) -> Manifest {
            Manifest::new("hooked", "1.2.3", "Registers one hook")
        }

        fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
            registry.hook(Arc::new(First));
            Ok(())
        }
    }

    struct First;

    #[async_trait::async_trait]
    impl Hook for First {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::ToolBefore
        }

        fn priority(&self) -> i32 {
            -5
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> Result<servo_agent_sdk::HookOutcome> {
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// A hook is attributed to its plugin like a command is, and the listing
    /// carries the priority: a point name alone cannot say where in the chain the
    /// hook runs.
    #[test]
    fn a_plugin_is_listed_with_the_hooks_it_registered() {
        let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Hooked)];
        let set = PluginSet::load(&plugins, &PluginSettings::default(), &["core"], "servo")
            .expect("the list loads");
        let rows = rows(&set);
        let hooked = row(&rows, "hooked");
        assert_eq!(hooked.hooks, [("tool_before".to_owned(), -5)]);
        assert!(
            row(&rows, "core").hooks.is_empty(),
            "a hook belongs to the plugin that registered it"
        );

        let text = render_table(&rows);
        let line = text
            .lines()
            .find(|line| line.starts_with("hooked"))
            .expect("hooked is listed");
        assert!(
            line.split_whitespace().any(|cell| cell == "tool_before"),
            "the hook reads in its own column: {line}"
        );

        let line = hooked.json();
        let value: serde_json::Value = serde_json::from_str(&line).expect("one JSON object");
        assert_eq!(
            value["hooks"],
            serde_json::json!([{ "point": "tool_before", "priority": -5 }])
        );
    }

    /// A plugin's commands are attributed to it, in registration order.
    #[test]
    fn a_plugin_is_listed_with_the_commands_it_registered() {
        use async_trait::async_trait;
        use servo_agent_sdk::{Command, CommandIo, CommandSpec, Invocation};

        struct First;

        #[async_trait]
        impl Command for First {
            fn spec(&self) -> CommandSpec {
                CommandSpec::new("first", "First", "first")
            }

            async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
                Ok(0)
            }
        }

        struct Second;

        #[async_trait]
        impl Command for Second {
            fn spec(&self) -> CommandSpec {
                CommandSpec::new("second", "Second", "second")
            }

            async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
                Ok(0)
            }
        }

        struct Commands;

        impl Plugin for Commands {
            fn manifest(&self) -> Manifest {
                Manifest::new("commands", "1.2.3", "Registers two commands")
            }

            fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
                registry.command(Arc::new(First));
                registry.command(Arc::new(Second));
                Ok(())
            }
        }

        let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Commands)];
        let set = PluginSet::load(&plugins, &PluginSettings::default(), &["core"], "servo")
            .expect("the list loads");
        let rows = rows(&set);
        let commands = row(&rows, "commands");
        assert!(!commands.required, "the plugin is optional");
        assert_eq!(commands.commands, ["first", "second"]);
    }

    #[test]
    fn a_listing_row_json_carries_every_contribution_kind() {
        let listing = PluginListing {
            id: "alpha".to_owned(),
            version: "1.2.3".to_owned(),
            description: "test plugin".to_owned(),
            enabled: true,
            required: false,
            owns_frontend: false,
            contributions: servo_agent_sdk::PluginContributionsListing {
                commands: vec!["run".to_owned()],
                hooks: vec![servo_agent_sdk::HookListing {
                    point: "session.start".to_owned(),
                    priority: 3,
                }],
                prompts: vec![servo_agent_sdk::PluginPromptListing {
                    id: "block".to_owned(),
                    order: 10,
                }],
                frontends: vec!["tui".to_owned()],
                slash_commands: vec!["thing".to_owned()],
                prompt_adornments: vec![servo_agent_sdk::PluginAdornmentListing {
                    id: "jobs".to_owned(),
                    slot: servo_agent_sdk::PromptAdornmentSlot::AboveRight,
                    order: 5,
                }],
                statuses: vec![servo_agent_sdk::PluginStatusListing {
                    id: "waiting".to_owned(),
                    priority: 2,
                }],
                secret_stores: vec!["store".to_owned()],
                redactors: vec!["redactor".to_owned()],
                executors: vec!["mode".to_owned()],
                providers: vec!["api".to_owned()],
                context_policies: vec!["policy".to_owned()],
                external_commands: vec!["ext".to_owned()],
            },
        };
        let row = Row::from(listing.clone());
        let value: serde_json::Value = serde_json::from_str(&row.json()).expect("a JSON object");
        assert_eq!(value["id"], "alpha");
        assert_eq!(value["enabled"], true);
        assert_eq!(value["required"], false);
        assert_eq!(value["commands"], serde_json::json!(["run"]));
        assert_eq!(
            value["hooks"],
            serde_json::json!([{"point": "session.start", "priority": 3}])
        );
        assert_eq!(
            value["prompts"],
            serde_json::json!([{"id": "block", "order": 10}])
        );
        assert_eq!(value["slash_commands"], serde_json::json!(["thing"]));
        assert_eq!(
            value["prompt_adornments"],
            serde_json::json!([{"id": "jobs", "slot": "above-right", "order": 5}])
        );
        assert_eq!(
            value["statuses"],
            serde_json::json!([{"id": "waiting", "priority": 2}])
        );
        assert_eq!(value["frontends"], serde_json::json!(["tui"]));
        assert_eq!(value["secret_stores"], serde_json::json!(["store"]));
        assert_eq!(value["redactors"], serde_json::json!(["redactor"]));
        assert_eq!(value["executors"], serde_json::json!(["mode"]));
        assert_eq!(value["providers"], serde_json::json!(["api"]));
        assert_eq!(value["context_policies"], serde_json::json!(["policy"]));
        assert_eq!(value["external_commands"], serde_json::json!(["ext"]));
    }

    #[test]
    fn a_toggle_reports_what_changed_where_and_when_it_applies() {
        let listing = PluginListing {
            id: "alpha".to_owned(),
            version: "1.2.3".to_owned(),
            description: "test".to_owned(),
            enabled: false,
            required: false,
            owns_frontend: false,
            contributions: servo_agent_sdk::PluginContributionsListing::default(),
        };
        let toggle = PluginToggle {
            plugin: listing,
            config_path: Some("/home/me/.servo/config.json".to_owned()),
            changed: true,
            apply: servo_agent_sdk::PluginApply::Reload,
        };
        let text = render_toggle(&toggle, false);
        assert!(text.contains("disabled `alpha`"), "{text}");
        assert!(text.contains("/home/me/.servo/config.json"), "{text}");
        assert!(text.contains("after /reload"), "{text}");
        assert!(text.contains("ID"), "the resulting row is printed: {text}");

        let unchanged = PluginToggle {
            changed: false,
            ..toggle.clone()
        };
        let text = render_toggle(&unchanged, false);
        assert!(text.contains("already disabled"), "{text}");
        assert!(!text.contains("ID"), "no row is repeated: {text}");
        let text = render_toggle(
            &PluginToggle {
                plugin: PluginListing {
                    enabled: true,
                    ..unchanged.plugin.clone()
                },
                changed: false,
                ..unchanged
            },
            true,
        );
        assert!(text.contains("already enabled"), "{text}");

        let json: serde_json::Value =
            serde_json::from_str(&toggle_json(&toggle)).expect("one JSON object");
        assert_eq!(json["id"], "alpha");
        assert_eq!(json["changed"], true);
        assert_eq!(json["apply"], "after /reload");
        assert_eq!(json["config_path"], "/home/me/.servo/config.json");
    }

    #[test]
    fn listing_works_without_selection_validation_but_set_rejects_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"model":{"default":"local/gpt"},"providers":{"local":{"api":"unknown_api","base_url":"http://x"}},"sandbox":{"mode":"none"}}"#,
        )
        .expect("write");
        let sources = Sources::new(dir.path()).with_user_config(&path);
        let setup =
            servo_agent_core::load_prompt_config(&sources).expect("structural config loads");
        let set = load_unvalidated(&setup, &sources).expect("listing needs no runtime validation");
        assert!(
            admin::listing(&set, REQUIRED)
                .iter()
                .any(|row| row.id == "core")
        );
        let error = load_set(&setup, &sources, true).expect_err("unknown provider api is rejected");
        assert!(error.problem().contains("unknown_api"), "{error}");
        let error =
            validate_candidate(&sources, "tui", false).expect_err("candidate is invalid too");
        assert!(error.problem().contains("unknown_api"), "{error}");

        std::fs::write(
            &path,
            r#"{"model":{"default":"local/gpt"},"providers":{"local":{"api":"chat_completions","base_url":"http://x","api_key_env":"K"}},"sandbox":{"mode":"none"}}"#,
        )
        .expect("write");
        let setup = servo_agent_core::load_prompt_config(&sources).expect("loads");
        load_set(&setup, &sources, true).expect("registered ids validate");
        validate_candidate(&sources, "tui", false).expect("disabling tui keeps the build valid");
        validate_candidate(&sources, "tui", true).expect("enabling tui is valid");
    }

    struct Reported(&'static str);

    impl StatusContribution for Reported {
        fn id(&self) -> &'static str {
            self.0
        }

        fn status(&self) -> Option<String> {
            Some(self.0.to_owned())
        }
    }

    struct Reporter {
        id: &'static str,
        priority: i32,
        states: &'static [&'static str],
    }

    impl Plugin for Reporter {
        fn manifest(&self) -> Manifest {
            let mut manifest = Manifest::new(self.id, "1.0.0", "reports a live status");
            manifest.priority = self.priority;
            manifest
        }

        fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
            for id in self.states {
                registry.status(Arc::new(Reported(id)));
            }
            Ok(())
        }
    }

    #[test]
    fn statuses_are_ordered_by_plugin_priority_then_load_order() {
        let plugins: Vec<Arc<dyn Plugin>> = vec![
            Arc::new(Reporter {
                id: "first",
                priority: 5,
                states: &["first"],
            }),
            Arc::new(Reporter {
                id: "urgent",
                priority: -5,
                states: &["urgent"],
            }),
            Arc::new(Reporter {
                id: "last",
                priority: 5,
                states: &["last"],
            }),
        ];
        let set = PluginSet::load(&plugins, &PluginSettings::default(), &[], "servo")
            .expect("the set loads");
        let ids: Vec<&'static str> = statuses(&set).iter().map(|status| status.id()).collect();
        assert_eq!(ids, ["urgent", "first", "last"]);
    }
}
