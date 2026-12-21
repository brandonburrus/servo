//! The plugin contract: what a plugin is, and the registry it registers into.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::command::{Command, CommandSpec};
use crate::context::ContextPolicy;
use crate::frontend::{Frontend, PromptAdornment, SlashCommand};
use crate::hooks::{Hook, RegisteredHook};
use crate::manifest::Manifest;
use crate::pricing::PriceTable;
use crate::prompt::PromptContribution;
use crate::protocol::Sha256Hex;
use crate::provider::ProviderFactory;
use crate::sandbox::ExecutorFactory;
use crate::secrets::{Redactor, SecretStore, SecretsHandle};
use crate::{Error, Result};

/// One compiled-in plugin.
///
/// The host calls [`register`](Plugin::register) once for each plugin set it
/// builds: at process startup and again on an explicit reload. Registration must
/// therefore be repeatable and must not keep mutable process-global state. What a
/// plugin contributes is frozen into that set (see [`Registry`]).
pub trait Plugin: Send + Sync + 'static {
    /// Identity, version, and contribution priority.
    fn manifest(&self) -> Manifest;

    /// Add this plugin's contributions.
    ///
    /// Called in the order the build lists its plugins. An `Err` here stops startup
    /// and names the plugin, because a plugin that cannot register is a build
    /// problem, not something a session can work around.
    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()>;
}

/// Permission for one project-scoped plugin entry, bound to its exact definition.
///
/// Project trust admits the project's config files; a project-scoped contribution
/// with side effects or credentials needs an explicit per-entry approval on top.
/// The host supplies only approvals recorded for the current project content, and
/// a changed definition digest does not match until it is approved again.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectApproval {
    plugin: String,
    entry: String,
    definition_sha256: Sha256Hex,
}

impl ProjectApproval {
    /// Build an approval for the plugin entry's exact definition digest.
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        entry: impl Into<String>,
        definition_sha256: Sha256Hex,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            entry: entry.into(),
            definition_sha256,
        }
    }

    /// The plugin whose project-scoped entry is approved.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The entry name inside that plugin's settings.
    #[must_use]
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The digest of the exact entry definition that was approved.
    #[must_use]
    pub fn definition_sha256(&self) -> &Sha256Hex {
        &self.definition_sha256
    }
}

/// Where a plugin set is being built: the session's workspace and the homes the
/// host resolved, handed to every plugin as it registers.
///
/// A set is built for one workspace, and for a resumed or child session that is
/// not the directory the process started in, so a plugin that read the process's
/// own working directory would answer for the wrong session. Every location is
/// optional: a set built only to list or toggle plugins describes no session, and a
/// plugin given no location contributes as if nothing were there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostContext {
    cwd: Option<PathBuf>,
    project_root: Option<PathBuf>,
    project_trusted: bool,
    home: Option<PathBuf>,
    servo_home: Option<PathBuf>,
    pricing: PriceTable,
    approvals: Vec<ProjectApproval>,
    build_info: Option<BuildInfo>,
}

/// What a plugin may know about the host build without reading process globals.
///
/// The version line is the exact line the CLI prints for itself. The embedded
/// changelog is `None` when this build has no snapshot for its version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfo {
    version_line: Option<String>,
    changelog: Option<String>,
}

impl BuildInfo {
    /// An empty build description.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the exact version line, such as `0.9.0 (aarch64-apple-darwin)`.
    #[must_use]
    pub fn with_version_line(mut self, line: impl Into<String>) -> Self {
        self.version_line = Some(line.into());
        self
    }

    /// Set the embedded changelog snapshot for this build.
    #[must_use]
    pub fn with_changelog(mut self, changelog: impl Into<String>) -> Self {
        self.changelog = Some(changelog.into());
        self
    }

    /// The exact version line, when the host provided one.
    #[must_use]
    pub fn version_line(&self) -> Option<&str> {
        self.version_line.as_deref()
    }

    /// The embedded changelog, when this build shipped one.
    #[must_use]
    pub fn changelog(&self) -> Option<&str> {
        self.changelog.as_deref()
    }
}

impl HostContext {
    /// A context that names no location and trusts no project.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The directory the session runs in, which its config layers were read from.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The project the session runs in, and whether project-scoped contributions
    /// may register from it.
    ///
    /// The root is the trust identity: the nearest ancestor of the working
    /// directory holding `.git`, or the directory itself outside a repository.
    /// `trusted` is false whenever the host is not honouring that project's
    /// config, so a plugin reading repository content treats it as untrusted then
    /// too.
    #[must_use]
    pub fn with_project(mut self, root: impl Into<PathBuf>, trusted: bool) -> Self {
        let root = root.into();
        if !trusted || self.project_root.as_deref() != Some(root.as_path()) {
            self.approvals.clear();
        }
        self.project_root = Some(root);
        self.project_trusted = trusted;
        self
    }

    /// Add one approval for a project-scoped plugin entry.
    #[must_use]
    pub fn with_approval(mut self, approval: ProjectApproval) -> Self {
        self.approvals.push(approval);
        self
    }

    /// Replace the approvals with those recorded for the current project content.
    #[must_use]
    pub fn with_approvals(mut self, approvals: impl IntoIterator<Item = ProjectApproval>) -> Self {
        self.approvals = approvals.into_iter().collect();
        self
    }

    /// The user's home directory.
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Servo's own home: `$SERVO_HOME`, or `~/.servo`.
    #[must_use]
    pub fn with_servo_home(mut self, servo_home: impl Into<PathBuf>) -> Self {
        self.servo_home = Some(servo_home.into());
        self
    }

    /// The prices the user's config states.
    #[must_use]
    pub fn with_pricing(mut self, pricing: PriceTable) -> Self {
        self.pricing = pricing;
        self
    }

    /// The host build description.
    #[must_use]
    pub fn with_build_info(mut self, build_info: BuildInfo) -> Self {
        self.build_info = Some(build_info);
        self
    }

