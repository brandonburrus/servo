//! The plugin contract: what a plugin is, and the registry it registers into.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::admin::{
    ContributionListing, HookListing, PluginAdornmentListing, PluginPromptListing,
    PluginStatusListing,
};
use crate::changes::ChangeSource;
use crate::command::{Command, CommandSpec};
use crate::context::ContextPolicy;
use crate::extensions::Extensions;
use crate::frontend::{
    Frontend, PromptAdornment, SlashCommand, SlashCommandEntry, SlashCommandOptions,
    SlashCommandSource,
};
use crate::hooks::{
    ConfiguredHook, ModelRequestHook, ModelResponseHook, RegisteredHook, SessionEndHook,
    SessionStartHook, ToolAfterHook, ToolBeforeHook, TurnStartHook, UserMessageHook,
};
use crate::manifest::Manifest;
use crate::name_source::NameSource;
use crate::opening_text::OpeningText;
use crate::prompt::PromptContribution;
use crate::protocol::Sha256Hex;
use crate::provider::ProviderFactory;
use crate::review::{DecisionFactory, Reviewer, UndoCheck};
use crate::sandbox::ExecutorFactory;
use crate::secrets::SecretsHandle;
use crate::service::{Service, ServiceHandle, ServiceSlot, Services};
use crate::snippet::SnippetReader;
use crate::spend::SpendCap;
use crate::status::StatusContribution;
use crate::warning::Warning;
use crate::{Error, Result};

/// One compiled-in plugin.
///
/// The host calls [`register`](Plugin::register) once for each plugin set it
/// builds: at process startup and again on an explicit reload. Registration must
/// therefore be repeatable and must not keep mutable process-global state. What a
/// plugin contributes is frozen into that set (see [`Registry`]).
#[async_trait::async_trait]
pub trait Plugin: Send + Sync + 'static {
    /// Identity, version, and contribution priority.
    fn manifest(&self) -> Manifest;

    /// Add this plugin's contributions.
    ///
    /// Called in the order the build lists its plugins. An `Err` here stops startup
    /// and names the plugin, because a plugin that cannot register is a build
    /// problem, not something a session can work around.
    ///
    /// Plugins register one at a time, each finishing before the next starts. The
    /// host may drive this on a runtime that ends when the load does, so leave no
    /// task or I/O handle behind that a session needs later.
    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()>;

    /// The JSON Schema of this plugin's config block, without the host's `disabled`
    /// and `hook_timeout_s`. `None`, the default, takes any key.
    ///
    /// The published config schema is made from it (`settings_schema`, behind the
    /// `schema` feature, derives it from the type that reads the settings).
    fn config_schema(&self) -> Option<Value> {
        None
    }
}

/// What a plugin does once a session goes by its registration: see [`Registry::on_used`].
#[derive(Clone)]
pub struct OnUsed(Arc<dyn Fn() + Send + Sync>);

impl OnUsed {
    /// Tell the plugin that a session goes by this registration now.
    pub fn call(&self) {
        (self.0)();
    }
}

impl fmt::Debug for OnUsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnUsed").finish_non_exhaustive()
    }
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
    /// The checkout it was given in, when the project inherits it from there.
    checkout: Option<PathBuf>,
}

impl ProjectApproval {
    /// Build an approval for the plugin entry's exact definition digest.
    #[must_use]
    #[cfg(any(feature = "host", test))]
    pub fn new(
        plugin: impl Into<String>,
        entry: impl Into<String>,
        definition_sha256: Sha256Hex,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            entry: entry.into(),
            definition_sha256,
            checkout: None,
        }
    }

    /// The same approval, given in `checkout` and inherited by the project, a
    /// linked worktree of it.
    #[must_use]
    #[cfg(any(feature = "host", test))]
    pub fn given_in(mut self, checkout: impl Into<PathBuf>) -> Self {
        self.checkout = Some(checkout.into());
        self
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
    main_checkout: Option<PathBuf>,
    refused: bool,
    chat: bool,
    home: Option<PathBuf>,
    servo_home: Option<PathBuf>,
    approvals: Vec<ProjectApproval>,
    build_info: Option<BuildInfo>,
    services: Option<ServiceSlot>,
    extensions: Extensions,
}

/// What a plugin is registered for, which decides whether what it runs for the session goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Registering {
    /// A new session, or a reload that somebody asked for: everything starts anew.
    #[default]
    Anew,
    /// The session goes on by a config that changed. What the change does not touch is best
    /// left running.
    Changed,
}

/// What a plugin may know about the host build without reading process globals.
///
/// The version line is the exact line the CLI prints for itself. The changelog has the
/// notes of every release up to this build, and is `None` when the host gave none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfo {
    version_line: Option<String>,
    changelog: Option<String>,
}

impl BuildInfo {
    /// An empty build description.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the exact version line, such as `0.9.0 (aarch64-apple-darwin)`.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_version_line(mut self, line: impl Into<String>) -> Self {
        self.version_line = Some(line.into());
        self
    }

    /// Set the changelog this build ships: every release under a `## [<version>] - <date>`
    /// heading, the newest first, in the form of Keep a Changelog.
    #[cfg(any(feature = "host", test))]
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

    /// The changelog this build shipped, as Markdown with every release, the newest first.
    #[must_use]
    pub fn changelog(&self) -> Option<&str> {
        self.changelog.as_deref()
    }
}

