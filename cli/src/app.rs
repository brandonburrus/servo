//! The one place the pieces are assembled: config, prompt, provider, shell.
//!
//! Both the headless run and `inspect` start here, so the prompt a person
//! prints is the prompt a session sends.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use std::sync::Arc;

use crate::args::Fail;
use crate::hint;
use crate::plugins;
use servo_agent_core::{
    CORE_BASE, Config, ConfigError, ConfiguredProviders, DEFAULT_SANDBOX_MODE, Emitter, IndexEntry,
    KeySource, LocalExecutor, PluginError, PluginSet, ProjectConfigPolicy, ProjectContent, Prompt,
    Shell, ShellSettings, Sources, TrustStore, load_prompt_config, load_tui_config, load_with,
    render, render_with, resolve_key, today,
};
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    AuditSink, BuildInfo, Error as SdkError, EventPayload, HostContext, NetworkDenial,
    ProjectApproval, PromptEnv, SecretStore, SecretValue, SessionId, TextRedactor,
};
use servo_agent_sdk::{CommandLevel, SubmitWhileRunning, TranscriptVerbosity};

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
    /// The selected provider's key, already resolved so a missing key fails
    /// before a session exists. `SecretValue` keeps `Debug` safe.
    pub key: SecretValue,
    /// Keys resolved at startup for explicit secondary roles on other providers.
    pub secondary_keys: Vec<SecretValue>,
    /// The resolved servo home, when one exists. The local diagnostic log lives
    /// under it.
    pub home: Option<PathBuf>,
    /// The user config file that was loaded, resolved so a sandbox can protect
    /// it even when the path was relative or the file is not there yet.
    pub user_config: Option<PathBuf>,
    /// How project config was treated when this was loaded, so child sessions
    /// this process starts make the same trust decision.
    pub policy: ProjectConfigPolicy,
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
            .field("key", &self.key)
            .field("secondary_keys", &self.secondary_keys)
            .field("home", &self.home)
            .field("user_config", &self.user_config)
            .field("policy", &self.policy)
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
) -> Result<Prepared, Fail> {
    let sources =
        with_cwd(Sources::from_process().map_err(fail_from)?, cwd).with_project_config(policy);
    let mut prepared = prepare_from(sources, model, inherited)?;
    prepared.policy = policy;
    Ok(prepared)
}

/// `sources` with the overrides that belong to the default provider removed.
///
/// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` replace the endpoint and key of
/// whichever provider the *default* model resolves to. A role on another
/// provider keeps its own, as `Config::endpoint_for_role` resolves it, so a
/// config built to give a role its own model drops them first.
pub(crate) fn without_default_overrides(mut sources: Sources) -> Sources {
    sources.env.remove("SERVO_BASE_URL");
    sources.env.remove("SERVO_API_KEY_ENV");
    sources
}

/// [`prepare_with_policy`] for the model of a role on another provider than the
/// session's default: that provider's endpoint and key are its own.
pub(crate) fn prepare_role_with_policy(
    model: &str,
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
) -> Result<Prepared, Fail> {
    let sources = without_default_overrides(
        with_cwd(Sources::from_process().map_err(fail_from)?, cwd).with_project_config(policy),
    );
    let mut prepared = prepare_from(sources, Some(model), None)?;
    prepared.policy = policy;
    Ok(prepared)
}