    /// The directory the session runs in.
    #[must_use]
    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// The project root, when the host resolved one.
    #[must_use]
    pub fn project_root(&self) -> Option<&Path> {
        self.project_root.as_deref()
    }

    /// Whether the project's own content may register contributions.
    #[must_use]
    pub fn project_trusted(&self) -> bool {
        self.project_trusted
    }

    /// The user's home directory.
    #[must_use]
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// Servo's home directory.
    #[must_use]
    pub fn servo_home(&self) -> Option<&Path> {
        self.servo_home.as_deref()
    }

    /// The prices the config states, empty when it states none.
    #[must_use]
    pub fn pricing(&self) -> &PriceTable {
        &self.pricing
    }

    /// Approvals recorded for the current project content.
    #[must_use]
    pub fn approvals(&self) -> &[ProjectApproval] {
        &self.approvals
    }

    /// Whether the current project's exact definition for this plugin entry is
    /// approved. Untrusted projects never are, whatever approvals were supplied.
    #[must_use]
    pub fn approves(&self, plugin: &str, entry: &str, definition_sha256: &Sha256Hex) -> bool {
        self.project_trusted
            && self.project_root.is_some()
            && self.approvals.iter().any(|approval| {
                approval.plugin == plugin
                    && approval.entry == entry
                    && &approval.definition_sha256 == definition_sha256
            })
    }

    /// The host build description, when a host provided one.
    #[must_use]
    pub fn build_info(&self) -> Option<&BuildInfo> {
        self.build_info.as_ref()
    }
}

/// The top-level `<id>` object from config, handed to the plugin that owns the id.
///
/// Core reserves its own keys inside that object (`disabled`, `hook_timeout_s`)
/// and removes them before this is built, so everything here is the plugin's own.
/// The [`HostContext`] the set is being built for travels with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginConfig {
    settings: Map<String, Value>,
    layers: Vec<SettingsLayer>,
    host: HostContext,
}

/// Where a configuration file sits in the lookup order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigScope {
    /// The user's own configuration file.
    User,
    /// A `.servo.json` in the project, admitted by project trust.
    Project,
}

impl ConfigScope {
    /// The word surfaces print for the scope: `user` or `project`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// One configuration file's own settings for a plugin, before layers are merged.
///
/// Core merges objects key by key, so two files that define the same entry under a
/// plugin's block produce one entry neither file wrote. A plugin that must apply
/// its own precedence, such as naming which file won, reads these instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsLayer {
    /// Whether the file is the user's or a project's.
    pub scope: ConfigScope,
    /// The file that supplied the settings.
    pub file: PathBuf,
    /// The plugin's block in that file, minus the keys the host reserves.
    pub settings: Map<String, Value>,
}

impl PluginConfig {
    /// Wrap the settings a config layer provided for one plugin.
    #[must_use]
    pub fn new(settings: Map<String, Value>) -> Self {
        Self {
            settings,
            layers: Vec::new(),
            host: HostContext::default(),
        }
    }

    /// Attach the per-file settings the host read, farthest from the working
    /// directory first: the user's file, then each project file down to the
    /// directory.
    #[must_use]
    pub fn with_layers(mut self, layers: Vec<SettingsLayer>) -> Self {
        self.layers = layers;
        self
    }

    /// Each file's own settings for this plugin, nearest last. Empty when the host
    /// supplied none, which is not the same as no settings: [`settings`](Self::settings)
    /// is always the merged answer.
    #[must_use]
    pub fn layers(&self) -> &[SettingsLayer] {
        &self.layers
    }

    /// The same settings, for a set built in `host`.
    #[must_use]
    pub fn with_host(mut self, host: HostContext) -> Self {
        self.host = host;
        self
    }

    /// Where the set this plugin is registering into is being built.
    #[must_use]
    pub fn host(&self) -> &HostContext {
        &self.host
    }

    /// Everything configured for the plugin, as written.
    #[must_use]
    pub fn settings(&self) -> &Map<String, Value> {
        &self.settings
    }

    /// The settings as the plugin's own type.
    ///
    /// Absent settings parse as `T::default()`, which is what makes a plugin
    /// usable with no configuration at all. A key the plugin does not understand is
    /// an error: a typo in a settings block should not be silently ignored any more
    /// than a typo anywhere else in the config.
    pub fn parse<T: DeserializeOwned + Default>(&self) -> Result<T> {
        if self.settings.is_empty() {
            return Ok(T::default());
        }
        serde_json::from_value(Value::Object(self.settings.clone()))
            .map_err(|error| Error::Invalid(format!("plugin settings: {error}")))
    }

    /// Reject any settings at all, for a plugin that reads none.
    ///
    /// A plugin with no settings still owns its block, so a key here is a key it
    /// never asked for. Silently ignoring it is how a typo like `core.disabled` becomes a
    /// typo that looks like it worked.
    pub fn expect_no_settings(&self) -> Result<()> {
        if self.settings.is_empty() {
            return Ok(());
        }
        let keys: Vec<&str> = self.settings.keys().map(String::as_str).collect();
        Err(Error::Invalid(format!(
            "plugin settings: this plugin takes none, but was given `{}`",
            keys.join("`, `")
        )))
    }
}

/// The collector one plugin registers its contributions into.
///
/// One is created per plugin, for the length of one [`Plugin::register`] call. Each
/// contribution is tagged with [`plugin_id`](Registry::plugin_id) as it is added, so
/// the host can attribute a prompt block or a command to the plugin that added it
/// without the contribution having to know.
///
/// The registry is consumed when `register` returns. Nothing a plugin adds reaches
/// a session any other way, which is what "the registry is frozen after
/// registration" means in practice.
#[derive(Debug)]
pub struct Registry {
    plugin: String,
    priority: i32,
    secrets: SecretsHandle,
    contributions: Contributions,
}