impl HostContext {
    /// A context that names no location and trusts no project.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The directory the session runs in, which its config layers were read from.
    #[cfg(any(feature = "host", test))]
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
    #[cfg(any(feature = "host", test))]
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

    /// The main checkout of the project, when it is a linked worktree that the repository
    /// there lists.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_main_checkout(mut self, checkout: impl Into<PathBuf>) -> Self {
        self.main_checkout = Some(checkout.into());
        self
    }

    /// Say that the project has something to trust, and that the owner did not trust it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_refused_project(mut self) -> Self {
        self.refused = true;
        self
    }

    /// The session is a chat: it works in a folder of its own that is no project.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_chat(mut self) -> Self {
        self.chat = true;
        self
    }

    /// Add one approval for a project-scoped plugin entry.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_approval(mut self, approval: ProjectApproval) -> Self {
        self.approvals.push(approval);
        self
    }

    /// Replace the approvals with those recorded for the current project content.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_approvals(mut self, approvals: impl IntoIterator<Item = ProjectApproval>) -> Self {
        self.approvals = approvals.into_iter().collect();
        self
    }

    /// The user's home directory.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Servo's own home: `$SERVO_HOME`, or `~/.servo`.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_servo_home(mut self, servo_home: impl Into<PathBuf>) -> Self {
        self.servo_home = Some(servo_home.into());
        self
    }

    /// Attach host metadata a plugin reads back by its type.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_extension<T>(mut self, value: T) -> Self
    where
        T: std::any::Any + Clone + std::fmt::Debug + PartialEq + Send + Sync,
    {
        self.extensions.insert(value);
        self
    }

    /// Hand plugins the way to each other's services.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_services(mut self, services: ServiceSlot) -> Self {
        self.services = Some(services);
        self
    }

    /// Hand plugins the build's read-only secret store handle, where there is no other service.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_secrets(self, secrets: SecretsHandle) -> Self {
        self.with_services(secrets.services)
    }

    /// Hand plugins `service`, beside the services that are known already.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_service<T: Service + ?Sized>(mut self, service: Arc<T>) -> Self {
        self.services = Some(self.services.unwrap_or_default().beside(service));
        self
    }

    /// The host build description.
    #[cfg(any(feature = "host", test))]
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

    /// The canonical path that every checkout of this project shares: the main checkout for
    /// a linked worktree that its repository lists, and the project root for anything else.
    ///
    /// A plugin that keeps something for a project keeps it under this. A `.git` file that
    /// only claims a repository is no worktree of it.
    #[must_use]
    pub fn project_identity(&self) -> Option<&Path> {
        self.main_checkout.as_deref().or(self.project_root())
    }

    /// Whether the project has content that needs trust and does not have it.
    ///
    /// A plain folder with no configuration of its own is neither trusted nor refused.
    #[must_use]
    pub fn project_refused(&self) -> bool {
        self.refused
    }

    /// Whether the session is a chat, whose folder holds nothing to load and no repository.
    #[must_use]
    pub fn is_chat(&self) -> bool {
        self.chat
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

    /// Host metadata of type `T`, when the host attached one.
    #[must_use]
    pub fn extension<T: std::any::Any>(&self) -> Option<&T> {
        self.extensions.get::<T>()
    }

    /// What this registration is for.
    #[must_use]
    pub fn registering(&self) -> Registering {
        self.extension().copied().unwrap_or_default()
    }

    /// The way to a [`Service`] of another plugin, which answers once registration is over.
    #[must_use]
    pub fn service<T: Service + ?Sized>(&self) -> ServiceHandle<T> {
        let services = self.services.as_ref();
        services.map(ServiceSlot::handle).unwrap_or_default()
    }

    /// The build's secret store, reachable once registration is over.
    ///
    /// Empty when no store was contributed or the set is still registering.
    #[must_use]
    pub fn secrets(&self) -> SecretsHandle {
        self.service()
    }

    /// Approvals recorded for the current project content.
    #[must_use]
    pub fn approvals(&self) -> &[ProjectApproval] {
        &self.approvals
    }

    /// Whether an approval this project inherits covers the plugin entry as it
    /// reads in the checkout the approval was given in: `definition_in` is that
    /// checkout's digest of the entry, for one that differs by directory, such
    /// as one with relative paths. An approval given in the project itself never
    /// matches this way, and untrusted projects never do.
    #[must_use]
    pub fn approves_inherited(
        &self,
        plugin: &str,
        entry: &str,
        definition_in: impl Fn(&Path) -> Sha256Hex,
    ) -> bool {
        self.project_trusted
            && self.approvals.iter().any(|approval| {
                approval.plugin == plugin
                    && approval.entry == entry
                    && approval.checkout.as_deref().is_some_and(|checkout| {
                        definition_in(checkout) == approval.definition_sha256
                    })
            })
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
    host: HostContext,
    extensions: Extensions,
}

/// Where a configuration file sits in the lookup order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConfigScope {
    /// The user's own configuration file.
    #[default]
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
#[non_exhaustive]
pub struct SettingsLayer {
    /// Whether the file is the user's or a project's.
    pub scope: ConfigScope,
    /// The file that supplied the settings.
    pub file: PathBuf,
    /// The plugin's block in that file, minus the keys the host reserves.
    pub settings: Map<String, Value>,
    /// Whether the file is the user config that tools share, which Servo never writes.
    pub shared: bool,
}

impl SettingsLayer {
    /// The `settings` that `file` contributes at `scope`.
    #[must_use]
    pub fn new(scope: ConfigScope, file: impl Into<PathBuf>, settings: Map<String, Value>) -> Self {
        Self {
            scope,
            file: file.into(),
            settings,
            shared: false,
        }
    }

    with_fields!(with_shared => shared: bool,);
}

impl PluginConfig {
    /// Wrap the settings a config layer provided for one plugin.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn new(settings: Map<String, Value>) -> Self {
        Self {
            settings,
            host: HostContext::default(),
            extensions: Extensions::default(),
        }
    }

    /// Attach host metadata about the plugin's configuration, selected by its
    /// type.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn with_extension<T>(mut self, value: T) -> Self
    where
        T: std::any::Any + Clone + std::fmt::Debug + PartialEq + Send + Sync,
    {
        self.extensions.insert(value);
        self
    }

    /// Configuration metadata of type `T`, when the host attached one.
    #[must_use]
    pub fn extension<T: std::any::Any>(&self) -> Option<&T> {
        self.extensions.get::<T>()
    }

    /// The same settings, for a set built in `host`.
    #[cfg(any(feature = "host", test))]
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
            "plugin settings: this plugin takes none, but was given {}",
            keys.join(", ")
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
    priority: crate::PluginPriority,
    contributions: Contributions,
}

