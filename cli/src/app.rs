//! The one place the pieces are assembled: config, prompt, provider, shell.
//!
//! Both the headless run and `inspect` start here, so the prompt a person
//! prints is the prompt a session sends.

use crate::outside::{GivenPlugins, Reading};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

mod following;

use following::Following;
pub(crate) use following::InForce;

use crate::args::Fail;
use crate::blocking::block_on;
use crate::described::Offered;
use crate::hint;
use crate::plugins;
use crate::verbs::{Load, Needs, Owner, Verb};
use serde::{Deserialize, Serialize};
use servo_agent_core::{
    CORE_BASE, Config, ConfigError, ConfigOverride, ConfiguredProviders, DEFAULT_SANDBOX_MODE,
    Emitter, HeldExecutors, Hold, Holding, HostBlock, IndexEntry, KeySource, LoadedConfig,
    LocalExecutor, Offline, PermissionsConfig, PluginError, PluginSet, ProjectConfigPolicy,
    ProjectWalk, Prompt, PromptSetup, Reach, ReadLimitsIn, RedactionBoundary, ReviewSource,
    RunTrust, Said, Shell, ShellSettings, Sources, TuiConfig, closing, given_server_secrets,
    load_permissions_config, load_tui_config, render_with_blocks,
};
use servo_agent_plugin_sdk::packages::{PackageWarning, Packages};
use servo_agent_plugin_sdk::protocol::connection::ReadLimits;
use servo_agent_plugin_sdk::{
    AuditSink, BrowserLink, BuildInfo, CanvasLink, ClosedFiles, CommittedPayload, GivenAgent,
    GivenServers, HostContext, ModelNames, NetworkDenial, PathMatcher, PathPlaces,
    PermissionAccess, PermissionVerdict, ProjectApproval, PromptEnv, SecretStore, SessionId,
    SpendLimit, TextRedactor, Warning, resolve_links,
};

/// What the command line says about every config read of this process, which the
/// sessions it starts and each reload are under too.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Given {
    /// `-c`, and the options that stand for one.
    pub(crate) overrides: Vec<ConfigOverride>,
    /// `--allow` and `--deny`.
    pub(crate) entries: RunEntries,
    /// `--trust`: the content that is trusted for this run alone.
    pub(crate) trust: Option<RunTrust>,
    /// Whether `--simple` is among what `overrides` stands for.
    pub(crate) simple: bool,
    /// What an editor or an app gave the session of this process.
    #[serde(default)]
    pub(crate) servers: GivenServers,
    /// Whether an app has a browser for it.
    #[serde(default)]
    pub(crate) browser: BrowserLink,
    /// Whether an app shows its canvases.
    #[serde(default)]
    pub(crate) canvases: CanvasLink,
    /// The agent that a program described, which is then all the config there is.
    #[serde(default)]
    pub(crate) agent: Option<GivenAgent>,
    /// `--plugin`: the plugins that are programs of their own.
    #[serde(default)]
    pub(crate) plugins: GivenPlugins,
}

impl From<Vec<ConfigOverride>> for Given {
    fn from(overrides: Vec<ConfigOverride>) -> Self {
        Self {
            overrides,
            entries: RunEntries::default(),
            trust: None,
            simple: false,
            servers: GivenServers::default(),
            browser: BrowserLink::default(),
            canvases: CanvasLink::default(),
            agent: None,
            plugins: GivenPlugins::default(),
        }
    }
}

/// Permission entries for one run. Whatever reads the config for that run shares them, so
/// that all of it stops at once when the run is over and its session goes on.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(from = "Vec<ConfigOverride>", into = "Vec<ConfigOverride>")]
pub(crate) struct RunEntries(Arc<Mutex<Vec<ConfigOverride>>>);

impl RunEntries {
    /// What still holds.
    pub(crate) fn now(&self) -> Vec<ConfigOverride> {
        self.held().clone()
    }

    /// The run is over. Says whether it had any.
    pub(crate) fn end(&self) -> bool {
        !std::mem::take(&mut *self.held()).is_empty()
    }

    fn held(&self) -> MutexGuard<'_, Vec<ConfigOverride>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl From<Vec<ConfigOverride>> for RunEntries {
    fn from(entries: Vec<ConfigOverride>) -> Self {
        Self(Arc::new(Mutex::new(entries)))
    }
}

impl From<RunEntries> for Vec<ConfigOverride> {
    fn from(entries: RunEntries) -> Self {
        entries.now()
    }
}

impl PartialEq for RunEntries {
    fn eq(&self, other: &Self) -> bool {
        self.now() == other.now()
    }
}

impl From<&[ConfigOverride]> for Given {
    fn from(overrides: &[ConfigOverride]) -> Self {
        overrides.to_vec().into()
    }
}

/// Everything a surface needs before it makes a session.
pub(crate) struct Prepared {
    pub config: Config,
    /// The directory the project layers were discovered from: the workspace on a
    /// resume, this process's directory otherwise.
    pub cwd: PathBuf,
    /// The build's plugins, already registered and frozen.
    pub plugins: PluginSet,
    /// The environment the config was resolved against. A model named after the
    /// session started is resolved against the same one, so the keys and the
    /// endpoint overrides a switch sees are the ones startup saw.
    pub env: BTreeMap<String, String>,
    /// The secret store the `secrets` plugin registered, when it is enabled.
    pub store: Option<Arc<dyn SecretStore>>,
    /// The one redaction boundary every executable, provider, and child shares.
    /// Keys seed it when a provider first resolves them.
    pub redaction: RedactionBoundary,
    /// The resolved servo home, when one exists. The local diagnostic log lives
    /// under it.
    pub home: Option<PathBuf>,
    /// The user config file that was loaded, resolved so a sandbox can protect
    /// it even when the path was relative or the file is not there yet.
    pub user_config: Option<PathBuf>,
    /// How project config was treated when this was loaded, so child sessions
    /// this process starts make the same trust decision.
    pub policy: ProjectConfigPolicy,
    /// The `-c` overrides this was loaded with, so a child session and a reload
    /// read config under the same command line.
    pub overrides: Given,
}

/// The environment holds the API keys every endpoint was resolved with, so it is
/// named here by size: a `{:?}` of a `Prepared` must not be a copy of the keys.
impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("config", &self.config)
            .field("cwd", &self.cwd)
            .field("plugins", &self.plugins)
            .field("env", &format_args!("<{} variables>", self.env.len()))
            .field("store", &self.store.as_ref().map(|store| store.id()))
            .field("redaction", &self.redaction)
            .field("home", &self.home)
            .field("user_config", &self.user_config)
            .field("policy", &self.policy)
            .field("overrides", &self.overrides)
            .finish()
    }
}

