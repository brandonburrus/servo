//! Loading the build's plugins: validate them, honor their top-level entries, freeze them.
//!
//! The order is the static list order. A build's plugins are listed once in
//! `servo-agent`, and making that list the load order means the set a session runs
//! with is a function of the build rather than of iteration order somewhere.
//! `Manifest::priority` orders contributions against each other inside the prompt
//! and chains hooks; it never reorders plugins.
//!
//! A plugin registers once per `PluginSet`: at startup, and again when a session
//! explicitly reloads ([`Session::reload`](crate::session::Session::reload)). The
//! result is frozen for that set, so two sessions without a reload still agree
//! about what exists; reload swaps the whole set at once instead of registering
//! per turn.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};
use servo_agent_sdk::PluginRef;
use servo_agent_sdk::{
    API_VERSION, CommandSpec, ConfigScope, ContentPart, Contributions, Error, HostContext,
    Manifest, Message, ModelRequest, Plugin, PluginConfig, Redactor, RegisteredCommand,
    RegisteredContextPolicy, RegisteredExternalCommand, RegisteredHook, RegisteredProvider,
    Registry, Result, SecretStore, SecretsHandle, SettingsLayer, StreamRedaction, ToolCall,
};

use crate::prompt::{IndexEntry, base};

/// The most words a command summary may spend on the index line.
///
/// Past this the index stops being an index, so it warns rather than failing: a
/// long summary is a plugin to fix, not a session that cannot start.
pub const SUMMARY_MAX_WORDS: usize = 60;

/// Per-plugin settings, as the configuration layer hands them over: keyed by plugin
/// id, with one object of settings each.
pub type PluginSettings = BTreeMap<String, Map<String, Value>>;

/// A plugin loading problem, rendered as `error:` over a `hint:`.
///
/// Kept in the same two-line shape as a [`ConfigError`](crate::ConfigError) because
/// these are startup problems a person fixes in a config file or reports as a bug,
/// and both read the same on a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginError {
    problem: String,
    hint: String,
}

impl PluginError {
    /// A plugin problem and the thing to do about it.
    pub fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    /// What went wrong, without the hint.
    #[must_use]
    pub fn problem(&self) -> &str {
        &self.problem
    }

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.problem)
    }
}

impl std::error::Error for PluginError {}

/// The plugins a session runs with, and what they contributed.
///
/// Built by [`PluginSet::load`] at startup and again on explicit session reload,
/// then shared behind an `Arc`, so it is immutable by construction.
#[derive(Debug)]
pub struct PluginSet {
    installed: Vec<Installed>,
    contributions: Contributions,
    warnings: Vec<String>,
    /// The disabled plugins that own a frontend, learned only by the loads that
    /// administer a config.
    dormant_frontends: Vec<&'static str>,
}

/// One plugin the build links, and whether the settings left it on.
///
/// A disabled plugin is still part of the build, so it is still something a
/// listing has to be able to name: "this build has jobs and you turned it off"
/// is a different answer from "this build has no jobs".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The plugin's own description of itself.
    pub manifest: Manifest,
    /// Whether the settings left it on.
    pub enabled: bool,
}

impl PluginSet {
    /// Validate the build's plugins against their settings and register them.
    ///
    /// `plugins` is the static list, in load order, and `settings` is the
    /// top-level plugin entries from the configuration. `required` names the ids this
    /// build cannot run without: `servo-agent-core` does not know which plugins a
    /// links, so the composition root passes its own set rather than core guessing.
    /// `program` is the binary's own name, which a command cannot take: a shim
    /// sharing it could not be told apart from starting the harness.
    pub fn load(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
    ) -> std::result::Result<Self, PluginError> {
        Self::load_in(
            plugins,
            settings,
            required,
            program,
            &HostContext::default(),
        )
    }

    /// [`load`](Self::load) for the session whose workspace is `host`.
    ///
    /// Every plugin registers with that context, so one that contributes from the
    /// workspace (skills in a repository, say) reads the session's directory and
    /// trust rather than the process's.
    pub fn load_in(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
        host: &HostContext,
    ) -> std::result::Result<Self, PluginError> {
        Self::load_checking(plugins, settings, required, program, true, host)
    }

    /// [`load`](Self::load) for the commands that repair a config.
    ///
    /// An external program that cannot run is not refused, so the plugin naming it
    /// can still be listed and turned off. Nothing loaded this way hosts commands.
    pub fn load_for_administration(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
    ) -> std::result::Result<Self, PluginError> {
        Self::load_for_administration_in(
            plugins,
            settings,
            required,
            program,
            &HostContext::default(),
        )
    }

    /// [`load_for_administration`](Self::load_for_administration) for the session
    /// whose workspace is `host`.
    pub fn load_for_administration_in(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
        host: &HostContext,
    ) -> std::result::Result<Self, PluginError> {
        Self::load_checking(plugins, settings, required, program, false, host)
    }

    fn load_checking(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
        runnable: bool,
        host: &HostContext,
    ) -> std::result::Result<Self, PluginError> {
        let manifests = collect(plugins)?;
        check_configured_ids(&manifests, settings)?;

        // Every on/off decision is made before anything registers, so a config that
        // turns a required plugin off is reported as that rather than as whatever
        // the plugin ahead of it in the list failed to do.
        let mut decided = Vec::with_capacity(manifests.len());
        for manifest in &manifests {
            decided.push(is_enabled(settings, manifest, required)?);
        }

        let mut installed = Vec::with_capacity(manifests.len());
        let mut dormant_frontends = Vec::new();
        let mut contributions = Contributions::default();
        let secrets = SecretsHandle::new();
        for ((plugin, manifest), on) in plugins.iter().zip(&manifests).zip(decided) {
            if !on {
                if !runnable && owns_frontend(plugin.as_ref(), manifest) {
                    dormant_frontends.push(manifest.id);
                }
                installed.push(Installed {
                    manifest: *manifest,
                    enabled: false,
                });
                continue;
            }
            let mut registry = Registry::new(manifest.id)
                .with_priority(manifest.priority)
                .with_secrets(secrets.clone());
            let scoped = plugin_config(settings, manifest.id, host);
            plugin.register(&mut registry, &scoped).map_err(|error| {
                PluginError::new(
                    format!("the `{}` plugin could not register: {error}", manifest.id),
                    format!(
                        "check the `{}` entry in the config; if the settings are right, \
                         this is a bug in the plugin",
                        manifest.id
                    ),
                )
            })?;
            contributions.add(registry);
            installed.push(Installed {
                manifest: *manifest,
                enabled: true,
            });
        }

        check_command_names(&contributions, program)?;
        check_executors(&contributions)?;
        check_frontends(&contributions)?;
        let yielded = drop_yielding_slash_commands(&mut contributions);
        check_slash_commands(&contributions)?;
        check_secret_stores(&contributions)?;
        check_redactors(&contributions)?;
        check_providers(&contributions)?;
        check_context_policies(&contributions)?;
        check_statuses(&contributions)?;
        check_external_commands(&contributions, program, runnable)?;
        // Every plugin has registered, so the handle can name the store the build
        // actually has. A plugin kept a clone to read stored values later.
        secrets.provide(
            contributions
                .secret_stores()
                .first()
                .map(|registered| registered.store_arc()),
        );
        let mut warnings = summary_warnings(&contributions);
        warnings.extend(builtin_warnings(&contributions));
        warnings.extend(
            contributions
                .warnings()
                .iter()
                .map(|warning| format!("the `{}` plugin: {}", warning.plugin, warning.message)),
        );
        warnings.extend(yielded);

        Ok(Self {
            installed,
            dormant_frontends,
            contributions,
            warnings,
        })
    }

    /// Every plugin the build links, in load order, enabled or not.
    ///
    /// This is what a listing walks: a plugin that is off contributes nothing, so
    /// nothing else in the set remembers it.
    #[must_use]
    pub fn installed(&self) -> &[Installed] {
        &self.installed
    }

    /// The hook timeout each enabled plugin's manifest declares, keyed by plugin id.
    ///
    /// A plugin that says nothing is absent and gets the host's default. A
    /// configured `<id>.hook_timeout_s` is applied over these by the caller.
    #[must_use]
    pub fn default_hook_timeouts(&self) -> BTreeMap<String, std::time::Duration> {
        self.enabled()
            .filter_map(|manifest| {
                let seconds = manifest.hook_timeout_s?;
                Some((
                    manifest.id.to_owned(),
                    std::time::Duration::from_secs(seconds.max(1)),
                ))
            })
            .collect()
    }

    /// The enabled plugins, in load order.
    pub fn enabled(&self) -> impl Iterator<Item = &Manifest> {
        self.installed
            .iter()
            .filter(|installed| installed.enabled)
            .map(|installed| &installed.manifest)
    }

    /// Whether `id` supplies a frontend, so turning it on or off takes a new
    /// surface.
    ///
    /// A disabled plugin is only known to when this set was loaded with
    /// [`load_for_administration`](Self::load_for_administration).
    #[must_use]
    pub fn owns_frontend(&self, id: &str) -> bool {
        self.dormant_frontends.contains(&id)
            || self
                .contributions
                .frontends()
                .iter()
                .any(|frontend| frontend.plugin() == id)
    }

    /// Every command the enabled plugins install, in registration order.
    #[must_use]
    pub fn commands(&self) -> &[RegisteredCommand] {
        self.contributions.commands()
    }

    /// The hooks the enabled plugins registered, in registration order.
    #[must_use]
    pub fn hooks(&self) -> &[RegisteredHook] {
        self.contributions.hooks()
    }

    /// The factory registered for a `sandbox.mode` value, when one is enabled.
    #[must_use]
    pub fn executor(&self, id: &str) -> Option<&servo_agent_sdk::RegisteredExecutor> {
        self.contributions
            .executors()
            .iter()
            .find(|registered| registered.executor.id() == id)
    }

    /// The provider factory registered for a `providers.*.api` value.
    #[must_use]
    pub fn provider(&self, api: &str) -> Option<&RegisteredProvider> {
        self.contributions
            .providers()
            .iter()
            .find(|registered| registered.factory.api() == api)
    }

    /// The host-selected context policy.
    ///
    /// Selection stays host code rather than configuration: the policy of the
    /// enabled plugin with the highest manifest priority wins, `identity` is the
    /// choice only when no other policy is registered, and a tie keeps the first
    /// registration. Highest wins here, unlike hooks and prompt blocks, because a
    /// policy that wraps another must outrank the one it wraps.
    #[must_use]
    pub fn context_policy(&self) -> Arc<dyn servo_agent_sdk::ContextPolicy> {
        let mut chosen: Option<&RegisteredContextPolicy> = None;
        for registered in self.contributions.context_policies() {
            if registered.policy.id() == servo_agent_sdk::IDENTITY_CONTEXT_POLICY_ID {
                continue;
            }
            if chosen.is_none_or(|best| registered.priority > best.priority) {
                chosen = Some(registered);
            }
        }
        chosen.map_or_else(
            || Arc::new(servo_agent_sdk::IdentityContextPolicy) as Arc<_>,
            |registered| Arc::clone(&registered.policy),
        )
    }

    /// Resolve the configured provider/executor ids against this set.
    pub fn validate_config(
        &self,
        config: &crate::config::Config,
    ) -> std::result::Result<(), PluginError> {
        self.validate_selection(
            config
                .providers
                .iter()
                .map(|(name, provider)| (name.as_str(), provider.api.as_str())),
            &config.sandbox.mode,
        )
    }

    /// Resolve the provider api and executor selected without a complete model
    /// configuration against this set.
    pub fn validate_runtime(
        &self,
        runtime: &crate::config::RuntimeSelection,
    ) -> std::result::Result<(), PluginError> {
        self.validate_selection(runtime.configured_providers(), runtime.sandbox_mode())
    }