impl Registry {
    /// A registry for one plugin, named by its manifest id.
    #[must_use]
    #[cfg(any(feature = "host", test))]
    pub fn new(plugin: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
            priority: crate::PluginPriority::DEFAULT,
            contributions: Contributions::default(),
        }
    }

    /// The same for a plugin whose manifest declares `priority`.
    ///
    /// It is the host's to say: a plugin's priority is part of how the build orders
    /// commands, prompts, providers, executors, and frontends against each other, not
    /// something a registration decides. Hooks carry their own
    /// [`HookPhase`](crate::HookPhase), and context policies declare composition explicitly
    /// instead of by priority.
    #[must_use]
    #[cfg(any(feature = "host", test))]
    pub fn prioritized(plugin: impl Into<String>, priority: crate::PluginPriority) -> Self {
        Self {
            priority,
            ..Self::new(plugin)
        }
    }

    fn tagged<T: ?Sized>(&self, item: Arc<T>) -> Registered<T> {
        Registered::new(self.plugin.clone(), self.priority.get(), item)
    }

    /// Do `T` for the other plugins and the host, which reach it through
    /// [`HostContext::service`].
    ///
    /// At most one enabled plugin may offer each [`Service`]; a second is a startup error
    /// naming both plugins.
    pub fn service<T: Service + ?Sized>(&mut self, service: Arc<T>) {
        let service = self.tagged(service);
        self.contributions.services.add(service);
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
        let automation_only = command.automation_only();
        self.contributions
            .commands
            .push(self.tagged(Arc::new(CommandEntry {
                spec,
                requires_owner,
                automation_only,
                command,
            })));
    }

    /// Install a hook at one point of the loop.
    ///
    /// Every hook for a point runs, in ascending phase then by plugin id; the
    /// first that stops or denies ends the point. A hook is called in the turn's
    /// own task, so it must not block one.
    pub fn hook_session_start(&mut self, hook: Arc<dyn SessionStartHook>) {
        self.register(RegisteredHook::session_start(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_session_end(&mut self, hook: Arc<dyn SessionEndHook>) {
        self.register(RegisteredHook::session_end(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_turn_start(&mut self, hook: Arc<dyn TurnStartHook>) {
        self.register(RegisteredHook::turn_start(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_user_message(&mut self, hook: Arc<dyn UserMessageHook>) {
        self.register(RegisteredHook::user_message(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_model_request(&mut self, hook: Arc<dyn ModelRequestHook>) {
        self.register(RegisteredHook::model_request(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_model_response(&mut self, hook: Arc<dyn ModelResponseHook>) {
        self.register(RegisteredHook::model_response(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_tool_before(&mut self, hook: Arc<dyn ToolBeforeHook>) {
        self.register(RegisteredHook::tool_before(self.plugin.clone(), hook));
    }

    /// See [`hook_session_start`](Self::hook_session_start).
    pub fn hook_tool_after(&mut self, hook: Arc<dyn ToolAfterHook>) {
        self.register(RegisteredHook::tool_after(self.plugin.clone(), hook));
    }

    /// Install one user-configured handler at the point it names.
    ///
    /// Handlers run after every plugin hook at the point, in the order they were
    /// registered, and see a read-only [`HookPayload`](crate::HookPayload).
    pub fn hook_configured(&mut self, hook: Arc<dyn ConfiguredHook>) {
        self.register(RegisteredHook::configured(self.plugin.clone(), hook));
    }

    /// Keep the hooks `register` adds for sessions another session started.
    ///
    /// For a hook that a session needs because of where it sits and not because of its
    /// own config, such as the check of a limit on a session above it.
    pub fn in_children(&mut self, register: impl FnOnce(&mut Self)) {
        let own = self.contributions.hooks.len();
        register(self);
        let hooks = self.contributions.hooks.split_off(own);
        self.contributions.child_hooks.extend(hooks);
    }

    /// Say that this plugin keeps sessions to their spend limits, and what this
    /// session's config limits it and everything below it to.
    ///
    /// An empty cap says the first half alone, which is what lets the host start a
    /// session with limits of its own: without a plugin that keeps them it refuses.
    pub fn limit_spending(&mut self, cap: SpendCap) {
        self.contributions.spend_cap = Some(cap);
    }

    /// Register a hook already tagged with the plugin that owns it.
    pub fn register(&mut self, hook: RegisteredHook) {
        self.contributions.hooks.push(hook);
    }

    /// Add a block to the system prompt.
    pub fn prompt(&mut self, contribution: Arc<dyn PromptContribution>) {
        self.contributions.prompts.push(self.tagged(contribution));
    }

    /// Install a frontend: a surface a person runs the harness in.
    ///
    /// A build may register more than one (the terminal surface, a headless one),
    /// and which runs is chosen when the process starts. Two plugins claiming one
    /// id is a startup error, like two commands claiming one name.
    pub fn frontend(&mut self, frontend: Arc<dyn Frontend>) {
        self.contributions.frontends.push(self.tagged(frontend));
    }

    /// Install a slash command a frontend answers `/<name>` with.
    ///
    /// The names are validated when the set is frozen: a slash command's name and
    /// aliases share one namespace across every plugin, because a person typing
    /// `/resume` has to get the same command whichever plugin happened to register
    /// it.
    pub fn slash_command(&mut self, command: Arc<dyn SlashCommand>) {
        self.slash_command_with(command, SlashCommandOptions::default());
    }

    /// Install a slash command with registration options that say whether it
    /// yields its names and what kind of command a listing should call it.
    pub fn slash_command_with(
        &mut self,
        command: Arc<dyn SlashCommand>,
        options: SlashCommandOptions,
    ) {
        self.contributions
            .slash_commands
            .push(self.tagged(Arc::new(SlashCommandEntry::new(command, options))));
    }

    /// Install a source of slash commands that come and go while a session runs, such as
    /// one for each prompt of an MCP server.
    ///
    /// A name with a colon in it is one that no command registered with
    /// [`slash_command`](Self::slash_command) can have, so the two never meet. One without it
    /// gives way to every other command, and is left out unless it is
    /// [yielding](crate::SlashCommandOptions::yielding).
    pub fn slash_command_source(&mut self, source: Arc<dyn SlashCommandSource>) {
        self.contributions
            .slash_command_sources
            .push(self.tagged(source));
    }

    /// Install a source of names a message can hold after an `@` besides those of files.
    pub fn name_source(&mut self, source: Arc<dyn NameSource>) {
        self.contributions.name_sources.push(self.tagged(source));
    }

    /// Install a text that a conversation starts with.
    pub fn opening_text(&mut self, text: Arc<dyn OpeningText>) {
        self.contributions.opening_texts.push(self.tagged(text));
    }

    /// Install an adornment a prompt surface draws around its input field.
    ///
    /// Adornments are ordered by [`PromptAdornmentSlot`], then by
    /// [`PromptAdornment::order`], with ties kept in registration order.
    pub fn prompt_adornment(&mut self, adornment: Arc<dyn PromptAdornment>) {
        self.contributions
            .prompt_adornments
            .push(self.tagged(adornment));
    }

    /// Install what knows a kind of text in a block of code, so that a surface draws it in
    /// colors of its own.
    pub fn snippet_reader(&mut self, reader: Arc<dyn SnippetReader>) {
        self.contributions.snippet_readers.push(self.tagged(reader));
    }

    /// Install a sandbox executor selected by `sandbox.mode`.
    pub fn executor(&mut self, executor: Arc<dyn ExecutorFactory>) {
        self.contributions.executors.push(self.tagged(executor));
    }

    /// Install a command hosted by an external executable.
    ///
    /// The executable runs directly through the session's selected executor,
    /// without a shell. `program` must be an absolute path to an executable file;
    /// the host validates it when the set is frozen.
    pub fn external_command(&mut self, spec: CommandSpec, program: PathBuf) {
        self.contributions
            .external_commands
            .push(self.tagged(Arc::new(ExternalCommand { spec, program })));
    }

    /// Install a provider factory selected by `providers.*.api`.
    pub fn provider(&mut self, factory: Arc<dyn ProviderFactory>) {
        self.contributions.providers.push(self.tagged(factory));
    }

    /// Install a decision API selected by `providers.*.api`: one for models that
    /// answer questions with probabilities and hold no conversation.
    pub fn decision_provider(&mut self, factory: Arc<dyn DecisionFactory>) {
        self.contributions
            .decision_providers
            .push(self.tagged(factory));
    }

    /// Install the reviewer that decides commands in the permission mode `auto`.
    /// One can be enabled at a time.
    pub fn reviewer(&mut self, reviewer: Arc<dyn Reviewer>) {
        self.contributions.reviewers.push(self.tagged(reviewer));
    }

    /// Say that this plugin knows whether a change to the project could be taken
    /// back. An edit runs without a review only when every check agrees.
    pub fn undo_check(&mut self, check: Arc<dyn UndoCheck>) {
        self.contributions.undo_checks.push(self.tagged(check));
    }

    /// Install a context policy.
    pub fn context_policy(&mut self, policy: Arc<dyn ContextPolicy>) {
        self.contributions
            .context_policies
            .push(Registered::new(self.plugin.clone(), 0, policy));
    }

    /// Install a live status shown in the surface's activity row.
    ///
    /// The status is polled while the surface draws, so it must only report state
    /// the plugin already holds and must not block.
    pub fn status(&mut self, status: Arc<dyn StatusContribution>) {
        self.contributions.statuses.push(self.tagged(status));
    }

    /// Install a source of what changed in the session's files.
    ///
    /// Each [`ChangeView`](crate::ChangeView) is given by the first source that has it.
    pub fn change_source(&mut self, source: Arc<dyn ChangeSource>) {
        self.contributions.change_sources.push(self.tagged(source));
    }

    /// Keep the environment variable `name`, which holds a key of this plugin's, from the
    /// model: out of the environment of its commands, and its value out of what they print.
    pub fn secret_env(&mut self, name: impl Into<String>) {
        self.contributions.secret_env.push(name.into());
    }

    /// Have `used` called once a session that ran by an earlier registration of this plugin
    /// goes by this one.
    ///
    /// A reload registers its plugins before it is known to succeed, and one that fails
    /// leaves the session as it was. So what stops or replaces something of the session waits
    /// for this. A session's first registration is used without a call.
    pub fn on_used(&mut self, used: impl Fn() + Send + Sync + 'static) {
        self.contributions.on_used.push(OnUsed(Arc::new(used)));
    }

    /// Report something a person should be told about this plugin's
    /// contributions without failing the build: a configured item it skipped, or
    /// two sources it had to choose between.
    ///
    /// The host prints it with the startup warnings and carries it into a reload's
    /// report, prefixed with the plugin's id, so a plugin never has to print.
    pub fn warning(&mut self, message: impl Into<String>, hint: impl Into<String>) {
        self.contributions.warnings.push(PluginWarning {
            plugin: self.plugin.clone(),
            warning: Warning::new(message, hint),
        });
    }

    /// What was registered, for the host to freeze.
    #[must_use]
    #[cfg(any(feature = "host", test))]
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
    child_hooks: Vec<RegisteredHook>,
    spend_cap: Option<SpendCap>,
    frontends: Vec<RegisteredFrontend>,
    slash_commands: Vec<RegisteredSlashCommand>,
    slash_command_sources: Vec<RegisteredSlashCommandSource>,
    name_sources: Vec<RegisteredNameSource>,
    opening_texts: Vec<RegisteredOpeningText>,
    prompt_adornments: Vec<RegisteredPromptAdornment>,
    snippet_readers: Vec<Registered<dyn SnippetReader>>,
    executors: Vec<RegisteredExecutor>,
    providers: Vec<RegisteredProvider>,
    decision_providers: Vec<RegisteredDecisionProvider>,
    reviewers: Vec<RegisteredReviewer>,
    undo_checks: Vec<RegisteredUndoCheck>,
    context_policies: Vec<RegisteredContextPolicy>,
    statuses: Vec<RegisteredStatus>,
    change_sources: Vec<RegisteredChangeSource>,
    pub(crate) services: Services,
    external_commands: Vec<RegisteredExternalCommand>,
    secret_env: Vec<String>,
    on_used: Vec<OnUsed>,
    warnings: Vec<PluginWarning>,
}

impl Contributions {
    /// Fold one plugin's registry into the set, keeping its tags.
    pub fn add(&mut self, registry: Registry) {
        let Contributions {
            commands,
            prompts,
            hooks,
            child_hooks,
            spend_cap,
            frontends,
            slash_commands,
            slash_command_sources,
            name_sources,
            opening_texts,
            prompt_adornments,
            snippet_readers,
            executors,
            providers,
            decision_providers,
            reviewers,
            undo_checks,
            context_policies,
            statuses,
            change_sources,
            services,
            external_commands,
            secret_env,
            on_used,
            warnings,
        } = registry.contributions;
        self.commands.extend(commands);
        self.prompts.extend(prompts);
        self.hooks.extend(hooks);
        self.child_hooks.extend(child_hooks);
        self.spend_cap = self.spend_cap.or(spend_cap);
        self.frontends.extend(frontends);
        self.slash_commands.extend(slash_commands);
        self.slash_command_sources.extend(slash_command_sources);
        self.name_sources.extend(name_sources);
        self.opening_texts.extend(opening_texts);
        self.prompt_adornments.extend(prompt_adornments);
        self.snippet_readers.extend(snippet_readers);
        self.executors.extend(executors);
        self.providers.extend(providers);
        self.decision_providers.extend(decision_providers);
        self.reviewers.extend(reviewers);
        self.undo_checks.extend(undo_checks);
        self.context_policies.extend(context_policies);
        self.statuses.extend(statuses);
        self.change_sources.extend(change_sources);
        self.services.extend(services);
        self.external_commands.extend(external_commands);
        self.secret_env.extend(secret_env);
        self.on_used.extend(on_used);
        self.warnings.extend(warnings);
    }

    /// Every contribution a listing shows, with the id of the plugin that made it, in
    /// registration order within each kind.
    ///
    /// The destructuring names every kind, so a new one does not compile until it is
    /// yielded here or named as left out.
    pub fn listed(&self) -> impl Iterator<Item = (&str, ContributionListing)> {
        let Contributions {
            commands,
            prompts,
            hooks,
            frontends,
            slash_commands,
            prompt_adornments,
            executors,
            providers,
            decision_providers,
            context_policies,
            statuses,
            change_sources,
            services,
            external_commands,
            // Left out: a listing has no place for these.
            child_hooks: _,
            spend_cap: _,
            slash_command_sources: _,
            name_sources: _,
            opening_texts: _,
            snippet_readers: _,
            reviewers: _,
            undo_checks: _,
            secret_env: _,
            warnings: _,
            on_used: _,
        } = self;
        use ContributionListing as Kind;
        std::iter::empty()
            .chain(
                commands
                    .iter()
                    .map(|command| (command.plugin(), Kind::Command(command.spec().name.clone()))),
            )
            .chain(hooks.iter().map(|hook| {
                let listing = HookListing::new(hook.point().as_str(), hook.phase().as_str());
                (hook.plugin(), Kind::Hook(listing))
            }))
            .chain(prompts.iter().map(|prompt| {
                let listing = PluginPromptListing::new(prompt.item().id(), prompt.item().order());
                (prompt.plugin(), Kind::Prompt(listing))
            }))
            .chain(frontends.iter().map(|frontend| {
                (
                    frontend.plugin(),
                    Kind::Frontend(frontend.item().id().to_owned()),
                )
            }))
            .chain(slash_commands.iter().map(|slash| {
                (
                    slash.plugin(),
                    Kind::SlashCommand(slash.item().name().to_owned()),
                )
            }))
            .chain(prompt_adornments.iter().map(|adornment| {
                let item = adornment.item();
                let listing = PluginAdornmentListing::new(item.id(), item.slot(), item.order());
                (adornment.plugin(), Kind::PromptAdornment(listing))
            }))
            .chain(
                services
                    .get::<dyn crate::SecretStore>()
                    .into_iter()
                    .map(|store| {
                        (
                            store.plugin(),
                            Kind::SecretStore(store.item().id().to_owned()),
                        )
                    }),
            )
            .chain(
                services
                    .get::<dyn crate::Redactor>()
                    .into_iter()
                    .map(|redactor| {
                        (
                            redactor.plugin(),
                            Kind::Redactor(redactor.item().id().to_owned()),
                        )
                    }),
            )
            .chain(executors.iter().map(|executor| {
                (
                    executor.plugin(),
                    Kind::Executor(executor.item().id().to_owned()),
                )
            }))
            .chain(providers.iter().map(|provider| {
                (
                    provider.plugin(),
                    Kind::Provider(provider.item().api().to_owned()),
                )
            }))
            .chain(decision_providers.iter().map(|provider| {
                (
                    provider.plugin(),
                    Kind::Provider(provider.item().api().to_owned()),
                )
            }))
            .chain(context_policies.iter().map(|policy| {
                (
                    policy.plugin(),
                    Kind::ContextPolicy(policy.item().id().to_owned()),
                )
            }))
            .chain(statuses.iter().map(|status| {
                let listing = PluginStatusListing::new(status.item().id(), status.priority());
                (status.plugin(), Kind::Status(listing))
            }))
            .chain(
                services
                    .get::<dyn crate::Dictation>()
                    .into_iter()
                    .map(|source| {
                        (
                            source.plugin(),
                            Kind::Dictation(source.item().id().to_owned()),
                        )
                    }),
            )
            .chain(change_sources.iter().map(|source| {
                (
                    source.plugin(),
                    Kind::ChangeSource(source.item().id().to_owned()),
                )
            }))
            .chain(
                services
                    .get::<dyn crate::SpendingSource>()
                    .into_iter()
                    .map(|source| {
                        (
                            source.plugin(),
                            Kind::SpendingSource(source.item().id().to_owned()),
                        )
                    }),
            )
            .chain(external_commands.iter().map(|external| {
                let name = external.item().spec.name.clone();
                (external.plugin(), Kind::ExternalCommand(name))
            }))
    }

    /// Every command, in the order the plugins registered them.
    #[must_use]
    pub fn commands(&self) -> &[RegisteredCommand] {
        &self.commands
    }

    /// Take the command `name` out, which the owner turned off with a setting of the host's.
    #[cfg(any(feature = "host", test))]
    pub fn drop_command(&mut self, name: &str) {
        self.commands
            .retain(|registered| registered.spec().name != name);
    }

    /// Every prompt block, in the order the plugins registered them.
    #[must_use]
    pub fn prompts(&self) -> &[RegisteredPrompt] {
        &self.prompts
    }

    /// Every hook, in the order the plugins registered them. The chain that runs
    /// them orders by hook phase and plugin id, not by this order.
    #[must_use]
    pub fn hooks(&self) -> &[RegisteredHook] {
        &self.hooks
    }

    /// The hooks only a session another one started runs, beside [`hooks`](Self::hooks).
    #[must_use]
    pub fn child_hooks(&self) -> &[RegisteredHook] {
        &self.child_hooks
    }

    /// The spend limits the config sets, when a plugin keeps sessions to theirs. See
    /// [`Registry::limit_spending`].
    #[must_use]
    pub fn spend_cap(&self) -> Option<SpendCap> {
        self.spend_cap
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

    /// Every source of slash commands, in the order the plugins registered them.
    #[must_use]
    pub fn slash_command_sources(&self) -> &[RegisteredSlashCommandSource] {
        &self.slash_command_sources
    }

    /// Every source of names after an `@`, in the order the plugins registered them.
    #[must_use]
    pub fn name_sources(&self) -> &[RegisteredNameSource] {
        &self.name_sources
    }

    /// Every text a conversation starts with, in the order the plugins registered them.
    #[must_use]
    pub fn opening_texts(&self) -> &[RegisteredOpeningText] {
        &self.opening_texts
    }

    /// Every prompt adornment, in the order the plugins registered them.
    #[must_use]
    pub fn prompt_adornments(&self) -> &[RegisteredPromptAdornment] {
        &self.prompt_adornments
    }

    /// Everything that knows a kind of code, in the order the plugins registered them.
    #[must_use]
    pub fn snippet_readers(&self) -> &[Registered<dyn SnippetReader>] {
        &self.snippet_readers
    }

    /// Keep only the slash commands `keep` accepts.
    ///
    /// For the host, which settles name conflicts before the set is frozen: a
    /// command that [yields](SlashCommandEntry::yields) to another plugin's
    /// spelling is taken out here rather than routed.
    pub fn retain_slash_commands(&mut self, keep: impl FnMut(&RegisteredSlashCommand) -> bool) {
        self.slash_commands.retain(keep);
    }

    /// What to call once a session goes by these contributions in place of earlier ones.
    #[must_use]
    pub fn on_used(&self) -> &[OnUsed] {
        &self.on_used
    }

    /// Every warning a plugin reported while registering, in registration order.
    #[must_use]
    pub fn warnings(&self) -> &[PluginWarning] {
        &self.warnings
    }

    /// The [`Service`] of one kind, with the plugin that offers it.
    #[must_use]
    pub fn service<T: Service + ?Sized>(&self) -> Option<&Registered<T>> {
        self.services.get()
    }

    /// Whatever two plugins both install although a build has at most one of it, with the
    /// first plugin and the second.
    #[cfg(any(feature = "host", test))]
    pub fn doubled_services(&self) -> impl Iterator<Item = (&'static str, &str, &str)> {
        self.services.doubled()
    }

    /// Every source of what changed in the files, in the order the plugins registered
    /// them.
    #[must_use]
    pub fn change_sources(&self) -> &[RegisteredChangeSource] {
        &self.change_sources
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

    /// Every decision API a plugin registered.
    #[must_use]
    pub fn decision_providers(&self) -> &[RegisteredDecisionProvider] {
        &self.decision_providers
    }

    /// Every permission reviewer a plugin registered.
    #[must_use]
    pub fn reviewers(&self) -> &[RegisteredReviewer] {
        &self.reviewers
    }

    /// Every check of whether a change could be taken back.
    #[must_use]
    pub fn undo_checks(&self) -> &[RegisteredUndoCheck] {
        &self.undo_checks
    }

    /// Every context policy a plugin registered.
    #[must_use]
    pub fn context_policies(&self) -> &[RegisteredContextPolicy] {
        &self.context_policies
    }

    /// Every environment variable that a plugin named as holding a key.
    #[must_use]
    pub fn secret_env(&self) -> &[String] {
        &self.secret_env
    }

    /// Every external executable command a plugin registered.
    #[must_use]
    pub fn external_commands(&self) -> &[RegisteredExternalCommand] {
        &self.external_commands
    }

    /// Every live status a plugin registered, in plugin registration order.
    ///
    /// A frontend selects the first non-empty status ordered by priority ascending,
    /// then registration order.
    #[must_use]
    pub fn statuses(&self) -> &[RegisteredStatus] {
        &self.statuses
    }
}

/// A warning a plugin reported through [`Registry::warning`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginWarning {
    /// The reporting plugin's id.
    pub plugin: String,
    /// What it said and how to resolve it.
    pub warning: Warning,
}

impl PluginWarning {
    /// `message` and `hint`, from `plugin`.
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            warning: Warning::new(message, hint),
        }
    }
}

/// An external executable command's declaration, independent of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExternalCommand {
    /// Name, summary, help, and environment allowlist.
    pub spec: CommandSpec,
    /// Absolute path to the executable.
    pub program: PathBuf,
}

impl ExternalCommand {
    /// The command `spec`, run by `program`.
    #[must_use]
    pub fn new(spec: CommandSpec, program: impl Into<PathBuf>) -> Self {
        Self {
            spec,
            program: program.into(),
        }
    }
}

/// One registration, tagged with the plugin that made it and its priority.
///
/// Every contribution kind shares this shape; the item is the plugin's
/// contribution and the wrapper carries only the host's bookkeeping.
pub struct Registered<T: ?Sized> {
    plugin: String,
    priority: i32,
    item: Arc<T>,
}

impl<T: ?Sized> Registered<T> {
    pub(crate) fn new(plugin: String, priority: i32, item: Arc<T>) -> Self {
        Self {
            plugin,
            priority,
            item,
        }
    }

    /// The id of the plugin that registered this.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The priority of the plugin that registered it, from its manifest.
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The contribution itself.
    #[must_use]
    pub fn item(&self) -> &T {
        &self.item
    }

    /// The contribution itself, shared.
    #[must_use]
    pub fn item_arc(&self) -> Arc<T> {
        Arc::clone(&self.item)
    }

    /// The contribution itself, owned.
    #[must_use]
    pub fn into_item(self) -> Arc<T> {
        self.item
    }
}

impl<T: ?Sized> Clone for Registered<T> {
    fn clone(&self) -> Self {
        Self {
            plugin: self.plugin.clone(),
            priority: self.priority,
            item: Arc::clone(&self.item),
        }
    }
}

impl<T: ?Sized> fmt::Debug for Registered<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registered")
            .field("plugin", &self.plugin)
            .field("priority", &self.priority)
            .field("type", &std::any::type_name::<T>())
            .finish_non_exhaustive()
    }
}

/// The metadata a command keeps from the moment it registers.
pub struct CommandEntry {
    spec: CommandSpec,
    requires_owner: bool,
    automation_only: bool,
    command: Arc<dyn Command>,
}

impl fmt::Debug for dyn Plugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Plugin").field(&self.manifest().id).finish()
    }
}

impl fmt::Debug for CommandEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandEntry")
            .field("spec", &self.spec)
            .field("requires_owner", &self.requires_owner)
            .field("automation_only", &self.automation_only)
            .finish_non_exhaustive()
    }
}

/// A [`Command`] and the plugin that registered it.
pub type RegisteredCommand = Registered<CommandEntry>;

impl Registered<CommandEntry> {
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
        let automation_only = command.automation_only();
        Self::new(
            plugin.into(),
            priority,
            Arc::new(CommandEntry {
                spec,
                requires_owner,
                automation_only,
                command,
            }),
        )
    }

    /// Whether this command is only visible where a person can answer for the
    /// session.
    #[must_use]
    pub fn requires_owner(&self) -> bool {
        self.item.requires_owner
    }

    /// Whether this command is only there in a run of an automation.
    #[must_use]
    pub fn automation_only(&self) -> bool {
        self.item.automation_only
    }

    /// Whether this command can be used now, which can change.
    #[must_use]
    pub fn available(&self) -> bool {
        self.item.command.available()
    }

    /// The command itself.
    #[must_use]
    pub fn command(&self) -> Arc<dyn Command> {
        Arc::clone(&self.item.command)
    }

    /// The name, summary, and help text, as they were when the command registered.
    #[must_use]
    pub fn spec(&self) -> &CommandSpec {
        &self.item.spec
    }
}

/// A [`Frontend`] and the plugin that registered it.
pub type RegisteredFrontend = Registered<dyn Frontend>;
/// A [`SlashCommand`] with its registration options, and the plugin that
/// registered it.
pub type RegisteredSlashCommand = Registered<SlashCommandEntry>;
/// A [`SlashCommandSource`] and the plugin that registered it.
pub type RegisteredSlashCommandSource = Registered<dyn SlashCommandSource>;
/// A [`NameSource`] and the plugin that registered it.
pub type RegisteredNameSource = Registered<dyn NameSource>;
/// See [`Registered`].
pub type RegisteredOpeningText = Registered<dyn OpeningText>;
/// A [`PromptAdornment`] and the plugin that registered it.
pub type RegisteredPromptAdornment = Registered<dyn PromptAdornment>;
/// A [`PromptContribution`] and the plugin that registered it.
pub type RegisteredPrompt = Registered<dyn PromptContribution>;

/// A [`StatusContribution`] and the plugin that registered it.
pub type RegisteredStatus = Registered<dyn StatusContribution>;

/// A [`ChangeSource`] and the plugin that registered it.
pub type RegisteredChangeSource = Registered<dyn ChangeSource>;

/// An executor factory and the plugin that registered it.
pub type RegisteredExecutor = Registered<dyn ExecutorFactory>;
/// A provider factory and the plugin that registered it.
pub type RegisteredProvider = Registered<dyn ProviderFactory>;
/// A decision API and the plugin that registered it.
pub type RegisteredDecisionProvider = Registered<dyn DecisionFactory>;
/// A [`Reviewer`] and the plugin that registered it.
pub type RegisteredReviewer = Registered<dyn Reviewer>;
/// An [`UndoCheck`] and the plugin that registered it.
pub type RegisteredUndoCheck = Registered<dyn UndoCheck>;
/// A context policy and the plugin that registered it.
pub type RegisteredContextPolicy = Registered<dyn ContextPolicy>;
/// An external command and the plugin that registered it.
pub type RegisteredExternalCommand = Registered<ExternalCommand>;

#[cfg(test)]
mod tests;