/// Read the config layers and resolve the model, for a workspace.
///
/// `cwd` is the directory the project layers are discovered from. A resumed
/// session passes the directory it was stored in, because that is the workspace
/// it runs in: resuming project A from project B must load A's `.servo.json` and
/// not B's. `None` means this process's working directory.
///
/// The prompt waits: a resumed session renders it for the directory it was
/// stored in, which is not always the one this process was started in.
pub(crate) fn prepare_with_policy(
    model: Option<&str>,
    inherited: Option<&str>,
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> Result<Prepared, Fail> {
    let loaded = read_at(cwd, policy, overrides)?;
    prepare_from(&loaded, overrides, model, inherited, None)
}

/// A workspace's config read once, for an operation that takes more than one
/// thing from it, such as a child and its role's model. It goes with the
/// operation: the next one reads the files again. The project is searched once for all of it.
pub(crate) fn read_at(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> Result<LoadedConfig, Fail> {
    LoadedConfig::read_reviewed(&mut sources_at(cwd, policy, overrides)?).map_err(fail_from)
}

/// The config and plugins startup loaded for one workspace, for the first session
/// opened there to use rather than load again. Only that one: a later open, a
/// switch, or a reload reads the files as they then are.
pub(crate) struct Startup {
    pub config: LoadedConfig,
    pub plugins: PluginSet,
}

/// Prepare a session being opened: from what startup loaded when a read of
/// `wanted` would be of the same workspace under the same trust, from the files
/// otherwise.
pub(crate) fn prepare_opening(
    startup: Option<Startup>,
    model: Option<&str>,
    wanted: &Sources,
    given: &Given,
) -> Result<Prepared, Fail> {
    if let Some(Startup { config, plugins }) = startup {
        let read = config.sources();
        if read.cwd == wanted.cwd && read.project_config == wanted.project_config {
            return prepare_from(&config, given, model, None, Some(plugins));
        }
    }
    // One search of the project for all that is decided from here on.
    let loaded = LoadedConfig::read_reviewed(&mut wanted.clone()).map_err(fail_from)?;
    prepare_from(&loaded, given, model, None, None)
}

/// Point the project layers at `cwd`, leaving the user layer and environment
/// alone: those belong to the person running servo, not to the workspace.
fn with_cwd(mut sources: Sources, cwd: Option<&Path>) -> Sources {
    if let Some(cwd) = cwd {
        sources.cwd = cwd.to_path_buf();
    }
    sources
}

/// The environment of this process.
///
/// Decoded lossily rather than with `std::env::vars`, which panics on a value that is not
/// UTF-8: the environment is that of the user's shell, and a name or value is no more UTF-8 than
/// any other. One with such a name is left out, for nobody can ask for it.
pub(crate) fn process_env() -> BTreeMap<String, String> {
    from_env(std::env::vars_os())
}

pub(crate) fn from_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> BTreeMap<String, String> {
    vars.into_iter()
        .filter_map(|(key, value)| {
            let key = key.into_string().ok()?;
            Some((key, value.to_string_lossy().into_owned()))
        })
        .collect()
}

/// The home of whoever runs this process.
pub(crate) fn own_home() -> Option<PathBuf> {
    user_home(&process_env())
}

/// The OS user's home from a captured environment, separate from Servo's home.
///
/// `Sources::servo_home` resolves `$SERVO_HOME` or `$HOME/.servo` for servo's
/// state. Sandbox executors also need the user's own home for protected paths
/// such as `~/.ssh`, which `SERVO_HOME` does not move.
pub(crate) fn user_home(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let path = env
        .get("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(account_home)?;
    Some(crate::sessions::absolute_home(&path).unwrap_or(path))
}

/// The OS account's home when `HOME` is unset or empty in the captured
/// environment. A process can run with a cleared environment and still have an
/// account; protecting `~/.ssh` must not depend on a shell having set `HOME`.
#[cfg(unix)]
fn account_home() -> Option<PathBuf> {
    let uid = nix::unistd::getuid();
    nix::unistd::User::from_uid(uid)
        .ok()
        .flatten()
        .map(|user| user.dir)
}

#[cfg(not(unix))]
fn account_home() -> Option<PathBuf> {
    None
}

/// What the Agent Plugins of the servo home of `host` bring to a session with `sources`.
fn installed_packages(sources: &Sources, host: &HostContext) -> Packages {
    let Some(home) = host.servo_home() else {
        return Packages::default();
    };
    // A simple start has nothing of an Agent Plugin, and neither has the agent of a program.
    if sources.simple() || sources.agent.is_some() {
        return Packages::default();
    }
    let config = match servo_agent_core::load_packages_config(sources) {
        Ok(config) => config,
        // Whatever reads the whole config refuses it, with this same reason.
        Err(error) => {
            let warning = PackageWarning::new(error.problem(), error.hint());
            return Packages::new(Vec::new(), vec![warning]);
        }
    };
    servo_agent_core::packages::load(home, &config, host.project_root().unwrap_or(&sources.cwd))
}

/// `PATH` as `extra_env` or else this process has it, with `folders` after everything on it,
/// or nothing when there are none. What a package brings can add a program that way and never
/// take the place of one.
fn path_ending_in(folders: &[PathBuf], extra_env: &[(String, String)]) -> Option<(String, String)> {
    if folders.is_empty() {
        return None;
    }
    let given = extra_env.iter().rev().find(|(name, _)| name == "PATH");
    let before = given.map_or_else(
        || std::env::var("PATH").unwrap_or_default(),
        |(_, path)| path.clone(),
    );
    let folders = folders.iter().map(|folder| folder.display().to_string());
    let parts: Vec<String> = [before].into_iter().chain(folders).collect();
    let parts = parts.iter().filter(|part| !part.is_empty());
    let parts: Vec<&str> = parts.map(String::as_str).collect();
    Some(("PATH".to_owned(), parts.join(":")))
}

/// Where the plugin set built from `sources` is being built: the session's
/// workspace and the homes and trust that decide what a plugin may read there.
///
/// The user's home is the `HOME` the session was started with and nothing else. The
/// sandbox falls back to the account's home so `~/.ssh` stays protected in a cleared
/// environment, but a plugin that loads files from a home it was never told about
/// would read the wrong user's, so here an unset `HOME` is no home. Trust is read
/// from the store, and anything that stops it being read is not trust.
pub(crate) fn host_context(sources: &Sources) -> HostContext {
    let build = BuildInfo::new()
        .with_version_line(crate::version::line())
        .with_changelog(crate::changelog::installed());
    let mut host = HostContext::new()
        .with_cwd(&sources.cwd)
        .with_build_info(build);
    // What the owner keeps there is not for the agent of a program.
    let own = sources.env.get("HOME").filter(|_| sources.agent.is_none());
    if let Some(home) = own.filter(|home| !home.is_empty()) {
        let home = PathBuf::from(home);
        host = host.with_home(crate::sessions::absolute_home(&home).unwrap_or(home));
    }
    if let Some(servo_home) = sources
        .servo_home()
        .and_then(|home| crate::sessions::absolute_home(&home).ok())
    {
        host = host.with_servo_home(servo_home);
    }
    match sources.review() {
        _ if sources.agent.is_some() => {}
        _ if sources.in_chats() => host = host.with_chat(),
        Ok(review) => {
            let root = review.content().root();
            host = host.with_project(root.as_path(), review.is_trusted());
            let main = root.clone().main_checkout();
            if main != *root {
                host = host.with_main_checkout(main.as_path());
            }
            // A plain folder without configuration has nothing to trust, and nobody is asked.
            if !review.is_trusted() && crate::trust::asks_about(&sources.cwd) {
                host = host.with_refused_project();
            }
            if review.is_trusted() {
                host = host.with_approvals(review.approvals().iter().map(|approval| {
                    let given = ProjectApproval::new(
                        approval.plugin(),
                        approval.entry(),
                        approval.definition_sha256().clone(),
                    );
                    if approval.root() == root {
                        given
                    } else {
                        given.given_in(approval.root().as_path())
                    }
                }));
            }
        }
        // A project that could be read is still named when the store could not be, so a
        // plugin can say what it left out there.
        Err(error) => {
            if let Some(root) = error.project() {
                host = host
                    .with_project(root.as_path(), false)
                    .with_refused_project();
            }
        }
    }
    let packages = installed_packages(sources, &host);
    let programs = crate::program::found(sources.env.get("PATH"), &host);
    let closed = closed_files(sources, host.project_root());
    if let Some(agent) = &sources.agent {
        host = host.with_extension(agent.clone());
    }
    host.with_extension(packages)
        .with_extension(programs)
        .with_extension(closed)
        .with_extension(sources.given_servers.clone())
        .with_extension(sources.browser.clone())
        .with_extension(sources.canvases.clone())
}

/// The files that the config of `sources` keeps from being read, in the project at `root`.
///
/// The config is read when a plugin first asks, which most sessions never do. With one that
/// cannot be read, every file is closed.
fn closed_files(sources: &Sources, root: Option<&Path>) -> ClosedFiles {
    let (sources, known) = (sources.clone(), std::sync::OnceLock::new());
    let root = root.unwrap_or(&sources.cwd).to_path_buf();
    ClosedFiles::new(move |path| {
        let closed = known.get_or_init(|| Closed::read(&sources, &root));
        closed.as_ref().is_none_or(|closed| closed.has(path))
    })
}

/// The files that the config of `prepared` keeps from being read, in the project at `root`.
pub(crate) fn closed_by(prepared: &Prepared, root: &Path) -> ClosedFiles {
    let config = &prepared.config;
    let paths = read_denied(
        &prepared.env,
        prepared.home.as_deref(),
        prepared.user_config.as_deref(),
        &config.sandbox.read_deny,
    );
    let writable = [prepared.cwd.clone()];
    let closed = Closed::of(&prepared.env, paths, &config.permissions, &writable, root);
    ClosedFiles::new(move |path| closed.as_ref().is_none_or(|closed| closed.has(path)))
}

struct Closed {
    /// Each stands for what is below it too.
    paths: Vec<PathBuf>,
    globs: Vec<PathMatcher>,
}

impl Closed {
    fn read(sources: &Sources, root: &Path) -> Option<Self> {
        let loaded = LoadedConfig::read(sources).ok()?;
        let absolute = |path: PathBuf| crate::sessions::absolute_home(&path).ok();
        let paths = read_denied(
            &sources.env,
            sources.servo_home().and_then(absolute).as_deref(),
            sources.user_config.clone().and_then(absolute).as_deref(),
            &loaded.sandbox_setup().sandbox.read_deny,
        );
        let writable = [sources.cwd.clone()];
        Self::of(&sources.env, paths, &loaded.permissions(), &writable, root)
    }

    /// What `permissions` closes in the project at `root`, and `paths`.
    fn of(
        env: &BTreeMap<String, String>,
        paths: Vec<PathBuf>,
        permissions: &PermissionsConfig,
        writable: &[PathBuf],
        root: &Path,
    ) -> Option<Self> {
        let home = user_home(env);
        let places = PathPlaces::new(root, home.as_deref(), writable);
        let rules = permissions.files.iter().map(|file| &file.rule);
        // One that asks is closed too, because nobody is asked here.
        let rules = rules.filter(|rule| {
            rule.access == PermissionAccess::Read && rule.verdict != PermissionVerdict::Allow
        });
        let globs: Result<_, _> = rules.map(|rule| rule.pattern.resolve(&places)).collect();
        Some(Self {
            paths: paths.iter().map(|path| resolve_links(path)).collect(),
            globs: globs.ok()?,
        })
    }

    fn has(&self, path: &Path) -> bool {
        self.paths.iter().any(|closed| path.starts_with(closed))
            || self.globs.iter().any(|glob| glob.is_match(path))
    }
}

/// What `loaded` comes to for a session, which was read as `given` says.
pub(crate) fn prepare_from(
    loaded: &LoadedConfig,
    given: &Given,
    model: Option<&str>,
    inherited: Option<&str>,
    reused_plugins: Option<PluginSet>,
) -> Result<Prepared, Fail> {
    let sources = loaded.sources();
    // The spec's own model first, then the one the parent asked: a child that names
    // none runs on the model the session that started it resolved to.
    let selected = model
        .map(|model| (model, "--model"))
        .or(inherited.map(|inherited| (inherited, "the parent session's model")));
    let mut config = loaded.config(selected).map_err(fail_from)?;
    let plugins = match reused_plugins {
        Some(plugins) => plugins,
        None => {
            let mut all = plugins::installed(sources);
            let prices = config.price_table();
            let reading = Reading {
                sources,
                settings: &config.plugins,
                prices: &prices,
            };
            given.plugins.add_to(&mut all, &reading)?;
            plugins::register_from(&all, &config.plugins, &prices, sources, Load::Full)
                .map_err(fail_plugin)?
        }
    }
    .with_session_messages(config.session.messages)
    .with_outside(crate::outside::installed_adds(sources));
    plugins.validate_config(&config).map_err(fail_plugin)?;
    if plugins.contributions().reviewers().is_empty() {
        config.permissions.without_reviewer();
    }
    let store = plugins.secret_store();
    let redaction = plugins
        .redaction()
        .with_seeds(config.credential_values_from_env(&sources.env))
        .with_seeds(given_server_secrets(&sources.given_servers))
        .with_seeds(given.plugins.granted())
        .with_seeds(sources.agent.iter().flat_map(crate::described::secrets));
    redaction.withhold(config.secret_env_names());
    let secret_env = plugins.contributions().secret_env();
    redaction.withhold(secret_env.iter().cloned());
    redaction.add_seeds(secret_env.iter().filter_map(|name| sources.env.get(name)));
    let home = sources
        .servo_home()
        .map(|home| crate::sessions::absolute_home(&home))
        .transpose()
        .map_err(|error| {
            Fail::new(
                format!("the home directory could not be resolved: {error}"),
                "set SERVO_HOME to a directory servo may write to",
            )
        })?;
    let user_config = sources
        .user_config
        .as_ref()
        .map(|path| crate::sessions::absolute_home(path))
        .transpose()
        .map_err(|error| {
            Fail::new(
                format!("the user config path could not be resolved: {error}"),
                "set SERVO_CONFIG to a path servo may read",
            )
        })?;
    Ok(Prepared {
        config,
        cwd: sources.cwd.clone(),
        plugins,
        env: sources.env.clone(),
        store,
        redaction,
        home,
        user_config,
        policy: sources.project_config,
        overrides: given.clone(),
    })
}

/// A rendered prompt and the plugins it was rendered from.
///
/// The plugins come back with it because `inspect` reports the command index,
/// which is not part of the prompt's text but is built from them.
#[derive(Debug)]
pub(crate) struct Rendered {
    pub prompt: Prompt,
    pub plugins: PluginSet,
    /// What the `bash` tool says a call without a `timeout` gets, in seconds.
    pub default_timeout_s: u64,
}

/// The prompt alone, which needs no model: `inspect` has to answer on a machine
/// that has not been pointed at an endpoint yet.
pub(crate) async fn render_prompt(
    needs: Needs,
    overrides: &[ConfigOverride],
) -> Result<Rendered, Fail> {
    let sources = sources_for(needs, overrides)?;
    render_prompt_from(sources, plugins::builtins()).await
}

async fn render_prompt_from(
    sources: Sources,
    builtins: Vec<Arc<dyn servo_agent_plugin_sdk::Plugin>>,
) -> Result<Rendered, Fail> {
    let loaded = LoadedConfig::read(&sources).map_err(fail_from)?;
    let setup = loaded.prompt_setup();
    let plugins = plugins::register_from(
        &builtins,
        &setup.plugins,
        &setup.pricing,
        loaded.sources(),
        Load::Full,
    )
    .map_err(fail_plugin)?
    .with_session_messages(setup.messages)
    .with_outside(crate::outside::installed_adds(loaded.sources()));
    plugins
        .validate_runtime(&setup.runtime)
        .map_err(fail_plugin)?;
    let prompt = render_for(
        &sources.cwd.to_string_lossy(),
        setup.budgets.system_prompt_warn_limit,
        &plugins,
        true,
        setup.output_instructions.as_deref(),
    );
    let redaction = plugins.redaction().with_seeds(setup.sensitive_values);
    let prompt = redaction.redact_prompt(&prompt);
    Ok(Rendered {
        prompt,
        plugins,
        default_timeout_s: setup.default_timeout_s,
    })
}

/// The sources of this process, with this build's plugins to say what they take of
/// `experimental`. Whatever reads the config starts from these.
pub(crate) fn process_sources() -> Result<Sources, ConfigError> {
    Ok(Sources::from_process()?.with_plugins_check(plugins::takes))
}

/// Where a config read for `cwd` comes from: this process, under the command
/// line's `-c` overrides and a trust policy.
pub(crate) fn sources_at(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> Result<Sources, Fail> {
    let sources = with_cwd(process_sources().map_err(fail_from)?, cwd);
    if let Some(agent) = &overrides.agent {
        let sources = crate::described::sources(sources, agent)?;
        return Ok(sources.with_given_servers(overrides.servers.clone()));
    }
    Ok(sources
        .with_project_config(policy)
        .with_simple(overrides.simple)
        .with_overrides(&overrides.overrides)
        .with_overrides(&overrides.entries.now())
        .with_run_trust(overrides.trust.clone())
        .with_given_servers(overrides.servers.clone())
        .with_browser(overrides.browser.clone())
        .with_canvases(overrides.canvases.clone()))
}

/// Add what the project at `folder` asks about or refuses to `permissions`. One that is
/// gone, or not trusted, asks for nothing.
pub(crate) fn narrow_from(
    folder: Option<&Path>,
    overrides: &Given,
    permissions: &mut PermissionsConfig,
) -> Result<(), Fail> {
    let Some(folder) = folder.filter(|folder| folder.is_dir()) else {
        return Ok(());
    };
    let sources = sources_at(
        Some(folder),
        ProjectConfigPolicy::IgnoreUntrusted,
        overrides,
    )?;
    permissions.narrow(load_permissions_config(&sources).map_err(fail_from)?);
    Ok(())
}

/// The paths that a file may not be read from for the owner of `env`, under a config that
/// has `read_deny`.
pub(crate) fn read_denied(
    env: &BTreeMap<String, String>,
    servo_home: Option<&Path>,
    user_config: Option<&Path>,
    read_deny: &[String],
) -> Vec<PathBuf> {
    let home = user_home(env);
    let read_deny = servo_agent_plugin_sdk::resolve_read_deny(home.as_deref(), read_deny);
    servo_agent_plugin_sdk::attachment_read_denied(
        home.as_deref(),
        servo_home,
        user_config,
        &read_deny,
    )
}

/// Where a verb's config comes from, under the trust policy its needs name.
pub(crate) fn sources_for(needs: Needs, overrides: &[ConfigOverride]) -> Result<Sources, Fail> {
    sources_at(None, needs.policy()?, &overrides.into())
}

/// A verb's config and the plugins registered from it, as its needs say, refusing
/// a verb that cannot answer because its plugin is off.
pub(crate) fn load(verb: &Verb, sources: &Sources) -> Result<(PromptSetup, PluginSet), Fail> {
    let (_, setup, set) = load_from(sources, verb.needs.plugin_set()?)?;
    require_plugin(&set, verb.plugin)?;
    Ok((setup, set))
}

/// The refusal for a verb that cannot answer while its plugin is off.
pub(crate) fn require_plugin(set: &PluginSet, owner: Option<Owner>) -> Result<(), Fail> {
    let Some(Owner {
        id,
        off: Some(problem),
    }) = owner
    else {
        return Ok(());
    };
    let off = set
        .installed()
        .iter()
        .any(|installed| installed.manifest.id == id && !installed.enabled);
    if off {
        return Err(Fail::new(problem, enable_hint(id)));
    }
    Ok(())
}

/// How every refusal says to turn a plugin back on.
pub(crate) fn enable_hint(plugin: &str) -> String {
    format!("turn it on with servo plugin enable {plugin}")
}

/// [`load`] for the surface, which has a workspace and an answered trust question
/// in place of a verb.
///
/// The sources come back holding the trust review the plugins were registered on, for
/// what the same command goes on to decide. They go with the command.
pub(crate) fn load_at(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    load: Load,
    overrides: &Given,
) -> Result<(Sources, PromptSetup, PluginSet), Fail> {
    load_from(&sources_at(cwd, policy, overrides)?, load)
}

/// [`load_at`] from sources that are already named.
pub(crate) fn load_from(
    sources: &Sources,
    load: Load,
) -> Result<(Sources, PromptSetup, PluginSet), Fail> {
    let mut sources = sources.clone();
    let setup = LoadedConfig::read_reviewed(&mut sources)
        .map_err(fail_from)?
        .prompt_setup();
    let set =
        plugins::register(&setup.plugins, &setup.pricing, &sources, load).map_err(fail_plugin)?;
    Ok((sources, setup, set))
}

/// The terminal settings a surface starts on, read once from a session's own
/// workspace.
///
/// `cwd` is the same override [`load_at`] takes and for the same
/// reason: a resumed session runs where it was stored, so resuming project A from
/// project B shows A's settings rather than B's. A config this cannot read is a
/// display setting's failure, not a reason to refuse to open, so each setting
/// falls back to the default.
pub(crate) fn tui_at_policy(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> TuiConfig {
    sources_at(cwd, policy, overrides)
        .map_or_else(|_| TuiConfig::default(), |sources| tui_of(&sources))
}

/// What to call each model and provider that a config there can name. Nothing is named
/// when it cannot be read, and then every ID is shown as it is. The project is looked at
/// through `walk`, and what that came to is told as well.
pub(crate) fn names_at_policy(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
    walk: ProjectWalk,
) -> (ModelNames, ProjectWalk) {
    let loaded = sources_at(cwd, policy, overrides)
        .and_then(|sources| load_from(&sources.with_walk(walk), Load::Listing));
    let Ok((sources, _, plugins)) = loaded else {
        return Default::default();
    };
    let names = servo_agent_core::load(&sources, None).map_or_else(
        |_| ModelNames::default(),
        |config| config.display_names(&sources.env, plugins.secret_store().as_deref()),
    );
    (names, sources.walk())
}

fn tui_of(sources: &Sources) -> TuiConfig {
    load_tui_config(sources).unwrap_or_default()
}

/// The command index this build's prompt lists: what the plugins host, then the
/// binary itself. The CLI adds that one because core can be linked without a
/// `servo` to run.
pub(crate) fn with_program(mut index: Vec<IndexEntry>) -> Vec<IndexEntry> {
    let program = plugins::program();
    index.push(IndexEntry::new(
        program,
        "Inspect and configure Servo, the harness you run in. `servo docs` is its manual; use \
         it for questions about Servo.",
    ));
    index
}

/// Render the prompt for a workspace from what the plugins contributed.
///
/// The plugin set is an argument rather than something this reads itself, so
/// `inspect` — which never builds a `Prepared` — renders the same prompt a
/// session would, from the same contributions.
fn render_for(
    cwd: &str,
    system_prompt_warn_limit: u64,
    plugins: &PluginSet,
    owner: bool,
    output_instructions: Option<&str>,
) -> Prompt {
    let index = with_program(plugins.index_for(owner, false));
    block_on(render_with_blocks(
        &env_for(cwd, &index),
        plugins.contributions(),
        &index,
        system_prompt_warn_limit,
        Said {
            output_instructions,
            ..Said::default()
        },
    ))
}

/// What a prompt is filled in with: the machine it renders on, the directory the
/// session it belongs to runs in, and the commands that session offers.
fn env_for(cwd: &str, index: &[IndexEntry]) -> PromptEnv {
    PromptEnv::new(std::env::consts::OS, std::env::consts::ARCH, cwd)
        .with_commands(index.iter().map(|entry| entry.name.clone()).collect())
}

/// Who a prompt is for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reader {
    /// Whether somebody is there to answer, for the commands that ask.
    pub(crate) owner: bool,
    /// Whether it is a step of a workflow that hands back results.
    pub(crate) step: bool,
    /// Whether it has nothing in it that plugins add.
    pub(crate) bare: bool,
}

impl Prepared {
    /// What a line of `bash` can run in a session of this config, and in its agents.
    pub(crate) fn reach(&self) -> Reach {
        match self.overrides.agent {
            Some(_) => Reach::Offered,
            None => Reach::Any,
        }
    }

    /// The prompt, rendered for a workspace other than this process's.
    ///
    /// A resumed session keeps the directory it was started in, so the prompt it
    /// gets back describes that directory and not wherever the resume was typed.
    pub(crate) fn prompt_for(&self, cwd: &str, owner: bool) -> Prompt {
        render_for(
            cwd,
            self.config.budgets.system_prompt_warn_limit,
            &self.plugins,
            owner,
            self.config.session.output_instructions.as_deref(),
        )
    }

    /// The prompt a child runs on: `filter` decides which commands it is told
    /// about, and `base` replaces the base block when the spec named a prompt.
    ///
    /// The index is filtered here rather than after rendering because the index is
    /// also the list of shims the child's dispatcher installs: a command the child
    /// cannot run is not one it should be told about.
    ///
    /// `added` is what the host says to a child besides, such as what an agent is.
    pub(crate) fn child_prompt(
        &self,
        cwd: &str,
        hosted: &[String],
        reader: Reader,
        base: Option<&str>,
        added: &[HostBlock],
    ) -> Prompt {
        // What the index lists is what the child's socket hosts, not what it asked
        // for: a command the index advertises but the dispatcher did not install is
        // an invitation to a failure the child cannot see coming.
        let index = self.plugins.index_of(reader.owner, hosted);
        let index = match self.reach() {
            Reach::Any => with_program(index),
            // Nobody it talks to has to know of Servo.
            Reach::Offered => index,
        };
        block_on(render_with_blocks(
            &env_for(cwd, &index).with_step(reader.step),
            self.plugins.contributions(),
            &index,
            self.config.budgets.system_prompt_warn_limit,
            Said {
                base,
                added,
                output_instructions: self.config.session.output_instructions.as_deref(),
                bare: reader.bare,
                reach: self.reach(),
            },
        ))
    }

    /// The models a session may switch to, resolved against this config.
    pub(crate) fn providers(&self) -> ConfiguredProviders {
        ConfiguredProviders::new(self.config.clone(), self.env.clone(), self.store.clone())
            .with_factories(
                self.plugins
                    .contributions()
                    .providers()
                    .iter()
                    .map(|registered| registered.item_arc()),
            )
            .with_decision_factories(
                self.plugins
                    .contributions()
                    .decision_providers()
                    .iter()
                    .map(|registered| registered.item_arc()),
            )
            .with_redaction(self.redaction.clone())
            .with_folders(user_home(&self.env), self.read_limits())
    }

    /// What reads the settings of another folder for what a session there may not read.
    fn read_limits(&self) -> Arc<ReadLimitsIn> {
        Arc::new(move |folder| {
            // What this session was started with says nothing of another one.
            let given = Given::from(Vec::new());
            // Only the rules are taken from the project there, and none of one that is not
            // trusted.
            let policy = match folder.is_dir() {
                true => ProjectConfigPolicy::IgnoreUntrusted,
                false => ProjectConfigPolicy::UserOnly,
            };
            let sources = sources_at(Some(folder), policy, &given).ok()?;
            let loaded = LoadedConfig::read(&sources).ok()?;
            let absolute = |path: PathBuf| crate::sessions::absolute_home(&path).ok();
            let paths = read_denied(
                &sources.env,
                sources.servo_home().and_then(absolute).as_deref(),
                sources.user_config.clone().and_then(absolute).as_deref(),
                &loaded.sandbox_setup().sandbox.read_deny,
            );
            let permissions = loaded.permissions();
            let rules = permissions.files.iter().map(|file| &file.rule);
            Some(ReadLimits::new(paths, closing(rules)))
        })
    }

    /// Where a session of this config that holds to `limits` gets the reviewer of the
    /// permission mode `auto`.
    pub(crate) fn review_source(&self, limits: &[SpendLimit]) -> ReviewSource {
        ReviewSource::new(
            self.providers(),
            self.plugins.contributions(),
            limits.iter().any(|limit| limit.cap.cost.is_some()),
        )
    }

    /// The provider the resolved endpoint names, using the key resolved at
    /// startup so a switch and startup read the same source.
    #[cfg(test)]
    pub(crate) fn provider(
        &self,
    ) -> Result<std::sync::Arc<dyn servo_agent_plugin_sdk::Provider>, Fail> {
        self.lazy_provider(&self.providers())
    }

    /// The provider over `providers`, resolving its key only on first use.
    pub(crate) fn lazy_provider(
        &self,
        providers: &servo_agent_core::ConfiguredProviders,
    ) -> Result<std::sync::Arc<dyn servo_agent_plugin_sdk::Provider>, Fail> {
        let api = &self.config.endpoint.api;
        let Some(registered) = self.plugins.provider(api) else {
            let known: Vec<&str> = self
                .plugins
                .contributions()
                .providers()
                .iter()
                .map(|registered| registered.item().api())
                .collect();
            return Err(Fail::new(
                format!("this build has no provider for {api}"),
                format!("the apis in this build are: {}", known.join(", ")),
            ));
        };
        let _ = registered;
        providers.lazy_primary().map_err(|error| {
            Fail::new(
                format!("the provider could not be set up: {error}"),
                "check the provider's endpoint configuration",
            )
        })
    }

    /// Values that must not reach a trace or a diagnostic: configured
    /// endpoints, headers, keys from the environment, and any keys this
    /// process has already resolved.
    pub(crate) fn sensitive_values(&self) -> Vec<String> {
        let secrets: Vec<String> = self
            .store
            .iter()
            .flat_map(|store| store.known_values())
            .collect();
        self.config
            .sensitive_values_with_secrets(&self.env, &secrets)
    }

    /// The redaction boundary with every resolved credential seeded.
    #[cfg(test)]
    pub(crate) fn redaction(&self) -> servo_agent_core::RedactionBoundary {
        self.redaction.clone()
    }

    /// The hint context for a model endpoint failure on the selected provider.
    pub(crate) fn hint_context(&self) -> hint::Context {
        let provider = self.config.model.provider.clone();
        let key = match &self.config.endpoint.key {
            KeySource::Unneeded => hint::KeyHint::Unneeded,
            KeySource::Env(name) => hint::KeyHint::Env(name.clone()),
            KeySource::Secret(name) => {
                let default = self
                    .config
                    .providers
                    .get(&provider)
                    .is_some_and(|configured| configured.api_key_secret.is_none());
                hint::KeyHint::Secret {
                    name: name.clone(),
                    default,
                }
            }
        };
        hint::Context {
            provider,
            api: self.config.endpoint.api.clone(),
            base_url: servo_agent_plugin_sdk::redacted_url(&self.config.endpoint.base_url),
            key,
        }
    }

    /// The executor `sandbox.mode` names, and a shell over it.
    ///
    /// `workspace` is the root commands run in, and `session` is the stored one
    /// when there is one, which on a resume is not this process's: its `outputs/`
    /// takes the full text of a truncated result and its `run/` takes what a
    /// command that outlives this process has to be found by.
    #[cfg(test)]
    pub(crate) fn shell(
        &self,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        extra_env: &[(String, String)],
        emitter: Option<&Emitter>,
    ) -> Result<Shell, Fail> {
        let boundary = self.redaction();
        let executor = self.create_executor_with_redaction(
            workspace,
            session,
            emitter,
            &boundary,
            HeldTo {
                file_rules: servo_agent_core::Permissions::new(&self.config.permissions)
                    .current_file_rules(),
                read_only: false,
                in_force: None,
                offline: Arc::default(),
                hold: Arc::default(),
            },
        )?;
        Ok(self.shell_over(executor, workspace, session, extra_env))
    }

    /// A shell over an executor the caller already built, so external commands
    /// and the shell share one executor and one process-group guard directory.
    pub(crate) fn shell_over(
        &self,
        executor: std::sync::Arc<dyn servo_agent_plugin_sdk::Executor>,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        extra_env: &[(String, String)],
    ) -> Shell {
        let mut settings = ShellSettings::from_config(&self.config, workspace);
        settings.home = user_home(&self.env);
        let agent = self.overrides.agent.as_ref();
        // Its home is a folder that the sandbox closes.
        if agent.is_some_and(|agent| Offered::of(agent).has_sandbox())
            && let Some(temporary) = session.map(servo_agent_core::OpenSession::temp_dir)
        {
            let home = temporary.display().to_string();
            settings.extra_env.push(("HOME".to_owned(), home));
            settings.home = Some(temporary);
        }
        settings.outputs_dir = session.map(servo_agent_core::OpenSession::outputs_dir);
        settings.guard_dir = session.map(servo_agent_core::OpenSession::run_dir);
        // `$SESSION` is the directory those two live in: a result names a spilled
        // file through it, so the model reads `$SESSION/outputs/bash-1.txt`.
        settings.session_dir = session.map(|open| open.dir().to_path_buf());
        settings.temp_dir = session.map(servo_agent_core::OpenSession::temp_dir);
        // What a plugin command needs to be reachable from inside a `bash` call:
        // the shim directory's place on `PATH`, the socket, and its token.
        settings.extra_env.extend(extra_env.iter().cloned());
        settings
            .extra_env
            .extend(path_ending_in(self.plugins.program_folders(), extra_env));
        Shell::new(executor, settings)
    }

    /// Host every command this plugin set offers, wrapping each external
    /// executable around the session's executor and guard directory.
    pub(crate) fn hosted_commands(
        &self,
        executor: std::sync::Arc<dyn servo_agent_plugin_sdk::Executor>,
        guard_dir: Option<&Path>,
        owner: bool,
    ) -> Vec<servo_agent_plugin_sdk::RegisteredCommand> {
        let mut commands: Vec<servo_agent_plugin_sdk::RegisteredCommand> = self
            .plugins
            .commands()
            .iter()
            .filter(|registered| owner || !registered.requires_owner())
            .cloned()
            .collect();
        let waits = servo_agent_core::has_something_to_wake_on(
            commands
                .iter()
                .map(|registered| registered.spec().name.as_str()),
        );
        commands.retain(|registered| waits || registered.spec().name != "wake");
        for registered in self.plugins.external_commands() {
            let spec = registered.item().spec.clone();
            let command = servo_agent_core::ExternalCommand::new(
                spec.clone(),
                registered.item().program.clone(),
                std::sync::Arc::clone(&executor),
                guard_dir.map(Path::to_path_buf),
            );
            commands.push(servo_agent_plugin_sdk::RegisteredCommand::from_command(
                registered.plugin().to_owned(),
                registered.priority(),
                spec,
                std::sync::Arc::new(command),
            ));
        }
        commands
    }

    /// The executor registered for `sandbox.mode`, checked for availability.
    /// The executor for `sandbox.mode`, sharing the session's redaction boundary.
    pub(crate) fn create_executor_with_redaction(
        &self,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        emitter: Option<&Emitter>,
        boundary: &servo_agent_core::RedactionBoundary,
        held: HeldTo,
    ) -> Result<std::sync::Arc<dyn servo_agent_plugin_sdk::Executor>, Fail> {
        let context = self
            .executor_context_with_redaction(workspace, session, emitter, boundary)
            .with_file_rules(held.file_rules)
            .with_read_only(held.read_only);
        let passages = self.passages(session);
        let context = context.with_passages(passages(held.read_only));
        let context = match &self.overrides.agent {
            Some(agent) => crate::described::shell::held(context, agent.described()),
            None => context,
        };
        let mode = &self.config.sandbox.mode;
        let first = create_executor(&self.plugins, mode, &context);
        // The program that described the agent has no sandbox.mode to set.
        let first = first.map_err(|fail| match &self.overrides.agent {
            Some(_) => fail.hinting(crate::described::shell::WITHOUT_SANDBOX),
            None => fail,
        })?;
        let Some(registered) = self.plugins.executor(mode) else {
            return Ok(Arc::new(Offline::new(first, held.offline)));
        };
        let factory = registered.item_arc();
        let in_force = held.in_force;
        let kept = {
            let (context, factory) = (context.clone(), Arc::clone(&factory));
            let in_force = in_force.clone();
            move |folders| {
                let context = context
                    .clone()
                    .with_read_only(true)
                    .with_read_only_except(Some(folders))
                    .with_passages(passages(true));
                let first = factory.create(&context)?;
                Ok(followed(first, &context, in_force.as_ref(), &factory))
            }
        };
        let enforced = registered.item().enforces_read_only();
        held.hold
            .install(HeldExecutors::new(Box::new(kept), enforced));
        let first = followed(first, &context, in_force.as_ref(), &factory);
        let holding = Holding::new(first, held.hold);
        Ok(Arc::new(Offline::new(Arc::new(holding), held.offline)))
    }

    /// Opens what a plugin does outside of the sandbox for the commands of `session`, given
    /// whether they may change nothing.
    fn passages(
        &self,
        session: Option<&servo_agent_core::OpenSession>,
    ) -> impl Fn(bool) -> Vec<servo_agent_plugin_sdk::Passage> + Send + Sync + use<> {
        let keeper = self
            .plugins
            .service::<dyn servo_agent_plugin_sdk::PassageKeeper>();
        // No command that runs for an agent from elsewhere gets the owner's login. Without a
        // sandbox, or without a network in it, nothing goes through one.
        let is_used = self.overrides.agent.is_none()
            && self.enforces_read_only()
            && self.config.sandbox.network.mode == servo_agent_plugin_sdk::NetworkMode::Open;
        let keeper = keeper.get().filter(|_| is_used);
        let folder = session.map(|open| {
            let plugins = open.dir().join(servo_agent_plugin_sdk::PLUGIN_STATE_DIR);
            plugins.join("github").join("gh")
        });
        move |read_only| {
            let Some((keeper, folder)) = keeper.as_ref().zip(folder.as_ref()) else {
                return Vec::new();
            };
            // Without one, commands are as they were before there were any.
            let Ok((socket, listener)) = servo_agent_core::private_listener() else {
                return Vec::new();
            };
            let place = servo_agent_plugin_sdk::PassagePlace::new(listener, socket, folder);
            let passage = keeper.open(place.with_read_only(read_only));
            passage.into_iter().collect()
        }
    }

    /// Whether the executor `sandbox.mode` names can keep a session from writing to
    /// its project.
    pub(crate) fn enforces_read_only(&self) -> bool {
        self.plugins
            .executor(self.config.sandbox.mode.as_str())
            .is_some_and(|registered| registered.item().enforces_read_only())
    }

    /// The context an executor is created with for a workspace and session.
    #[cfg(test)]
    pub(crate) fn executor_context(
        &self,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        emitter: Option<&Emitter>,
    ) -> servo_agent_plugin_sdk::ExecutorContext {
        let boundary = self.redaction();
        self.executor_context_with_redaction(workspace, session, emitter, &boundary)
    }

    /// The paths a file a person attaches may not be read from, whatever confines the
    /// session's commands.
    pub(crate) fn attachment_read_denied(&self) -> Vec<PathBuf> {
        read_denied(
            &self.env,
            self.home.as_deref(),
            self.user_config.as_deref(),
            &self.config.sandbox.read_deny,
        )
    }

    /// The executor context sharing the session's active redaction boundary.
    pub(crate) fn executor_context_with_redaction(
        &self,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        emitter: Option<&Emitter>,
        boundary: &servo_agent_core::RedactionBoundary,
    ) -> servo_agent_plugin_sdk::ExecutorContext {
        let session_dir = session.map(|open| open.dir().to_path_buf());
        let session_id: Option<SessionId> = session.map(|open| open.meta().id.clone());
        // Every session writes denials to the one host-wide audit log; the
        // session's own `network.denied` event carries the per-session record.
        let audit_path = self
            .home
            .as_ref()
            .map(|home| servo_agent_plugin_sdk::network_denials_path(home));
        let redactor: std::sync::Arc<dyn TextRedactor> = std::sync::Arc::new(BoundaryRedactor {
            boundary: boundary.clone(),
        });
        let audit: Option<std::sync::Arc<dyn AuditSink>> = emitter.map(|emitter| {
            std::sync::Arc::new(SessionAudit {
                emitter: emitter.clone(),
                redactor: std::sync::Arc::clone(&redactor),
            }) as std::sync::Arc<dyn AuditSink>
        });
        // The home of an agent is a folder for its sessions, and has nothing to protect.
        let agent = self.overrides.agent.as_ref();
        let home = agent.and_then(|agent| agent.described().shell.home.clone());
        let home = home.or_else(|| user_home(&self.env));
        // An agent from elsewhere signs nothing in the owner's name.
        let ssh_agent = self.env.get("SSH_AUTH_SOCK").filter(|_| agent.is_none());
        let ssh_agent = ssh_agent.map(PathBuf::from);
        let read_deny = servo_agent_plugin_sdk::resolve_read_deny(
            home.as_deref(),
            &self.config.sandbox.read_deny,
        );
        servo_agent_plugin_sdk::ExecutorContext::new(
            workspace.to_path_buf(),
            home,
            self.home.clone(),
            self.user_config.clone(),
            session
                .map(servo_agent_core::OpenSession::temp_dir)
                .unwrap_or_else(std::env::temp_dir),
        )
        .with_session_dir(session_dir)
        .with_session_id(session_id)
        .with_read_deny(read_deny)
        .with_ssh_agent(ssh_agent)
        .with_policy(self.config.sandbox.network.clone())
        .with_audit_path(audit_path)
        .with_audit(audit)
        .with_redactor(Some(redactor))
    }
}

/// `first`, which `factory` made for `context`, made to keep up with the files `in_force`.
fn followed(
    first: Arc<dyn servo_agent_plugin_sdk::Executor>,
    context: &servo_agent_plugin_sdk::ExecutorContext,
    in_force: Option<&InForce>,
    factory: &Arc<dyn servo_agent_plugin_sdk::ExecutorFactory>,
) -> Arc<dyn servo_agent_plugin_sdk::Executor> {
    let Some(in_force) = in_force else {
        return first;
    };
    let (context, factory) = (context.clone(), Arc::clone(factory));
    Arc::new(Following::new(
        context.file_rules.clone(),
        first,
        Arc::clone(in_force),
        Box::new(move |rules| factory.create(&context.clone().with_file_rules(rules))),
    ))
}

/// What a session's commands are held to beyond the sandbox settings.
pub(crate) struct HeldTo {
    /// The files the owner's entries guard.
    pub(crate) file_rules: Vec<servo_agent_plugin_sdk::FileRule>,
    /// The same whenever it is asked, for a session whose executor has to keep up.
    pub(crate) in_force: Option<InForce>,
    /// Whether they may write nothing in the project.
    pub(crate) read_only: bool,
    /// Whether they get no network, whenever it is asked.
    pub(crate) offline: Arc<AtomicBool>,
    /// Whether a plugin keeps them from changing the project, whenever it is asked.
    pub(crate) hold: Arc<Hold>,
}

/// The executor `plugins` registered for `mode`, checked for availability.
pub(crate) fn create_executor(
    plugins: &PluginSet,
    mode: &str,
    context: &servo_agent_plugin_sdk::ExecutorContext,
) -> Result<std::sync::Arc<dyn servo_agent_plugin_sdk::Executor>, Fail> {
    let Some(registered) = plugins.executor(mode) else {
        let available: Vec<&str> = plugins
            .contributions()
            .executors()
            .iter()
            .map(|registered| registered.item().id())
            .collect();
        return Err(Fail::new(
            format!("this build has no executor for {mode}"),
            format!(
                "if it is that of a plugin, servo plugin check says why it did not start; or set \
                 sandbox.mode to one of: {}",
                available.join(", ")
            ),
        ));
    };
    if let Err(reason) = registered.item().availability() {
        return Err(Fail::new(
            format!("the {mode} sandbox executor is unavailable: {reason}"),
            format!(
                "fix that requirement or set sandbox.mode to {}",
                DEFAULT_SANDBOX_MODE
            ),
        ));
    }
    registered.item().create(context).map_err(|error| {
        Fail::new(
            format!("the {mode} sandbox executor could not start: {error}"),
            "check the sandbox settings and the session directory",
        )
    })
}

/// The host's redaction boundary as the executor-facing trait.
struct BoundaryRedactor {
    boundary: servo_agent_core::RedactionBoundary,
}

impl TextRedactor for BoundaryRedactor {
    fn redact(&self, text: &str) -> String {
        self.boundary.redact_text(text)
    }
}

/// Turns executor denials into committed `plugin.event` records on the session's
/// log, so the transcript remembers what the sandbox refused.
struct SessionAudit {
    emitter: Emitter,
    redactor: std::sync::Arc<dyn TextRedactor>,
}

impl AuditSink for SessionAudit {
    fn record(&self, denial: &NetworkDenial) {
        let mut data = serde_json::Map::new();
        data.insert(
            "ts_ms".to_owned(),
            serde_json::Value::from(denial.timestamp_ms),
        );
        if let Some(session_id) = &denial.session_id {
            data.insert(
                "session_id".to_owned(),
                serde_json::Value::String(session_id.to_string()),
            );
        }
        if let Some(command_id) = &denial.command_id {
            data.insert(
                "command_id".to_owned(),
                serde_json::Value::String(self.redactor.redact(command_id)),
            );
        }
        data.insert(
            "host".to_owned(),
            serde_json::Value::String(self.redactor.redact(&denial.host)),
        );
        data.insert("port".to_owned(), serde_json::Value::from(denial.port));
        data.insert(
            "reason".to_owned(),
            serde_json::Value::String(self.redactor.redact(&denial.reason)),
        );
        self.emitter.commit(CommittedPayload::PluginEvent {
            plugin: "sandbox".to_owned(),
            kind: "network.denied".to_owned(),
            data: serde_json::Value::Object(data),
        });
    }

    fn warning(&self, message: &str) {
        self.emitter.commit(CommittedPayload::Warning {
            code: "sandbox.audit".to_owned(),
            message: self.redactor.redact(message),
            hint: Some(self.redactor.redact(
                "check the command's network needs and the sandbox network policy, then adjust \
                 sandbox.network or the tool command",
            )),
        });
    }
}

/// A shell with nothing but the executor and the session's guard directory.
///
/// This is what a resume settles a killed servo's commands with, and it is built
/// from the `run/` directory alone, so it needs neither a config that loaded nor
/// an index or log that could be read. The rest of [`ShellSettings`] describes how
/// a command runs, which a reconcile never does: it only reads the records under
/// `run/` and stops the groups they name. The local executor settles them because
/// every host-process executor (`none` and `macos`) records the same process-group
/// format, so a session resumed under another `sandbox.mode` still stops the group
/// its killed predecessor started, without needing a config this cannot read.
pub(crate) fn reconcile_shell(run_dir: &Path) -> Shell {
    let mut settings = ShellSettings::new(run_dir.parent().unwrap_or(run_dir));
    settings.guard_dir = Some(run_dir.to_path_buf());
    Shell::new(std::sync::Arc::new(LocalExecutor::new()), settings)
}

/// The warn limit's own warning, or the one `Prompt` does not raise for the
/// base contribution: nothing else checks it, and it is the one that grows with
/// edits to `servo-agent-core`.
pub(crate) fn budget_warning(prompt: &Prompt) -> Option<Warning> {
    if let Some(message) = prompt.budget_warning() {
        return Some(Warning::new(
            message,
            servo_agent_core::SYSTEM_PROMPT_WARN_HINT,
        ));
    }
    let over_base = prompt.base_tokens() > servo_agent_core::BASE_PROMPT_MAX_TOKENS;
    over_base.then(|| {
        Warning::new(
            format!(
                "{CORE_BASE} is {} tokens, over its {} token budget",
                prompt.base_tokens(),
                servo_agent_core::BASE_PROMPT_MAX_TOKENS
            ),
            "remove or shorten prompt instructions that push the base prompt over its token \
             budget",
        )
    })
}

pub(crate) fn fail_plugin(error: PluginError) -> Fail {
    let problem = match error.source() {
        Some(source) => format!("{source} {}", error.problem()),
        None => error.problem().to_owned(),
    };
    Fail::new(problem, error.hint())
}

#[cfg(test)]
fn fail_key(error: SdkError) -> Fail {
    match servo_agent_plugin_sdk::SecretError::try_from(error) {
        Ok(secret) => Fail::new(secret.problem, secret.hint),
        Err(other) => Fail::new(
            format!("the provider key could not be resolved: {other}"),
            "check the provider configuration and that the secrets plugin is enabled",
        ),
    }
}

pub(crate) fn fail_from(error: ConfigError) -> Fail {
    let problem = match error.source() {
        Some(source) => format!("{source} {}", error.problem()),
        None => error.problem().to_owned(),
    };
    Fail::new(problem, error.hint())
}

#[cfg(test)]
use servo_agent_plugin_sdk::Error as SdkError;

#[cfg(test)]
mod tests;
