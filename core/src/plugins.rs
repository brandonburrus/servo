//! Loading the build's plugins: validate them, honor their top-level entries, freeze them.
//!
//! The order is the static list order. A build's plugins are listed once in
//! `servo-agent`, and making that list the load order means the set a session runs
//! with is a function of the build rather than of iteration order somewhere.
//! `Manifest::priority` orders prompt blocks and commands against each other;
//! hooks order by their named phase and context policies compose by explicit
//! wrapping. Priority never reorders plugins.
//!
//! A plugin registers once per `PluginSet`: at startup, and again when a session
//! explicitly reloads ([`Session::reload`](crate::session::Session::reload)). The
//! result is frozen for that set, so two sessions without a reload still agree
//! about what exists; reload swaps the whole set at once instead of registering
//! per turn.

use servo_agent_sdk::{ReasoningBlock, TextBlock, grouped, joined};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};
use servo_agent_sdk::PluginRef;
use servo_agent_sdk::packages::Packages;
use servo_agent_sdk::{
    AssistantBlock, CommandSpec, ConfigScope, ContentPart, Contributions, Error, ErrorKind,
    HostContext, Manifest, Message, ModelDelta, ModelRequest, NarrowCheck, NarrowRule, Plugin,
    PluginConfig, Redactor, RegisteredCommand, RegisteredContextPolicy, RegisteredExternalCommand,
    RegisteredHook, RegisteredProvider, Registry, Result, SecretStore, SettingsLayer,
    SlashCommandOptions, StreamRedaction, ToolCall, Warning,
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
    source: Option<String>,
}

impl PluginError {
    /// A plugin problem and the thing to do about it.
    pub fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
            source: None,
        }
    }

    /// Attach the file whose value caused the problem.
    #[must_use]
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// What went wrong, without the hint.
    #[must_use]
    pub fn problem(&self) -> &str {
        &self.problem
    }

    /// The file the problem came from, when one layer caused it.
    #[must_use]
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(source) = &self.source {
            write!(f, "{source} {}", self.problem)
        } else {
            f.write_str(&self.problem)
        }
    }
}

impl std::error::Error for PluginError {}

/// The plugins a session runs with, and what they contributed.
///
/// Built by [`PluginSet::load`] at startup and again on explicit session reload,
/// then shared behind an `Arc`, so it is immutable by construction.
#[derive(Debug)]
pub struct PluginSet {
    linked: Vec<Arc<dyn Plugin>>,
    installed: Vec<Installed>,
    contributions: Contributions,
    warnings: Vec<Warning>,
    /// The disabled plugins that own a frontend, learned only by the loads that
    /// administer a config.
    dormant_frontends: Vec<String>,
    /// The folders of the programs that Agent Plugins bring.
    program_folders: Vec<PathBuf>,
}