impl Registry {
    /// A registry for one plugin, named by its manifest id.
    #[must_use]
    pub fn new(plugin: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
            priority: 0,
            secrets: SecretsHandle::new(),
            contributions: Contributions::default(),
        }
    }

    /// Give the plugin the handle the host fills with the build's secret store once
    /// every plugin has registered. A registry made without one holds an empty
    /// handle, as a build with no secret store does.
    #[must_use]
    pub fn with_secrets(mut self, secrets: SecretsHandle) -> Self {
        self.secrets = secrets;
        self
    }

    /// The build's secret store, reachable once registration is over.
    ///
    /// A plugin that resolves a stored value when a command runs keeps a clone of
    /// this; calling [`SecretsHandle::store`] inside `register` finds nothing, because
    /// the plugin that owns the store may not have registered yet.
    #[must_use]
    pub fn secrets(&self) -> SecretsHandle {
        self.secrets.clone()
    }

    /// Tag what this plugin adds with the priority its manifest declares.
    ///
    /// The host sets it from the manifest, and only it can: a plugin's priority is
    /// part of how the build orders plugins against each other, not something a
    /// registration decides. It applies to contributions added before or after, so
    /// a caller does not have to remember which order to call it in.
    #[must_use]
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        for command in &mut self.contributions.commands {
            command.priority = priority;
        }
        for prompt in &mut self.contributions.prompts {
            prompt.priority = priority;
        }
        for frontend in &mut self.contributions.frontends {
            frontend.priority = priority;
        }
        for command in &mut self.contributions.slash_commands {
            command.priority = priority;
        }
        for provider in &mut self.contributions.providers {
            provider.priority = priority;
        }
        for executor in &mut self.contributions.executors {
            executor.priority = priority;
        }
        for policy in &mut self.contributions.context_policies {
            policy.priority = priority;
        }
        for command in &mut self.contributions.external_commands {
            command.priority = priority;
        }
        self
    }

    /// The id of the plugin registering, for a contribution that wants to know.
    #[must_use]
    pub fn plugin_id(&self) -> &str {
        &self.plugin
    }

    /// Install a command.
    ///
    /// The command appears on the session's `PATH` under its spec's name, and in
    /// the command index. Two plugins claiming one name is an error the host
    /// reports at startup rather than a race settled by registration order.
    pub fn command(&mut self, command: Arc<dyn Command>) {
        // The spec is read here, once, and kept: the name, summary, and help text
        // are what the index, the validation passes, and `--help` all describe, so
        // they have to be the same answer every time they are asked for.
        let spec = command.spec();
        let requires_owner = command.requires_owner();
        self.contributions.commands.push(RegisteredCommand {
            plugin: self.plugin.clone(),
            priority: self.priority,
            spec,
            requires_owner,
            command,
        });
    }

    /// Install a hook at one point of the loop.
    ///
    /// Every hook for a point runs, in ascending [`Hook::priority`] then by plugin
    /// id; the first that stops or denies ends the point. A hook is called in the
    /// turn's own task, so it must not block one.
    pub fn hook(&mut self, hook: Arc<dyn Hook>) {
        self.contributions
            .hooks
            .push(RegisteredHook::new(self.plugin.clone(), hook));
    }

    /// Add a block to the system prompt.
    pub fn prompt(&mut self, contribution: Arc<dyn PromptContribution>) {
        self.contributions.prompts.push(RegisteredPrompt {
            plugin: self.plugin.clone(),
            priority: self.priority,
            contribution,
        });
    }

    /// Install a frontend: a surface a person runs the harness in.
    ///
    /// A build may register more than one (the terminal surface, a headless one),
    /// and which runs is chosen when the process starts. Two plugins claiming one
    /// id is a startup error, like two commands claiming one name.
    pub fn frontend(&mut self, frontend: Arc<dyn Frontend>) {
        self.contributions.frontends.push(RegisteredFrontend {
            plugin: self.plugin.clone(),
            priority: self.priority,
            frontend,
        });
    }

    /// Install a slash command a frontend answers `/<name>` with.
    ///
    /// The names are validated when the set is frozen: a slash command's name and
    /// aliases share one namespace across every plugin, because a person typing
    /// `/resume` has to get the same command whichever plugin happened to register
    /// it.
    pub fn slash_command(&mut self, command: Arc<dyn SlashCommand>) {
        self.contributions
            .slash_commands
            .push(RegisteredSlashCommand {
                plugin: self.plugin.clone(),
                priority: self.priority,
                command,
            });
    }

    /// Install an adornment a prompt surface draws around its input field.
    ///
    /// Adornments are ordered by [`PromptAdornmentSlot`], then by
    /// [`PromptAdornment::order`], with ties kept in registration order.
    pub fn prompt_adornment(&mut self, adornment: Arc<dyn PromptAdornment>) {
        self.contributions
            .prompt_adornments
            .push(RegisteredPromptAdornment {
                plugin: self.plugin.clone(),
                priority: self.priority,
                adornment,
            });
    }

    /// Install a secret store.
    ///
    /// At most one enabled plugin may contribute one; a second is a startup
    /// error naming both plugins, like two frontends claiming an id.
    pub fn secret_store(&mut self, store: Arc<dyn SecretStore>) {
        self.contributions
            .secret_stores
            .push(RegisteredSecretStore {
                plugin: self.plugin.clone(),
                priority: self.priority,
                store,
            });
    }

    /// Install a redactor.
    ///
    /// At most one enabled plugin may contribute one; a second is a startup
    /// error naming both plugins.
    pub fn redactor(&mut self, redactor: Arc<dyn Redactor>) {
        self.contributions.redactors.push(RegisteredRedactor {
            plugin: self.plugin.clone(),
            priority: self.priority,
            redactor,
        });
    }

    /// Install a sandbox executor selected by `sandbox.mode`.
    pub fn executor(&mut self, executor: Arc<dyn ExecutorFactory>) {
        self.contributions.executors.push(RegisteredExecutor {
            plugin: self.plugin.clone(),
            priority: self.priority,
            executor,
        });
    }

    /// Install a command hosted by an external executable.
    ///
    /// The executable runs directly through the session's selected executor,
    /// without a shell. `program` must be an absolute path to an executable file;
    /// the host validates it when the set is frozen.
    pub fn external_command(&mut self, spec: CommandSpec, program: PathBuf) {
        self.contributions
            .external_commands
            .push(RegisteredExternalCommand {
                plugin: self.plugin.clone(),
                priority: self.priority,
                command: ExternalCommand { spec, program },
            });
    }

    /// Install a provider factory selected by `providers.*.api`.
    pub fn provider(&mut self, factory: Arc<dyn ProviderFactory>) {
        self.contributions.providers.push(RegisteredProvider {
            plugin: self.plugin.clone(),
            priority: self.priority,
            factory,
        });
    }

    /// Install a context policy.
    pub fn context_policy(&mut self, policy: Arc<dyn ContextPolicy>) {
        self.contributions
            .context_policies
            .push(RegisteredContextPolicy {
                plugin: self.plugin.clone(),
                priority: self.priority,
                policy,
            });
    }

    /// Report something a person should be told about this plugin's
    /// contributions without failing the build: a configured item it skipped, or
    /// two sources it had to choose between.
    ///
    /// The host prints it with the startup warnings and carries it into a reload's
    /// report, prefixed with the plugin's id, so a plugin never has to print.
    pub fn warning(&mut self, message: impl Into<String>) {
        self.contributions.warnings.push(PluginWarning {
            plugin: self.plugin.clone(),
            message: message.into(),
        });
    }

    /// What was registered, for the host to freeze.
    #[must_use]
    pub fn into_contributions(self) -> Contributions {
        self.contributions
    }
}