    fn validate_selection<'a>(
        &self,
        providers: impl IntoIterator<Item = (&'a str, &'a str)>,
        executor: &str,
    ) -> std::result::Result<(), PluginError> {
        for (name, api) in providers {
            if self.provider(api).is_none() {
                let known: Vec<&str> = self
                    .contributions
                    .providers()
                    .iter()
                    .map(|registered| registered.factory.api())
                    .collect();
                let hint = if api == "messages" {
                    "the Anthropic-compatible `messages` encoder is planned with the Anthropic \
                     provider plugin (F9 / S23); this build implements chat_completions only"
                        .to_owned()
                } else if known.is_empty() {
                    "no provider plugins are enabled".to_owned()
                } else {
                    format!("registered apis: {}", known.join(", "))
                };
                return Err(PluginError::new(
                    format!(
                        "the `{name}` provider uses api `{api}`, which no enabled plugin implements"
                    ),
                    hint,
                ));
            }
        }
        if self.executor(executor).is_none() {
            let known: Vec<&str> = self
                .contributions
                .executors()
                .iter()
                .map(|registered| registered.executor.id())
                .collect();
            let hint = match known.is_empty() {
                true => "no executor plugins are enabled".to_owned(),
                false => format!("registered executors: {}", known.join(", ")),
            };
            return Err(PluginError::new(
                format!("the configured sandbox mode `{executor}` has no enabled executor"),
                hint,
            ));
        }
        Ok(())
    }

    /// External executable commands contributed by enabled plugins.
    #[must_use]
    pub fn external_commands(&self) -> &[RegisteredExternalCommand] {
        self.contributions.external_commands()
    }

    /// Context policies contributed by enabled plugins.
    #[must_use]
    pub fn context_policies(&self) -> &[RegisteredContextPolicy] {
        self.contributions.context_policies()
    }

    /// The enabled plugins as the log records them.
    #[must_use]
    pub fn refs(&self) -> Vec<PluginRef> {
        self.enabled()
            .map(|manifest| PluginRef {
                id: manifest.id.to_owned(),
                version: manifest.version.to_owned(),
            })
            .collect()
    }

    /// What the enabled plugins contributed.
    #[must_use]
    pub fn contributions(&self) -> &Contributions {
        &self.contributions
    }

    /// The secret store the enabled plugins contributed, when one did.
    #[must_use]
    pub fn secret_store(&self) -> Option<Arc<dyn SecretStore>> {
        self.contributions
            .secret_stores()
            .first()
            .map(|registered| Arc::clone(&registered.store_arc()))
    }

    /// The redactor the enabled plugins contributed, when one did.
    #[must_use]
    pub fn redactor(&self) -> Option<Arc<dyn Redactor>> {
        self.contributions
            .redactors()
            .first()
            .map(|registered| Arc::clone(&registered.redactor_arc()))
    }

    /// The host boundary that applies the contributed redactor and secret store
    /// to text before it is persisted, displayed, or sent to the model.
    ///
    /// With no contributed redactor this is inert: the secret store is never
    /// read and every text passes through unchanged.
    #[must_use]
    pub fn redaction(&self) -> RedactionBoundary {
        RedactionBoundary::new(self.redactor(), self.secret_store())
    }

    /// Things that are worth saying but not worth refusing to start over.
    ///
    /// Startup prints them, and `session inspect` prints them with the prompt, so
    /// a plugin author sees them without reading the source of the host.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The command index, in the order it renders.
    ///
    /// Commands are ordered by their plugin's `priority` and then by name, so a
    /// plugin can put its commands at the top of the index without controlling the
    /// names of the others. The name is the tie-break because two plugins with the
    /// same priority are a common case and the order still has to be stable.
    #[must_use]
    pub fn index(&self) -> Vec<IndexEntry> {
        self.index_for(true)
    }

    /// The command index a surface with the given owner capability may see.
    ///
    /// An owner-only command is absent when no person is attached to answer its
    /// questions: a surface without an owner can neither run it nor wait on it.
    #[must_use]
    pub fn index_for(&self, owner: bool) -> Vec<IndexEntry> {
        let mut entries: Vec<(i32, IndexEntry)> = self
            .contributions
            .commands()
            .iter()
            .filter(|registered| owner || !registered.requires_owner())
            .map(|registered| {
                let spec = registered.spec();
                let summary = spec.one_line_summary();
                (
                    registered.priority(),
                    IndexEntry::new(spec.name.clone(), summary),
                )
            })
            .chain(
                self.contributions
                    .external_commands()
                    .iter()
                    .map(|registered| {
                        let spec = &registered.command.spec;
                        (
                            registered.priority,
                            IndexEntry::new(spec.name.clone(), spec.one_line_summary()),
                        )
                    }),
            )
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        entries.into_iter().map(|(_, entry)| entry).collect()
    }
}

/// Two plugins cannot install one command name.
///
/// A name is how the model reaches a command, so a duplicate would make the shim on
/// `PATH` ambiguous and the index list the same name twice. Registration order would
/// settle it silently, which is exactly the kind of bug that shows up as "the wrong
/// command ran".
fn check_executors(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in contributions.executors() {
        let id = registered.executor.id();
        if let Some((_, first)) = seen.iter().find(|(seen, _)| *seen == id) {
            return Err(PluginError::new(
                format!(
                    "the `{first}` and `{}` plugins both register the `{id}` sandbox executor",
                    registered.plugin
                ),
                "disable one of the plugins that registers it, or remove the duplicate",
            ));
        }
        seen.push((id, &registered.plugin));
    }
    Ok(())
}

fn check_providers(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in contributions.providers() {
        let api = registered.factory.api();
        if api.is_empty() {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin registered a provider with an empty api",
                    registered.plugin
                ),
                "an api id must be a non-empty string",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(id, _)| *id == api) {
            let (first, second) = (*first, &registered.plugin);
            return Err(PluginError::new(
                format!("the `{first}` and `{second}` plugins both register provider api `{api}`"),
                "only one provider factory can serve an api id; rename or disable one",
            ));
        }
        seen.push((api, &registered.plugin));
    }
    Ok(())
}

fn check_context_policies(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in contributions.context_policies() {
        let id = registered.policy.id();
        if id.is_empty() {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin registered a context policy with an empty id",
                    registered.plugin
                ),
                "a context policy id must be a non-empty string",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(seen, _)| *seen == id) {
            let (first, second) = (*first, &registered.plugin);
            return Err(PluginError::new(
                format!("the `{first}` and `{second}` plugins both register context policy `{id}`"),
                "only one context policy can own an id; rename or disable one",
            ));
        }
        seen.push((id, &registered.plugin));
    }
    Ok(())
}

fn check_external_commands(
    contributions: &Contributions,
    program: &str,
    runnable: bool,
) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in contributions.external_commands() {
        let spec = &registered.command.spec;
        if !CommandSpec::is_valid_name(&spec.name) {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin registers an external command named `{}`, which is not a \
                     valid command name",
                    registered.plugin, spec.name
                ),
                "a command name is lower case letters, digits, and hyphens, between 2 and 32 \
                 characters, and starts with a letter",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(name, _)| *name == spec.name) {
            let (first, second) = (*first, &registered.plugin);
            return Err(PluginError::new(
                format!(
                    "the `{first}` and `{second}` plugins both register a command named `{}`",
                    spec.name
                ),
                "a command name is how the model reaches it, so it has to be unique; rename one",
            ));
        }
        if let Some((_, why)) = RESERVED_COMMANDS
            .iter()
            .find(|(name, _)| *name == spec.name.as_str())
        {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin registers an external command named `{}`, which the \
                     harness answers to itself",
                    registered.plugin, spec.name
                ),
                format!("{why}; rename it"),
            ));
        }
        if spec.name == program {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin's external command `{}` collides with the harness binary",
                    registered.plugin, spec.name
                ),
                format!(
                    "the harness binary is named `{program}`, so a shim with that name would start \
                     the CLI instead of the command; rename it"
                ),
            ));
        }
        if let Some(existing) = contributions
            .commands()
            .iter()
            .find(|c| c.spec().name == spec.name)
        {
            return Err(PluginError::new(
                format!(
                    "the `{}` and `{}` plugins both register a command named `{}`",
                    existing.plugin(),
                    registered.plugin,
                    spec.name
                ),
                "a command name is how the model reaches it, so it has to be unique; rename one",
            ));
        }
        check_env_allowlist(&registered.plugin, "external command", spec)?;
        let path = &registered.command.program;
        if !path.is_absolute() {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin's external command `{}` has a relative program path `{}`",
                    registered.plugin,
                    spec.name,
                    path.display()
                ),
                "register an absolute path to an executable file",
            ));
        }
        let executable = std::fs::metadata(path)
            .map(|meta| meta.is_file() && is_executable(&meta))
            .unwrap_or(false);
        if runnable && !executable {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin's external command `{}` points at `{}`, which is not an \
                     executable file",
                    registered.plugin,
                    spec.name,
                    path.display()
                ),
                format!(
                    "install an executable there, or turn the plugin off with `{program} plugin \
                     disable {0}` (`{0}.disabled` in the config)",
                    registered.plugin
                ),
            ));
        }
        seen.push((spec.name.as_str(), &registered.plugin));
    }
    Ok(())
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    true
}

/// A command's allowlist names variables the dispatcher lets a caller pass in,
/// so both kinds of command are held to one rule.
fn check_env_allowlist(
    plugin: &str,
    kind: &str,
    spec: &CommandSpec,
) -> std::result::Result<(), PluginError> {
    let valid = spec.env_allowlist.iter().enumerate().all(|(i, name)| {
        CommandSpec::is_valid_env_name(name)
            && !name.starts_with("SERVO_")
            && !spec.env_allowlist[..i].contains(name)
    });
    if valid {
        return Ok(());
    }
    Err(PluginError::new(
        format!(
            "the `{plugin}` plugin's {kind} `{}` has an invalid env allowlist",
            spec.name
        ),
        "allowlist entries are unique environment variable names matching \
         [A-Za-z_][A-Za-z0-9_]* and cannot start with SERVO_",
    ))
}

/// Whether a plugin the settings turned off would supply a frontend.
///
/// It is asked to register into a registry that is thrown away, with no
/// settings, and nothing else it says is kept. One that cannot register that way
/// is taken to own none.
fn owns_frontend(plugin: &dyn Plugin, manifest: &Manifest) -> bool {
    let mut registry = Registry::new(manifest.id);
    plugin
        .register(&mut registry, &PluginConfig::new(Map::new()))
        .is_ok()
        && !registry.into_contributions().frontends().is_empty()
}

fn check_command_names(
    contributions: &Contributions,
    program: &str,
) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(String, &str)> = Vec::new();
    for registered in contributions.commands() {
        let spec = registered.spec();
        if let Some((_, why)) = RESERVED_COMMANDS
            .iter()
            .find(|(name, _)| *name == spec.name.as_str())
        {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin installs a command named `{}`, which the harness answers to \
                     itself",
                    registered.plugin(),
                    spec.name
                ),
                format!("{why}; rename it"),
            ));
        }
        if spec.name == program {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin installs a command named `{}`, which the harness answers to \
                     itself",
                    registered.plugin(),
                    spec.name
                ),
                format!(
                    "the harness binary is named `{program}`, so a shim with that name would start \
                     the CLI instead of the command; rename it"
                ),
            ));
        }
        if !CommandSpec::is_valid_name(&spec.name) {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin installs a command named `{}`, which is not a shape `PATH` \
                     can hold",
                    registered.plugin(),
                    spec.name
                ),
                "a command name is lower case letters, digits, and hyphens, between 2 and 32 \
                 characters, and starts with a letter",
            ));
        }
        if let Some((_, first)) = seen
            .iter()
            .find(|(name, _)| name.as_str() == spec.name.as_str())
        {
            let (first, second) = (*first, registered.plugin());
            return Err(PluginError::new(
                format!(
                    "the `{first}` and `{second}` plugins both install a command named `{}`",
                    spec.name
                ),
                "a command name is how the model reaches it, so it has to be unique; \
                 rename one of them",
            ));
        }
        check_env_allowlist(registered.plugin(), "command", spec)?;
        seen.push((spec.name.clone(), registered.plugin()));
    }
    Ok(())
}

/// Two plugins cannot install one frontend id, and a frontend id has to be a shape
/// a config key can name.
///
/// Which frontend runs is chosen by id, from the command line or the config, so two
/// plugins claiming one id is a startup error rather than a race.
fn check_frontends(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(String, &str)> = Vec::new();
    for registered in contributions.frontends() {
        let id = registered.frontend().id();
        if !CommandSpec::is_valid_name(id) {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin installs a frontend identified as `{id}`, which is not a \
                     shape the config can name",
                    registered.plugin()
                ),
                "a frontend id is lower case letters, digits, and hyphens, between 2 and 32 \
                 characters, and starts with a letter",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(seen, _)| seen == id) {
            let (first, second) = (*first, registered.plugin());
            return Err(PluginError::new(
                format!("the `{first}` and `{second}` plugins both install a `{id}` frontend"),
                "a frontend id is how the surface is chosen, so it has to be unique; rename one \
                 of them",
            ));
        }
        seen.push((id.to_owned(), registered.plugin()));
    }
    Ok(())
}