/// Point the project layers at `cwd`, leaving the user layer and environment
/// alone: those belong to the person running servo, not to the workspace.
fn with_cwd(mut sources: Sources, cwd: Option<&Path>) -> Sources {
    if let Some(cwd) = cwd {
        sources.cwd = cwd.to_path_buf();
    }
    sources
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

/// Where the plugin set built from `sources` is being built: the session's
/// workspace and the homes and trust that decide what a plugin may read there.
///
/// The user's home is the `HOME` the session was started with and nothing else. The
/// sandbox falls back to the account's home so `~/.ssh` stays protected in a cleared
/// environment, but a plugin that loads files from a home it was never told about
/// would read the wrong user's, so here an unset `HOME` is no home. Trust is read
/// from the store, and anything that stops it being read is not trust.
pub(crate) fn host_context(sources: &Sources) -> HostContext {
    let mut build = BuildInfo::new().with_version_line(crate::version::line());
    if let Some(changelog) = crate::changelog::installed() {
        build = build.with_changelog(changelog);
    }
    let mut host = HostContext::new()
        .with_cwd(&sources.cwd)
        .with_build_info(build);
    if let Some(home) = sources.env.get("HOME").filter(|home| !home.is_empty()) {
        let home = PathBuf::from(home);
        host = host.with_home(crate::sessions::absolute_home(&home).unwrap_or(home));
    }
    if let Some(servo_home) = sources
        .servo_home()
        .and_then(|home| crate::sessions::absolute_home(&home).ok())
    {
        host = host.with_servo_home(servo_home);
    }
    if let Ok(content) = ProjectContent::resolve(&sources.cwd) {
        let approvals = TrustStore::for_env(&sources.env).and_then(|store| {
            if !store.status(&content)? {
                return Ok(None);
            }
            Ok(Some(store.approvals(&content)?))
        });
        match approvals {
            Ok(Some(approvals)) => {
                host = host
                    .with_project(content.root().as_path(), true)
                    .with_approvals(approvals.into_iter().map(|approval| {
                        ProjectApproval::new(
                            approval.plugin(),
                            approval.entry(),
                            approval.definition_sha256().clone(),
                        )
                    }));
            }
            Ok(None) | Err(_) => {
                host = host.with_project(content.root().as_path(), false);
            }
        }
    }
    host
}

fn prepare_from(
    sources: Sources,
    model: Option<&str>,
    inherited: Option<&str>,
) -> Result<Prepared, Fail> {
    // The spec's own model first, then the one the parent asked: a child that names
    // none runs on the model the session that started it resolved to.
    let selected = model
        .map(|model| (model, "--model"))
        .or(inherited.map(|inherited| (inherited, "the parent session's model")));
    let config = load_with(&sources, selected).map_err(fail_from)?;
    let plugins = PluginSet::load_in(
        &plugins::builtins(),
        &config.plugins,
        plugins::REQUIRED,
        plugins::program(),
        &host_context(&sources).with_extension(config.price_table()),
    )
    .map_err(fail_plugin)?;
    plugins.validate_config(&config).map_err(fail_plugin)?;
    let store = plugins.secret_store();
    let key = resolve_key(&config.endpoint, &sources.env, store.as_deref()).map_err(fail_key)?;
    // Explicit secondary roles can name another provider, whose key must also
    // resolve now. The default-only environment overrides do not reach them.
    let mut resolved = Vec::new();
    let mut secondary_keys = Vec::new();
    for role in [&config.model_roles.summarizer, &config.model_roles.decision] {
        if role.provider == config.model.provider || resolved.contains(&role.provider) {
            continue;
        }
        let endpoint = config
            .endpoint_for_role(role, &sources.env)
            .map_err(fail_from)?;
        let role_key = resolve_key(&endpoint, &sources.env, store.as_deref()).map_err(fail_key)?;
        secondary_keys.push(role_key);
        resolved.push(role.provider.clone());
    }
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
        cwd: sources.cwd,
        plugins,
        env: sources.env,
        store,
        key,
        secondary_keys,
        home,
        user_config,
        policy: ProjectConfigPolicy::RequireTrust,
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
}

/// The prompt alone, which needs no model: `inspect` has to answer on a machine
/// that has not been pointed at an endpoint yet.
pub(crate) async fn render_prompt() -> Result<Rendered, Fail> {
    let sources = Sources::from_process().map_err(fail_from)?;
    render_prompt_from(sources, plugins::builtins()).await
}

async fn render_prompt_from(
    sources: Sources,
    builtins: Vec<Arc<dyn servo_agent_sdk::Plugin>>,
) -> Result<Rendered, Fail> {
    let setup = load_prompt_config(&sources).map_err(fail_from)?;
    let plugins = PluginSet::load_in(
        &builtins,
        &setup.plugins,
        plugins::REQUIRED,
        plugins::program(),
        &host_context(&sources).with_extension(setup.pricing.clone()),
    )
    .map_err(fail_plugin)?;
    plugins
        .validate_runtime(&setup.runtime)
        .map_err(fail_plugin)?;
    let prompt = render_for(
        &sources.cwd.to_string_lossy(),
        setup.budgets.system_prompt_warn_limit,
        &plugins,
        true,
    );
    let redaction = plugins.redaction().with_seeds(setup.sensitive_values);
    let prompt = redaction.redact_prompt(&prompt);
    Ok(Rendered { prompt, plugins })
}

/// The build's plugins, registered by the settings, without a model.
///
/// Listing plugins and running a single plugin command are the two questions that
/// have to answer on a machine with no endpoint configured: what this build
/// installs, and what each plugin registers, does not depend on which model
/// serves it.
pub(crate) fn load_plugins() -> Result<PluginSet, Fail> {
    load_plugins_at(None)
}

/// [`load_plugins`], for a session that runs somewhere other than where the
/// command was typed.
///
/// `cwd` is the directory the project layers are read from, as in [`prepare`]: a
/// resumed session runs in the directory it was stored in, so the settings that
/// decide which plugins this build has are that directory's and not the resume's.
pub(crate) fn load_plugins_at(cwd: Option<&Path>) -> Result<PluginSet, Fail> {
    load_plugins_at_policy(cwd, ProjectConfigPolicy::RequireTrust)
}

/// [`load_plugins_at`], deciding what to do with an untrusted project's gated config.
pub(crate) fn sources_at(cwd: Option<&Path>, policy: ProjectConfigPolicy) -> Result<Sources, Fail> {
    Ok(with_cwd(Sources::from_process().map_err(fail_from)?, cwd).with_project_config(policy))
}

pub(crate) fn load_plugins_at_policy(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
) -> Result<PluginSet, Fail> {
    let sources = sources_at(cwd, policy)?;
    let setup = load_prompt_config(&sources).map_err(fail_from)?;
    PluginSet::load_in(
        &plugins::builtins(),
        &setup.plugins,
        plugins::REQUIRED,
        plugins::program(),
        &host_context(&sources).with_extension(setup.pricing.clone()),
    )
    .map_err(fail_plugin)
}

/// [`load_plugins_at_policy`] for a listing, which has to name a plugin whose
/// program is missing so that it can be turned off.
pub(crate) fn load_plugins_to_list(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
) -> Result<PluginSet, Fail> {
    let sources = sources_at(cwd, policy)?;
    let setup = load_prompt_config(&sources).map_err(fail_from)?;
    plugins::load_unvalidated(&setup, &sources).map_err(fail_plugin)
}

/// The command level a surface starts on, read from a session's own workspace.
///
/// `cwd` is the same override [`load_plugins_at`] takes and for the same reason:
/// a resumed session runs where it was stored, so resuming project A from
/// project B shows A's `tui.bash_verbosity` rather than B's. A config this cannot read
/// is a display setting's failure, not a reason to refuse to open, so it falls
/// back to the level a run with no setting shows.
/// The level the surface starts on, extending [`commands_at`] with the policy
/// for an untrusted project's gated config.
pub(crate) fn commands_at_policy(cwd: Option<&Path>, policy: ProjectConfigPolicy) -> CommandLevel {
    Sources::from_process().map_or_else(
        |_| CommandLevel::default(),
        |sources| command_level(&with_cwd(sources, cwd).with_project_config(policy)),
    )
}

/// The level one set of layers names, or the level a config that will not load
/// leaves the surface on.
fn command_level(sources: &Sources) -> CommandLevel {
    load_tui_config(sources).map_or_else(|_| CommandLevel::default(), |tui| tui.bash_verbosity)
}

/// The transcript verbosity a surface starts on, read from a session's own
/// workspace and deciding what to do with an untrusted project's gated config.
///
/// `cwd` and the fallback are [`commands_at`]'s for the same reason: a resumed
/// session reads the project it was stored in, and a display setting that cannot
/// be read is not a reason to refuse to open a surface.
pub(crate) fn transcript_at_policy(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
) -> TranscriptVerbosity {
    Sources::from_process().map_or_else(
        |_| TranscriptVerbosity::default(),
        |sources| transcript_verbosity(&with_cwd(sources, cwd).with_project_config(policy)),
    )
}

/// The transcript verbosity one set of layers names, or the one a config that
/// will not load leaves the surface on.
fn transcript_verbosity(sources: &Sources) -> TranscriptVerbosity {
    load_tui_config(sources).map_or_else(
        |_| TranscriptVerbosity::default(),
        |tui| tui.transcript_verbosity,
    )
}

/// What a line sent while a turn runs does, read from a session's own workspace.
///
/// The setting is user-only, so the workspace decides nothing but which user
/// config layers apply to it; `cwd` and the fallback are [`transcript_at_policy`]'s
/// for the same reasons.
pub(crate) fn submit_at_policy(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
) -> SubmitWhileRunning {
    Sources::from_process().map_or_else(
        |_| SubmitWhileRunning::default(),
        |sources| submit_while_running(&with_cwd(sources, cwd).with_project_config(policy)),
    )
}

/// The submit mode one set of layers names, or the one a config that will not
/// load leaves the surface on.
fn submit_while_running(sources: &Sources) -> SubmitWhileRunning {
    load_tui_config(sources).map_or_else(
        |_| SubmitWhileRunning::default(),
        |tui| tui.submit_while_running,
    )
}

/// The theme a surface draws in, which the user config alone decides.
///
/// The workspace only picks which user config layers apply, as for
/// [`submit_at_policy`], and a config that will not load leaves the surface on the
/// default theme: the config's failure is reported where the config is loaded, not
/// by a surface that cannot draw.
pub(crate) fn theme_at_policy(cwd: Option<&Path>, policy: ProjectConfigPolicy) -> Theme {
    Sources::from_process().map_or_else(
        |_| Theme::default(),
        |sources| theme_of(&with_cwd(sources, cwd).with_project_config(policy)),
    )
}

/// The theme one set of layers names, or the default one when they will not load.
fn theme_of(sources: &Sources) -> Theme {
    load_tui_config(sources).map_or_else(|_| Theme::default(), |tui| tui.theme)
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
) -> Prompt {
    render(
        &env_for(cwd),
        plugins.contributions(),
        &plugins.index_for(owner),
        system_prompt_warn_limit,
    )
}

/// What a prompt is filled in with: the machine it renders on, and the directory
/// the session it belongs to runs in.
fn env_for(cwd: &str) -> PromptEnv {
    PromptEnv::new(std::env::consts::OS, std::env::consts::ARCH, cwd, today())
}

impl Prepared {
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
        )
    }

    /// The prompt a child runs on: `filter` decides which commands it is told
    /// about, and `base` replaces the base block when the spec named a prompt.
    ///
    /// The index is filtered here rather than after rendering because the index is
    /// also the list of shims the child's dispatcher installs: a command the child
    /// cannot run is not one it should be told about.
    pub(crate) fn child_prompt(&self, cwd: &str, hosted: &[String], base: Option<&str>) -> Prompt {
        // What the index lists is what the child's socket hosts, not what it asked
        // for: a command the index advertises but the dispatcher did not install is
        // an invitation to a failure the child cannot see coming.
        let index: Vec<IndexEntry> = self
            .plugins
            .index_for(false)
            .into_iter()
            .filter(|entry| hosted.contains(&entry.name))
            .collect();
        render_with(
            &env_for(cwd),
            self.plugins.contributions(),
            &index,
            self.config.budgets.system_prompt_warn_limit,
            base,
        )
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
    }

    /// The provider the resolved endpoint names, using the key resolved at
    /// startup so a switch and startup read the same source.
    pub(crate) fn provider(&self) -> Result<std::sync::Arc<dyn servo_agent_sdk::Provider>, Fail> {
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
                format!("this build has no provider for `{api}`"),
                format!("the apis in this build are: {}", known.join(", ")),
            ));
        };
        let endpoint = servo_agent_sdk::ProviderEndpoint {
            api: api.clone(),
            base_url: Some(self.config.endpoint.base_url.clone()),
            api_key: Some(self.key.expose_secret().to_owned()),
            extra_body: self.config.endpoint.extra_body.clone(),
            headers: self.config.endpoint.headers.clone(),
        };
        servo_agent_core::create_provider(
            registered.item(),
            &endpoint,
            &self.config.model.id,
        )
        .map_err(|error| {
            Fail::new(
                format!("the provider could not be set up: {error}"),
                "check the provider's endpoint configuration",
            )
        })
    }

    /// Values that must not reach a trace or a diagnostic: configured
    /// endpoints, headers, keys from the environment, and the resolved key.
    pub(crate) fn sensitive_values(&self) -> Vec<String> {
        let secrets: Vec<String> = std::iter::once(&self.key)
            .chain(&self.secondary_keys)
            .map(|key| key.expose_secret().to_owned())
            .collect();
        self.config
            .sensitive_values_with_secrets(&self.env, &secrets)
    }

    /// The redaction boundary with every resolved credential seeded.
    pub(crate) fn redaction(&self) -> servo_agent_core::RedactionBoundary {
        let secrets: Vec<String> = std::iter::once(&self.key)
            .chain(&self.secondary_keys)
            .map(|key| key.expose_secret().to_owned())
            .collect();
        let values = self
            .config
            .credential_values_with_secrets(&self.env, &secrets);
        let boundary = self.plugins.redaction().with_seeds(values);
        boundary.withhold(self.config.secret_env_names());
        boundary
    }

    /// The hint context for a model endpoint failure on the selected provider.
    pub(crate) fn hint_context(&self) -> hint::Context {
        let provider = self.config.model.provider.clone();
        let key = match &self.config.endpoint.key {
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
            base_url: self.config.endpoint.base_url.clone(),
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
        let executor =
            self.create_executor_with_redaction(workspace, session, emitter, &boundary)?;
        Ok(self.shell_over(executor, workspace, session, extra_env))
    }

    /// A shell over an executor the caller already built, so external commands
    /// and the shell share one executor and one process-group guard directory.
    pub(crate) fn shell_over(
        &self,
        executor: std::sync::Arc<dyn servo_agent_sdk::Executor>,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        extra_env: &[(String, String)],
    ) -> Shell {
        let mut settings = ShellSettings::from_config(&self.config, workspace);
        settings.outputs_dir = session.map(servo_agent_core::OpenSession::outputs_dir);
        settings.guard_dir = session.map(servo_agent_core::OpenSession::run_dir);
        // `$SESSION` is the directory those two live in: a result names a spilled
        // file through it, so the model reads `$SESSION/outputs/bash-1.txt`.
        settings.session_dir = session.map(|open| open.dir().to_path_buf());
        settings.temp_dir = session.map(servo_agent_core::OpenSession::temp_dir);
        // What a plugin command needs to be reachable from inside a `bash` call:
        // the shim directory's place on `PATH`, the socket, and its token.
        settings.extra_env.extend(extra_env.iter().cloned());
        Shell::new(executor, settings)
    }

    /// Every command name this plugin set offers the model: contributed commands
    /// and plugin-registered external executables, in registration order.
    pub(crate) fn command_names(&self, owner: bool) -> Vec<String> {
        self.plugins
            .commands()
            .iter()
            .filter(|registered| owner || !registered.requires_owner())
            .map(|registered| registered.spec().name.clone())
            .chain(
                self.plugins
                    .external_commands()
                    .iter()
                    .map(|registered| registered.item().spec.name.clone()),
            )
            .collect()
    }

    /// Host every command this plugin set offers, wrapping each external
    /// executable around the session's executor and guard directory.
    pub(crate) fn hosted_commands(
        &self,
        executor: std::sync::Arc<dyn servo_agent_sdk::Executor>,
        guard_dir: Option<&Path>,
        owner: bool,
    ) -> Vec<servo_agent_sdk::RegisteredCommand> {
        let mut commands: Vec<servo_agent_sdk::RegisteredCommand> = self
            .plugins
            .commands()
            .iter()
            .filter(|registered| owner || !registered.requires_owner())
            .cloned()
            .collect();
        for registered in self.plugins.external_commands() {
            let spec = registered.item().spec.clone();
            let command = servo_agent_core::ExternalCommand::new(
                spec.clone(),
                registered.item().program.clone(),
                std::sync::Arc::clone(&executor),
                guard_dir.map(Path::to_path_buf),
            );
            commands.push(servo_agent_sdk::RegisteredCommand::from_command(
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
    ) -> Result<std::sync::Arc<dyn servo_agent_sdk::Executor>, Fail> {
        let mode = self.config.sandbox.mode.as_str();
        let Some(registered) = self.plugins.executor(mode) else {
            let available: Vec<&str> = self
                .plugins
                .contributions()
                .executors()
                .iter()
                .map(|registered| registered.item().id())
                .collect();
            return Err(Fail::new(
                format!("this build has no executor for `{mode}`"),
                format!("set `sandbox.mode` to one of: {}", available.join(", ")),
            ));
        };
        if let Err(reason) = registered.item().availability() {
            return Err(Fail::new(
                format!("the `{mode}` sandbox executor is unavailable: {reason}"),
                format!(
                    "fix that requirement or set `sandbox.mode` to `{}`",
                    DEFAULT_SANDBOX_MODE
                ),
            ));
        }
        let context = self.executor_context_with_redaction(workspace, session, emitter, boundary);
        registered.item().create(&context).map_err(|error| {
            Fail::new(
                format!("the `{mode}` sandbox executor could not start: {error}"),
                "check the sandbox settings and the session directory",
            )
        })
    }

    /// The context an executor is created with for a workspace and session.
    #[cfg(test)]
    pub(crate) fn executor_context(
        &self,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        emitter: Option<&Emitter>,
    ) -> servo_agent_sdk::ExecutorContext {
        let boundary = self.redaction();
        self.executor_context_with_redaction(workspace, session, emitter, &boundary)
    }

    /// The executor context sharing the session's active redaction boundary.
    pub(crate) fn executor_context_with_redaction(
        &self,
        workspace: &Path,
        session: Option<&servo_agent_core::OpenSession>,
        emitter: Option<&Emitter>,
        boundary: &servo_agent_core::RedactionBoundary,
    ) -> servo_agent_sdk::ExecutorContext {
        let session_dir = session.map(|open| open.dir().to_path_buf());
        let session_id: Option<SessionId> = session.map(|open| open.meta().id.clone());
        // Every session writes denials to the one host-wide audit log; the
        // session's own `network.denied` event carries the per-session record.
        let audit_path = self
            .home
            .as_ref()
            .map(|home| home.join("logs/network-denials.jsonl"));
        let redactor: std::sync::Arc<dyn TextRedactor> = std::sync::Arc::new(BoundaryRedactor {
            boundary: boundary.clone(),
        });
        let audit: Option<std::sync::Arc<dyn AuditSink>> = emitter.map(|emitter| {
            std::sync::Arc::new(SessionAudit {
                emitter: emitter.clone(),
                redactor: std::sync::Arc::clone(&redactor),
            }) as std::sync::Arc<dyn AuditSink>
        });
        let home = user_home(&self.env);
        servo_agent_sdk::ExecutorContext {
            workspace: workspace.to_path_buf(),
            session_dir,
            session_id,
            read_deny: servo_agent_sdk::resolve_read_deny(
                home.as_deref(),
                &self.config.sandbox.read_deny,
            ),
            home,
            servo_home: self.home.clone(),
            user_config: self.user_config.clone(),
            temp_dir: session
                .map(servo_agent_core::OpenSession::temp_dir)
                .unwrap_or_else(std::env::temp_dir),
            policy: self.config.sandbox.network.clone(),
            audit_path,
            audit,
            redactor: Some(redactor),
        }
    }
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
        self.emitter.commit(EventPayload::PluginEvent {
            plugin: "sandbox".to_owned(),
            kind: "network.denied".to_owned(),
            data: serde_json::Value::Object(data),
        });
    }

    fn warning(&self, message: &str) {
        self.emitter.commit(EventPayload::Warning {
            code: "sandbox.audit".to_owned(),
            message: self.redactor.redact(message),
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
pub(crate) fn budget_warning(prompt: &Prompt) -> Option<String> {
    prompt.budget_warning().or_else(|| {
        let over_base = prompt.base_tokens() > servo_agent_core::BASE_PROMPT_MAX_TOKENS;
        over_base.then(|| {
            format!(
                "{CORE_BASE} is {} tokens, over its {} token budget",
                prompt.base_tokens(),
                servo_agent_core::BASE_PROMPT_MAX_TOKENS
            )
        })
    })
}

pub(crate) fn fail_plugin(error: PluginError) -> Fail {
    let problem = match error.source() {
        Some(source) => format!("{source} {}", error.problem()),
        None => error.problem().to_owned(),
    };
    Fail::new(problem, error.hint())
}

fn fail_key(error: SdkError) -> Fail {
    match servo_agent_sdk::SecretError::try_from(error) {
        Ok(secret) => Fail::new(secret.problem, secret.hint),
        Err(other) => Fail::new(
            format!("the provider key could not be resolved: {other}"),
            "check the provider configuration and that the `secrets` plugin is enabled",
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
mod tests;