/// Everything the enabled plugins registered, tagged and ordered.
///
/// `Default` is the empty set: a build with no optional plugins, or one where every
/// plugin was disabled. Order is static list order, then registration order within a
/// plugin, so the same build and config always produce the same set.
#[derive(Debug, Default)]
pub struct Contributions {
    commands: Vec<RegisteredCommand>,
    prompts: Vec<RegisteredPrompt>,
    hooks: Vec<RegisteredHook>,
    frontends: Vec<RegisteredFrontend>,
    slash_commands: Vec<RegisteredSlashCommand>,
    prompt_adornments: Vec<RegisteredPromptAdornment>,
    secret_stores: Vec<RegisteredSecretStore>,
    redactors: Vec<RegisteredRedactor>,
    executors: Vec<RegisteredExecutor>,
    providers: Vec<RegisteredProvider>,
    context_policies: Vec<RegisteredContextPolicy>,
    external_commands: Vec<RegisteredExternalCommand>,
    warnings: Vec<PluginWarning>,
}

impl Contributions {
    /// Fold one plugin's registry into the set, keeping its tags.
    pub fn add(&mut self, registry: Registry) {
        let Contributions {
            commands,
            prompts,
            hooks,
            frontends,
            slash_commands,
            prompt_adornments,
            secret_stores,
            redactors,
            executors,
            providers,
            context_policies,
            external_commands,
            warnings,
        } = registry.contributions;
        self.commands.extend(commands);
        self.prompts.extend(prompts);
        self.hooks.extend(hooks);
        self.frontends.extend(frontends);
        self.slash_commands.extend(slash_commands);
        self.prompt_adornments.extend(prompt_adornments);
        self.secret_stores.extend(secret_stores);
        self.redactors.extend(redactors);
        self.executors.extend(executors);
        self.providers.extend(providers);
        self.context_policies.extend(context_policies);
        self.external_commands.extend(external_commands);
        self.warnings.extend(warnings);
    }

    /// Every command, in the order the plugins registered them.
    #[must_use]
    pub fn commands(&self) -> &[RegisteredCommand] {
        &self.commands
    }

    /// Every prompt block, in the order the plugins registered them.
    #[must_use]
    pub fn prompts(&self) -> &[RegisteredPrompt] {
        &self.prompts
    }

    /// Every hook, in the order the plugins registered them. The chain that runs
    /// them orders by priority and plugin id, not by this order.
    #[must_use]
    pub fn hooks(&self) -> &[RegisteredHook] {
        &self.hooks
    }

    /// Every frontend, in the order the plugins registered them.
    #[must_use]
    pub fn frontends(&self) -> &[RegisteredFrontend] {
        &self.frontends
    }

    /// Every slash command, in the order the plugins registered them. The frontend
    /// routes by name, so this order is not the dispatch order.
    #[must_use]
    pub fn slash_commands(&self) -> &[RegisteredSlashCommand] {
        &self.slash_commands
    }

    /// Every prompt adornment, in the order the plugins registered them.
    #[must_use]
    pub fn prompt_adornments(&self) -> &[RegisteredPromptAdornment] {
        &self.prompt_adornments
    }

    /// Keep only the slash commands `keep` accepts.
    ///
    /// For the host, which settles name conflicts before the set is frozen: a
    /// command that [yields](crate::SlashCommand::yields) to another plugin's
    /// spelling is taken out here rather than routed.
    pub fn retain_slash_commands(&mut self, keep: impl FnMut(&RegisteredSlashCommand) -> bool) {
        self.slash_commands.retain(keep);
    }

    /// Every warning a plugin reported while registering, in registration order.
    #[must_use]
    pub fn warnings(&self) -> &[PluginWarning] {
        &self.warnings
    }

    /// Every secret store, in the order the plugins registered them.
    #[must_use]
    pub fn secret_stores(&self) -> &[RegisteredSecretStore] {
        &self.secret_stores
    }

    /// Every redactor, in the order the plugins registered them.
    #[must_use]
    pub fn redactors(&self) -> &[RegisteredRedactor] {
        &self.redactors
    }

    /// Every sandbox executor a plugin registered.
    #[must_use]
    pub fn executors(&self) -> &[RegisteredExecutor] {
        &self.executors
    }

    /// Every provider factory a plugin registered.
    #[must_use]
    pub fn providers(&self) -> &[RegisteredProvider] {
        &self.providers
    }

    /// Every context policy a plugin registered.
    #[must_use]
    pub fn context_policies(&self) -> &[RegisteredContextPolicy] {
        &self.context_policies
    }