/// A slash command's name and aliases share one namespace, across every plugin.
///
/// A person types `/resume`; whichever plugin registered the spelling has to be the
/// one that runs, so a name, an alias, and another command's name cannot collide.
/// Take out the slash commands that give way to another plugin's spelling, and
/// say which.
///
/// A command that [yields](servo_agent_sdk::SlashCommand::yields) takes its names
/// from the workspace, so it cannot promise they are free. If a command that does
/// not yield already holds one of its spellings, the yielding one is dropped here
/// and reported, so [`check_slash_commands`] only sees real conflicts: two
/// commands the build itself claimed the same name for, or two that both yield.
fn drop_yielding_slash_commands(contributions: &mut Contributions) -> Vec<String> {
    let mut held: Vec<(String, String)> = Vec::new();
    for registered in contributions.slash_commands() {
        let command = registered.command();
        if command.yields() {
            continue;
        }
        let spellings = std::iter::once(command.name()).chain(command.aliases().iter().copied());
        for spelling in spellings {
            held.push((spelling.to_owned(), registered.plugin().to_owned()));
        }
    }
    let mut warnings = Vec::new();
    contributions.retain_slash_commands(|registered| {
        let command = registered.command();
        if !command.yields() {
            return true;
        }
        let spellings = std::iter::once(command.name()).chain(command.aliases().iter().copied());
        for spelling in spellings {
            if let Some((_, owner)) = held.iter().find(|(held, _)| held == spelling) {
                warnings.push(format!(
                    "`/{spelling}` from the `{}` plugin yields to the `{owner}` plugin's command \
                     of that name, so it is not available as a slash command",
                    registered.plugin()
                ));
                return false;
            }
        }
        true
    });
    warnings
}

fn check_slash_commands(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    // Every spelling ever claimed, with the command it reaches.
    let mut seen: Vec<(String, &str)> = Vec::new();
    for registered in contributions.slash_commands() {
        let command = registered.command();
        let canonical = command.name();
        let mut spellings = vec![canonical];
        spellings.extend(command.aliases().iter().copied());
        for spelling in spellings {
            if !CommandSpec::is_valid_spelling(spelling) {
                return Err(PluginError::new(
                    format!(
                        "the `{}` plugin installs a slash command spelled `/{spelling}`, which \
                         cannot be typed as one",
                        registered.plugin()
                    ),
                    "a slash command name is lower case letters, digits, and hyphens, between 1 \
                     and 32 characters, and starts with a letter",
                ));
            }
            if let Some((_, first)) = seen.iter().find(|(seen, _)| seen == spelling) {
                let (first, second) = (*first, registered.plugin());
                return Err(PluginError::new(
                    format!(
                        "`/{spelling}` reaches a command from `{first}` and one from `{second}`"
                    ),
                    "a name and every alias is one namespace, because that is what a person \
                     types; rename one of them",
                ));
            }
            seen.push((spelling.to_owned(), registered.plugin()));
        }
    }
    Ok(())
}

/// Where the host applies the contributed redactor to text it is about to
/// commit, display, or send to the model.
///
/// The host owns the boundaries; the enabled plugin owns the policy. The
/// boundary snapshots the store's already-resolved values for exact-match
/// redaction on each call; it never asks a store to enumerate its index or read
/// backend values. A store that has not resolved a value contributes nothing,
/// so the boundary degrades to whatever the [`Redactor`] can recognize alone.
/// With no redactor, every operation is a no-op.
#[derive(Default)]
struct RedactionFamily {
    redactor: RwLock<Option<Arc<dyn Redactor>>>,
    stores: RwLock<Vec<Arc<dyn SecretStore>>>,
    seeds: RwLock<Vec<String>>,
    /// The variables commands must not see, because a key was read from each.
    withheld: RwLock<BTreeSet<String>>,
}

#[derive(Clone, Default)]
pub struct RedactionBoundary {
    /// Shared between clones, and repointed when a reload or child boundary
    /// joins an existing family, so every handle already built over this
    /// boundary follows the live configuration.
    family: Arc<RwLock<Arc<RedactionFamily>>>,
}

impl fmt::Debug for RedactionBoundary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let family = self.family();
        f.debug_struct("RedactionBoundary")
            .field(
                "redactor",
                &family
                    .redactor
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(|redactor| redactor.id()),
            )
            .field(
                "stores",
                &family
                    .stores
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .map(|store| store.id())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl RedactionBoundary {
    /// Build a boundary from a contributed redactor and the store whose values
    /// are matched exactly alongside its own patterns.
    #[must_use]
    pub fn new(redactor: Option<Arc<dyn Redactor>>, store: Option<Arc<dyn SecretStore>>) -> Self {
        let family = RedactionFamily::default();
        *family.redactor.write().unwrap_or_else(|e| e.into_inner()) = redactor;
        if let Some(store) = store {
            family
                .stores
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .push(store);
        }
        Self {
            family: Arc::new(RwLock::new(Arc::new(family))),
        }
    }

    fn family(&self) -> Arc<RedactionFamily> {
        Arc::clone(&self.family.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// Add configured values that must never cross a boundary, such as endpoint
    /// URLs, header values, and environment credentials.
    #[must_use]
    pub fn with_seeds<I, S>(self, seeds: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.add_seeds(seeds);
        self
    }

    /// Add more configured values to an existing boundary, e.g. after a model
    /// switch resolved another endpoint and key.
    pub fn add_seeds<I, S>(&self, seeds: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.family().add_seeds(seeds);
    }

    /// Add the values another boundary has already seeded or resolved.
    ///
    /// A child session's boundary uses this to inherit its parent's resolved
    /// credentials before storing a prompt, without reading any secret store
    /// again.
    pub fn add_known_values_from(&self, other: &Self) {
        self.add_seeds(other.known_values());
    }

    /// Keep the variables `names` out of commands, along with any named before.
    pub fn withhold<I, S>(&self, names: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.family()
            .withheld
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .extend(names.into_iter().map(Into::into));
    }

    /// The variables this boundary's session keeps out of its commands, sorted.
    #[must_use]
    pub fn withheld(&self) -> Vec<String> {
        self.family()
            .withheld
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Join this boundary to `earlier`'s family and carry its protection over:
    /// every value it knew, every variable it withheld, and its redactor when
    /// this one has none.
    ///
    /// Existing clones of either boundary follow the joined family, so a reload
    /// or a child session reaches the telemetry, log, executor, and child
    /// handles already built over the startup boundary. This boundary's own
    /// redactor wins when it has one, and both secret stores stay available for
    /// values resolved later.
    pub fn inherit_from(&self, earlier: &Self) {
        let own = self.family();
        let own_redactor = own.redactor();
        let own_stores = own.stores();
        let own_seeds = own.known_values_without_store();
        let own_withheld = own.withheld();
        let target = earlier.family();
        if !Arc::ptr_eq(&own, &target) {
            let mut redactor = target.redactor.write().unwrap_or_else(|e| e.into_inner());
            if own_redactor.is_some() {
                *redactor = own_redactor;
            }
            drop(redactor);
            let mut stores = target.stores.write().unwrap_or_else(|e| e.into_inner());
            for store in own_stores {
                if !stores.iter().any(|existing| existing.id() == store.id()) {
                    stores.push(store);
                }
            }
            drop(stores);
            target.add_seeds(own_seeds);
            target.withhold(own_withheld);
        }
        *self.family.write().unwrap_or_else(|e| e.into_inner()) = target;
    }

    fn redactor(&self) -> Option<Arc<dyn Redactor>> {
        self.family()
            .redactor
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Compatibility no-op retained for callers that used to refresh the store
    /// before an operation. Stores now expose only values they have already
    /// resolved, without backend reads at host boundaries.
    pub async fn refresh(&self) {}

    /// Whether a redactor is installed, so trivial boundaries can skip fetches.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.redactor().is_some()
    }

    /// Redact one piece of text that is about to be persisted or displayed.
    #[must_use]
    pub fn redact_text(&self, text: &str) -> String {
        let Some(pass) = self.pass() else {
            return text.to_owned();
        };
        let mut redacted = text.to_owned();
        pass.text(&mut redacted);
        redacted
    }

    /// Redact a rendered system prompt before it is stored, hashed, or cited.
    ///
    /// Returning a prompt with the redacted text keeps the stored blob, the
    /// `system_prompt_sha256` in the session record, and the bytes sent to the
    /// model equal.
    #[must_use]
    pub fn redact_prompt(&self, prompt: &crate::prompt::Prompt) -> crate::prompt::Prompt {
        if !self.is_active() {
            return prompt.clone();
        }
        let redacted = self.redact_text(prompt.text());
        if redacted == prompt.text() {
            prompt.clone()
        } else {
            prompt.with_text(redacted)
        }
    }

    /// Snapshot the redactor and the store's lazily resolved values for one
    /// boundary crossing.
    pub(crate) fn pass(&self) -> Option<RedactionPass> {
        let redactor = self.redactor()?;
        let known = self.known_values();
        Some(RedactionPass { redactor, known })
    }

    pub(crate) fn known_values(&self) -> Vec<String> {
        let family = self.family();
        let mut values = family.known_values_without_store();
        for store in family.stores() {
            values.extend(store.known_values());
        }
        values.sort();
        values.dedup();
        values
    }

    /// Redact every failure string a provider may have put an opaque credential
    /// into, preserving the variant, status, and retry metadata.
    pub(crate) fn redact_error(&self, error: Error) -> Error {
        if !self.is_active() {
            return error;
        }
        let redact = |text: String| self.redact_text(&text);
        match error {
            Error::Connect(message) => Error::Connect(redact(message)),
            Error::Timeout(message) => Error::Timeout(redact(message)),
            Error::Status {
                status,
                message,
                retry_after_ms,
                api_error,
            } => Error::Status {
                status,
                message: redact(message),
                retry_after_ms,
                // Edited in place because the type is non-exhaustive: it cannot
                // be rebuilt from outside its crate.
                api_error: api_error.map(|mut api_error| {
                    api_error.kind = api_error.kind.map(&redact);
                    api_error.code = api_error.code.map(&redact);
                    api_error.param = api_error.param.map(&redact);
                    api_error
                }),
            },
            Error::Stream(message) => Error::Stream(redact(message)),
            Error::Decode(message) => Error::Decode(redact(message)),
            Error::Process(message) => Error::Process(redact(message)),
            Error::Invalid(message) => Error::Invalid(redact(message)),
            Error::Reentrant(message) => Error::Reentrant(redact(message)),
            Error::Locked(message) => Error::Locked(redact(message)),
            Error::Secret { problem, hint } => Error::Secret {
                problem: redact(problem),
                hint: redact(hint),
            },
            Error::Other(message) => Error::Other(redact(message)),
            other => other,
        }
    }
}

impl RedactionFamily {
    fn redactor(&self) -> Option<Arc<dyn Redactor>> {
        self.redactor
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn stores(&self) -> Vec<Arc<dyn SecretStore>> {
        self.stores
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn known_values_without_store(&self) -> Vec<String> {
        let mut values = self.seeds.read().unwrap_or_else(|e| e.into_inner()).clone();
        values.sort();
        values.dedup();
        values
    }

    fn withheld(&self) -> Vec<String> {
        self.withheld
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    fn add_seeds<I, S>(&self, seeds: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut guard = self.seeds.write().unwrap_or_else(|e| e.into_inner());
        guard.extend(
            seeds
                .into_iter()
                .map(|value| value.as_ref().to_owned())
                .filter(|value| !value.is_empty()),
        );
        guard.sort();
        guard.dedup();
    }

    fn withhold<I, S>(&self, names: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.withheld
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .extend(names.into_iter().map(Into::into));
    }
}

/// One redaction pass with the known values read when the boundary was crossed.
#[derive(Clone)]
pub(crate) struct RedactionPass {
    redactor: Arc<dyn Redactor>,
    known: Vec<String>,
}

impl fmt::Debug for RedactionPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedactionPass")
            .field("redactor", &self.redactor.id())
            .field("known", &self.known.len())
            .finish()
    }
}

impl RedactionPass {
    /// Redact a plain string in place, returning whether anything matched.
    pub(crate) fn text(&self, text: &mut String) -> bool {
        if text.is_empty() {
            return false;
        }
        let redaction = self.redactor.redact(text, &self.known);
        if redaction.count == 0 {
            return false;
        }
        *text = redaction.text;
        true
    }

    /// Redact a prefix that is safe to stream before the field is complete.
    pub(crate) fn stream(&self, text: &str) -> StreamRedaction {
        if text.is_empty() {
            return StreamRedaction::default();
        }
        self.redactor.redact_stream(text, &self.known)
    }

    /// Redact an optional string in place.
    pub(crate) fn optional(&self, text: &mut Option<String>) -> bool {
        text.as_mut().is_some_and(|text| self.text(text))
    }

    /// Redact a JSON arguments document without changing keys, key order,
    /// formatting, or non-string values when the redactor can name exactly what
    /// changed. Malformed arguments fall back to plain text redaction.
    pub(crate) fn arguments(&self, raw: &mut String) -> bool {
        if raw.is_empty() {
            return false;
        }
        let original = raw.clone();
        if serde_json::from_str::<serde_json::Value>(&original).is_ok() {
            if let Some((redacted, changed)) = self.redact_json_tokens(&original)
                && changed > 0
                && redacted != original
            {
                *raw = redacted;
                return true;
            }
            return false;
        }
        self.text(raw)
    }

    /// Redact the strings inside structured reasoning entries in place.
    ///
    /// The entries are the endpoint's own JSON and are echoed back to it, so
    /// only strings that matched change, object keys included: numbers and the
    /// shape of every entry stay as they arrived.
    pub(crate) fn details(&self, details: &mut Option<Vec<serde_json::Value>>) -> bool {
        details
            .iter_mut()
            .flatten()
            .fold(false, |changed, entry| self.json_strings(entry) | changed)
    }

    fn json_strings(&self, value: &mut serde_json::Value) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => self.text(text),
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |changed, item| self.json_strings(item) | changed),
            Value::Object(fields) => {
                let mut changed = false;
                // Rebuilt, because a key cannot be rewritten in place.
                for (mut key, mut field) in std::mem::take(fields) {
                    changed |= self.text(&mut key);
                    changed |= self.json_strings(&mut field);
                    // Two secrets redact to one placeholder, and neither entry
                    // may replace the other.
                    while fields.contains_key(&key) {
                        key.push('_');
                    }
                    fields.insert(key, field);
                }
                changed
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
        }
    }

    /// Redact a tool call's name and JSON arguments in place.
    pub(crate) fn tool_call(&self, call: &mut ToolCall) -> bool {
        let name = self.text(&mut call.name);
        let arguments = self.arguments(&mut call.arguments_raw);
        name || arguments
    }

    /// Redact a transcript message in place, returning whether anything changed.
    pub(crate) fn message(&self, message: &mut Message) -> bool {
        match message {
            Message::User { content, name } => {
                let mut changed = self.optional(name);
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= self.text(text);
                    }
                }
                changed
            }
            Message::Assistant {
                content,
                reasoning,
                reasoning_details,
                tool_calls,
                name,
                ..
            } => {
                let mut changed = self.text(content);
                changed |= self.optional(name);
                changed |= self.optional(reasoning);
                changed |= self.details(reasoning_details);
                for call in tool_calls {
                    changed |= self.tool_call(call);
                }
                changed
            }
            Message::Developer { content } => self.text(content),
            Message::Tool { content, .. } => self.text(content),
        }
    }

    /// Redact the model-visible request in place: the system prompt, every
    /// message, and every tool call's arguments.
    pub(crate) fn request(&self, request: &mut ModelRequest) -> bool {
        let mut changed = self.text(&mut request.system_prompt);
        for message in &mut request.messages {
            changed |= self.message(message);
        }
        changed
    }

    fn redact_json_tokens(&self, raw: &str) -> Option<(String, usize)> {
        let bytes = raw.as_bytes();
        let mut output = String::with_capacity(raw.len());
        let mut changed = 0;
        let mut cursor = 0;
        let mut containers: Vec<JsonContainer> = Vec::new();
        while cursor < bytes.len() {
            if bytes[cursor] != b'"' {
                let next = raw[cursor..]
                    .find('"')
                    .map_or(bytes.len(), |offset| cursor + offset);
                for &byte in &bytes[cursor..next] {
                    match byte {
                        b'{' => containers.push(JsonContainer::Object { key: None }),
                        b'[' => containers.push(JsonContainer::Array),
                        b'}' | b']' => {
                            containers.pop();
                        }
                        b',' => {
                            if let Some(JsonContainer::Object { key }) = containers.last_mut() {
                                *key = None;
                            }
                        }
                        _ => {}
                    }
                }
                output.push_str(&raw[cursor..next]);
                cursor = next;
                continue;
            }
            let start = cursor;
            cursor += 1;
            let mut escaped = false;
            let mut end = None;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b'\\' if !escaped => escaped = true,
                    b'"' if !escaped => {
                        end = Some(cursor);
                        cursor += 1;
                        break;
                    }
                    _ => escaped = false,
                }
                cursor += 1;
            }
            let Some(end) = end else {
                output.push_str(&raw[start..]);
                break;
            };
            let token = &raw[start..=end];
            let is_key = raw[end + 1..].trim_start().starts_with(':');
            if is_key {
                if let Some(JsonContainer::Object { key }) = containers.last_mut() {
                    *key = serde_json::from_str::<String>(token).ok();
                }
                output.push_str(token);
                continue;
            }
            if let Some(redacted) = self.redact_json_string_token(token)
                && redacted != token
            {
                output.push_str(&redacted);
                changed += 1;
                continue;
            }
            let current_key = match containers.last() {
                Some(JsonContainer::Object { key: Some(key) }) => Some(key.clone()),
                _ => None,
            };
            if let Some(key) = current_key
                && let Some(redacted) = self.redact_json_string_token_with_key(&key, token)
                && redacted != token
            {
                output.push_str(&redacted);
                changed += 1;
                continue;
            }
            output.push_str(token);
        }
        (changed > 0).then_some((output, changed))
    }

    /// Run the redactor against a one-member object so context-dependent rules
    /// (named credentials) can match, then return only the rewritten value.
    fn redact_json_string_token_with_key(&self, key: &str, token: &str) -> Option<String> {
        let encoded_key = serde_json::to_string(key).ok()?;
        let synthetic = format!("{{{encoded_key}:{token}}}");
        let redaction = self.redactor.redact(&synthetic, &self.known);
        if redaction.count == 0 {
            return None;
        }
        let prefix = json_value_prefix(&redaction.text)?;
        let value: serde_json::Value = serde_json::from_str(prefix).ok()?;
        let object = value.as_object()?;
        if object.len() != 1 {
            return None;
        }
        let redacted = object.get(key)?.as_str()?;
        serde_json::to_string(redacted).ok()
    }

    fn redact_json_string_token(&self, token: &str) -> Option<String> {
        let redaction = self.redactor.redact(token, &self.known);
        if redaction.count > 0 {
            if let Some(prefix) = json_value_prefix(&redaction.text) {
                return Some(prefix.to_owned());
            }
            if let Ok(encoded) =
                serde_json::to_string(&without_notice(redaction.text, redaction.count))
            {
                return Some(encoded);
            }
        }
        // Escapes inside a JSON string can split a pattern the redactor only
        // matches on the decoded value; retry on that value when the token
        // contains escapes.
        let inner = &token[1..token.len().saturating_sub(1)];
        if !inner.contains('\\') {
            return None;
        }
        let decoded = serde_json::from_str::<String>(token).ok()?;
        let redaction = self.redactor.redact(&decoded, &self.known);
        if redaction.count == 0 {
            return None;
        }
        serde_json::to_string(&without_notice(redaction.text, redaction.count)).ok()
    }
}