/// One plugin the build links, and whether the settings left it on.
///
/// A disabled plugin is still part of the build, so it is still something a
/// listing has to be able to name: "this build has jobs and you turned it off"
/// is a different answer from "this build has no jobs".
#[derive(Clone, Debug, PartialEq, Eq)]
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
    pub async fn load(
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
        .await
    }

    /// [`load`](Self::load) for the session whose workspace is `host`.
    ///
    /// Every plugin registers with that context, so one that contributes from the
    /// workspace (skills in a repository, say) reads the session's directory and
    /// trust rather than the process's.
    pub async fn load_in(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
        host: &HostContext,
    ) -> std::result::Result<Self, PluginError> {
        Self::load_checking(plugins, settings, required, program, true, host).await
    }

    /// [`load`](Self::load) for the commands that repair a config.
    ///
    /// An external program that cannot run is not refused, so the plugin naming it
    /// can still be listed and turned off. Nothing loaded this way hosts commands.
    pub async fn load_for_administration(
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
        .await
    }

    /// [`load_for_administration`](Self::load_for_administration) for the session
    /// whose workspace is `host`.
    pub async fn load_for_administration_in(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
        host: &HostContext,
    ) -> std::result::Result<Self, PluginError> {
        Self::load_checking(plugins, settings, required, program, false, host).await
    }

    async fn load_checking(
        plugins: &[Arc<dyn Plugin>],
        settings: &PluginSettings,
        required: &[&str],
        program: &str,
        runnable: bool,
        host: &HostContext,
    ) -> std::result::Result<Self, PluginError> {
        let manifests = collect(plugins)?;
        check_configured_ids(&manifests, settings)?;
        apply_narrowing(&manifests, settings)?;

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
        let secrets = servo_agent_sdk::SecretsSlot::new();
        let github = servo_agent_sdk::GitHubHandle::default();
        let memories = servo_agent_sdk::MemoryHandle::default();
        let context_sources = servo_agent_sdk::ContextSourcesHandle::default();
        let workflow_sources = servo_agent_sdk::WorkflowSourcesHandle::default();
        let agent_sources = servo_agent_sdk::AgentSourcesHandle::default();
        let skill_sources = servo_agent_sdk::SkillSourcesHandle::default();
        let hook_sources = servo_agent_sdk::HookSourcesHandle::default();
        let mcp_sources = servo_agent_sdk::McpSourcesHandle::default();
        let host = host
            .clone()
            .with_secrets(secrets.handle())
            .with_github(github.clone())
            .with_memories(memories.clone())
            .with_context_sources(context_sources.clone())
            .with_workflow_sources(workflow_sources.clone())
            .with_agent_sources(agent_sources.clone())
            .with_skill_sources(skill_sources.clone())
            .with_hook_sources(hook_sources.clone())
            .with_mcp_sources(mcp_sources.clone());
        for ((plugin, manifest), on) in plugins.iter().zip(&manifests).zip(decided) {
            if !on {
                if !runnable && owns_frontend(plugin.as_ref(), manifest).await {
                    dormant_frontends.push(manifest.id.to_string());
                }
                installed.push(Installed {
                    manifest: manifest.clone(),
                    enabled: false,
                });
                continue;
            }
            let mut registry = Registry::new(&*manifest.id).with_priority(manifest.priority);
            let scoped = plugin_config(settings, &manifest.id, &host);
            plugin
                .register(&mut registry, &scoped)
                .await
                .map_err(|error| {
                    PluginError::new(
                        format!("the {} plugin could not register: {error}", manifest.id),
                        format!(
                            "check the {} entry in the config; if the settings are right, \
                         this is a bug in the plugin",
                            manifest.id
                        ),
                    )
                })?;
            contributions.add(registry);
            installed.push(Installed {
                manifest: manifest.clone(),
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
        check_dictations(&contributions)?;
        check_providers(&contributions)?;
        check_reviewers(&contributions)?;
        check_context_policies(&contributions)?;
        check_statuses(&contributions)?;
        check_external_commands(&contributions, program, runnable)?;
        // Every plugin has registered, so the handle can name the store the build
        // actually has. A plugin kept a clone to read stored values later.
        secrets.provide(
            contributions
                .secret_stores()
                .first()
                .map(|registered| registered.item_arc()),
        );
        github.provide(contributions.github_reader());
        memories.provide(contributions.memory_store());
        context_sources.provide(contributions.context_sources());
        workflow_sources.provide(contributions.workflow_sources());
        agent_sources.provide(contributions.agent_sources());
        skill_sources.provide(contributions.skill_sources());
        hook_sources.provide(contributions.hook_sources());
        mcp_sources.provide(contributions.mcp_sources());
        let mut warnings = summary_warnings(&contributions);
        warnings.extend(builtin_warnings(&contributions));
        warnings.extend(contributions.warnings().iter().map(|warning| {
            Warning::new(
                format!("{} plugin: {}", warning.plugin, warning.warning.message),
                &warning.warning.hint,
            )
        }));
        warnings.extend(yielded);
        let packages = host.extension::<Packages>();
        for warning in packages.into_iter().flat_map(|packages| &packages.warnings) {
            warnings.push(Warning::new(&warning.problem, &warning.hint));
        }
        let program_folders = packages
            .into_iter()
            .flat_map(Packages::program_folders)
            .map(Path::to_path_buf)
            .collect();

        Ok(Self {
            linked: plugins.to_vec(),
            installed,
            dormant_frontends,
            contributions,
            warnings,
            program_folders,
        })
    }

    /// The folders of the programs that Agent Plugins bring, which a shell finds after
    /// everything else on `PATH`.
    #[must_use]
    pub fn program_folders(&self) -> &[PathBuf] {
        &self.program_folders
    }

    /// The plugins themselves, in load order, enabled or not.
    ///
    /// A session's reload registers these again, so that one can hand what it holds, such
    /// as its running servers, to what it registers next.
    #[must_use]
    pub fn linked(&self) -> &[Arc<dyn Plugin>] {
        &self.linked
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
                    manifest.id.to_string(),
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
        self.dormant_frontends.iter().any(|dormant| dormant == id)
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

    /// The hooks of one session: [`hooks`](Self::hooks), and for a `child` another
    /// session started the ones it needs because of that.
    #[must_use]
    pub fn session_hooks(&self, child: bool) -> Vec<RegisteredHook> {
        let mut hooks = self.hooks().to_vec();
        if child {
            hooks.extend_from_slice(self.contributions.child_hooks());
        }
        hooks
    }

    /// The sources of what changed in the files, in registration order.
    #[must_use]
    pub fn change_sources(&self) -> &[servo_agent_sdk::RegisteredChangeSource] {
        self.contributions.change_sources()
    }

    /// What to call once a session goes by this set in place of an earlier one.
    #[must_use]
    pub fn on_used(&self) -> &[servo_agent_sdk::OnUsed] {
        self.contributions.on_used()
    }

    /// The sources of what was spent, in registration order.
    #[must_use]
    pub fn spending_sources(&self) -> &[servo_agent_sdk::RegisteredSpendingSource] {
        self.contributions.spending_sources()
    }

    /// The spend limits the config sets, and `None` when no enabled plugin keeps a
    /// session to any.
    #[must_use]
    pub fn spend_cap(&self) -> Option<servo_agent_sdk::SpendCap> {
        self.contributions.spend_cap()
    }

    /// The factory registered for a `sandbox.mode` value, when one is enabled.
    #[must_use]
    pub fn executor(&self, id: &str) -> Option<&servo_agent_sdk::RegisteredExecutor> {
        self.contributions
            .executors()
            .iter()
            .find(|registered| registered.item().id() == id)
    }

    /// The provider factory registered for a `providers.*.api` value.
    #[must_use]
    pub fn provider(&self, api: &str) -> Option<&RegisteredProvider> {
        self.contributions
            .providers()
            .iter()
            .find(|registered| registered.item().api() == api)
    }

    /// The host-selected context policy.
    ///
    /// Selection stays host code rather than configuration: policies declare
    /// composition explicitly with [`ContextPolicy::wraps`], and the host picks
    /// the single outermost policy. `identity` is the choice only when no other
    /// policy is registered. Priority plays no part, so a plugin cannot win
    /// selection by outbidding another; `check_context_policies` rejects an
    /// ambiguous set at load.
    #[must_use]
    pub fn context_policy(&self) -> Arc<dyn servo_agent_sdk::ContextPolicy> {
        let candidates: Vec<&RegisteredContextPolicy> = self
            .contributions
            .context_policies()
            .iter()
            .filter(|registered| {
                registered.item().id() != servo_agent_sdk::IDENTITY_CONTEXT_POLICY_ID
            })
            .collect();
        let root = candidates.iter().copied().find(|registered| {
            !candidates
                .iter()
                .any(|outer| outer.item().wraps() == Some(registered.item().id()))
        });
        root.map_or_else(
            || Arc::new(servo_agent_sdk::IdentityContextPolicy) as Arc<_>,
            |registered| registered.item_arc(),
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
            if !provider_apis(&self.contributions).any(|(known, _)| known == api) {
                let known: Vec<&str> = provider_apis(&self.contributions)
                    .map(|(api, _)| api)
                    .collect();
                let hint = if known.is_empty() {
                    "no provider plugins are enabled".to_owned()
                } else {
                    format!("registered apis: {}", known.join(", "))
                };
                return Err(PluginError::new(
                    format!(
                        "the {name} provider uses api {api}, which no enabled plugin implements"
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
                .map(|registered| registered.item().id())
                .collect();
            let hint = match known.is_empty() {
                true => "no executor plugins are enabled".to_owned(),
                false => format!("registered executors: {}", known.join(", ")),
            };
            return Err(PluginError::new(
                format!("the configured sandbox mode {executor} has no enabled executor"),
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
            .map(|manifest| PluginRef::new(manifest.id.to_string(), manifest.version.to_string()))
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
            .map(|registered| Arc::clone(&registered.item_arc()))
    }

    /// The redactor the enabled plugins contributed, when one did.
    #[must_use]
    pub fn redactor(&self) -> Option<Arc<dyn Redactor>> {
        self.contributions
            .redactors()
            .first()
            .map(|registered| Arc::clone(&registered.item_arc()))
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
    pub fn warnings(&self) -> &[Warning] {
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
        self.index_for(true, false)
    }

    /// The command index a surface with the given owner capability may see.
    ///
    /// An owner-only command is absent when no person is attached to answer its
    /// questions: a surface without an owner can neither run it nor wait on it. One that is
    /// only for a run of an `automation` is absent anywhere else, and one that cannot be
    /// used now is absent too. One for a session of a [purpose](servo_agent_sdk::Command::purpose)
    /// is never here: [`index_of`](Self::index_of) has those a session hosts.
    #[must_use]
    pub fn index_for(&self, owner: bool, automation: bool) -> Vec<IndexEntry> {
        self.index_where(|registered| {
            (owner || !registered.requires_owner())
                && (automation || !registered.automation_only())
                && registered.command().purpose().is_none()
        })
    }

    /// The command index of a session that has the commands `hosted`.
    #[must_use]
    pub fn index_of(&self, owner: bool, hosted: &[String]) -> Vec<IndexEntry> {
        let mut index = self.index_where(|registered| owner || !registered.requires_owner());
        index.retain(|entry| hosted.contains(&entry.name));
        index
    }

    fn index_where(&self, has: impl Fn(&RegisteredCommand) -> bool) -> Vec<IndexEntry> {
        let mut entries: Vec<(i32, IndexEntry)> = self
            .contributions
            .commands()
            .iter()
            .filter(|registered| has(registered))
            .filter(|registered| !registered.spec().unlisted && registered.available())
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
                    .filter(|registered| !registered.item().spec.unlisted)
                    .map(|registered| {
                        let spec = &registered.item().spec;
                        (
                            registered.priority(),
                            IndexEntry::new(spec.name.clone(), spec.one_line_summary()),
                        )
                    }),
            )
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        if !crate::has_something_to_wake_on(entries.iter().map(|(_, entry)| entry.name.as_str())) {
            entries.retain(|(_, entry)| entry.name != "wake");
        }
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
        let id = registered.item().id();
        if let Some((_, first)) = seen.iter().find(|(seen, _)| *seen == id) {
            return Err(PluginError::new(
                format!(
                    "the {first} and {} plugins both register the {id} sandbox executor",
                    registered.plugin()
                ),
                "disable one of the plugins that registers it, or remove the duplicate",
            ));
        }
        seen.push((id, registered.plugin()));
    }
    Ok(())
}

/// Every provider api the plugins serve and the plugin that does, those for models
/// that only answer questions included.
fn provider_apis(contributions: &Contributions) -> impl Iterator<Item = (&str, &str)> {
    let ordinary = contributions
        .providers()
        .iter()
        .map(|registered| (registered.item().api(), registered.plugin()));
    let deciding = contributions
        .decision_providers()
        .iter()
        .map(|registered| (registered.item().api(), registered.plugin()));
    ordinary.chain(deciding)
}

/// Commands are reviewed once, so two reviewers would leave open which one it is.
fn check_reviewers(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let [first, second, ..] = contributions.reviewers() else {
        return Ok(());
    };
    Err(PluginError::new(
        format!(
            "the {} and {} plugins both register a reviewer",
            first.plugin(),
            second.plugin()
        ),
        "only one plugin can review commands; disable the other",
    ))
}

fn check_providers(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for (api, plugin) in provider_apis(contributions) {
        if api.is_empty() {
            return Err(PluginError::new(
                format!("the {plugin} plugin registered a provider with an empty api"),
                "an api id must be a non-empty string",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(id, _)| *id == api) {
            return Err(PluginError::new(
                format!("the {first} and {plugin} plugins both register provider api {api}"),
                "only one provider factory can serve an api id; rename or disable one",
            ));
        }
        seen.push((api, plugin));
    }
    Ok(())
}

fn check_context_policies(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let policies = contributions.context_policies();
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in policies {
        let id = registered.item().id();
        if id.is_empty() {
            return Err(PluginError::new(
                format!(
                    "the {} plugin registered a context policy with an empty id",
                    registered.plugin()
                ),
                "a context policy id must be a non-empty string",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(seen, _)| *seen == id) {
            let (first, second) = (*first, registered.plugin());
            return Err(PluginError::new(
                format!("the {first} and {second} plugins both register context policy {id}"),
                "only one context policy can own an id; rename or disable one",
            ));
        }
        seen.push((id, registered.plugin()));
    }

    let wraps_of = |id: &str| -> Option<(&str, Option<&str>)> {
        policies
            .iter()
            .find(|registered| registered.item().id() == id)
            .map(|registered| (registered.plugin(), registered.item().wraps()))
    };
    for registered in policies {
        let id = registered.item().id();
        let Some(target) = registered.item().wraps() else {
            continue;
        };
        if id == servo_agent_sdk::IDENTITY_CONTEXT_POLICY_ID {
            return Err(PluginError::new(
                format!(
                    "the {} plugin registered a wrapping identity context policy",
                    registered.plugin()
                ),
                "identity is the empty view; register a named policy instead",
            ));
        }
        if target.is_empty() {
            return Err(PluginError::new(
                format!(
                    "the {} plugin registered context policy {id} wrapping an empty id",
                    registered.plugin()
                ),
                "name the policy this one wraps in ContextPolicy::wraps",
            ));
        }
        if target == id {
            return Err(PluginError::new(
                format!(
                    "the {} plugin registered context policy {id} wrapping itself",
                    registered.plugin()
                ),
                "a context policy cannot wrap itself; remove wraps or name another policy",
            ));
        }
        let builtin = target == servo_agent_sdk::EDIT_CONTEXT_POLICY_ID
            || target == servo_agent_sdk::IDENTITY_CONTEXT_POLICY_ID;
        if !builtin && !policies.iter().any(|other| other.item().id() == target) {
            return Err(PluginError::new(
                format!(
                    "the {} plugin registered context policy {id} wrapping unknown policy {target}",
                    registered.plugin()
                ),
                "name an enabled policy or one of the SDK built-ins in ContextPolicy::wraps",
            ));
        }
        // A cycle is reachable only through registered policies; the built-ins
        // never wrap, so following registered edges terminates.
        let mut cursor = target;
        for _ in 0..policies.len() {
            let Some((_, next)) = wraps_of(cursor) else {
                break;
            };
            let Some(next) = next else {
                break;
            };
            if next == id {
                return Err(PluginError::new(
                    format!(
                        "the {} plugin registered context policy {id} in a wrapping cycle",
                        registered.plugin()
                    ),
                    "remove the cycle from ContextPolicy::wraps; the chain must end at a base policy",
                ));
            }
            cursor = next;
        }
    }

    let candidates: Vec<&RegisteredContextPolicy> = policies
        .iter()
        .filter(|registered| registered.item().id() != servo_agent_sdk::IDENTITY_CONTEXT_POLICY_ID)
        .collect();
    let roots: Vec<&RegisteredContextPolicy> = candidates
        .iter()
        .copied()
        .filter(|registered| {
            !candidates
                .iter()
                .any(|outer| outer.item().wraps() == Some(registered.item().id()))
        })
        .collect();
    if roots.len() > 1 {
        let first = roots[0];
        let second = roots[1];
        return Err(PluginError::new(
            format!(
                "the {} and {} plugins register unrelated context policies {} and {}",
                first.plugin(),
                second.plugin(),
                first.item().id(),
                second.item().id()
            ),
            "only one outermost context policy can be selected; compose them explicitly with ContextPolicy::wraps or remove one",
        ));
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
        let spec = &registered.item().spec;
        if !CommandSpec::is_valid_name(&spec.name) {
            return Err(PluginError::new(
                format!(
                    "the {} plugin registers an external command named {}, which is not a \
                     valid command name",
                    registered.plugin(),
                    spec.name
                ),
                "a command name is lower case letters, digits, and hyphens, between 2 and 32 \
                 characters, and starts with a letter",
            ));
        }
        if let Some((_, first)) = seen.iter().find(|(name, _)| *name == spec.name) {
            let (first, second) = (*first, registered.plugin());
            return Err(PluginError::new(
                format!(
                    "the {first} and {second} plugins both register a command named {}",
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
                    "the {} plugin registers an external command named {}, which the \
                     harness answers to itself",
                    registered.plugin(),
                    spec.name
                ),
                format!("{why}; rename it"),
            ));
        }
        if spec.name == program {
            return Err(PluginError::new(
                format!(
                    "the {} plugin's external command {} collides with the harness binary",
                    registered.plugin(),
                    spec.name
                ),
                format!(
                    "the harness binary is named {program}, so a shim with that name would start \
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
                    "the {} and {} plugins both register a command named {}",
                    existing.plugin(),
                    registered.plugin(),
                    spec.name
                ),
                "a command name is how the model reaches it, so it has to be unique; rename one",
            ));
        }
        check_env_allowlist(registered.plugin(), "external command", spec)?;
        let path = &registered.item().program;
        if !path.is_absolute() {
            return Err(PluginError::new(
                format!(
                    "the {} plugin's external command {} has a relative program path {}",
                    registered.plugin(),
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
                    "the {} plugin's external command {} points at {}, which is not an \
                     executable file",
                    registered.plugin(),
                    spec.name,
                    path.display()
                ),
                format!(
                    "install an executable there, or turn the plugin off with {program} plugin \
                     disable {0} ({0}.disabled in the config)",
                    registered.plugin()
                ),
            ));
        }
        seen.push((spec.name.as_str(), registered.plugin()));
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
            "the {plugin} plugin's {kind} {} has an invalid env allowlist",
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
async fn owns_frontend(plugin: &dyn Plugin, manifest: &Manifest) -> bool {
    let mut registry = Registry::new(&*manifest.id);
    plugin
        .register(&mut registry, &PluginConfig::new(Map::new()))
        .await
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
                    "the {} plugin installs a command named {}, which the harness answers to \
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
                    "the {} plugin installs a command named {}, which the harness answers to \
                     itself",
                    registered.plugin(),
                    spec.name
                ),
                format!(
                    "the harness binary is named {program}, so a shim with that name would start \
                     the CLI instead of the command; rename it"
                ),
            ));
        }
        if !CommandSpec::is_valid_name(&spec.name)
            && !CommandSpec::is_valid_packaged_name(&spec.name)
        {
            return Err(PluginError::new(
                format!(
                    "the {} plugin installs a command named {}, which is not a shape PATH \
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
                    "the {first} and {second} plugins both install a command named {}",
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
        let id = registered.item().id();
        if !CommandSpec::is_valid_name(id) {
            return Err(PluginError::new(
                format!(
                    "the {} plugin installs a frontend identified as {id}, which is not a \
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
                format!("the {first} and {second} plugins both install a {id} frontend"),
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
/// A command that [yields](servo_agent_sdk::SlashCommandEntry::yields) takes its names
/// from the workspace, so it cannot promise they are free. If a command that does
/// not yield already holds one of its spellings, the yielding one is dropped here
/// and reported, and then each that [yields last](SlashCommandOptions::yields_last) and
/// shares one with any other, so [`check_slash_commands`] only sees real conflicts: two
/// commands the build itself claimed the same name for, or two that yield alike.
fn drop_yielding_slash_commands(contributions: &mut Contributions) -> Vec<Warning> {
    let mut yielded = Vec::new();
    drop_yielding(contributions, &mut yielded, SlashCommandOptions::yields);
    drop_yielding(
        contributions,
        &mut yielded,
        SlashCommandOptions::yields_last,
    );
    grouped(yielded)
        .into_iter()
        .map(|(names, (plugin, owner))| {
            let (yields, command, it_is, a_command) = match names.len() {
                1 => ("yields", "command of that name", "it is", "a slash command"),
                _ => (
                    "yield",
                    "commands of those names",
                    "they are",
                    "slash commands",
                ),
            };
            Warning::new(
                format!(
                    "{} from the {plugin} plugin {yields} to the {owner} plugin's {command}, \
                     so {it_is} not available as {a_command}",
                    joined(&names)
                ),
                "rename the conflicting slash command or alias in one of the two plugins",
            )
        })
        .collect()
}

/// Drop each command that `gives_way` and shares a spelling with one that does not.
fn drop_yielding(
    contributions: &mut Contributions,
    yielded: &mut Vec<(String, (String, String))>,
    gives_way: fn(&SlashCommandOptions) -> bool,
) {
    let mut held: Vec<(String, String)> = Vec::new();
    for registered in contributions.slash_commands() {
        let command = registered.item();
        if gives_way(command.options()) {
            continue;
        }
        let spellings = std::iter::once(command.name()).chain(command.aliases());
        for spelling in spellings {
            held.push((spelling.to_owned(), registered.plugin().to_owned()));
        }
    }
    contributions.retain_slash_commands(|registered| {
        let command = registered.item();
        if !gives_way(command.options()) {
            return true;
        }
        let spellings = std::iter::once(command.name()).chain(command.aliases());
        for spelling in spellings {
            if let Some((_, owner)) = held.iter().find(|(held, _)| held == spelling) {
                let plugins = (registered.plugin().to_owned(), owner.clone());
                yielded.push((format!("/{spelling}"), plugins));
                return false;
            }
        }
        true
    });
}

fn check_slash_commands(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    // Every spelling ever claimed, with the command it reaches.
    let mut seen: Vec<(String, &str)> = Vec::new();
    for registered in contributions.slash_commands() {
        let command = registered.item();
        let canonical = command.name();
        if !command.activity().is_proper() {
            return Err(PluginError::new(
                format!(
                    "the {} plugin does not say properly what /{canonical} does while it runs",
                    registered.plugin()
                ),
                "begin each text of its activity with a capital letter, as in `Opening jobs`, and \
                 leave out the command's name and the full stop",
            ));
        }
        let mut spellings = vec![canonical];
        spellings.extend(command.aliases());
        for spelling in spellings {
            if !CommandSpec::is_valid_spelling(spelling)
                && !CommandSpec::is_valid_packaged_spelling(spelling)
            {
                return Err(PluginError::new(
                    format!(
                        "the {} plugin installs a slash command spelled /{spelling}, which \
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
                    format!("/{spelling} reaches a command from {first} and one from {second}"),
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

    /// Read `name` from the session's secret stores, so its value is one the
    /// redactor knows from here on (ADR-0074). A keychain read can wait for the
    /// person, so it runs off the async threads.
    pub(crate) async fn learn_secret(&self, name: &str) -> std::result::Result<(), String> {
        if !self.is_active() {
            return Err("this session has no redactor".to_owned());
        }
        let stores = self.family().stores();
        let asked = name.to_owned();
        let read = tokio::task::spawn_blocking(move || {
            for store in stores {
                if let Some(value) = store.get(&asked)? {
                    return Ok(Some(value));
                }
            }
            Ok::<_, Error>(None)
        })
        .await;
        match read {
            // Kept here: a store need not remember what it handed out, and one
            // that does forgets a value once the secret changes.
            Ok(Ok(Some(value))) => {
                self.add_seeds([value.expose_secret()]);
                Ok(())
            }
            Ok(Ok(None)) => Err(format!("the session finds no secret named {name}")),
            Ok(Err(error)) => Err(self.redact_text(&error.to_string())),
            Err(_) => Err("the session's secret store failed".to_owned()),
        }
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

    /// Redact every string of `value`, keys included, and say whether any changed.
    pub fn redact_json(&self, value: &mut serde_json::Value) -> bool {
        self.pass().is_some_and(|pass| pass.json_strings(value))
    }

    /// Redact a rendered system prompt before it is stored, hashed, or cited.
    ///
    /// Returning a prompt with the redacted text keeps the stored blob, the
    /// `system_prompt_sha256` in the session record, and the bytes sent to the
    /// model equal.
    #[must_use]
    pub fn redact_prompt(&self, prompt: &crate::prompt::Prompt) -> crate::prompt::Prompt {
        match self.pass() {
            Some(pass) => prompt.rewritten(|text| {
                pass.text(text);
            }),
            None => prompt.clone(),
        }
    }

    /// The redactor in force, over whatever this boundary knows at each use.
    pub(crate) fn pass(&self) -> Option<RedactionPass> {
        let redactor = self.redactor()?;
        Some(RedactionPass {
            redactor,
            boundary: self.clone(),
        })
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
                    api_error.error_kind = api_error
                        .error_kind
                        .map(|kind| ErrorKind::new(redact(kind.as_str().to_owned())));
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
            Error::Plugin {
                plugin,
                point,
                message,
            } => Error::Plugin {
                plugin,
                point: point.map(redact),
                message: redact(message),
            },
            Error::Other(message) => Error::Other(redact(message)),
            other => other,
        }
    }
}

const MAX_HOLD_STREAM: usize = 16 * 1024;

/// Bounded fallback for a custom redactor that cannot stream.
struct HoldStream {
    pass: RedactionPass,
    pending: String,
    changed: bool,
    withheld: bool,
}

impl servo_agent_sdk::RedactionStream for HoldStream {
    fn push(&mut self, text: &str) -> String {
        if self.withheld {
            return String::new();
        }
        if self.pending.len() + text.len() > MAX_HOLD_STREAM {
            self.pending.clear();
            self.changed = true;
            self.withheld = true;
            return "[redacted]".to_owned();
        }
        self.pending.push_str(text);
        String::new()
    }

    fn finish(&mut self) -> String {
        if self.withheld {
            return String::new();
        }
        let mut text = std::mem::take(&mut self.pending);
        if self.pass.text(&mut text) {
            self.changed = true;
        }
        text
    }

    fn holding(&self) -> bool {
        self.withheld || !self.pending.is_empty()
    }

    fn changed(&self) -> bool {
        self.changed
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

/// `text` without the line the pattern redactor adds to say how much it took
/// out, which counts per string and so differs between a block and a run of
/// blocks. Another redactor's notice stays, which only makes two results look
/// different, and different results are treated as the unsafe case.
pub(crate) fn without_notices(text: &str) -> String {
    let mut parts = text.split("\n[redacted ");
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.split_once(" secret(s)]") {
            Some((count, rest)) if count.parse::<usize>().is_ok() => kept.push_str(rest),
            _ => {
                kept.push_str("\n[redacted ");
                kept.push_str(part);
            }
        }
    }
    kept
}

/// A stream that also scrubs the values the session learns while it runs.
///
/// A redactor fixes a stream's values when the stream is opened, so when new ones
/// appear another stage holding all of them is opened ahead of the others. The
/// earlier stages keep what they were holding back and see only what the stages
/// ahead of them release.
struct Relearning {
    pass: RedactionPass,
    /// What the newest stage was opened with.
    known: Vec<String>,
    /// Newest first.
    stages: Vec<Box<dyn servo_agent_sdk::RedactionStream>>,
}

impl servo_agent_sdk::RedactionStream for Relearning {
    fn push(&mut self, text: &str) -> String {
        let known = self.pass.known();
        if known
            .iter()
            .any(|value| self.known.binary_search(value).is_err())
            && let Some(stage) = self.pass.redactor.bounded_stream(&known)
        {
            self.known = known;
            self.stages.insert(0, stage);
        }
        self.stages
            .iter_mut()
            .fold(text.to_owned(), |text, stage| stage.push(&text))
    }

    fn finish(&mut self) -> String {
        self.stages
            .iter_mut()
            .fold(String::new(), |carried, stage| {
                let mut released = stage.push(&carried);
                released.push_str(&stage.finish());
                released
            })
    }

    fn holding(&self) -> bool {
        self.stages.iter().any(|stage| stage.holding())
    }

    fn changed(&self) -> bool {
        self.stages.iter().any(|stage| stage.changed())
    }
}

/// The redactor in force, over the values the boundary knows.
///
/// The values are read at each use and not when the pass is made: a session can
/// learn one while a command is still printing it (ADR-0074).
#[derive(Clone)]
pub(crate) struct RedactionPass {
    redactor: Arc<dyn Redactor>,
    boundary: RedactionBoundary,
}

impl fmt::Debug for RedactionPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedactionPass")
            .field("redactor", &self.redactor.id())
            .field("known", &self.known().len())
            .finish()
    }
}

impl RedactionPass {
    /// Sorted, as [`RedactionBoundary::known_values`] returns them.
    fn known(&self) -> Vec<String> {
        self.boundary.known_values()
    }

    /// Redact a plain string in place, returning whether anything matched.
    pub(crate) fn text(&self, text: &mut String) -> bool {
        if text.is_empty() {
            return false;
        }
        let redaction = self.redactor.redact(text, &self.known());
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
        self.redactor.redact_stream(text, &self.known())
    }

    /// A bounded stateful stream when the redactor supports repeated chunks.
    pub(crate) fn streamer(&self) -> Option<Box<dyn servo_agent_sdk::RedactionStream>> {
        let known = self.known();
        let stage = self.redactor.bounded_stream(&known)?;
        Some(Box::new(Relearning {
            pass: self.clone(),
            known,
            stages: vec![stage],
        }))
    }

    /// A bounded stream for any redactor: built-in patterns stream statefully;
    /// a custom redactor holds at most 16 KiB and then fails closed.
    pub(crate) fn bounded_stream(&self) -> Box<dyn servo_agent_sdk::RedactionStream> {
        self.streamer().unwrap_or_else(|| {
            Box::new(HoldStream {
                pass: self.clone(),
                pending: String::new(),
                changed: false,
                withheld: false,
            })
        })
    }

    /// Redact the blocks of one kind of prose, each on its own and as the one
    /// string a reader sees.
    ///
    /// Neither pass covers the other: a provider that numbers its blocks can
    /// split a secret across two, and joining them can hide a match that a
    /// block shows alone. Each block keeps its own result when those results,
    /// run together, say what redacting the run says. A secret found only in
    /// the run leaves it, redacted, in the first block. When both passes found
    /// something and they disagree, no rewrite is known to be clean, so the run
    /// is withheld. Blocks keep their places and their provider data.
    pub(crate) fn run_together(&self, mut blocks: Vec<&mut String>) -> bool {
        if blocks.len() < 2 {
            return blocks.pop().is_some_and(|block| self.text(block));
        }
        let mut whole: String = blocks.iter().map(|block| block.as_str()).collect();
        let joined = self.matches(&mut whole);
        let mut each: Vec<String> = blocks.iter().map(|block| (**block).clone()).collect();
        let found: usize = each.iter_mut().map(|block| self.matches(block)).sum();
        if joined == 0 && found == 0 {
            return false;
        }
        let apart = each.concat();
        let agreed = joined == 0
            || (self.matches(&mut apart.clone()) == 0
                && without_notices(&apart) == without_notices(&whole));
        if !agreed {
            each = vec![String::new(); blocks.len()];
            each[0] = if found == 0 {
                whole
            } else {
                servo_agent_sdk::redaction::MARKER.to_owned()
            };
        }
        for (block, redacted) in blocks.into_iter().zip(each) {
            *block = redacted;
        }
        true
    }

    /// Redact a string in place, returning how many matches there were.
    fn matches(&self, text: &mut String) -> usize {
        if text.is_empty() {
            return 0;
        }
        let redaction = self.redactor.redact(text, &self.known());
        if redaction.count > 0 {
            *text = redaction.text;
        }
        redaction.count
    }

    /// Redact what a reply says, `blocks` being its text, and say whether any changed.
    ///
    /// The text is redacted as it reads, and so is what each JSON string in it decodes
    /// to: a secret spelled `\u0061` for `a`, or one with a quote or a line break in it,
    /// is not in the text as itself.
    pub(crate) fn reply_text(&self, mut blocks: Vec<&mut String>) -> bool {
        let changed = self.run_together(blocks.iter_mut().map(|block| &mut **block).collect());
        let whole: String = blocks.iter().map(|block| block.as_str()).collect();
        let Some(redacted) = self.escaped_strings(&whole) else {
            return changed;
        };
        // A string can run from one block into the next.
        for block in &mut blocks {
            block.clear();
        }
        if let Some(first) = blocks.first_mut() {
            **first = redacted;
        }
        true
    }

    /// `text` with each JSON string that holds a secret behind an escape redacted, or
    /// `None` when there is none. It is read token by token, not parsed: a value keeps
    /// only the last of two members with one name.
    fn escaped_strings(&self, text: &str) -> Option<String> {
        if !text.contains('\\') {
            return None;
        }
        let known = self.known();
        let (mut redacted, mut copied, mut at) = (String::new(), 0, 0);
        while let Some(open) = text[at..].find('"').map(|offset| at + offset) {
            let mut escaped = false;
            let close = text[open + 1..].bytes().position(|byte| {
                let ends = byte == b'"' && !escaped;
                escaped = byte == b'\\' && !escaped;
                ends
            });
            let Some(end) = close.map(|offset| open + 1 + offset + 1) else {
                break;
            };
            // The closing quote may open the next one: a lone quote in the words around
            // some JSON would otherwise turn every string after it inside out.
            at = end - 1;
            let token = &text[open..end];
            if !token.contains('\\') {
                continue;
            }
            let Ok(decoded) = serde_json::from_str::<String>(token) else {
                continue;
            };
            let found = self.redactor.redact(&decoded, &known);
            if found.count > 0 {
                redacted.push_str(&text[copied..open]);
                redacted
                    .push_str(&serde_json::Value::String(without_notices(&found.text)).to_string());
                (copied, at) = (end, end);
            }
        }
        (copied > 0).then(|| redacted + &text[copied..])
    }

    /// Redact a name in place. It stays one line, so nothing says how much was taken out.
    pub(crate) fn name(&self, name: &mut String) -> bool {
        let changed = self.text(name);
        if changed {
            *name = without_notices(name);
        }
        changed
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
        if let Some(redacted) = servo_agent_sdk::redaction::redact_tool_call_arguments(
            self.redactor.as_ref(),
            raw,
            &self.known(),
        ) && redacted != *raw
        {
            *raw = redacted;
            return true;
        }
        false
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

    pub(crate) fn json_strings(&self, value: &mut serde_json::Value) -> bool {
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

    /// Drop the provider data on a streamed piece when a secret is in it. It cannot
    /// be redacted in place, because an endpoint takes back only what it wrote.
    pub(crate) fn provider_data(&self, delta: &mut ModelDelta) {
        let opaque = match delta {
            ModelDelta::Reasoning(thought) => &mut thought.opaque,
            ModelDelta::Text(text) => &mut text.opaque,
            ModelDelta::ToolCall { opaque, .. } => opaque,
            _ => return,
        };
        if opaque
            .as_ref()
            .is_some_and(|data| self.json_strings(&mut data.value().clone()))
        {
            *opaque = None;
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
            Message::Outside { content, from } => {
                let mut changed = self.name(from);
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= self.text(text);
                    }
                }
                changed
            }
            Message::Assistant {
                blocks,
                reasoning_details,
                name,
                ..
            } => {
                let mut changed = self.optional(name);
                changed |= self.details(reasoning_details);
                let (mut thoughts, mut words) = (Vec::new(), Vec::new());
                for block in blocks {
                    match block {
                        AssistantBlock::Text(TextBlock { text, .. }) => words.push(text),
                        AssistantBlock::Reasoning(ReasoningBlock { text, .. }) => {
                            thoughts.push(text);
                        }
                        AssistantBlock::ToolCall(call) => changed |= self.tool_call(call),
                        _ => {}
                    }
                }
                changed |= self.run_together(thoughts);
                changed |= self.run_together(words);
                changed
            }
            Message::Developer { content } | Message::Report { content } => self.text(content),
            Message::Tool { content, .. } => {
                let mut changed = false;
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= self.text(text);
                    }
                }
                changed
            }
            _ => false,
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
}

/// A live status has a stable id inside its plugin, and no plugin repeats one.
fn check_statuses(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for registered in contributions.statuses() {
        let id = registered.item().id();
        if !CommandSpec::is_valid_spelling(id) {
            return Err(PluginError::new(
                format!(
                    "the {} plugin installs a status identified as {id}, which is not a \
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
                    "the {} plugin installs the {id} status twice",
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
                    "the {first} and {} plugins both install a secret store",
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
                    "the {first} and {} plugins both install a redactor",
                    registered.plugin()
                ),
                "a host has one redaction policy; remove one of the plugins",
            ));
        }
        seen = Some(registered.plugin());
    }
    Ok(())
}

/// Two plugins cannot both write what they hear into one prompt field.
fn check_dictations(contributions: &Contributions) -> std::result::Result<(), PluginError> {
    if let [first, second, ..] = contributions.dictations() {
        return Err(PluginError::new(
            format!(
                "the {} and {} plugins both install a source of spoken text",
                first.plugin(),
                second.plugin()
            ),
            "a prompt field listens to one source; remove one of the plugins",
        ));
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
        "the shim would sit where the harness binary is, and that binary reads servo as \"run \
         the CLI\"",
    ),
    (
        "bash",
        "every bash call the harness runs is looked up by name on the same PATH, so the call \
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
fn builtin_warnings(contributions: &Contributions) -> Vec<Warning> {
    contributions
        .commands()
        .iter()
        .filter_map(|registered| {
            let spec = registered.spec();
            let name = spec.name.as_str();
            let tail = "rename it, or reach it from a program that is not the shell";
            if SHELL_BUILTINS.contains(&name) {
                return Some(Warning::new(
                    format!(
                        "the {} command is named after a shell builtin, so a bash call reaches \
                         the builtin and never its shim; {tail}",
                        spec.name
                    ),
                    "rename the command so bash can reach its shim",
                ));
            }
            SHELL_KEYWORDS.contains(&name).then(|| {
                Warning::new(
                    format!(
                        "the {} command is named after a shell keyword, so bash parses the call \
                         as its own syntax and never reaches the shim; {tail}",
                        spec.name
                    ),
                    "rename the command so bash can reach its shim",
                )
            })
        })
        .collect()
}

/// Summaries that say nothing, or that spend more than [`SUMMARY_MAX_WORDS`] on the
/// index.
fn summary_warnings(contributions: &Contributions) -> Vec<Warning> {
    contributions
        .commands()
        .iter()
        .filter_map(|registered| {
            let spec = registered.spec();
            if spec.one_line_summary().is_empty() {
                return Some(Warning::new(
                    format!(
                        "the {} command has no summary, so the index lists its name alone; \
                         say when the model should reach for it",
                        spec.name
                    ),
                    "add a one-line summary to the command's spec",
                ));
            }
            let words = spec.summary_words();
            (words > SUMMARY_MAX_WORDS).then(|| {
                Warning::new(
                    format!(
                        "the {} command's summary is {words} words, over the {SUMMARY_MAX_WORDS} \
                         it may spend on the index; shorten it",
                        spec.name
                    ),
                    format!("shorten the command's summary to at most {SUMMARY_MAX_WORDS} words"),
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
        if !Manifest::is_valid_id(&manifest.id) {
            return Err(PluginError::new(
                format!("{} is not a usable plugin id", manifest.id),
                "a plugin id is lower case words joined by underscores, 2 to 32 \
                 characters, starting with a letter",
            ));
        }
        if !matches!(&*manifest.id, "tui" | "sandbox")
            && crate::config::is_reserved_root(&manifest.id)
        {
            return Err(PluginError::new(
                format!(
                    "the {} plugin id collides with a reserved core config key",
                    manifest.id
                ),
                "core roots own those top-level keys; rename the plugin; tui and \
                 sandbox are the documented shared roots",
            ));
        }
        if manifests.iter().any(|other| other.id == manifest.id) {
            return Err(PluginError::new(
                format!("two plugins in this build are named {}", manifest.id),
                "a plugin id is how the config and the log name a plugin, so it has to \
                 be unique; this is a bug in the build",
            ));
        }
        if let Err(error) = manifest.compatibility() {
            return Err(PluginError::new(error.problem(&manifest.id), error.hint()));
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
    let known: Vec<&str> = manifests.iter().map(|manifest| &*manifest.id).collect();
    for name in settings.keys() {
        if known.contains(&name.as_str()) {
            continue;
        }
        return Err(PluginError::new(
            format!("no plugin in this build is named {name}"),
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

/// Refuse project layers that loosen a setting whose manifest marks it narrow-only.
///
/// User layers establish the effective value unchecked, but for a setting that only a
/// project may make; each project layer is
/// compared against what is in effect so far, then merged recursively. `-c` arrives
/// as a user layer and is exempt for the same reason.
fn apply_narrowing(
    manifests: &[Manifest],
    settings: &PluginSettings,
) -> std::result::Result<(), PluginError> {
    for manifest in manifests {
        if manifest.narrow.is_empty() {
            continue;
        }
        let Some(entry) = settings.get(&*manifest.id) else {
            continue;
        };
        let Some(layers) = entry.get(crate::config::PLUGIN_LAYERS_KEY) else {
            continue;
        };
        let mut effective = Value::Object(Map::new());
        for layer in settings_layers(layers) {
            match layer.scope {
                ConfigScope::Project => apply_layer_narrowing(manifest, &layer, &effective)?,
                _ => refuse_project_only(manifest, &layer)?,
            }
            merge_value(&mut effective, &Value::Object(layer.settings));
        }
    }
    Ok(())
}

/// Refuse a user layer that makes a setting only a project may make.
fn refuse_project_only(
    manifest: &Manifest,
    layer: &SettingsLayer,
) -> std::result::Result<(), PluginError> {
    let only = manifest.narrow.iter();
    for rule in only.filter(|rule| rule.check == NarrowCheck::ProjectOnly) {
        let components: Vec<&str> = rule.key.split('.').collect();
        if value_at_in_settings(&layer.settings, &components).is_some() {
            return Err(PluginError::new(
                format!(
                    "sets {}.{}, which only a project may set",
                    manifest.id, rule.key
                ),
                "remove it from this file, or set it in the .servo.json of the project",
            )
            .with_source(&*layer.file.display().to_string()));
        }
    }
    Ok(())
}

fn apply_layer_narrowing(
    manifest: &Manifest,
    layer: &SettingsLayer,
    effective: &Value,
) -> std::result::Result<(), PluginError> {
    for rule in manifest.narrow.iter() {
        check_rule(
            &manifest.id,
            rule,
            &layer.settings,
            effective,
            &layer.file.display().to_string(),
        )?;
    }
    Ok(())
}

const NARROW_HINT: &str = "remove it from this project file, or set it in ~/.servo/config.json";

fn check_rule(
    plugin: &str,
    rule: &NarrowRule,
    project: &Map<String, Value>,
    effective: &Value,
    source: &str,
) -> std::result::Result<(), PluginError> {
    let components: Vec<&str> = rule.key.split('.').collect();
    let full_key = format!("{plugin}.{}", rule.key);
    match rule.check {
        NarrowCheck::Limit => {
            if components.len() > 1 {
                let parent = &components[..components.len() - 1];
                let parent_key = format!("{plugin}.{}", parent.join("."));
                let effective_parent = value_at(effective, parent);
                if let Some(project_parent) = value_at_in_settings(project, parent)
                    && !project_parent.is_object()
                    && matches!(effective_parent, Some(Value::Object(object)) if !object.is_empty())
                {
                    let noun = if parent.last() == Some(&"limits") {
                        "limits"
                    } else {
                        "settings"
                    };
                    return Err(PluginError::new(
                        format!(
                            "sets {parent_key} to {}, which would drop the {noun} already in effect",
                            describe_value(project_parent)
                        ),
                        NARROW_HINT,
                    )
                    .with_source(source));
                }
            }
            let Some(project_value) = value_at_in_settings(project, &components) else {
                return Ok(());
            };
            // A cap nobody set is the plugin's own, and a project may not raise that
            // either.
            let Some(effective_value) = value_at(effective, &components)
                .filter(|value| value.is_number())
                .cloned()
                .or_else(|| rule.default.map(Value::from))
            else {
                return Ok(());
            };
            let effective_value = &effective_value;
            let reason = if !project_value.is_number()
                || project_value.as_f64().is_some_and(|number| number < 0.0)
            {
                format!("which would remove the limit of {effective_value} already in effect")
            } else if raises_limit(project_value, effective_value) {
                format!("which raises the limit of {effective_value} already in effect")
            } else {
                return Ok(());
            };
            Err(PluginError::new(
                format!(
                    "sets {full_key} to {}, {reason}",
                    describe_value(project_value)
                ),
                NARROW_HINT,
            )
            .with_source(source))
        }
        NarrowCheck::DefaultOn => {
            if value_at_in_settings(project, &components) != Some(&Value::Bool(false)) {
                return Ok(());
            }
            let effective_on =
                !matches!(value_at(effective, &components), Some(Value::Bool(false)));
            if !effective_on {
                return Ok(());
            }
            Err(PluginError::new(
                format!("sets {full_key} to false, which turns off a safeguard that is on"),
                NARROW_HINT,
            )
            .with_source(source))
        }
        NarrowCheck::UserOnly => {
            if value_at_in_settings(project, &components).is_none() {
                return Ok(());
            }
            Err(PluginError::new(
                format!("sets {full_key}, which only user config may set"),
                NARROW_HINT,
            )
            .with_source(source))
        }
        // Checked where a user layer is read.
        NarrowCheck::ProjectOnly => Ok(()),
        _ => Err(PluginError::new(
            format!("{full_key} has an unknown narrow check"),
            NARROW_HINT,
        )
        .with_source(source)),
    }
}

fn value_at<'a>(value: &'a Value, components: &[&str]) -> Option<&'a Value> {
    let mut cursor = value;
    for component in components {
        cursor = cursor.as_object()?.get(*component)?;
    }
    Some(cursor)
}

fn value_at_in_settings<'a>(
    settings: &'a Map<String, Value>,
    components: &[&str],
) -> Option<&'a Value> {
    let (first, rest) = components.split_first()?;
    let mut cursor = settings.get(*first)?;
    for component in rest {
        cursor = cursor.as_object()?.get(*component)?;
    }
    Some(cursor)
}

fn merge_value(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            for (key, value) in overlay {
                if let Some(existing) = base.get_mut(key) {
                    merge_value(existing, value);
                } else {
                    base.insert(key.clone(), value.clone());
                }
            }
        }
        (base, overlay) => *base = overlay.clone(),
    }
}

fn describe_value(value: &Value) -> String {
    match value {
        Value::Array(_) => "an array".to_owned(),
        Value::Object(_) => "an object".to_owned(),
        scalar => scalar.to_string(),
    }
}

fn raises_limit(project: &Value, effective: &Value) -> bool {
    match (project.as_u64(), effective.as_u64()) {
        (Some(project), Some(effective)) => project > effective,
        _ => {
            matches!(
                (project.as_f64(), effective.as_f64()),
                (Some(project), Some(effective)) if project > effective
            )
        }
    }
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
        .with_extension(layers)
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
            let file = layer.get("file")?.as_str()?;
            let mut settings = layer.get("settings")?.as_object()?.clone();
            for key in RESERVED.iter().chain(&[crate::config::PLUGIN_LAYERS_KEY]) {
                settings.remove(*key);
            }
            let shared = layer.get("shared").and_then(Value::as_bool) == Some(true);
            Some(SettingsLayer::new(scope, file, settings).with_shared(shared))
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
        .get(&*manifest.id)
        .and_then(|settings| settings.get("disabled"))
        == Some(&Value::Bool(true));
    if !disabled {
        return Ok(true);
    }
    if required.contains(&&*manifest.id) {
        return Err(PluginError::new(
            format!("the {} plugin cannot be disabled", manifest.id),
            format!(
                "remove {}.disabled; this build needs that plugin to start a \
                 session",
                manifest.id
            ),
        ));
    }
    Ok(false)
}

/// What `servo-agent-core` contributes: the loop, the built-in providers and executor,
/// the system prompt.
///
/// It is a plugin like any other except that it cannot be disabled, because a
/// session without the loop is not a session. It registers the built-in
/// `chat_completions`, `messages`, `responses`, `generate_content`, and
/// `interactions` provider factories, `none` executor, and identity context policy through the same
/// [`Registry`] path plugins use.
#[derive(Clone, Copy, Debug, Default)]
pub struct CorePlugin;

#[async_trait::async_trait]
impl Plugin for CorePlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "core",
            env!("CARGO_PKG_VERSION"),
            "Runs the agent loop and reaches the built-in model providers.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        // The base prompt is a contribution so another plugin can render above it.
        // The command index is not: it is built from the commands the other plugins
        // registered, which are not known until they have all registered.
        config.expect_no_settings()?;
        registry.executor(std::sync::Arc::new(crate::exec::LocalExecutorFactory));
        registry.provider(std::sync::Arc::new(crate::provider::ChatCompletionsFactory));
        registry.provider(std::sync::Arc::new(crate::provider::MessagesFactory));
        registry.provider(std::sync::Arc::new(crate::provider::ResponsesFactory));
        registry.provider(std::sync::Arc::new(crate::provider::GenerateContentFactory));
        registry.provider(std::sync::Arc::new(crate::provider::InteractionsFactory));
        registry.decision_provider(std::sync::Arc::new(crate::provider::SystemOneFactory));
        registry.context_policy(std::sync::Arc::new(servo_agent_sdk::IdentityContextPolicy));
        registry.prompt(base());
        registry.command(std::sync::Arc::new(crate::ask_user::AskUser));
        registry.command(std::sync::Arc::new(crate::wake::Wake));
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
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
    pub warnings: Vec<Warning>,
    /// Stable id of the available registered secret store, if any.
    pub secret_store_id: Option<String>,
    /// Whether an enabled plugin can review commands.
    pub reviews: bool,
}

/// Validate and register plugins, collecting every problem instead of stopping at the first.
///
/// Registration runs with `runnable = false`, so external commands are not executed and
/// no frontend, session, or executor starts. The existing fail-fast loaders are unchanged.
#[allow(clippy::too_many_arguments)]
pub async fn diagnose_plugins(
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
            id: manifest.id.to_string(),
            version: manifest.version.to_string(),
            enabled: true,
            issues: Vec::new(),
        };
        let entry_index = diagnosis.plugins.len();
        diagnosis.plugins.push(entry);
        let issue = |diagnosis: &mut PluginDiagnosis, error: PluginError| {
            diagnosis.plugins[entry_index].issues.push(error);
        };
        if !Manifest::is_valid_id(&manifest.id) {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!("{} is not a usable plugin id", manifest.id),
                    "a plugin id is lower case words joined by underscores, 2 to 32 \
                     characters, starting with a letter",
                ),
            );
            continue;
        }
        if !matches!(&*manifest.id, "tui" | "sandbox")
            && crate::config::is_reserved_root(&manifest.id)
        {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!(
                        "the {} plugin id collides with a reserved core config key",
                        manifest.id
                    ),
                    "core roots own those top-level keys; rename the plugin; tui and \
                     sandbox are the documented shared roots",
                ),
            );
            continue;
        }
        if seen.iter().any(|id| *id == manifest.id) {
            issue(
                &mut diagnosis,
                PluginError::new(
                    format!("two plugins in this build are named {}", manifest.id),
                    "a plugin id is how the config and the log name a plugin, so it has to \
                     be unique; this is a bug in the build",
                ),
            );
            continue;
        }
        seen.push(manifest.id.to_string());
        if let Err(error) = manifest.compatibility() {
            issue(
                &mut diagnosis,
                PluginError::new(error.problem(&manifest.id), error.hint()),
            );
            continue;
        }
        valid.push((index, plugin, manifest));
    }

    let known: Vec<&str> = valid.iter().map(|(_, _, manifest)| &*manifest.id).collect();
    for name in settings.keys() {
        if !known.contains(&name.as_str()) {
            diagnosis.errors.push(PluginError::new(
                format!("no plugin in this build is named {name}"),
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

    let manifests: Vec<Manifest> = valid
        .iter()
        .map(|(_, _, manifest)| manifest.clone())
        .collect();
    if let Err(error) = apply_narrowing(&manifests, settings) {
        diagnosis.errors.push(error);
    }

    let mut contributions = Contributions::default();
    for (_, plugin, manifest) in &valid {
        let entry_index = diagnosis
            .plugins
            .iter()
            .position(|entry| entry.id == manifest.id)
            .unwrap_or_default();
        let disabled = settings
            .get(&*manifest.id)
            .and_then(|settings| settings.get("disabled"))
            == Some(&Value::Bool(true));
        if disabled {
            diagnosis.plugins[entry_index].enabled = false;
            if required.contains(&&*manifest.id) {
                diagnosis.plugins[entry_index].issues.push(PluginError::new(
                    format!("the {} plugin cannot be disabled", manifest.id),
                    format!(
                        "remove {}.disabled; this build needs that plugin to start a \
                         session",
                        manifest.id
                    ),
                ));
            }
            continue;
        }
        let mut registry = Registry::new(&*manifest.id).with_priority(manifest.priority);
        let scoped = plugin_config(settings, &manifest.id, host);
        match plugin.register(&mut registry, &scoped).await {
            Ok(()) => contributions.add(registry),
            Err(error) => {
                diagnosis.plugins[entry_index].issues.push(PluginError::new(
                    format!("the {} plugin could not register: {error}", manifest.id),
                    format!(
                        "check the {} entry in the config; if the settings are right, \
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
    if let Err(error) =
        check_providers(&contributions).and_then(|()| check_reviewers(&contributions))
    {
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
    diagnosis
        .warnings
        .extend(contributions.warnings().iter().map(|warning| {
            Warning::new(
                format!("{} plugin: {}", warning.plugin, warning.warning.message),
                &warning.warning.hint,
            )
        }));
    diagnosis.warnings.extend(yielded);
    diagnosis.reviews = !contributions.reviewers().is_empty();
    diagnosis.secret_store_id = contributions
        .secret_stores()
        .first()
        .map(|registered| registered.item().id().to_owned());
    diagnosis
}

#[cfg(test)]
mod tests;