    /// Every external executable command a plugin registered.
    #[must_use]
    pub fn external_commands(&self) -> &[RegisteredExternalCommand] {
        &self.external_commands
    }
}

/// A warning a plugin reported through [`Registry::warning`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginWarning {
    /// The reporting plugin's id.
    pub plugin: String,
    /// What it said, one line.
    pub message: String,
}

/// An external executable command's declaration, independent of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalCommand {
    /// Name, summary, help, and environment allowlist.
    pub spec: CommandSpec,
    /// Absolute path to the executable.
    pub program: PathBuf,
}

/// An external command and the plugin that registered it.
#[derive(Clone, Debug)]
pub struct RegisteredExternalCommand {
    /// The registering plugin's id.
    pub plugin: String,
    /// Registration priority.
    pub priority: i32,
    /// The declaration and executable path.
    pub command: ExternalCommand,
}

/// A provider factory and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredProvider {
    /// The registering plugin's id.
    pub plugin: String,
    /// Registration priority.
    pub priority: i32,
    /// The factory itself.
    pub factory: Arc<dyn ProviderFactory>,
}

impl fmt::Debug for RegisteredProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredProvider")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("api", &self.factory.api())
            .finish()
    }
}

/// A context policy and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredContextPolicy {
    /// The registering plugin's id.
    pub plugin: String,
    /// Registration priority.
    pub priority: i32,
    /// The policy itself.
    pub policy: Arc<dyn ContextPolicy>,
}

impl fmt::Debug for RegisteredContextPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredContextPolicy")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("id", &self.policy.id())
            .finish()
    }
}

/// An executor factory and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredExecutor {
    /// The plugin id, for attribution and its visibility boundary.
    pub plugin: String,
    /// Registration priority.
    pub priority: i32,
    /// The factory itself.
    pub executor: Arc<dyn ExecutorFactory>,
}

impl fmt::Debug for RegisteredExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredExecutor")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("id", &self.executor.id())
            .finish()
    }
}

/// A [`Command`] and the plugin that registered it.
///
/// Cloning is cheap: the command and the plugin's id are both shared.
#[derive(Clone)]
pub struct RegisteredCommand {
    plugin: String,
    priority: i32,
    spec: CommandSpec,
    requires_owner: bool,
    command: Arc<dyn Command>,
}

impl RegisteredCommand {
    /// Wrap a host-built command (for example an external executable) under a
    /// plugin's attribution, so the dispatcher and prompt treat it like any other
    /// contributed command.
    #[must_use]
    pub fn from_command(
        plugin: impl Into<String>,
        priority: i32,
        spec: CommandSpec,
        command: Arc<dyn Command>,
    ) -> Self {
        let requires_owner = command.requires_owner();
        Self {
            plugin: plugin.into(),
            priority,
            spec,
            requires_owner,
            command,
        }
    }

    /// The id of the plugin that installed this command.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that installed it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// Whether this command is only visible where a person can answer for the
    /// session.
    #[must_use]
    pub fn requires_owner(&self) -> bool {
        self.requires_owner
    }

    /// The command itself.
    #[must_use]
    pub fn command(&self) -> Arc<dyn Command> {
        Arc::clone(&self.command)
    }

    /// The name, summary, and help text, as they were when the command registered.
    #[must_use]
    pub fn spec(&self) -> &CommandSpec {
        &self.spec
    }
}

impl fmt::Debug for RegisteredCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The help text can be long and is already in the prompt and the log; what
        // a debug dump needs is whose command this is.
        f.debug_struct("RegisteredCommand")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("name", &self.spec.name)
            .field("requires_owner", &self.requires_owner)
            .finish_non_exhaustive()
    }
}

/// A [`Frontend`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredFrontend {
    plugin: String,
    priority: i32,
    frontend: Arc<dyn Frontend>,
}

impl RegisteredFrontend {
    /// The id of the plugin that added this surface.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that added it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The surface itself.
    #[must_use]
    pub fn frontend(&self) -> &dyn Frontend {
        self.frontend.as_ref()
    }

    /// The surface itself, owned, which is what handing it to a
    /// [`SessionManager`](crate::SessionManager) needs.
    #[must_use]
    pub fn into_frontend(self) -> Arc<dyn Frontend> {
        self.frontend
    }
}

impl fmt::Debug for RegisteredFrontend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredFrontend")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("id", &self.frontend.id())
            .finish()
    }
}

/// A [`SlashCommand`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredSlashCommand {
    plugin: String,
    priority: i32,
    command: Arc<dyn SlashCommand>,
}

impl RegisteredSlashCommand {
    /// The id of the plugin that added this command.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that added it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The command itself.
    #[must_use]
    pub fn command(&self) -> &dyn SlashCommand {
        self.command.as_ref()
    }

    /// The command, ready to be handed to a surface that keeps it.
    #[must_use]
    pub fn into_command(self) -> Arc<dyn SlashCommand> {
        self.command
    }
}

impl fmt::Debug for RegisteredSlashCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredSlashCommand")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("name", &self.command.name())
            .finish_non_exhaustive()
    }
}

/// A [`PromptAdornment`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredPromptAdornment {
    plugin: String,
    priority: i32,
    adornment: Arc<dyn PromptAdornment>,
}

impl RegisteredPromptAdornment {
    /// The id of the plugin that added this adornment.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that added it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The adornment itself.
    #[must_use]
    pub fn adornment(&self) -> &dyn PromptAdornment {
        self.adornment.as_ref()
    }

    /// The adornment, ready to be handed to a surface that keeps it.
    #[must_use]
    pub fn into_adornment(self) -> Arc<dyn PromptAdornment> {
        self.adornment
    }
}

impl fmt::Debug for RegisteredPromptAdornment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredPromptAdornment")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("id", &self.adornment.id())
            .field("slot", &self.adornment.slot())
            .field("order", &self.adornment.order())
            .finish()
    }
}