enum JsonContainer {
    Object { key: Option<String> },
    Array,
}

/// Drop the trailing count notice the secrets redactor appends when placing a
/// redaction inside a JSON string, where the notice is not part of the value.
fn without_notice(text: String, count: usize) -> String {
    let notice = format!("\n[redacted {count} secret(s)]");
    match text.strip_suffix(&notice) {
        Some(trimmed) => trimmed.to_owned(),
        None => text,
    }
}

/// The first complete JSON value at the start of `text`, without any suffix a
/// redactor appended after it.
fn json_value_prefix(text: &str) -> Option<&str> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
    values.next()?.ok()?;
    Some(&text[..values.byte_offset()])
}

/// A live status has a stable id inside its plugin, and no plugin repeats one.
fn check_statuses(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in contributions.statuses() {
        let id = registered.status().id();
        if !CommandSpec::is_valid_spelling(id) {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin installs a status identified as `{id}`, which is not a \
                     shape a status id can take",
                    registered.plugin()
                ),
                "a status id is lower case letters, digits, and hyphens, between 1 and 32 \
                 characters, and starts with a letter",
            ));
        }
        if seen
            .iter()
            .any(|(plugin, seen)| *plugin == registered.plugin() && *seen == id)
        {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin installs the `{id}` status twice",
                    registered.plugin()
                ),
                "give each status a unique id inside the plugin",
            ));
        }
        seen.push((registered.plugin(), id));
    }
    Ok(())
}

/// Two plugins cannot contribute one secret store.
fn check_secret_stores(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Option<&str> = None;
    for registered in contributions.secret_stores() {
        if let Some(first) = seen {
            return Err(PluginError::new(
                format!(
                    "the `{first}` and `{}` plugins both install a secret store",
                    registered.plugin()
                ),
                "a host has one place secrets live; remove one of the plugins",
            ));
        }
        seen = Some(registered.plugin());
    }
    Ok(())
}

/// Two plugins cannot contribute one redactor.
fn check_redactors(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Option<&str> = None;
    for registered in contributions.redactors() {
        if let Some(first) = seen {
            return Err(PluginError::new(
                format!(
                    "the `{first}` and `{}` plugins both install a redactor",
                    registered.plugin()
                ),
                "a host has one redaction policy; remove one of the plugins",
            ));
        }
        seen = Some(registered.plugin());
    }
    Ok(())
}

/// Names a plugin command cannot take, and why, because the harness answers to them.
///
/// A command is reached by its shim on the session's `PATH`, and that `PATH` entry
/// comes first, so a shim wins every lookup the session makes by name.
const RESERVED_COMMANDS: &[(&str, &str)] = &[
    (
        "servo",
        "the shim would sit where the harness binary is, and that binary reads `servo` as \"run \
         the CLI\"",
    ),
    (
        "bash",
        "every `bash` call the harness runs is looked up by name on the same `PATH`, so the call \
         would reach a shim instead of a shell",
    ),
];

/// Names `bash` answers itself, before it looks at `PATH`.
///
/// A command may take one, and the shim would still be installed: it just cannot be
/// reached, because the shell resolves the name to its own builtin — or parses it as
/// its own syntax — first. That is worth saying and not worth refusing, so it is a
/// warning.
const SHELL_BUILTINS: &[&str] = &[
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

/// Words the shell parses as syntax rather than as a command name.
///
/// The same warning applies for a stronger reason: `if` never reaches a lookup at
/// all, so a shim by that name is installed and unreachable in every call.
const SHELL_KEYWORDS: &[&str] = &[
    "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if", "in",
    "select", "then", "time", "until", "while",
];

/// Commands whose name the shell answers before it reaches `PATH`.
fn builtin_warnings(contributions: &Contributions) -> Vec<String> {
    contributions
        .commands()
        .iter()
        .filter_map(|registered| {
            let spec = registered.spec();
            let name = spec.name.as_str();
            let tail = "rename it, or reach it from a program that is not the shell";
            if SHELL_BUILTINS.contains(&name) {
                return Some(format!(
                    "the `{}` command is named after a shell builtin, so a `bash` call reaches \
                     the builtin and never its shim; {tail}",
                    spec.name
                ));
            }
            SHELL_KEYWORDS.contains(&name).then(|| {
                format!(
                    "the `{}` command is named after a shell keyword, so `bash` parses the call \
                     as its own syntax and never reaches the shim; {tail}",
                    spec.name
                )
            })
        })
        .collect()
}

/// Summaries that say nothing, or that spend more than [`SUMMARY_MAX_WORDS`] on the
/// index.
fn summary_warnings(contributions: &Contributions) -> Vec<String> {
    contributions
        .commands()
        .iter()
        .filter_map(|registered| {
            let spec = registered.spec();
            if spec.one_line_summary().is_empty() {
                return Some(format!(
                    "the `{}` command has no summary, so the index lists its name alone; \
                     say when the model should reach for it",
                    spec.name
                ));
            }
            let words = spec.summary_words();
            (words > SUMMARY_MAX_WORDS).then(|| {
                format!(
                    "the `{}` command's summary is {words} words, over the {SUMMARY_MAX_WORDS} \
                     it may spend on the index; shorten it",
                    spec.name
                )
            })
        })
        .collect()
}

/// Read and check every manifest, before any of them registers.
///
/// All the static checks happen here rather than inside the loop below so a build
/// with two broken plugins reports the first in list order rather than whichever one
/// registration would have reached first.
fn collect(plugins: &[Arc<dyn Plugin>]) -> std::result::Result<Vec<Manifest>, PluginError> {
    let mut manifests: Vec<Manifest> = Vec::with_capacity(plugins.len());
    for plugin in plugins {
        let manifest = plugin.manifest();
        if !Manifest::is_valid_id(manifest.id) {
            return Err(PluginError::new(
                format!("`{}` is not a usable plugin id", manifest.id),
                "a plugin id is lower case words joined by underscores, 2 to 32 \
                 characters, starting with a letter",
            ));
        }
        if !matches!(manifest.id, "tui" | "sandbox") && crate::config::is_reserved_root(manifest.id)
        {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin id collides with a reserved core config key",
                    manifest.id
                ),
                "core roots own those top-level keys; rename the plugin; `tui` and \
                 `sandbox` are the documented shared roots",
            ));
        }
        if manifests.iter().any(|other| other.id == manifest.id) {
            return Err(PluginError::new(
                format!("two plugins in this build are named `{}`", manifest.id),
                "a plugin id is how the config and the log name a plugin, so it has to \
                 be unique; this is a bug in the build",
            ));
        }
        if manifest.api_version != API_VERSION {
            return Err(PluginError::new(
                format!(
                    "the `{}` plugin targets servo-agent-sdk {}, but this servo is {}",
                    manifest.id, manifest.api_version, API_VERSION
                ),
                "rebuild the plugin against the servo-agent-sdk this servo ships",
            ));
        }
        manifests.push(manifest);
    }
    Ok(manifests)
}