/// A [`PromptContribution`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredPrompt {
    plugin: String,
    priority: i32,
    contribution: Arc<dyn PromptContribution>,
}

impl RegisteredPrompt {
    /// The id of the plugin that added this block.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that added it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The block itself.
    #[must_use]
    pub fn contribution(&self) -> &dyn PromptContribution {
        self.contribution.as_ref()
    }
}

impl fmt::Debug for RegisteredPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The block's text can be long and is already in the prompt and the log;
        // what a debug dump needs is whose it is.
        f.debug_struct("RegisteredPrompt")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("order", &self.contribution.order())
            .finish_non_exhaustive()
    }
}

/// A [`SecretStore`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredSecretStore {
    plugin: String,
    priority: i32,
    store: Arc<dyn SecretStore>,
}

impl RegisteredSecretStore {
    /// The id of the plugin that added this store.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that added it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The store itself.
    #[must_use]
    pub fn store(&self) -> &dyn SecretStore {
        self.store.as_ref()
    }

    /// The store itself, shared.
    #[must_use]
    pub fn store_arc(&self) -> Arc<dyn SecretStore> {
        Arc::clone(&self.store)
    }

    /// The store itself, owned.
    #[must_use]
    pub fn into_store(self) -> Arc<dyn SecretStore> {
        self.store
    }
}

impl fmt::Debug for RegisteredSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredSecretStore")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("id", &self.store.id())
            .finish()
    }
}

/// A [`Redactor`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredRedactor {
    plugin: String,
    priority: i32,
    redactor: Arc<dyn Redactor>,
}

impl RegisteredRedactor {
    /// The id of the plugin that added this redactor.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that added it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The redactor itself.
    #[must_use]
    pub fn redactor(&self) -> &dyn Redactor {
        self.redactor.as_ref()
    }

    /// The redactor itself, shared.
    #[must_use]
    pub fn redactor_arc(&self) -> Arc<dyn Redactor> {
        Arc::clone(&self.redactor)
    }

    /// The redactor itself, owned.
    #[must_use]
    pub fn into_redactor(self) -> Arc<dyn Redactor> {
        self.redactor
    }
}