/// Refuse a top-level plugin entry that names no plugin in the build.
///
/// Silently ignoring it would make `jobs.disabled = true` look applied in a
/// build without the jobs plugin, and the feature would then appear in a session the
/// moment it was linked in.
fn check_configured_ids(
    manifests: &[Manifest],
    settings: &PluginSettings,
) -> std::result::Result<(), PluginError> {
    let known: Vec<&str> = manifests.iter().map(|manifest| manifest.id).collect();
    for name in settings.keys() {
        if known.contains(&name.as_str()) {
            continue;
        }
        return Err(PluginError::new(
            format!("no plugin in this build is named `{name}`"),
            format!(
                "check the top-level key; core settings are {}; plugins in this build: {}",
                crate::config::CORE_ROOTS.join(", "),
                match known.is_empty() {
                    true => "none".to_owned(),
                    false => known.join(", "),
                }
            ),
        ));
    }
    Ok(())
}

/// The keys inside a plugin entry that belong to the host rather than the plugin.
///
/// The config schema validates them, so they are removed before a plugin sees its
/// settings. `command` and `args` stay reserved for the future subprocess host
/// (`F53`/`S142`); the schema rejects them until that host exists. A plugin that
/// derives its own type with `deny_unknown_fields` would otherwise refuse a config
/// that is valid.
const RESERVED: &[&str] = &["disabled", "hook_timeout_s", "command", "args"];

/// What plugin `id` is handed when it registers: its top-level block minus the keys
/// the host reserved, what each config file said about it on its own, and where the
/// set is being built.
///
/// Public so a caller that runs one plugin's code outside a full set, such as a
/// command that answers from a single plugin or an administration command, reads the
/// settings exactly as the session's own load does.
#[must_use]
pub fn plugin_config(settings: &PluginSettings, id: &str, host: &HostContext) -> PluginConfig {
    let mut scoped = settings.get(id).cloned().unwrap_or_default();
    let layers = scoped
        .remove(crate::config::PLUGIN_LAYERS_KEY)
        .map(|layers| settings_layers(&layers))
        .unwrap_or_default();
    for key in RESERVED {
        scoped.remove(*key);
    }
    PluginConfig::new(scoped)
        .with_layers(layers)
        .with_host(host.clone())
}

/// The per-file blocks the config layer embedded, with the reserved keys removed
/// from each as they are from the merged block.
fn settings_layers(layers: &Value) -> Vec<SettingsLayer> {
    let Some(layers) = layers.as_array() else {
        return Vec::new();
    };
    layers
        .iter()
        .filter_map(|layer| {
            let scope = match layer.get("scope")?.as_str()? {
                "user" => ConfigScope::User,
                "project" => ConfigScope::Project,
                _ => return None,
            };
            let file = layer.get("file")?.as_str()?.into();
            let mut settings = layer.get("settings")?.as_object()?.clone();
            for key in RESERVED.iter().chain(&[crate::config::PLUGIN_LAYERS_KEY]) {
                settings.remove(*key);
            }
            Some(SettingsLayer {
                scope,
                file,
                settings,
            })
        })
        .collect()
}

/// Whether this plugin runs, refusing to disable one the build needs.
fn is_enabled(
    settings: &PluginSettings,
    manifest: &Manifest,
    required: &[&str],
) -> std::result::Result<bool, PluginError> {
    // Only a literal `true` disables: the config layer already rejected anything
    // that is not a boolean, so a value that is not `true` here is not a disable.
    let disabled = settings
        .get(manifest.id)
        .and_then(|settings| settings.get("disabled"))
        == Some(&Value::Bool(true));
    if !disabled {
        return Ok(true);
    }
    if required.contains(&manifest.id) {
        return Err(PluginError::new(
            format!("the `{}` plugin cannot be disabled", manifest.id),
            format!(
                "remove `{}.disabled`; this build needs that plugin to start a \
                 session",
                manifest.id
            ),
        ));
    }
    Ok(false)
}

/// What `servo-agent-core` contributes: the loop, the built-in provider and executor,
/// the system prompt.
///
/// It is a plugin like any other except that it cannot be disabled, because a
/// session without the loop is not a session. It registers the built-in
/// `chat_completions` provider factory, `none` executor, and identity context
/// policy through the same [`Registry`] path plugins use.
#[derive(Clone, Copy, Debug, Default)]
pub struct CorePlugin;