impl fmt::Debug for RegisteredRedactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredRedactor")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("id", &self.redactor.id())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PromptEnv;
    use crate::{PriceTable, Pricing, SlashCommand};
    use serde::Deserialize;

    struct Fixed {
        id: &'static str,
        order: i32,
        text: String,
    }

    impl PromptContribution for Fixed {
        fn id(&self) -> &'static str {
            self.id
        }

        fn order(&self) -> i32 {
            self.order
        }

        fn render(&self, _: &PromptEnv) -> Option<String> {
            Some(self.text.clone())
        }
    }

    fn block(order: i32, text: &str) -> Arc<dyn PromptContribution> {
        Arc::new(Fixed {
            id: "block",

            order,
            text: text.to_owned(),
        })
    }

    #[derive(Debug, Default, Deserialize, PartialEq, Eq)]
    #[serde(default, deny_unknown_fields)]
    struct Settings {
        root: String,
        watchers: u32,
    }

    #[test]
    fn absent_settings_parse_as_the_default() {
        let config = PluginConfig::default();
        assert_eq!(config.parse::<Settings>().unwrap(), Settings::default());
    }

    #[test]
    fn settings_parse_into_the_plugins_own_type() {
        let config = PluginConfig::new(
            serde_json::json!({ "root": "/repo", "watchers": 2 })
                .as_object()
                .cloned()
                .unwrap(),
        );
        assert_eq!(
            config.parse::<Settings>().unwrap(),
            Settings {
                root: "/repo".to_owned(),
                watchers: 2
            }
        );
    }

    #[test]
    fn a_key_the_plugin_does_not_know_is_refused() {
        let config = PluginConfig::new(
            serde_json::json!({ "root": "/repo", "watcher": 2 })
                .as_object()
                .cloned()
                .unwrap(),
        );
        let error = config.parse::<Settings>().unwrap_err();
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("watcher")),
            "{error}"
        );
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("a JSON object")
    }

    fn layer(scope: ConfigScope, file: &str, settings: Value) -> SettingsLayer {
        SettingsLayer {
            scope,
            file: PathBuf::from(file),
            settings: object(settings),
        }
    }

    #[test]
    fn a_scope_is_named_for_the_word_surfaces_print() {
        assert_eq!(ConfigScope::User.as_str(), "user");
        assert_eq!(ConfigScope::Project.as_str(), "project");
    }

    #[test]
    fn a_config_given_layers_returns_them_nearest_last_beside_the_merged_settings() {
        let user = layer(
            ConfigScope::User,
            "/home/u/.servo/config.json",
            serde_json::json!({ "root": "/user" }),
        );
        let project = layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            serde_json::json!({ "watchers": 2 }),
        );
        let config = PluginConfig::new(object(
            serde_json::json!({ "root": "/user", "watchers": 2 }),
        ))
        .with_layers(vec![user.clone(), project.clone()]);

        assert_eq!(config.layers(), [user, project], "the order given is kept");
        assert_eq!(
            config.settings(),
            &object(serde_json::json!({ "root": "/user", "watchers": 2 })),
            "settings stay the merged answer"
        );
    }

    /// The doc on `layers` is explicit that empty means the host supplied none, not
    /// that the plugin has no settings.
    #[test]
    fn a_config_the_host_gave_no_layers_has_none_but_keeps_its_settings() {
        let config = PluginConfig::new(object(serde_json::json!({ "root": "/repo" })));
        assert!(config.layers().is_empty());
        assert_eq!(config.settings().len(), 1);
        assert!(PluginConfig::default().layers().is_empty());
    }

    #[test]
    fn attaching_layers_again_replaces_the_earlier_ones() {
        let first = layer(ConfigScope::User, "/u.json", serde_json::json!({}));
        let second = layer(ConfigScope::Project, "/p.json", serde_json::json!({}));
        let config = PluginConfig::default()
            .with_layers(vec![first])
            .with_layers(vec![second.clone()]);

        assert_eq!(config.layers(), [second]);
        let cleared = config.with_layers(Vec::new());
        assert!(cleared.layers().is_empty());
    }

    /// A layer is context about where settings came from, not a setting: a plugin
    /// that reads none must not be told it was given some.
    #[test]
    fn layers_do_not_count_as_settings() {
        let config = PluginConfig::default().with_layers(vec![layer(
            ConfigScope::User,
            "/u.json",
            serde_json::json!({ "root": "/repo" }),
        )]);

        config
            .expect_no_settings()
            .expect("no merged settings were given");
        assert_eq!(config.parse::<Settings>().unwrap(), Settings::default());
    }

    #[test]
    fn two_configs_are_equal_only_when_settings_and_layers_both_match() {
        let settings = object(serde_json::json!({ "root": "/repo" }));
        let a = layer(
            ConfigScope::User,
            "/u.json",
            serde_json::json!({ "root": "/repo" }),
        );
        let with = PluginConfig::new(settings.clone()).with_layers(vec![a.clone()]);

        assert_eq!(
            with,
            PluginConfig::new(settings.clone()).with_layers(vec![a])
        );
        assert_ne!(
            with,
            PluginConfig::new(settings.clone()),
            "the same settings without the layers is a different config"
        );
        let elsewhere = layer(
            ConfigScope::Project,
            "/u.json",
            serde_json::json!({ "root": "/repo" }),
        );
        assert_ne!(
            with,
            PluginConfig::new(settings).with_layers(vec![elsewhere]),
            "the same file under another scope is a different layer"
        );
    }

    /// A store that only names itself: the registry tests never read a value.
    struct NamedStore(&'static str);

    impl SecretStore for NamedStore {
        fn id(&self) -> &str {
            self.0
        }

        fn get(&self, _: &str) -> Result<Option<crate::secrets::SecretValue>> {
            Ok(None)
        }

        fn set(&self, _: &str, _: &crate::secrets::SecretValue) -> Result<()> {
            Ok(())
        }

        fn remove(&self, _: &str) -> Result<bool> {
            Ok(false)
        }

        fn list(&self) -> Result<Vec<crate::secrets::SecretEntry>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_registry_built_without_a_handle_holds_an_empty_one() {
        let registry = Registry::new("mcp");
        assert!(registry.secrets().store().is_none());
    }

    #[test]
    fn a_registry_given_a_handle_shares_it_with_the_host_and_its_plugin() {
        let handle = SecretsHandle::new();
        let registry = Registry::new("mcp").with_secrets(handle.clone());
        let kept_by_the_plugin = registry.secrets();
        assert!(
            kept_by_the_plugin.store().is_none(),
            "nothing is behind the handle while the set registers"
        );

        handle.provide(Some(Arc::new(NamedStore("keychain"))));

        assert_eq!(
            kept_by_the_plugin.store().expect("the host filled it").id(),
            "keychain"
        );
        assert_eq!(
            registry.secrets().store().expect("same handle").id(),
            "keychain"
        );
    }

    /// The host builds one registry per plugin around one handle, so what one
    /// plugin kept must name the same store as what the next plugin kept.
    #[test]
    fn registries_built_around_one_handle_all_see_the_store_the_host_provides() {
        let handle = SecretsHandle::new();
        let first = Registry::new("core").with_secrets(handle.clone());
        let second = Registry::new("mcp").with_secrets(handle.clone());

        handle.provide(Some(Arc::new(NamedStore("keychain"))));

        assert_eq!(first.secrets().store().unwrap().id(), "keychain");
        assert_eq!(second.secrets().store().unwrap().id(), "keychain");
    }

    #[test]
    fn the_host_reads_the_tags_it_adds() {
        let mut first = Registry::new("core");
        first.prompt(block(0, "base"));
        let mut second = Registry::new("agents_md");
        second.prompt(block(150, "agents"));
        second.prompt(block(200, "skills"));

        let mut contributions = Contributions::default();
        contributions.add(first);
        contributions.add(second);

        let tags: Vec<&str> = contributions
            .prompts()
            .iter()
            .map(RegisteredPrompt::plugin)
            .collect();
        assert_eq!(tags, ["core", "agents_md", "agents_md"]);
        let orders: Vec<i32> = contributions
            .prompts()
            .iter()
            .map(|prompt| prompt.contribution().order())
            .collect();
        assert_eq!(orders, [0, 150, 200], "registration order is kept");
    }

    #[test]
    fn a_registry_names_the_plugin_registering_into_it() {
        let mut registry = Registry::new("jobs");
        assert_eq!(registry.plugin_id(), "jobs");
        registry.prompt(block(100, "index"));
        assert_eq!(registry.into_contributions().prompts().len(), 1);
    }

    /// A command whose help changes on every read, so a host that asks twice can be
    /// caught disagreeing with itself.
    struct Drifting {
        reads: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Command for Drifting {
        fn spec(&self) -> CommandSpec {
            use std::sync::atomic::Ordering;
            let read = self.reads.fetch_add(1, Ordering::Relaxed);
            CommandSpec::new(format!("cmd{read}"), "does nothing", "help")
        }

        async fn invoke(
            &self,
            _: crate::command::Invocation,
            _: crate::command::CommandIo,
        ) -> Result<i32> {
            Ok(0)
        }
    }

    #[test]
    fn the_spec_is_read_once_and_kept() {
        use std::sync::atomic::Ordering;

        let command = Arc::new(Drifting {
            reads: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut registry = Registry::new("jobs");
        registry.command(command.clone());
        let contributions = registry.into_contributions();
        let registered = &contributions.commands()[0];

        assert_eq!(registered.spec().name, "cmd0");
        assert!(format!("{registered:?}").contains("cmd0"));
        assert_eq!(
            command.reads.load(Ordering::Relaxed),
            1,
            "the spec is read when the command registers, not on every question"
        );
    }

    #[test]
    fn the_empty_set_is_the_default() {
        assert!(Contributions::default().prompts().is_empty());
    }

    #[test]
    fn a_host_context_names_nothing_until_it_is_told() {
        let host = HostContext::new();
        assert_eq!(host.cwd(), None);
        assert_eq!(host.project_root(), None);
        assert!(!host.project_trusted(), "no project is trusted by default");
        assert_eq!(host.home(), None);
        assert_eq!(host.servo_home(), None);
        assert!(
            host.pricing().is_empty(),
            "no prices unless the config has some"
        );
    }

    #[test]
    fn a_host_context_hands_a_plugin_the_price_table_it_was_given() {
        let price = Pricing::per_mtok(3.0, 15.0).unwrap();
        let table = PriceTable::new().with_model("anthropic", "sonnet", price.clone());
        let host = HostContext::new().with_pricing(table.clone());
        assert_eq!(host.pricing(), &table);
        assert_eq!(host.pricing().get("anthropic", "sonnet"), Some(price));
        assert_ne!(host, HostContext::new(), "the table is part of what it is");
    }

    #[test]
    fn the_price_table_travels_with_the_plugin_settings() {
        let price = Pricing::per_mtok(0.0, 0.0).unwrap();
        let host = HostContext::new()
            .with_pricing(PriceTable::new().with_provider("local", price.clone()));
        let config = PluginConfig::default().with_host(host);
        assert_eq!(config.host().pricing().get("local", "any"), Some(price));
    }

    #[test]
    fn a_host_context_reports_what_it_was_given() {
        let host = HostContext::new()
            .with_cwd("/repo/sub")
            .with_project("/repo", true)
            .with_home("/home/u")
            .with_servo_home("/home/u/.servo");
        assert_eq!(host.cwd(), Some(Path::new("/repo/sub")));
        assert_eq!(host.project_root(), Some(Path::new("/repo")));
        assert!(host.project_trusted());
        assert_eq!(host.home(), Some(Path::new("/home/u")));
        assert_eq!(host.servo_home(), Some(Path::new("/home/u/.servo")));
    }

    #[test]
    fn host_context_approvals_match_plugin_entry_and_exact_digest_only_when_trusted() {
        let hash = Sha256Hex::new("a".repeat(64));
        let other = Sha256Hex::new("b".repeat(64));
        let approval = ProjectApproval::new("mcp", "github", hash.clone());
        assert_eq!(approval.plugin(), "mcp");
        assert_eq!(approval.entry(), "github");
        assert_eq!(approval.definition_sha256(), &hash);

        let host = HostContext::new()
            .with_project("/repo", true)
            .with_approval(approval.clone());
        assert_eq!(host.approvals(), std::slice::from_ref(&approval));
        assert!(host.approves("mcp", "github", &hash));
        assert!(!host.approves("mcp", "github", &other));
        assert!(!host.approves("mcp", "other", &hash));
        assert!(!host.approves("skills", "github", &hash));

        let untrusted = HostContext::new()
            .with_project("/repo", true)
            .with_approvals([approval.clone()])
            .with_project("/repo", false);
        assert!(untrusted.approvals().is_empty());
        assert!(!untrusted.approves("mcp", "github", &hash));

        let moved = HostContext::new()
            .with_project("/one", true)
            .with_approval(approval)
            .with_project("/two", true);
        assert!(moved.approvals().is_empty());
        assert!(!moved.approves("mcp", "github", &hash));
    }

    #[test]
    fn the_host_context_travels_with_the_plugin_settings() {
        let config = PluginConfig::new(
            serde_json::json!({ "root": "/repo" })
                .as_object()
                .cloned()
                .unwrap(),
        )
        .with_host(HostContext::new().with_cwd("/work"));
        assert_eq!(config.host().cwd(), Some(Path::new("/work")));
        assert_eq!(
            config.parse::<Settings>().unwrap().root,
            "/repo",
            "the context is not part of the plugin's own settings"
        );
        assert_eq!(PluginConfig::default().host(), &HostContext::default());
    }

    #[test]
    fn a_warning_is_tagged_with_the_plugin_that_reported_it() {
        let mut first = Registry::new("skills");
        first.warning("skipped `x`");
        first.warning("skipped `y`");
        let mut second = Registry::new("jobs");
        second.warning("slow disk");

        let mut contributions = Contributions::default();
        contributions.add(first);
        contributions.add(second);

        let said: Vec<(&str, &str)> = contributions
            .warnings()
            .iter()
            .map(|warning| (warning.plugin.as_str(), warning.message.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("skills", "skipped `x`"),
                ("skills", "skipped `y`"),
                ("jobs", "slow disk")
            ],
            "registration order is kept across plugins"
        );
    }

    #[test]
    fn a_set_with_no_warnings_reports_none() {
        assert!(Contributions::default().warnings().is_empty());
    }

    struct Named(&'static str);

    #[async_trait::async_trait]
    impl SlashCommand for Named {
        fn name(&self) -> &str {
            self.0
        }

        fn summary(&self) -> &str {
            "does nothing"
        }

        async fn run(
            &self,
            _: &str,
            _: &dyn crate::FrontendServices,
            _: Arc<dyn crate::SessionHandle>,
        ) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn slash_commands_can_be_filtered_out_of_the_set() {
        let mut registry = Registry::new("skills");
        registry.slash_command(Arc::new(Named("keep")));
        registry.slash_command(Arc::new(Named("drop")));
        let mut contributions = registry.into_contributions();

        contributions.retain_slash_commands(|registered| registered.command().name() != "drop");

        let names: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(names, ["keep"]);
    }

    #[test]
    fn filtering_every_slash_command_leaves_an_empty_set() {
        let mut registry = Registry::new("skills");
        registry.slash_command(Arc::new(Named("only")));
        let mut contributions = registry.into_contributions();
        contributions.retain_slash_commands(|_| false);
        assert!(contributions.slash_commands().is_empty());
    }

    #[test]
    fn a_slash_command_does_not_yield_unless_it_says_so() {
        assert!(!Named("plain").yields());
    }
}