impl Plugin for CorePlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "core",
            env!("CARGO_PKG_VERSION"),
            "The agent loop, the built-in provider and executor, and the system prompt",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        // The base prompt is a contribution so another plugin can render above it.
        // The command index is not: it is built from the commands the other plugins
        // registered, which are not known until they have all registered.
        config.expect_no_settings()?;
        registry.executor(std::sync::Arc::new(crate::exec::LocalExecutorFactory));
        registry.provider(std::sync::Arc::new(crate::provider::ChatCompletionsFactory));
        registry.context_policy(std::sync::Arc::new(servo_agent_sdk::IdentityContextPolicy));
        registry.prompt(base());
        registry.command(std::sync::Arc::new(crate::ask_user::AskUser));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use serde_json::json;
    use servo_agent_sdk::PromptEnv;
    use servo_agent_sdk::{
        Command, CommandIo, CommandSpec, Error, Frontend, FrontendServices, FrontendStart,
        Invocation, PromptContribution, Redaction, Redactor, SecretEntry, SecretStore, SecretValue,
        SessionHandle, SessionManager, SlashCommand, StatusContribution,
    };

    use super::*;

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
        warnings: Vec<&'static str>,
        statuses: Vec<&'static str>,
        store: bool,
        redactor: bool,
        provider: Option<&'static str>,
        executor: Option<&'static str>,
        policy: Option<&'static str>,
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
                warnings: Vec::new(),
                statuses: Vec::new(),
                store: false,
                redactor: false,
                provider: None,
                executor: None,
                policy: None,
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
            self.manifest.priority = priority;
            self
        }

        fn with_hook_timeout(mut self, seconds: u64) -> Self {
            self.manifest.hook_timeout_s = Some(seconds);
            self
        }

        fn failing(mut self) -> Self {
            self.fail = true;
            self
        }
    }

    impl Plugin for TestPlugin {
        fn manifest(&self) -> Manifest {
            self.manifest
        }

        fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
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
                registry.slash_command(Arc::new(Typed {
                    name,
                    aliases,
                    yields: false,
                }));
            }
            for name in &self.yielding {
                registry.slash_command(Arc::new(Typed {
                    name,
                    aliases: &[],
                    yields: true,
                }));
            }
            for message in &self.warnings {
                registry.warning(*message);
            }
            for id in &self.statuses {
                registry.status(Arc::new(TestStatus(id)));
            }
            if self.store {
                registry.secret_store(Arc::new(TestStore));
            }
            if self.redactor {
                registry.redactor(Arc::new(TestRedactor));
            }
            if let Some(api) = self.provider {
                registry.provider(Arc::new(TestProviderFactory(api)));
            }
            if let Some(id) = self.executor {
                registry.executor(Arc::new(TestExecutorFactory(id)));
            }
            if let Some(id) = self.policy {
                registry.context_policy(Arc::new(TestPolicy(id)));
            }
            Ok(())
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

    impl servo_agent_sdk::ProviderFactory for TestProviderFactory {
        fn api(&self) -> &str {
            self.0
        }

        fn create(
            &self,
            _endpoint: &servo_agent_sdk::ProviderEndpoint,
            _model: &str,
        ) -> Result<Arc<dyn servo_agent_sdk::Provider>> {
            Err(Error::Other("the test never creates a provider".to_owned()))
        }
    }

    struct TestExecutorFactory(&'static str);

    impl servo_agent_sdk::ExecutorFactory for TestExecutorFactory {
        fn id(&self) -> &str {
            self.0
        }

        fn availability(&self) -> std::result::Result<(), String> {
            Ok(())
        }

        fn create(
            &self,
            _context: &servo_agent_sdk::ExecutorContext,
        ) -> Result<Arc<dyn servo_agent_sdk::Executor>> {
            Err(Error::Other(
                "the test never creates an executor".to_owned(),
            ))
        }
    }

    struct TestPolicy(&'static str);

    impl servo_agent_sdk::ContextPolicy for TestPolicy {
        fn id(&self) -> &str {
            self.0
        }

        fn view(
            &self,
            snapshot: &servo_agent_sdk::SessionSnapshot,
        ) -> Vec<servo_agent_sdk::Message> {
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
            Ok(vec![SecretEntry {
                name: "known".to_owned(),
                updated_at: None,
            }])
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
            Redaction {
                text: output,
                count,
            }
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
            CommandSpec::new(self.name, self.summary, format!("usage: {}", self.name))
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

        async fn run(
            &self,
            _manager: Arc<dyn SessionManager>,
            _start: FrontendStart,
        ) -> Result<u8> {
            Ok(0)
        }
    }

    /// A slash command that does nothing, so a test can look at its names alone.
    struct Typed {
        name: &'static str,
        aliases: &'static [&'static str],
        yields: bool,
    }

    #[async_trait]
    impl SlashCommand for Typed {
        fn name(&self) -> &str {
            self.name
        }

        fn aliases(&self) -> &[&str] {
            self.aliases
        }

        fn yields(&self) -> bool {
            self.yields
        }

        fn summary(&self) -> &str {
            "a test command"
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

    impl PromptContribution for Block {
        fn id(&self) -> &'static str {
            "block"
        }

        fn order(&self) -> i32 {
            self.order
        }

        fn render(&self, _: &PromptEnv) -> Option<String> {
            Some((*self.text).to_owned())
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

    impl Plugin for StrictPlugin {
        fn manifest(&self) -> Manifest {
            Manifest::new("jobs", "0.0.1", "a plugin with strict settings")
        }

        fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> Result<()> {
            let settings: Strict = config.parse()?;
            assert_eq!(settings.mine, 7);
            Ok(())
        }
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
        let set = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap();
        let ids: Vec<&str> = set
            .contributions()
            .prompts()
            .iter()
            .map(servo_agent_sdk::RegisteredPrompt::plugin)
            .collect();
        assert_eq!(ids, ["core", "jobs"]);
    }

    #[test]
    fn a_disabled_plugin_is_not_asked_to_register() {
        let plugins = arced(vec![
            TestPlugin::new("core"),
            TestPlugin::new("jobs").failing(),
        ]);
        let set = PluginSet::load(
            &plugins,
            &settings(r#"{"jobs": {"disabled": true}}"#),
            &["core"],
            "servo",
        )
        .expect("a disabled plugin does not register");
        let ids: Vec<&str> = set.enabled().map(|manifest| manifest.id).collect();
        assert_eq!(ids, ["core"]);
    }

    #[test]
    fn the_enabled_set_is_the_static_list_order() {
        let plugins = arced(vec![TestPlugin::new("zeta"), TestPlugin::new("alpha")]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        let ids: Vec<&str> = set.enabled().map(|manifest| manifest.id).collect();
        assert_eq!(ids, ["zeta", "alpha"], "priority does not reorder plugins");
    }

    #[test]
    fn the_log_records_id_and_version() {
        let plugins = arced(vec![TestPlugin::new("core")]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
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
        let error = PluginSet::load(
            &plugins,
            &settings(r#"{"core": {"disabled": true}}"#),
            &["core"],
            "servo",
        )
        .unwrap_err();
        assert!(
            error.problem().contains("`core` plugin cannot be disabled"),
            "{error}"
        );
        assert!(error.hint().contains("core.disabled"), "{error}");
    }

    #[test]
    fn disabling_a_plugin_that_is_not_required_is_allowed() {
        let plugins = arced(vec![TestPlugin::new("core"), TestPlugin::new("jobs")]);
        let set = PluginSet::load(
            &plugins,
            &settings(r#"{"jobs": {"disabled": true}}"#),
            &["core"],
            "servo",
        )
        .unwrap();
        assert_eq!(set.enabled().count(), 1);
    }

    #[test]
    fn a_disabled_plugin_is_still_installed() {
        let plugins = arced(vec![TestPlugin::new("core"), TestPlugin::new("jobs")]);
        let set = PluginSet::load(
            &plugins,
            &settings(r#"{"jobs": {"disabled": true}}"#),
            &["core"],
            "servo",
        )
        .unwrap();
        let installed: Vec<(&str, bool)> = set
            .installed()
            .iter()
            .map(|installed| (installed.manifest.id, installed.enabled))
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
        let set = PluginSet::load(
            &plugins,
            &settings(r#"{"jobs": {"disabled": false}}"#),
            &[],
            "servo",
        )
        .unwrap();
        assert_eq!(set.enabled().count(), 1);
    }

    #[test]
    fn an_unknown_plugin_block_is_refused() {
        let plugins = arced(vec![TestPlugin::new("core")]);
        let error =
            PluginSet::load(&plugins, &settings(r#"{"seats": {}}"#), &[], "servo").unwrap_err();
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
            let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
            assert!(
                error
                    .problem()
                    .contains("collides with a reserved core config key"),
                "{id}: {error}"
            );
        }

        for id in ["tui", "sandbox"] {
            PluginSet::load(
                &arced(vec![TestPlugin::new(id)]),
                &settings("{}"),
                &[],
                "servo",
            )
            .unwrap_or_else(|error| {
                panic!("`{id}` is a documented shared-root exception: {error}")
            });
        }
    }

    #[test]
    fn host_tui_settings_are_refused_when_the_tui_plugin_is_absent() {
        let plugins = arced(vec![TestPlugin::new("core")]);
        let error = PluginSet::load(
            &plugins,
            &settings(r#"{"tui": {"disabled": true, "bash_verbosity": "command"}}"#),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            error
                .problem()
                .contains("no plugin in this build is named `tui`"),
            "{error}"
        );

        let with_tui = arced(vec![TestPlugin::new("core"), TestPlugin::new("tui")]);
        PluginSet::load(
            &with_tui,
            &settings(r#"{"tui": {"disabled": true, "hook_timeout_s": 5}}"#),
            &[],
            "servo",
        )
        .expect("a build that links `tui` owns the host settings");
    }

    #[test]
    fn host_sandbox_settings_are_refused_when_the_sandbox_plugin_is_absent() {
        let plugins = arced(vec![TestPlugin::new("core")]);
        let error = PluginSet::load(
            &plugins,
            &settings(r#"{"sandbox": {"disabled": true, "mode": "none"}}"#),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            error
                .problem()
                .contains("no plugin in this build is named `sandbox`"),
            "{error}"
        );

        let with_sandbox = arced(vec![TestPlugin::new("core"), TestPlugin::new("sandbox")]);
        PluginSet::load(
            &with_sandbox,
            &settings(r#"{"sandbox": {"disabled": true, "mode": "none"}}"#),
            &[],
            "servo",
        )
        .expect(
            "a build that links `sandbox` owns the host settings without receiving policy keys",
        );
    }

    #[test]
    fn an_empty_build_names_no_plugins_to_configure() {
        let error = PluginSet::load(&[], &settings(r#"{"seats": {}}"#), &[], "servo").unwrap_err();
        assert!(
            error.hint().contains("plugins in this build: none"),
            "{error}"
        );
    }

    #[test]
    fn a_malformed_id_is_refused() {
        let plugins = arced(vec![TestPlugin::new("Bad_Id")]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("not a usable plugin id"),
            "{error}"
        );
    }

    #[test]
    fn two_plugins_with_one_id_are_refused() {
        let plugins = arced(vec![TestPlugin::new("jobs"), TestPlugin::new("jobs")]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(error.problem().contains("named `jobs`"), "{error}");
        assert_eq!(
            error.hint(),
            "a plugin id is how the config and the log name a plugin, so it has to be unique; this is a bug in the build"
        );
    }

    #[test]
    fn a_plugin_from_another_api_major_is_refused() {
        let mut plugin = TestPlugin::new("jobs");
        plugin.manifest.api_version = API_VERSION + 1;
        let error =
            PluginSet::load(&arced(vec![plugin]), &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("targets servo-agent-sdk"),
            "{error}"
        );
    }

    #[test]
    fn a_register_failure_names_the_plugin() {
        let plugins = arced(vec![TestPlugin::new("jobs").failing()]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("`jobs` plugin could not register"),
            "{error}"
        );
        assert!(error.hint().contains("`jobs` entry"), "{error}");
    }

    #[test]
    fn two_plugins_cannot_install_one_command_name() {
        let plugins = arced(vec![
            TestPlugin::new("core"),
            TestPlugin::new("jobs").with_command("job", "run a command"),
            TestPlugin::new("shell").with_command("job", "wait for one"),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap_err();
        assert_eq!(
            error.problem(),
            "the `jobs` and `shell` plugins both install a command named `job`"
        );
        assert!(error.hint().contains("has to be unique"), "{error}");
    }

    #[test]
    fn a_command_cannot_take_the_harness_own_name() {
        let plugins = arced(vec![
            TestPlugin::new("core"),
            TestPlugin::new("jobs").with_command("servo", "be the harness"),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap_err();
        assert_eq!(
            error.problem(),
            "the `jobs` plugin installs a command named `servo`, which the harness answers to \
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
        let error =
            PluginSet::load(&plugins, &settings("{}"), &["core"], "servo-fixture").unwrap_err();
        assert_eq!(
            error.problem(),
            "the `jobs` plugin installs a command named `servo-fixture`, which the harness answers \
             to itself"
        );
        assert!(
            error
                .hint()
                .contains("harness binary is named `servo-fixture`"),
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
        let error = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap_err();
        assert!(error.problem().contains("named `bash`"), "{error}");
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
        let set =
            PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").expect("a warning only");
        assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
        assert!(
            set.warnings()[0].contains("shell keyword"),
            "{:?}",
            set.warnings()
        );
        assert!(
            set.warnings()[0].contains("never reaches the shim"),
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
        let set =
            PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").expect("a warning only");
        assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
        assert!(
            set.warnings()[0].contains("shell builtin"),
            "{:?}",
            set.warnings()
        );
        assert!(
            set.warnings()[0].contains("`printf`"),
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
        let error = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap_err();
        assert_eq!(
            error.problem(),
            "the `jobs` plugin installs a command named `Job_List`, which is not a shape `PATH` \
             can hold"
        );
    }

    #[test]
    fn a_status_id_follows_the_command_shape_and_fails_the_load() {
        let plugins = arced(vec![
            TestPlugin::new("core"),
            TestPlugin::new("jobs").with_status("Wait_Now"),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap_err();
        assert_eq!(
            error.problem(),
            "the `jobs` plugin installs a status identified as `Wait_Now`, which is not a shape a \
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
        let error = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap_err();
        assert_eq!(
            error.problem(),
            "the `jobs` plugin installs the `waiting` status twice"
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
        let set = PluginSet::load(&plugins, &settings("{}"), &["core"], "servo").unwrap();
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
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo")
            .expect("a warning is not a failure");
        assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
        assert!(
            set.warnings()[0].contains("over the 60"),
            "{:?}",
            set.warnings()
        );
        assert!(set.warnings()[0].contains("`job`"), "{:?}", set.warnings());
    }

    #[test]
    fn a_command_with_no_summary_warns() {
        let plugins = arced(vec![TestPlugin::new("jobs").with_command("job", "  ")]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
        assert!(
            set.warnings()[0].contains("`job` command has no summary"),
            "{:?}",
            set.warnings()
        );
    }

    #[test]
    fn a_wrapped_summary_is_one_index_line() {
        let plugins = arced(vec![
            TestPlugin::new("jobs").with_command("job", "run\n  a  command\tin the background"),
        ]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        assert_eq!(set.index()[0].summary, "run a command in the background");
    }

    #[test]
    fn a_summary_at_the_limit_is_accepted() {
        let summary = "word ".repeat(SUMMARY_MAX_WORDS);
        let summary: &'static str = Box::leak(summary.trim_end().to_owned().into_boxed_str());
        let plugins = arced(vec![TestPlugin::new("jobs").with_command("job", summary)]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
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
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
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
        let set = PluginSet::load(
            &arced(vec![TestPlugin::new("core")]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap();
        assert!(set.contributions().prompts().is_empty());

        let mut registry = Registry::new("core");
        CorePlugin
            .register(&mut registry, &PluginConfig::new(Map::new()))
            .unwrap();
        assert_eq!(
            registry.into_contributions().prompts()[0]
                .contribution()
                .id(),
            "base"
        );
    }

    #[test]
    fn the_reserved_keys_do_not_reach_the_plugin() {
        let plugins = vec![Arc::new(StrictPlugin) as Arc<dyn Plugin>];
        PluginSet::load(
            &plugins,
            &settings(r#"{"jobs": {"disabled": false, "hook_timeout_s": 5, "mine": 7}}"#),
            &[],
            "servo",
        )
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
        let error = PluginSet::load(
            &plugins,
            &settings(r#"{"core": {"disabled": true}}"#),
            &["core"],
            "servo",
        )
        .unwrap_err();
        assert!(
            error.problem().contains("`core` plugin cannot be disabled"),
            "{error}"
        );
    }

    #[test]
    fn a_plugin_with_no_settings_refuses_a_table() {
        let plugins = vec![Arc::new(CorePlugin) as Arc<dyn Plugin>];
        let error = PluginSet::load(
            &plugins,
            &settings(r#"{"core": {"disabeld": true}}"#),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            error.problem().contains("`core` plugin could not register"),
            "{error}"
        );
        assert!(
            error
                .problem()
                .contains("takes none, but was given `disabeld`"),
            "{error}"
        );
        PluginSet::load(&plugins, &settings("{}"), &[], "servo")
            .expect("no settings is the normal case");
    }

    #[test]
    fn a_secret_store_and_redactor_are_exposed_from_the_enabled_set() {
        let plugins = arced(vec![TestPlugin::new("core").with_store().with_redactor()]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");
        assert_eq!(set.secret_store().expect("store").id(), "test-store");
        assert_eq!(set.redactor().expect("redactor").id(), "test-redactor");
    }

    #[test]
    fn the_host_boundary_consumes_a_contributed_redactor_and_store() {
        let plugins = arced(vec![TestPlugin::new("core").with_store().with_redactor()]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");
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
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");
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
                    .map(|name| SecretEntry {
                        name: name.clone(),
                        updated_at: None,
                    })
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
                    Redaction {
                        text: text.replace("hunterhunter2", "[redacted]"),
                        count: 1,
                    }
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
            api_error: None,
        });
        match error {
            Error::Status {
                status,
                message,
                retry_after_ms,
                ..
            } => {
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

    #[test]
    fn two_plugins_cannot_install_one_secret_store() {
        let plugins = arced(vec![
            TestPlugin::new("core").with_store(),
            TestPlugin::new("jobs").with_store(),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error
                .problem()
                .contains("the `core` and `jobs` plugins both install a secret store"),
            "{error}"
        );
    }

    #[test]
    fn two_plugins_cannot_install_one_redactor() {
        let plugins = arced(vec![
            TestPlugin::new("core").with_redactor(),
            TestPlugin::new("jobs").with_redactor(),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error
                .problem()
                .contains("the `core` and `jobs` plugins both install a redactor"),
            "{error}"
        );
    }

    #[test]
    fn a_disabled_plugin_contributes_no_secret_store() {
        let plugins = arced(vec![TestPlugin::new("core").with_store()]);
        let set = PluginSet::load(
            &plugins,
            &settings(r#"{"core": {"disabled": true}}"#),
            &[],
            "servo",
        )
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

    impl Plugin for Watcher {
        fn manifest(&self) -> Manifest {
            Manifest::new(self.id, "0.0.1", "a plugin that watches what it is given")
        }

        fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
            *self.seen.settings.lock().unwrap() = Some(config.settings().clone());
            *self.seen.layers.lock().unwrap() = config.layers().to_vec();
            let handle = registry.secrets();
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

        PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");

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

        PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");

        assert!(first_seen.kept().store().is_none());
        assert!(second_seen.kept().store().is_none());
    }

    #[test]
    fn a_disabled_secrets_plugin_gives_the_handle_no_store() {
        let (mcp, seen) = watcher("mcp");
        let plugins = vec![mcp, test_plugin(TestPlugin::new("core").with_store())];

        PluginSet::load(
            &plugins,
            &settings(r#"{"core": {"disabled": true}}"#),
            &[],
            "servo",
        )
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

        PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");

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
        PluginSet::load(
            &[first, test_plugin(TestPlugin::new("core").with_store())],
            &settings("{}"),
            &[],
            "servo",
        )
        .expect("the first load");
        let (second, second_seen) = watcher("mcp");
        PluginSet::load(
            &[second, test_plugin(TestPlugin::new("core").with_store())],
            &settings(r#"{"core": {"disabled": true}}"#),
            &[],
            "servo",
        )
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

        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();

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

        PluginSet::load(&[mcp], &entries, &[], "servo").expect("loads");

        assert_eq!(
            Value::Object(seen.settings()),
            json!({"mode": "fast"}),
            "the merged block lost the host's reserved keys and the layers"
        );
        assert_eq!(
            seen.layers(),
            vec![
                SettingsLayer {
                    scope: ConfigScope::User,
                    file: "/home/u/.servo/config.json".into(),
                    settings: json!({"mode": "slow", "kept": 1})
                        .as_object()
                        .cloned()
                        .unwrap(),
                },
                SettingsLayer {
                    scope: ConfigScope::Project,
                    file: "/repo/.servo.json".into(),
                    settings: json!({"mode": "fast"}).as_object().cloned().unwrap(),
                },
            ],
            "each layer lost the reserved keys too, and kept its own order"
        );
    }

    #[test]
    fn a_plugin_with_no_layers_key_or_no_block_gets_no_layers() {
        let (mcp, seen) = watcher("mcp");
        PluginSet::load(
            &[mcp],
            &settings(r#"{"mcp": {"mode": "fast"}}"#),
            &[],
            "servo",
        )
        .expect("loads");
        assert!(seen.layers().is_empty());
        assert_eq!(Value::Object(seen.settings()), json!({"mode": "fast"}));

        let (bare, bare_seen) = watcher("mcp");
        PluginSet::load(&[bare], &settings("{}"), &[], "servo").expect("loads");
        assert!(bare_seen.layers().is_empty());
        assert!(bare_seen.settings().is_empty());
    }

    #[test]
    fn layers_that_are_not_an_array_are_ignored() {
        for layers in ["\"forged\"", "5", "null", "{\"scope\": \"user\"}"] {
            let (mcp, seen) = watcher("mcp");
            let entries = settings(&format!(r#"{{"mcp": {{"mode": 1, "$layers": {layers}}}}}"#));

            PluginSet::load(&[mcp], &entries, &[], "servo").expect("loads");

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

        PluginSet::load(&[mcp], &entries, &[], "servo").expect("loads");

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
        use crate::trust::{ProjectRoot, TRUST_FILE, TrustStore};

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
            .grant(&ProjectRoot::resolve(dir.path()).expect("root"))
            .expect("grant");
        let sources = Sources::new(dir.path()).with_user_config(&user).with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
        let setup = load_sandbox_config(&sources).expect("the config loads");
        let (mcp, seen) = watcher("mcp");

        PluginSet::load(&[mcp], &setup.plugins, &[], "servo").expect("loads");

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
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("both install a `tui` frontend"),
            "{error}"
        );
    }

    #[test]
    fn a_frontend_id_has_to_be_one_the_config_can_name() {
        let plugins = arced(vec![TestPlugin::new("core").with_frontend("Tui")]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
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
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("`/resume` reaches a command"),
            "{error}"
        );
    }

    fn slash_names(set: &PluginSet) -> Vec<String> {
        set.contributions()
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name().to_owned())
            .collect()
    }

    #[test]
    fn a_yielding_command_that_is_not_in_the_way_is_installed() {
        let plugins = arced(vec![
            TestPlugin::new("core").with_slash("help", &[]),
            TestPlugin::new("skills").with_yielding_slash("review"),
        ]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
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
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo")
            .expect("a yielded name is not a conflict");
        assert_eq!(slash_names(&set), ["help", "review"]);
        let said = set.warnings().join("\n");
        assert!(
            said.contains("`/help` from the `skills` plugin yields to the `core` plugin"),
            "{said}"
        );
    }

    #[test]
    fn a_yielding_command_gives_way_to_an_alias_too() {
        let plugins = arced(vec![
            TestPlugin::new("core").with_slash("quit", &["q"]),
            TestPlugin::new("skills").with_yielding_slash("q"),
        ]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        assert_eq!(slash_names(&set), ["quit"]);
        assert!(set.warnings().join("\n").contains("`/q`"));
    }

    #[test]
    fn a_yielding_command_does_not_win_when_it_registers_first() {
        let plugins = arced(vec![
            TestPlugin::new("skills").with_yielding_slash("help"),
            TestPlugin::new("core").with_slash("help", &[]),
        ]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        assert_eq!(
            slash_names(&set),
            ["help"],
            "the command the build owns is the one that stays, whatever the load order"
        );
    }

    #[test]
    fn two_commands_that_both_yield_are_still_a_conflict() {
        let plugins = arced(vec![
            TestPlugin::new("skills").with_yielding_slash("review"),
            TestPlugin::new("other").with_yielding_slash("review"),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("`/review` reaches a command"),
            "{error}"
        );
    }

    #[test]
    fn two_commands_that_do_not_yield_are_still_a_conflict() {
        let plugins = arced(vec![
            TestPlugin::new("core").with_slash("help", &[]),
            TestPlugin::new("jobs").with_slash("help", &[]),
        ]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("`/help` reaches a command"),
            "{error}"
        );
    }

    #[test]
    fn a_plugin_warning_is_reported_with_its_plugin_named() {
        let plugins = arced(vec![
            TestPlugin::new("skills").with_warning("skipped `/tmp/x`: no description"),
        ]);
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        assert_eq!(
            set.warnings(),
            ["the `skills` plugin: skipped `/tmp/x`: no description"]
        );
    }

    /// A plugin that keeps the context it was registered with, so a test can see
    /// what the host handed it.
    struct Spy(Arc<std::sync::Mutex<Vec<HostContext>>>);

    impl Plugin for Spy {
        fn manifest(&self) -> Manifest {
            Manifest::new("spy", "0.0.1", "records its host context")
        }

        fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> Result<()> {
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
        PluginSet::load_in(&plugins, &settings("{}"), &[], "servo", &host).unwrap();
        PluginSet::load_for_administration_in(&plugins, &settings("{}"), &[], "servo", &host)
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), [host.clone(), host]);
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
        PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap();
        assert_eq!(*seen.lock().unwrap(), [HostContext::default()]);
    }

    #[test]
    fn a_slash_command_can_carry_aliases_of_its_own() {
        let plugins = arced(vec![TestPlugin::new("core").with_slash("model", &["mode"])]);
        PluginSet::load(&plugins, &settings("{}"), &[], "servo")
            .expect("`/mode` collides with nothing");
    }

    #[test]
    fn a_name_is_held_to_the_length_a_slash_can_carry() {
        let short = arced(vec![TestPlugin::new("core").with_slash("model", &["m"])]);
        PluginSet::load(&short, &settings("{}"), &[], "servo")
            .expect("`/m` is a spelling `/model` carries");

        let long = "mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm";
        assert_eq!(long.chars().count(), 32);
        let fits = arced(vec![TestPlugin::new("core").with_slash(long, &[])]);
        PluginSet::load(&fits, &settings("{}"), &[], "servo").expect("32 characters is a name");

        let too_long = arced(vec![
            TestPlugin::new("core").with_slash("mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm", &[]),
        ]);
        let error = PluginSet::load(&too_long, &settings("{}"), &[], "servo").unwrap_err();
        assert!(
            error.problem().contains("cannot be typed as one"),
            "{error}"
        );
    }

    #[test]
    fn a_slash_command_name_has_to_be_typeable() {
        let plugins = arced(vec![TestPlugin::new("core").with_slash("Resume", &[])]);
        let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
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
        assert!(Manifest::is_valid_id(manifest.id));
    }

    #[test]
    fn provider_factories_are_validated_and_selected_by_api() {
        let set = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core")
                    .with_provider("chat_completions")
                    .with_executor("none"),
            ]),
            &settings("{}"),
            &["core"],
            "servo",
        )
        .expect("loads");
        assert!(set.provider("chat_completions").is_some());
        assert!(set.provider("missing").is_none());
        assert!(set.executor("none").is_some());
        assert!(set.executor("missing").is_none());

        let duplicate = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core").with_provider("chat_completions"),
                TestPlugin::new("jobs").with_provider("chat_completions"),
            ]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            duplicate.problem().contains("`core` and `jobs`")
                && duplicate.problem().contains("chat_completions"),
            "{duplicate}"
        );

        let empty = PluginSet::load(
            &arced(vec![TestPlugin::new("core").with_provider("")]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(empty.problem().contains("empty api"), "{empty}");

        let duplicate_executor = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core").with_executor("none"),
                TestPlugin::new("jobs").with_executor("none"),
            ]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            duplicate_executor.problem().contains("`core` and `jobs`")
                && duplicate_executor
                    .problem()
                    .contains("`none` sandbox executor"),
            "{duplicate_executor}"
        );
    }

    #[test]
    fn configured_selections_are_checked_against_registered_ids() {
        let set = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core")
                    .with_provider("chat_completions")
                    .with_executor("none"),
            ]),
            &settings("{}"),
            &["core"],
            "servo",
        )
        .unwrap();
        set.validate_selection([("local", "chat_completions")], "none")
            .expect("the selected ids are registered");

        let bad_api = set
            .validate_selection([("x", "messages")], "none")
            .unwrap_err();
        assert!(
            bad_api.problem().contains("`x`")
                && bad_api.problem().contains("`messages`")
                && bad_api.hint().contains("F9 / S23")
                && !bad_api.hint().contains("F13"),
            "{bad_api}"
        );
        let bad_executor = set
            .validate_selection(std::iter::empty::<(&str, &str)>(), "docker")
            .unwrap_err();
        assert!(
            bad_executor.problem().contains("`docker`")
                && bad_executor.hint().contains("registered executors: none"),
            "{bad_executor}"
        );

        let empty = PluginSet::load(
            &arced(vec![TestPlugin::new("core")]),
            &settings("{}"),
            &["core"],
            "servo",
        )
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
        assert!(
            none_executor.problem().contains("`none`"),
            "{none_executor}"
        );
    }

    /// A plugin that needs longer than the host's default says so in its manifest;
    /// a plugin that is off, or that says nothing, adds nothing.
    #[test]
    fn a_manifest_that_declares_a_hook_timeout_sets_the_default_for_its_plugin_only() {
        let set = PluginSet::load(
            &arced(vec![
                TestPlugin::new("plain"),
                TestPlugin::new("slow").with_hook_timeout(120),
                TestPlugin::new("off").with_hook_timeout(60),
            ]),
            &settings(r#"{"off": {"disabled": true}}"#),
            &[],
            "servo",
        )
        .unwrap();

        let defaults = set.default_hook_timeouts();

        assert_eq!(
            defaults,
            BTreeMap::from([("slow".to_owned(), std::time::Duration::from_secs(120))])
        );
    }

    #[test]
    fn the_highest_priority_policy_beats_identity_and_ties_keep_the_first_enabled() {
        let identity_alone = PluginSet::load(
            &arced(vec![TestPlugin::new("core").with_policy("identity")]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap();
        assert_eq!(identity_alone.context_policy().id(), "identity");

        let beats_identity = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core").with_policy("identity"),
                TestPlugin::new("custom").with_policy("custom"),
            ]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap();
        assert_eq!(beats_identity.context_policy().id(), "custom");

        let by_priority = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core").with_policy("identity"),
                TestPlugin::new("edits").with_policy("edits"),
                TestPlugin::new("compact")
                    .with_policy("compact")
                    .with_priority(10),
                TestPlugin::new("other").with_policy("other"),
            ]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap();
        assert_eq!(by_priority.context_policy().id(), "compact");

        let disabled = PluginSet::load(
            &arced(vec![
                TestPlugin::new("core").with_policy("identity"),
                TestPlugin::new("compact")
                    .with_policy("compact")
                    .with_priority(10),
            ]),
            &settings(r#"{"compact": {"disabled": true}}"#),
            &[],
            "servo",
        )
        .unwrap();
        assert_eq!(
            disabled.context_policy().id(),
            "identity",
            "a policy whose plugin is off is not a candidate"
        );

        let empty = PluginSet::load(&[], &settings("{}"), &[], "servo").unwrap();
        assert_eq!(empty.context_policy().id(), "identity");

        let fallback = PluginSet::load(
            &arced(vec![
                TestPlugin::new("first").with_policy("first-policy"),
                TestPlugin::new("second").with_policy("second-policy"),
            ]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap();
        assert_eq!(fallback.context_policy().id(), "first-policy");

        let duplicate = PluginSet::load(
            &arced(vec![
                TestPlugin::new("first").with_policy("same"),
                TestPlugin::new("second").with_policy("same"),
            ]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            duplicate.problem().contains("`first` and `second`")
                && duplicate.problem().contains("context policy `same`"),
            "{duplicate}"
        );
        let empty = PluginSet::load(
            &arced(vec![TestPlugin::new("core").with_policy("")]),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(empty.problem().contains("empty id"), "{empty}");
    }

    struct ExternalPlugin {
        id: &'static str,
        specs: Vec<CommandSpec>,
        program: std::path::PathBuf,
    }

    impl Plugin for ExternalPlugin {
        fn manifest(&self) -> Manifest {
            Manifest::new(self.id, "0.0.1", "hosts an external executable")
        }

        fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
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
        let set = PluginSet::load(&plugins, &settings("{}"), &[], "servo").expect("loads");
        let external = set.external_commands();
        assert_eq!(external.len(), 1);
        assert_eq!(external[0].plugin, "ext");
        assert_eq!(external[0].command.spec.name, "probe-ext");
        assert_eq!(external[0].command.spec.env_allowlist, ["HOME", "MY_VAR"]);
    }

    struct HostedPlugin(Vec<&'static str>);

    impl Plugin for HostedPlugin {
        fn manifest(&self) -> Manifest {
            Manifest::new("hosted", "0.0.1", "hosts a command in process")
        }

        fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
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
        PluginSet::load(&plugins, &settings("{}"), &[], "servo")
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
                    .contains("command `probe-env` has an invalid env allowlist"),
                "{allow:?}: {error}"
            );
            assert!(error.problem().contains("`hosted`"), "{error}");
        }
    }

    #[test]
    fn external_command_names_and_programs_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let program = executable(dir.path());
        let invalid_name = PluginSet::load(
            &ext_plugins("ext", vec![spec("Bad Name")], program.clone()),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            invalid_name.problem().contains("not a valid command name"),
            "{invalid_name}"
        );

        let reserved = PluginSet::load(
            &ext_plugins("ext", vec![spec("bash")], program.clone()),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            reserved.problem().contains("harness answers to itself"),
            "{reserved}"
        );

        let harness = PluginSet::load(
            &ext_plugins("ext", vec![spec("harness-test")], program.clone()),
            &settings("{}"),
            &[],
            "harness-test",
        )
        .unwrap_err();
        assert!(
            harness
                .problem()
                .contains("collides with the harness binary"),
            "{harness}"
        );

        let duplicate = PluginSet::load(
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
        )
        .unwrap_err();
        assert!(
            duplicate.problem().contains("`one` and `two`")
                && duplicate.problem().contains("dup-ext"),
            "{duplicate}"
        );

        let collides = PluginSet::load(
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
        )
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
            let error = PluginSet::load(&plugins, &settings("{}"), &[], "servo").unwrap_err();
            assert!(
                error.problem().contains("invalid env allowlist"),
                "{allow:?}: {error}"
            );
        }

        let relative = PluginSet::load(
            &ext_plugins(
                "ext",
                vec![spec("probe-ext")],
                std::path::PathBuf::from("probe"),
            ),
            &settings("{}"),
            &[],
            "servo",
        )
        .unwrap_err();
        assert!(
            relative.problem().contains("relative program path"),
            "{relative}"
        );

        let missing = PluginSet::load(
            &ext_plugins("ext", vec![spec("probe-ext")], dir.path().join("absent")),
            &settings("{}"),
            &[],
            "servo",
        )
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
        let not_executable = PluginSet::load(
            &ext_plugins("ext", vec![spec("probe-ext")], plain),
            &settings("{}"),
            &[],
            "servo",
        )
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
            PluginSet::load_for_administration(
                &ext_plugins("ext", specs, program),
                &settings("{}"),
                &[],
                "servo",
            )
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
    ) -> servo_agent_sdk::ApiError {
        let mut api_error = servo_agent_sdk::ApiError::default();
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
            content: String::new(),
            tool_calls: Vec::new(),
            reasoning: None,
            reasoning_details: Some(vec![serde_json::json!({
                "type": "reasoning.text",
                "index": 0,
                "text": "uses pattern-secret",
            })]),
            name: None,
            reasoning_field: None,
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
            content: String::new(),
            tool_calls: Vec::new(),
            reasoning: None,
            reasoning_details: Some(vec![serde_json::json!({"text": "fine"})]),
            name: None,
            reasoning_field: None,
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
                    content: String::new(),
                    tool_calls: Vec::new(),
                    reasoning: None,
                    reasoning_details: None,
                    name: Some(name.to_owned()),
                    reasoning_field: None,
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
}

/// One plugin's enabled state and collected problems.
#[derive(Clone, Debug)]
pub struct PluginDiagnosisEntry {
    /// Plugin id.
    pub id: String,
    /// Plugin version.
    pub version: String,
    /// Whether the plugin is enabled.
    pub enabled: bool,
    /// Validation or registration problems for this plugin.
    pub issues: Vec<PluginError>,
}

/// The collected result of validating and registering plugins without starting a session.
#[derive(Clone, Debug, Default)]
pub struct PluginDiagnosis {
    /// Every plugin in load order, enabled or not.
    pub plugins: Vec<PluginDiagnosisEntry>,
    /// Problems that are not tied to one plugin (unknown ids, contribution conflicts).
    pub errors: Vec<PluginError>,
    /// Non-fatal warnings the contributions produced.
    pub warnings: Vec<String>,
    /// Stable id of the available registered secret store, if any.
    pub secret_store_id: Option<String>,
}

/// Validate and register plugins, collecting every problem instead of stopping at the first.
///
/// Registration runs with `runnable = false`, so external commands are not executed and
/// no frontend, session, or executor starts. The existing fail-fast loaders are unchanged.
#[allow(clippy::too_many_arguments)]
pub fn diagnose_plugins(
    plugins: &[Arc<dyn Plugin>],
    settings: &PluginSettings,
    required: &[&str],
    program: &str,
    host: &HostContext,
) -> PluginDiagnosis {
    let mut diagnosis = PluginDiagnosis::default();
    let mut valid: Vec<(usize, &Arc<dyn Plugin>, Manifest)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    for (index, plugin) in plugins.iter().enumerate() {
        let manifest = plugin.manifest();
        let entry = PluginDiagnosisEntry {
            id: manifest.id.to_owned(),
            version: manifest.version.to_owned(),
            enabled: true,
            issues: Vec::new(),
        };
        let entry_index = diagnosis.plugins.len();
        diagnosis.plugins.push(entry);
        let issue = |diagnosis: &mut PluginDiagnosis, error: PluginError| {
            diagnosis.plugins[entry_index].issues.push(error);
        };
        if !Manifest::is_valid_id(manifest.id) {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!("`{}` is not a usable plugin id", manifest.id),
                    "a plugin id is lower case words joined by underscores, 2 to 32 \
                     characters, starting with a letter",
                ),
            );
            continue;
        }
        if !matches!(manifest.id, "tui" | "sandbox") && crate::config::is_reserved_root(manifest.id)
        {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!(
                        "the `{}` plugin id collides with a reserved core config key",
                        manifest.id
                    ),
                    "core roots own those top-level keys; rename the plugin; `tui` and \
                     `sandbox` are the documented shared roots",
                ),
            );
            continue;
        }
        if seen.iter().any(|id| id == manifest.id) {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!("two plugins in this build are named `{}`", manifest.id),
                    "a plugin id is how the config and the log name a plugin, so it has to \
                     be unique; this is a bug in the build",
                ),
            );
            continue;
        }
        seen.push(manifest.id.to_owned());
        if manifest.api_version != API_VERSION {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!(
                        "the `{}` plugin targets servo-agent-sdk {}, but this servo is {}",
                        manifest.id, manifest.api_version, API_VERSION
                    ),
                    "rebuild the plugin against the servo-agent-sdk this servo ships",
                ),
            );
            continue;
        }
        valid.push((index, plugin, manifest));
    }

    let known: Vec<&str> = valid.iter().map(|(_, _, manifest)| manifest.id).collect();
    for name in settings.keys() {
        if !known.contains(&name.as_str()) {
            diagnosis.errors.push(PluginError::new(
                format!("no plugin in this build is named `{name}`"),
                format!(
                    "check the top-level key; core settings are {}; plugins in this build: {}",
                    crate::config::CORE_ROOTS.join(", "),
                    match known.is_empty() {
                        true => "none".to_owned(),
                        false => known.join(", "),
                    }
                ),
            ));
        }
    }

    let mut contributions = Contributions::default();
    let secrets = SecretsHandle::new();
    for (_, plugin, manifest) in &valid {
        let entry_index = diagnosis
            .plugins
            .iter()
            .position(|entry| entry.id == manifest.id)
            .unwrap_or_default();
        let disabled = settings
            .get(manifest.id)
            .and_then(|settings| settings.get("disabled"))
            == Some(&Value::Bool(true));
        if disabled {
            diagnosis.plugins[entry_index].enabled = false;
            if required.contains(&manifest.id) {
                diagnosis.plugins[entry_index].issues.push(PluginError::new(
                    format!("the `{}` plugin cannot be disabled", manifest.id),
                    format!(
                        "remove `{}.disabled`; this build needs that plugin to start a \
                         session",
                        manifest.id
                    ),
                ));
            }
            continue;
        }
        let mut registry = Registry::new(manifest.id)
            .with_priority(manifest.priority)
            .with_secrets(secrets.clone());
        let scoped = plugin_config(settings, manifest.id, host);
        match plugin.register(&mut registry, &scoped) {
            Ok(()) => contributions.add(registry),
            Err(error) => {
                diagnosis.plugins[entry_index].issues.push(PluginError::new(
                    format!("the `{}` plugin could not register: {error}", manifest.id),
                    format!(
                        "check the `{}` entry in the config; if the settings are right, \
                         this is a bug in the plugin",
                        manifest.id
                    ),
                ));
                diagnosis.plugins[entry_index].enabled = false;
            }
        }
    }

    if let Err(error) = check_command_names(&contributions, program) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_executors(&contributions) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_frontends(&contributions) {
        diagnosis.errors.push(error);
    }
    let yielded = drop_yielding_slash_commands(&mut contributions);
    if let Err(error) = check_slash_commands(&contributions) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_secret_stores(&contributions) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_redactors(&contributions) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_providers(&contributions) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_context_policies(&contributions) {
        diagnosis.errors.push(error);
    }
    if let Err(error) = check_external_commands(&contributions, program, false) {
        diagnosis.errors.push(error);
    }
    diagnosis.warnings.extend(summary_warnings(&contributions));
    diagnosis.warnings.extend(builtin_warnings(&contributions));
    diagnosis.warnings.extend(
        contributions
            .warnings()
            .iter()
            .map(|warning| format!("the `{}` plugin: {}", warning.plugin, warning.message)),
    );
    diagnosis.warnings.extend(yielded);
    diagnosis.secret_store_id = contributions
        .secret_stores()
        .first()
        .map(|registered| registered.store().id().to_owned());
    diagnosis
}
