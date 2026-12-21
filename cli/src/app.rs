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
        &host_context(&sources).with_pricing(config.price_table()),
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
        &host_context(&sources).with_pricing(setup.pricing.clone()),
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
        &host_context(&sources).with_pricing(setup.pricing.clone()),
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
                    .map(|registered| std::sync::Arc::clone(&registered.factory)),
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
                .map(|registered| registered.factory.api())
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
            registered.factory.as_ref(),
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
                    .map(|registered| registered.command.spec.name.clone()),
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
            let spec = registered.command.spec.clone();
            let command = servo_agent_core::ExternalCommand::new(
                spec.clone(),
                registered.command.program.clone(),
                std::sync::Arc::clone(&executor),
                guard_dir.map(Path::to_path_buf),
            );
            commands.push(servo_agent_sdk::RegisteredCommand::from_command(
                registered.plugin.clone(),
                registered.priority,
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
                .map(|registered| registered.executor.id())
                .collect();
            return Err(Fail::new(
                format!("this build has no executor for `{mode}`"),
                format!("set `sandbox.mode` to one of: {}", available.join(", ")),
            ));
        };
        if let Err(reason) = registered.executor.availability() {
            return Err(Fail::new(
                format!("the `{mode}` sandbox executor is unavailable: {reason}"),
                format!(
                    "fix that requirement or set `sandbox.mode` to `{}`",
                    DEFAULT_SANDBOX_MODE
                ),
            ));
        }
        let context = self.executor_context_with_redaction(workspace, session, emitter, boundary);
        registered.executor.create(&context).map_err(|error| {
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
    match error {
        SdkError::Secret { problem, hint } => Fail::new(problem, hint),
        other => Fail::new(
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
mod tests {
    use std::fs;
    use std::sync::Arc;

    use async_trait::async_trait;
    use servo_agent_sdk::{
        Command, CommandIo, CommandSpec, Invocation, Manifest, PluginConfig, PriceTable, Pricing,
        Registry, Result as PluginResult,
    };

    use super::*;

    const USER_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K"
            }
        }
    }"#;

    const NO_MODEL_CONFIG: &str = r#"{
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K"
            }
        }
    }"#;

    /// The level is the workspace's, not the invocation directory's: a session
    /// resumed from another project shows the project it belongs to.
    #[test]
    fn the_command_level_comes_from_the_workspace_that_asked_for_it() {
        let dir = tree(&[(".servo.json", r#"{"tui": {"bash_verbosity": "output"}}"#)]);
        assert_eq!(
            command_level(&Sources::new(dir.path())),
            CommandLevel::Output
        );
        // A workspace with no setting of its own says nothing, and the level a
        // run with no flag shows is the one left over.
        let quiet = tree(&[]);
        assert_eq!(
            command_level(&Sources::new(quiet.path())),
            CommandLevel::default()
        );
    }

    #[test]
    fn the_transcript_verbosity_comes_from_the_workspace_that_asked_for_it() {
        let dir = tree(&[(
            ".servo.json",
            r#"{"tui": {"transcript_verbosity": "full"}}"#,
        )]);
        assert_eq!(
            transcript_verbosity(&Sources::new(dir.path())),
            TranscriptVerbosity::Full
        );
        let quiet = tree(&[]);
        assert_eq!(
            transcript_verbosity(&Sources::new(quiet.path())),
            TranscriptVerbosity::Condensed
        );
        let broken = tree(&[(
            ".servo.json",
            r#"{"tui": {"transcript_verbosity": "nope"}}"#,
        )]);
        assert_eq!(
            transcript_verbosity(&Sources::new(broken.path())),
            TranscriptVerbosity::Condensed
        );
    }

    #[test]
    fn the_submit_mode_comes_from_the_user_config_and_a_bad_one_leaves_the_default() {
        let queueing = tree(&[(
            "home/config.json",
            r#"{"tui": {"submit_while_running": "queue"}}"#,
        )]);
        let sources = Sources::new(queueing.path())
            .with_user_config(queueing.path().join("home/config.json"));
        assert_eq!(submit_while_running(&sources), SubmitWhileRunning::Queue);

        let quiet = tree(&[]);
        assert_eq!(
            submit_while_running(&Sources::new(quiet.path())),
            SubmitWhileRunning::Steer,
            "a workspace with no setting of its own steers"
        );
        let broken = tree(&[(
            "home/config.json",
            r#"{"tui": {"submit_while_running": "nope"}}"#,
        )]);
        let sources =
            Sources::new(broken.path()).with_user_config(broken.path().join("home/config.json"));
        assert_eq!(
            submit_while_running(&sources),
            SubmitWhileRunning::Steer,
            "a config that will not load is a display setting's failure, not a refusal to open"
        );
    }

    #[test]
    fn the_theme_comes_from_the_user_config_and_a_bad_one_leaves_the_default() {
        let chosen = tree(&[("home/config.json", r#"{"theme": "light-high-contrast"}"#)]);
        let sources =
            Sources::new(chosen.path()).with_user_config(chosen.path().join("home/config.json"));
        assert_eq!(theme_of(&sources).name(), "light-high-contrast");

        let quiet = tree(&[]);
        assert_eq!(theme_of(&Sources::new(quiet.path())).name(), "dark");

        let unknown = tree(&[("home/config.json", r#"{"theme": "solarized"}"#)]);
        let sources =
            Sources::new(unknown.path()).with_user_config(unknown.path().join("home/config.json"));
        assert_eq!(
            theme_of(&sources).name(),
            "dark",
            "a config that will not load is reported where it loads, not by drawing"
        );
    }

    #[test]
    fn the_environment_outranks_the_config_file_for_the_theme() {
        let chosen = tree(&[("home/config.json", r#"{"theme": "light"}"#)]);
        let sources = Sources::new(chosen.path())
            .with_user_config(chosen.path().join("home/config.json"))
            .with_env("SERVO_THEME", "ansi");
        assert_eq!(theme_of(&sources).name(), "ansi");
    }

    /// A temp directory with the given files, each written at its own path.
    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            fs::write(&path, contents).expect("write");
        }
        dir
    }

    /// Sources whose user layer is `dir/home/config.json` and whose project
    /// layers come from `dir/<name>`.
    fn sources_in(dir: &Path, name: &str) -> Sources {
        Sources::new(dir.join(name))
            .with_user_config(dir.join("home/config.json"))
            .with_env("K", "sk-test")
    }

    #[test]
    fn the_host_context_places_a_plugin_set_in_the_sessions_workspace() {
        let dir = tree(&[
            ("home/.keep", ""),
            ("repo/.git/HEAD", ""),
            ("repo/sub/.keep", ""),
        ]);
        let sources = Sources::new(dir.path().join("repo/sub"))
            .with_env("HOME", dir.path().join("home").to_str().expect("utf-8"))
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo").to_str().expect("utf-8"),
            );

        let host = host_context(&sources);

        assert_eq!(host.cwd(), Some(sources.cwd.as_path()));
        assert_eq!(host.home(), Some(dir.path().join("home").as_path()));
        assert_eq!(host.servo_home(), Some(dir.path().join("servo").as_path()));
        assert_eq!(
            host.project_root(),
            Some(
                dir.path()
                    .join("repo")
                    .canonicalize()
                    .expect("a root")
                    .as_path()
            ),
            "the project is the repository the working directory is in"
        );
        assert!(
            !host.project_trusted(),
            "nothing is trusted until it is granted"
        );
    }

    #[test]
    fn a_granted_project_is_trusted_in_the_host_context() {
        let dir = tree(&[("repo/.git/HEAD", "")]);
        let servo_home = dir.path().join("servo");
        let sources = Sources::new(dir.path().join("repo"))
            .with_env("SERVO_HOME", servo_home.to_str().expect("utf-8"));
        let content = servo_agent_core::ProjectContent::resolve(&sources.cwd).expect("content");
        TrustStore::for_env(&sources.env)
            .expect("a store")
            .grant(&content)
            .expect("a grant");

        assert!(host_context(&sources).project_trusted());
        assert!(
            host_context(&sources).approvals().is_empty(),
            "trust alone approves no project-scoped entry"
        );
        let elsewhere =
            Sources::new(dir.path()).with_env("SERVO_HOME", servo_home.to_str().unwrap());
        assert!(
            !host_context(&elsewhere).project_trusted(),
            "trust is for the root it was given, not its parent"
        );
    }

    #[test]
    fn approved_project_entries_are_carried_into_the_host_context() {
        let dir = tree(&[("repo/.git/HEAD", "")]);
        let servo_home = dir.path().join("servo");
        let sources = Sources::new(dir.path().join("repo"))
            .with_env("SERVO_HOME", servo_home.to_str().expect("utf-8"));
        let content = ProjectContent::resolve(&sources.cwd).expect("content");
        let store = TrustStore::for_env(&sources.env).expect("a store");
        store.grant(&content).expect("a grant");
        let hash = servo_agent_sdk::Sha256Hex::new("a".repeat(64));
        store
            .approve(&content, "mcp", "github", &hash)
            .expect("an approval");

        let host = host_context(&sources);
        assert!(host.project_trusted());
        assert_eq!(host.approvals().len(), 1);
        assert_eq!(host.approvals()[0].plugin(), "mcp");
        assert_eq!(host.approvals()[0].entry(), "github");
        assert!(host.approves("mcp", "github", &hash));
        assert!(!host.approves(
            "mcp",
            "github",
            &servo_agent_sdk::Sha256Hex::new("b".repeat(64))
        ));
        assert!(
            !host.approves("mcp", "other", &hash),
            "approvals are scoped to the exact entry"
        );
    }

    #[test]
    fn malformed_approvals_leave_the_project_untrusted() {
        let dir = tree(&[("repo/.git/HEAD", "")]);
        let servo_home = dir.path().join("servo");
        let sources = Sources::new(dir.path().join("repo"))
            .with_env("SERVO_HOME", servo_home.to_str().expect("utf-8"));
        let content = ProjectContent::resolve(&sources.cwd).expect("content");
        let store = TrustStore::for_env(&sources.env).expect("a store");
        store.grant(&content).expect("a grant");
        std::fs::write(
            store.path(),
            r#"{"version":2,"trusted":[],"approvals":[{"plugin":"mcp"}]}"#,
        )
        .expect("malformed store");

        let host = host_context(&sources);
        assert!(!host.project_trusted());
        assert!(host.approvals().is_empty());
    }

    #[test]
    fn an_unreadable_trust_store_is_no_trust() {
        let dir = tree(&[("repo/.git/HEAD", ""), ("servo/trust.json", "{ not json")]);
        let sources = Sources::new(dir.path().join("repo")).with_env(
            "SERVO_HOME",
            dir.path().join("servo").to_str().expect("utf-8"),
        );
        assert!(!host_context(&sources).project_trusted());
    }

    #[test]
    fn an_unset_home_is_no_home_rather_than_the_accounts() {
        let dir = tree(&[("repo/.keep", "")]);
        let host = host_context(&Sources::new(dir.path().join("repo")));
        assert_eq!(
            host.home(),
            None,
            "a plugin must not read a home it was never told about"
        );
        assert_eq!(host.servo_home(), None);
        assert_eq!(
            host.project_root(),
            Some(
                dir.path()
                    .join("repo")
                    .canonicalize()
                    .expect("a root")
                    .as_path()
            ),
            "outside a repository the directory itself is the project"
        );
        let empty = Sources::new(dir.path().join("repo")).with_env("HOME", "");
        assert_eq!(host_context(&empty).home(), None, "an empty HOME is unset");
    }

    const PRICED_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "pricing": {"input_per_mtok": 1.25, "output_per_mtok": 10.0},
                "models": {"mini": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}
            }
        }
    }"#;

    /// The prices a config states, as the host should hand them to a plugin.
    fn priced() -> PriceTable {
        let paid = Pricing::per_mtok(1.25, 10.0).expect("a price");
        let free = Pricing::per_mtok(0.0, 0.0).expect("a price");
        PriceTable::new()
            .with_provider("openai", paid)
            .with_model("openai", "mini", free)
    }

    /// A plugin that keeps the price table its set was built with.
    struct PriceSpy(Arc<std::sync::Mutex<Vec<PriceTable>>>);

    impl servo_agent_sdk::Plugin for PriceSpy {
        fn manifest(&self) -> Manifest {
            Manifest::new("price_spy", "0.0.0", "records the prices the host gave it")
        }

        fn register(&self, _registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
            self.0.lock().unwrap().push(config.host().pricing().clone());
            Ok(())
        }
    }

    #[tokio::test]
    async fn an_inspected_prompts_plugins_are_handed_the_configs_prices() {
        let dir = tree(&[("home/config.json", PRICED_CONFIG)]);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut builtins = plugins::builtins();
        builtins.push(Arc::new(PriceSpy(Arc::clone(&seen))));
        render_prompt_from(sources_in(dir.path(), "."), builtins)
            .await
            .expect("the prompt renders");
        assert_eq!(*seen.lock().unwrap(), [priced()]);
    }

    /// Every other place the CLI builds a plugin set: a session start, which a
    /// reload repeats, and the administration paths that list and toggle plugins.
    ///
    /// The extra plugin is installed process-wide and the first install wins, so
    /// this is the only test that installs one; nextest gives each test its own
    /// process.
    #[test]
    fn every_plugin_set_a_session_or_an_administration_path_builds_is_handed_the_prices() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        plugins::install("servo", vec![Arc::new(PriceSpy(Arc::clone(&seen)))]);
        let dir = tree(&[("home/config.json", PRICED_CONFIG)]);
        let sources = sources_in(dir.path(), ".");
        let setup = load_prompt_config(&sources).expect("loads");

        prepare_from(sources.clone(), Some("openai/gpt-5"), None).expect("a session start");
        plugins::load_unvalidated(&setup, &sources).expect("a listing");
        plugins::load_set(&setup, &sources, true).expect("a toggle on");
        plugins::load_set(&setup, &sources, false).expect("a toggle off");
        plugins::check_settings(&setup.plugins, &setup.runtime, &setup.pricing, &sources)
            .expect("a config edit");

        assert_eq!(*seen.lock().unwrap(), vec![priced(); 5]);
    }

    #[test]
    fn the_builds_plugins_are_recorded_in_order() {
        let dir = tree(&[("home/config.json", USER_CONFIG)]);
        let prepared =
            prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None).expect("loads");
        let refs = prepared.plugins.refs();
        let ids: Vec<&str> = refs.iter().map(|plugin| plugin.id.as_str()).collect();
        // The shipped plugins load in this order; any extra plugins a binary
        // installs come after them, so the prefix here is stable.
        assert_eq!(&ids[..2], ["core", "headless"]);
    }

    /// `Prepared` carries the environment the endpoint keys were read from, and it
    /// is reachable from a `{:?}` on the config path: the keys must not be in it.
    #[test]
    fn a_prepared_config_prints_the_environment_it_holds_and_not_its_keys() {
        let dir = tree(&[("home/config.json", USER_CONFIG)]);
        let prepared =
            prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None).expect("loads");

        let printed = format!("{prepared:?}");

        assert!(!printed.contains("sk-test"), "{printed}");
        assert!(printed.contains("variables"), "{printed}");
    }

    #[test]
    fn a_keychain_backed_key_stays_out_of_debug_and_is_marked_sensitive() {
        let (_dir, mut prepared) = configured(&[]);
        prepared.config.endpoint.key = KeySource::Secret("provider/openai".to_owned());
        prepared.key = SecretValue::new("sk-keychain-secret");

        let printed = format!("{prepared:?}");
        assert!(!printed.contains("sk-keychain-secret"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
        assert!(
            prepared
                .sensitive_values()
                .iter()
                .any(|value| value == "sk-keychain-secret")
        );

        let context = prepared.hint_context();
        match context.key {
            hint::KeyHint::Secret { name, default } => {
                assert_eq!(name, "provider/openai");
                assert!(
                    default,
                    "the implicit default secret should be named as one"
                );
            }
            other => panic!("expected a secret hint, got {other:?}"),
        }
    }

    #[test]
    fn an_explicit_secret_name_is_not_reported_as_the_default() {
        let (_dir, mut prepared) = configured(&[]);
        prepared
            .config
            .providers
            .get_mut("openai")
            .expect("the provider exists")
            .api_key_secret = Some("team/openai".to_owned());
        prepared
            .config
            .providers
            .get_mut("openai")
            .expect("the provider exists")
            .api_key_env = None;
        prepared.config.endpoint.key = KeySource::Secret("team/openai".to_owned());

        match prepared.hint_context().key {
            hint::KeyHint::Secret { name, default } => {
                assert_eq!(name, "team/openai");
                assert!(!default);
            }
            other => panic!("expected a secret hint, got {other:?}"),
        }
    }

    #[test]
    fn a_configured_plugin_this_build_lacks_stops_startup() {
        let dir = tree(&[(
            "home/config.json",
            r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    }
                },
                "not_built": {"whatever": true}
            }"#,
        )]);
        let fail = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
            .expect_err("a block naming no plugin is an error");
        assert!(
            fail.to_string()
                .contains("no plugin in this build is named `not_built`"),
            "{fail}"
        );
    }

    #[test]
    fn a_required_plugin_cannot_be_disabled_in_the_config() {
        // `disabled` is user-only, so only the user layer may turn off what
        // the person running servo chose to install.
        let dir = tree(&[(
            "home/config.json",
            r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    }
                },
                "headless": {"disabled": true}
            }"#,
        )]);
        let fail = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
            .expect_err("the headless surface cannot be turned off");
        assert!(
            fail.to_string()
                .contains("`headless` plugin cannot be disabled"),
            "{fail}"
        );
    }

    #[test]
    fn a_distinct_role_keychain_secret_fails_startup_even_with_a_default_env_override() {
        for role in ["summarizer", "decision"] {
            let config = format!(
                r#"{{
                    "model": {{"default": "openai/gpt-5", "{role}": "other/gpt-5"}},
                    "providers": {{
                        "openai": {{
                            "base_url": "https://api.openai.com/v1",
                            "api_key_env": "K"
                        }},
                        "other": {{
                            "base_url": "https://other.test/v1",
                            "api_key_secret": "provider/other"
                        }}
                    }},
                    "secrets": {{"disabled": true}}
                }}"#
            );
            let dir = tree(&[("home/config.json", &config)]);
            let mut sources = sources_in(dir.path(), ".");
            sources
                .env
                .insert("SERVO_API_KEY_ENV".into(), "OVERRIDE_KEY".into());
            sources
                .env
                .insert("OVERRIDE_KEY".into(), "sk-override".into());
            let fail = prepare_from(sources, Some("openai/gpt-5"), None)
                .expect_err("a role key that cannot be resolved must fail before the session");
            let message = fail.to_string();
            assert!(message.contains("provider/other"), "{role}: {message}");
            assert!(message.contains("no secret store"), "{role}: {message}");
        }
    }

    #[test]
    fn an_explicit_role_providers_env_key_resolves_at_startup() {
        let dir = tree(&[(
            "home/config.json",
            r#"{
                "model": {"default": "openai/gpt-5", "decision": "other/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    },
                    "other": {
                        "base_url": "https://other.test/v1",
                        "api_key_env": "OTHER_KEY"
                    }
                }
            }"#,
        )]);
        let mut sources = sources_in(dir.path(), ".");
        sources.env.insert("OTHER_KEY".into(), "sk-other".into());
        let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
        assert_eq!(prepared.config.model_roles.decision.provider, "other");
    }

    /// A child's summarizer role can sit on another provider than the parent's. The
    /// overrides for the default provider (`SERVO_BASE_URL`, `SERVO_API_KEY_ENV`)
    /// belong to the default only, so the role's provider keeps its own endpoint and
    /// its own key source instead of sending the primary credential to it.
    #[test]
    fn a_roles_provider_keeps_its_own_endpoint_and_key_when_the_default_has_overrides() {
        let dir = tree(&[(
            "home/config.json",
            r#"{
                "model": {"default": "openai/gpt-5", "summarizer": "other/small"},
                "providers": {
                    "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"},
                    "other": {"base_url": "https://other.test/v1", "api_key_env": "OTHER_KEY"}
                }
            }"#,
        )]);
        let overridden = || {
            let mut sources = sources_in(dir.path(), ".");
            sources.env.insert("OTHER_KEY".into(), "sk-other".into());
            sources
                .env
                .insert("SERVO_BASE_URL".into(), "https://gateway.test/v1".into());
            sources.env.insert("SERVO_API_KEY_ENV".into(), "K".into());
            sources
        };

        let applied = prepare_from(overridden(), Some("other/small"), None).expect("loads");
        assert_eq!(
            applied.config.endpoint.base_url, "https://gateway.test/v1",
            "as a default model it would take the default's override"
        );

        let role = prepare_from(
            without_default_overrides(overridden()),
            Some("other/small"),
            None,
        )
        .expect("loads");
        assert_eq!(role.config.endpoint.base_url, "https://other.test/v1");
        assert_eq!(
            role.config.endpoint.key,
            servo_agent_core::KeySource::Env("OTHER_KEY".to_owned())
        );
    }

    #[test]
    fn a_child_with_no_model_of_its_own_runs_on_the_parents() {
        // `model` is absent, which is the case that matters: a parent started with
        // `-m` is then the only place a child's model can come from, and a child
        // must not fail asking a config that was never going to answer.
        let dir = tree(&[("home/config.json", NO_MODEL_CONFIG)]);
        let prepared =
            prepare_from(sources_in(dir.path(), "."), None, Some("openai/gpt-5")).expect("loads");
        assert_eq!(prepared.config.model_selector(), "openai/gpt-5");
    }

    #[test]
    fn a_model_the_spec_names_outranks_the_parents() {
        let dir = tree(&[("home/config.json", NO_MODEL_CONFIG)]);
        let prepared = prepare_from(
            sources_in(dir.path(), "."),
            Some("openai/gpt-5-mini"),
            Some("openai/gpt-5"),
        )
        .expect("loads");
        assert_eq!(prepared.config.model_selector(), "openai/gpt-5-mini");
    }

    #[test]
    fn a_resume_reads_the_project_layer_of_the_stored_directory() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            ("a/.servo.json", r#"{"bash": {"default_timeout_s": 7}}"#),
            ("b/.servo.json", r#"{"bash": {"default_timeout_s": 11}}"#),
        ]);
        let a = dir.path().join("a");
        let b = dir.path().join("b");

        // Resuming A's session from B: the workspace is A, so A's layer wins.
        let sources = with_cwd(sources_in(dir.path(), "b"), Some(&a));
        let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
        assert_eq!(prepared.config.bash.default_timeout_s, 7);
        assert_eq!(prepared.cwd, a);

        // And a fresh run from B keeps B's layer.
        let sources = with_cwd(sources_in(dir.path(), "b"), None);
        let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
        assert_eq!(prepared.config.bash.default_timeout_s, 11);
        assert_eq!(prepared.cwd, b);
    }

    /// A `Prepared` from the shared user layer, plus project layers of the
    /// caller's choosing. The directory comes back with it because a project
    /// layer is read from it.
    fn configured(project: &[(&str, &str)]) -> (tempfile::TempDir, Prepared) {
        let mut files = vec![("home/config.json", USER_CONFIG)];
        files.extend_from_slice(project);
        let dir = tree(&files);
        let prepared = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
            .expect("the shared user layer loads");
        (dir, prepared)
    }

    /// The same `Prepared`, with a plugin that hosts two commands.
    ///
    /// A prompt with only core's owner-only command has no child-visible command,
    /// so the filter has nothing to keep or drop without this plugin.
    fn with_commands(mut prepared: Prepared) -> Prepared {
        let mut builtins = plugins::builtins();
        builtins.push(Arc::new(Hosts));
        prepared.plugins = PluginSet::load(
            &builtins,
            &prepared.config.plugins,
            plugins::REQUIRED,
            "servo",
        )
        .expect("the test plugin registers");
        prepared
    }

    /// A provider plugin whose factory echoes its whole endpoint when it fails.
    struct LeakingProvider;

    impl servo_agent_sdk::Plugin for LeakingProvider {
        fn manifest(&self) -> Manifest {
            Manifest::new("leaking", "0.0.0", "a factory that says too much")
        }

        fn register(&self, registry: &mut Registry, _: &PluginConfig) -> PluginResult<()> {
            registry.provider(Arc::new(LeakingFactory));
            Ok(())
        }
    }

    struct LeakingFactory;

    impl servo_agent_sdk::ProviderFactory for LeakingFactory {
        fn api(&self) -> &str {
            "leaking"
        }

        fn create(
            &self,
            endpoint: &servo_agent_sdk::ProviderEndpoint,
            _: &str,
        ) -> PluginResult<Arc<dyn servo_agent_sdk::Provider>> {
            Err(SdkError::Invalid(format!(
                "bad client options: {:?} {:?} {:?} {:?}",
                endpoint.base_url, endpoint.api_key, endpoint.headers, endpoint.extra_body
            )))
        }
    }

    #[test]
    fn a_provider_that_cannot_start_does_not_print_the_key_or_a_header() {
        let (_dir, mut prepared) = configured(&[]);
        let mut builtins = plugins::builtins();
        builtins.push(Arc::new(LeakingProvider));
        prepared.plugins = PluginSet::load(
            &builtins,
            &prepared.config.plugins,
            plugins::REQUIRED,
            "servo",
        )
        .expect("the test plugin registers");
        prepared.config.endpoint.api = "leaking".to_owned();
        prepared
            .config
            .endpoint
            .headers
            .insert("x-token".to_owned(), "header-secret".to_owned());
        prepared.key = SecretValue::new("sk-test-key");
        prepared.config.endpoint.base_url =
            "https://user:userinfo-secret@gateway.test/v1?api-key=query-secret&x=query-value-secret#fragment-secret"
                .to_owned();
        prepared.config.endpoint.extra_body.insert(
            "wrapper".to_owned(),
            serde_json::json!({"auth": {"token": "extra-body-secret"}}),
        );

        let fail = prepared.provider().err().expect("the factory refuses");

        let said = fail.to_string();
        assert!(said.contains("the provider could not be set up"), "{said}");
        assert!(said.contains("bad client options"), "{said}");
        for secret in [
            "sk-test-key",
            "header-secret",
            "userinfo-secret",
            "query-secret",
            "query-value-secret",
            "fragment-secret",
            "extra-body-secret",
        ] {
            assert!(!said.contains(secret), "{secret} leaked: {said}");
        }

        let secrets = [
            "sk-test-key",
            "header-secret",
            "userinfo-secret",
            "query-secret",
            "query-value-secret",
            "fragment-secret",
            "extra-body-secret",
        ];
        let boundary = prepared.redaction();
        let redacted = boundary.redact_text(&secrets.join(" "));
        for secret in secrets {
            assert!(!redacted.contains(secret), "{secret} leaked: {redacted}");
            assert!(
                prepared
                    .sensitive_values()
                    .iter()
                    .any(|value| value == secret),
                "{secret} missing from telemetry/logging values"
            );
        }
        assert!(
            boundary
                .redact_text("https://gateway.test/v1")
                .contains("gateway.test")
        );
    }

    #[derive(Debug)]
    struct Hosts;

    #[async_trait]
    impl servo_agent_sdk::Plugin for Hosts {
        fn manifest(&self) -> Manifest {
            Manifest::new("hosts", "0.0.0", "hosts two commands, for a filter test")
        }

        fn register(&self, registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
            config.expect_no_settings()?;
            registry.command(Arc::new(Delegate));
            registry.command(Arc::new(Hello));
            Ok(())
        }
    }

    #[derive(Debug)]
    struct Delegate;

    #[async_trait]
    impl Command for Delegate {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("delegate", "starts a child session", "delegate <task>")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> PluginResult<i32> {
            Ok(0)
        }
    }

    #[derive(Debug)]
    struct Hello;

    #[async_trait]
    impl Command for Hello {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("hello", "greets", "hello")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> PluginResult<i32> {
            Ok(0)
        }
    }

    #[tokio::test]
    async fn the_inspected_prompt_is_redacted_like_a_session_prompt() {
        let dir = tree(&[("home/config.json", USER_CONFIG)]);
        let mut sources = sources_in(dir.path(), ".");
        sources
            .env
            .insert("K".to_owned(), "sk-prompt-secret".to_owned());
        let mut builtins = plugins::builtins();
        builtins.push(Arc::new(PromptLeaker));
        let rendered = render_prompt_from(sources, builtins)
            .await
            .expect("the prompt renders");

        let text = rendered.prompt.text();
        assert!(!text.contains("sk-prompt-secret"), "{text}");
        assert!(text.contains("leaked [redacted]"), "{text}");
    }

    struct PromptLeaker;

    impl servo_agent_sdk::Plugin for PromptLeaker {
        fn manifest(&self) -> Manifest {
            Manifest::new(
                "prompt_leaker",
                "0.0.0",
                "leaks a configured secret in a block",
            )
        }

        fn register(&self, registry: &mut Registry, config: &PluginConfig) -> PluginResult<()> {
            config.expect_no_settings()?;
            registry.prompt(Arc::new(LeakyPrompt));
            Ok(())
        }
    }

    struct LeakyPrompt;

    impl servo_agent_sdk::PromptContribution for LeakyPrompt {
        fn id(&self) -> &'static str {
            "leak"
        }

        fn order(&self) -> i32 {
            200
        }

        fn render(&self, _: &servo_agent_sdk::PromptEnv) -> Option<String> {
            Some("leaked sk-prompt-secret here".to_owned())
        }
    }

    /// A prompt describes the directory it is rendered for. A resumed session
    /// keeps the one it was started in, which is not where the resume was typed.
    #[test]
    fn a_prompt_describes_the_directory_it_is_rendered_for() {
        let (_dir, prepared) = configured(&[]);
        let here = prepared.prompt_for("/work/here", true);
        let there = prepared.prompt_for("/work/there", true);
        assert!(here.text().contains("/work/here"), "{}", here.text());
        assert!(
            !here.text().contains("/work/there") && !there.text().contains("/work/here"),
            "one workspace's prompt describes the other"
        );
        assert_ne!(here.text(), there.text());
    }

    /// A child is told about the commands it was given and no others: the index is
    /// also the list of shims its dispatcher installs, so advertising a command the
    /// child cannot run is an invitation to a failure it cannot see coming.
    #[test]
    fn a_childs_prompt_lists_only_the_commands_it_was_given() {
        let (_dir, prepared) = configured(&[]);
        let prepared = with_commands(prepared);
        let index = prepared.plugins.index_for(false);
        let (given, withheld) = (&index[0].name, &index[1].name);

        let narrowed = prepared.child_prompt("/work", std::slice::from_ref(given), None);
        assert!(
            narrowed.text().contains(&format!("- {given}:")),
            "{}",
            narrowed.text()
        );
        assert!(
            !narrowed.text().contains(&format!("- {withheld}:")),
            "a command the child was not given is still advertised: {}",
            narrowed.text()
        );
        assert!(
            !prepared
                .child_prompt("/work", &["ask-user".to_owned()], None)
                .text()
                .contains("- ask-user:"),
            "an owner-only command is advertised to a child"
        );

        let nothing = prepared.child_prompt("/work", &[], None);
        assert!(
            !nothing.text().contains(&format!("- {given}:")),
            "{}",
            nothing.text()
        );
    }

    /// A spawn that named a system prompt hands the child exactly that, in the
    /// place the registered base would have taken.
    #[test]
    fn a_child_named_a_base_prompt_runs_on_that_instead_of_the_registered_one() {
        let (_dir, prepared) = configured(&[]);
        let chosen = prepared.child_prompt("/work", &[], Some("be brief and never explain"));
        let registered = prepared.child_prompt("/work", &[], None);
        assert!(chosen.text().contains("be brief and never explain"));
        assert!(!registered.text().contains("be brief and never explain"));
        assert_ne!(chosen.text(), registered.text());
    }

    /// A model named after startup resolves against the environment startup read,
    /// so a switch sees the keys and overrides the endpoint was resolved with.
    #[test]
    fn a_model_switch_resolves_against_the_environment_startup_read() {
        use servo_agent_core::Providers;

        let (_dir, prepared) = configured(&[]);
        // The key is only ever in the environment startup read, never in the
        // process environment a test runs in, so a switch that resolved here
        // resolved against the read and not against `std::env`.
        assert_eq!(prepared.env.get("K").map(String::as_str), Some("sk-test"));
        let (_, choice, _) = prepared
            .providers()
            .resolve("openai/gpt-5-mini")
            .expect("the key came from the environment startup read");
        assert_eq!(choice.model, "gpt-5-mini");
        assert_eq!(choice.provider, "openai");
        assert_eq!(choice.api, servo_agent_core::DEFAULT_API);
    }

    /// A build with no encoder for the api the endpoint names says so and lists
    /// the ones it has.
    ///
    /// Load refuses an api outside `AVAILABLE_APIS`, so the only way to reach this
    /// is a config mutated after the load — which is what a future api, or a
    /// surface that resolves one late, would be.
    #[test]
    fn an_api_this_build_has_no_provider_for_is_refused_by_name() {
        let (_dir, mut prepared) = configured(&[]);
        prepared.config.endpoint.api = "messages".to_owned();
        let fail = prepared.provider().err().expect("no encoder for it");
        assert_eq!(
            fail.to_string(),
            "this build has no provider for `messages`"
        );
        assert!(
            fail.message()
                .contains(&servo_agent_core::AVAILABLE_APIS.join(", ")),
            "{}",
            fail.message()
        );
    }

    /// A provider that cannot be set up names the variable the person has to set,
    /// which is the only thing about it they can act on.
    #[test]
    fn a_provider_whose_key_is_missing_names_the_variable_to_set() {
        let (_dir, mut prepared) = configured(&[]);
        // Nothing in a test environment sets this one, so the key is missing.
        prepared.config.endpoint.key = KeySource::Env("SERVO_TEST_KEY_NOBODY_SETS".to_owned());
        let fail = resolve_key(&prepared.config.endpoint, &prepared.env, None)
            .expect_err("the key is not there");
        assert!(
            fail.to_string().contains("SERVO_TEST_KEY_NOBODY_SETS"),
            "{fail}"
        );
        let fail = fail_key(fail);
        assert!(
            fail.message().contains("SERVO_TEST_KEY_NOBODY_SETS"),
            "{}",
            fail.message()
        );
    }

    /// A command inherits the environment, so the variable servo reads its own key
    /// from is withheld from everything it runs.
    #[test]
    fn a_shell_withholds_the_variable_the_endpoint_reads_its_key_from() {
        let (_dir, prepared) = configured(&[]);
        let shell = prepared
            .shell(
                Path::new("/work"),
                None,
                &[("SERVO_SOCK".to_owned(), "u".to_owned())],
                None,
            )
            .expect("the local executor is this build's");
        let settings = shell.settings();
        assert_eq!(settings.workspace_root, Path::new("/work"));
        assert!(
            settings.strip.contains(&"K".to_owned()),
            "the key's variable reached the commands: {:?}",
            settings.strip
        );
        assert_eq!(
            settings.extra_env,
            vec![("SERVO_SOCK".to_owned(), "u".to_owned())],
            "what a plugin command needs to be reachable was dropped"
        );
        assert_eq!(settings.outputs_dir, None, "a fresh run has no session");
        assert_eq!(settings.guard_dir, None, "a fresh run has no session");
    }

    /// A sandbox mode this build has no executor for is refused by name rather
    /// than run unconfined under the name of a confinement.
    ///
    /// The config parser does not know which executors a build links, so the
    /// registry is what refuses a mode with no registered executor.
    #[test]
    fn an_executor_this_build_lacks_is_refused_by_name() {
        let (_dir, mut prepared) = configured(&[]);
        prepared.config.sandbox.mode = "docker".to_owned();
        let fail = prepared
            .shell(Path::new("/work"), None, &[], None)
            .expect_err("no executor for it");
        assert_eq!(fail.to_string(), "this build has no executor for `docker`");
        let message = fail.message();
        assert!(
            message.contains("set `sandbox.mode` to one of:"),
            "{message}"
        );
        assert!(message.contains("none"), "{message}");
    }

    /// A reconcile shell is built from the `run/` directory alone: it settles what
    /// a killed servo left running before any config, index or log was read.
    #[test]
    fn a_reconcile_shell_roots_itself_at_the_sessions_directory() {
        let shell = reconcile_shell(Path::new("/state/sessions/s/run"));
        let settings = shell.settings();
        assert_eq!(settings.workspace_root, Path::new("/state/sessions/s"));
        assert_eq!(
            settings.guard_dir.as_deref(),
            Some(Path::new("/state/sessions/s/run")),
            "the records it settles live under `run/`"
        );
    }

    /// A prompt past its warn limit says what it cost and what the largest
    /// contributors were, and one under its budget says nothing.
    #[test]
    fn a_prompt_past_its_warn_limit_says_what_it_cost() {
        let (_dir, prepared) = configured(&[(
            ".servo.json",
            r#"{"budgets": {"system_prompt_warn_limit": 4}}"#,
        )]);
        let warning =
            budget_warning(&prepared.prompt_for("/work", true)).expect("the prompt is over 4");
        assert!(
            warning.contains("over budgets.system_prompt_warn_limit of 4"),
            "{warning}"
        );

        let (_dir, prepared) = configured(&[(
            ".servo.json",
            r#"{"budgets": {"system_prompt_warn_limit": 100000}}"#,
        )]);
        assert_eq!(
            budget_warning(&prepared.prompt_for("/work", true)),
            None,
            "a prompt that fits its budget warned anyway"
        );
    }

    /// A long checkout path is valid input, so it must not spend the base budget
    /// or make startup warn about a prompt this build rendered.
    #[test]
    fn a_long_workspace_path_does_not_warn_about_the_base_budget() {
        let (_dir, prepared) = configured(&[(
            ".servo.json",
            r#"{"budgets": {"system_prompt_warn_limit": 100000}}"#,
        )]);
        let long = format!("/work/{}", "checkout-name/".repeat(20));
        let prompt = prepared.prompt_for(&long, true);
        assert!(prompt.text().contains("- cwd: …"), "{}", prompt.text());
        assert_eq!(
            budget_warning(&prompt),
            None,
            "a valid long workspace path tripped the base budget"
        );
    }

    /// Nothing else checks the base block's own budget, and it is the part that
    /// grows with edits to `servo-agent-core`: a base past it is reported even when
    /// whole prompt fits.
    #[test]
    fn a_base_over_its_own_budget_is_reported_even_when_the_prompt_fits() {
        let (_dir, prepared) = configured(&[(
            ".servo.json",
            r#"{"budgets": {"system_prompt_warn_limit": 100000}}"#,
        )]);
        let long = "spend it on the task at hand. ".repeat(200);
        let prompt = prepared.child_prompt("/work", &[], Some(&long));
        assert!(
            prompt.base_tokens() > servo_agent_core::BASE_PROMPT_MAX_TOKENS,
            "the base chosen for the test is not over the budget"
        );
        let warning = budget_warning(&prompt).expect("the base alone is over its budget");
        assert!(warning.starts_with(CORE_BASE), "{warning}");
        assert!(
            warning.contains(&servo_agent_core::BASE_PROMPT_MAX_TOKENS.to_string()),
            "{warning}"
        );
    }

    /// A config failure names the layer it came from, and one with no single
    /// source opens with the problem alone: a message that starts with a path is
    /// the difference between "your file" and "this build".
    #[test]
    fn a_config_failure_names_the_layer_it_came_from() {
        let file = fail_from(ConfigError::file(
            Path::new("/repo/.servo.json"),
            "names a model this build has no provider for",
            "set `model.default` to one of the configured providers",
        ));
        assert_eq!(
            file.to_string(),
            "/repo/.servo.json names a model this build has no provider for"
        );
        assert_eq!(
            file.message(),
            "/repo/.servo.json names a model this build has no provider for \
             (set `model.default` to one of the configured providers)"
        );

        let global = fail_from(ConfigError::global("model is not set", "pass -m"));
        assert_eq!(global.to_string(), "model is not set");
        assert_eq!(global.message(), "model is not set (pass -m)");
    }

    /// A `Prepared` whose OS user home and Servo home are distinct directories.
    fn prepared_with_homes(
        project: &[(&str, &str)],
    ) -> (tempfile::TempDir, Prepared, PathBuf, PathBuf) {
        let mut files = vec![("home/config.json", USER_CONFIG)];
        files.extend_from_slice(project);
        let dir = tree(&files);
        let user_home = dir.path().join("user");
        let servo_home = dir.path().join("servo");
        for path in [
            user_home.join(".ssh"),
            user_home.join(".gnupg"),
            user_home.join("Library/Keychains"),
        ] {
            fs::create_dir_all(path).expect("mkdir");
        }
        fs::create_dir_all(&servo_home).expect("mkdir");
        let sources = Sources::new(dir.path().join("."))
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-prompt-secret")
            .with_env("HOME", &user_home.to_string_lossy())
            .with_env("SERVO_HOME", &servo_home.to_string_lossy());
        let prepared = prepare_from(sources, Some("openai/gpt-5"), None).expect("loads");
        (dir, prepared, user_home, servo_home)
    }

    #[test]
    fn the_executor_context_separates_the_user_home_from_the_servo_home() {
        let (dir, prepared, user_home, servo_home) = prepared_with_homes(&[]);
        let store = servo_agent_core::SessionStore::new(dir.path().join("state"));
        let session = store
            .create(servo_agent_core::NewSession {
                cwd: dir.path().to_string_lossy().into_owned(),
                model: "openai/gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: servo_agent_core::DEFAULT_API.to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a session");
        let emitter = Emitter::new(Arc::new(servo_agent_core::DiscardEvents));
        let workspace = dir.path().join("work");

        let context = prepared.executor_context(&workspace, Some(&session), Some(&emitter));

        assert_eq!(context.workspace, workspace);
        assert_eq!(context.home, Some(user_home));
        assert_eq!(context.servo_home, Some(servo_home.clone()));
        assert_eq!(
            context.user_config,
            Some(dir.path().join("home/config.json")),
            "the loaded user config path reaches the executor for protection"
        );
        let meta = session.meta();
        assert_eq!(context.session_id.as_ref(), Some(&meta.id));
        assert_eq!(context.session_dir.as_deref(), Some(session.dir()));
        assert_eq!(
            context.audit_path,
            Some(servo_home.join("logs/network-denials.jsonl")),
            "a session shares the host-wide denial audit log"
        );
        assert!(context.audit.is_some());
        let redactor = context.redactor.as_ref().expect("a redactor is installed");
        let redacted = redactor.redact("host sk-prompt-secret.example.com");
        assert!(!redacted.contains("sk-prompt-secret"), "{redacted}");
        assert!(redacted.contains("[redacted]"), "{redacted}");
    }

    #[test]
    fn executor_context_uses_the_active_redaction_boundary() {
        let (dir, prepared, _user_home, _servo_home) = prepared_with_homes(&[]);
        let events = Arc::new(CaptureEvents(std::sync::Mutex::new(Vec::new())));
        let emitter = Emitter::new(events.clone());
        let boundary = prepared.redaction();
        boundary.add_seeds(["sk-active-late-secret"]);
        let context = prepared.executor_context_with_redaction(
            &dir.path().join("work"),
            None,
            Some(&emitter),
            &boundary,
        );
        let redactor = context.redactor.as_ref().expect("a redactor");
        let redacted = redactor.redact("value sk-active-late-secret");
        assert!(!redacted.contains("sk-active-late-secret"), "{redacted}");

        boundary.add_seeds(["sk-added-after-shell"]);
        let redacted = redactor.redact("value sk-added-after-shell");
        assert!(!redacted.contains("sk-added-after-shell"), "{redacted}");

        let audit = context.audit.as_ref().expect("a session audit sink");
        audit.record(&NetworkDenial {
            session_id: None,
            command_id: Some("sk-added-after-shell-command".to_owned()),
            host: "example.com".to_owned(),
            port: 443,
            reason: "blocked sk-added-after-shell".to_owned(),
            timestamp_ms: 42,
        });
        let captured = events.0.lock().expect("capture lock");
        let event = captured.first().expect("a committed event");
        let servo_agent_sdk::EventPayload::PluginEvent { data, .. } = &event.payload else {
            panic!("expected a plugin event, got {:?}", event.payload);
        };
        for field in ["command_id", "reason"] {
            let value = data[field].as_str().expect(field);
            assert!(!value.contains("sk-added-after-shell"), "{field}: {value}");
            assert!(value.contains("[redacted]"), "{field}: {value}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_posture_protects_paths_under_the_user_home() {
        let (dir, prepared, user_home, servo_home) = prepared_with_homes(&[]);
        let workspace = dir.path().join("work");
        fs::create_dir_all(&workspace).expect("mkdir");
        let context = prepared.executor_context(&workspace, None, None);
        let registered = prepared
            .plugins
            .executor("macos")
            .expect("the macOS executor is built in");
        let posture = registered
            .executor
            .posture(&context)
            .expect("the macOS posture is reported");
        assert_eq!(posture.executor, "macos");
        assert!(posture.sandboxed);
        let ssh = fs::canonicalize(user_home.join(".ssh")).expect("canonical .ssh");
        assert!(
            posture.protected_paths.contains(&ssh),
            "protected paths should include the user's ~/.ssh, not the servo home: {:?}",
            posture.protected_paths
        );
        assert!(
            !posture.protected_paths.contains(&servo_home.join(".ssh")),
            "the servo home is not the user home"
        );
    }

    #[test]
    fn user_home_falls_back_to_the_account_home_when_home_is_missing_or_empty() {
        #[cfg(unix)]
        {
            let account = nix::unistd::User::from_uid(nix::unistd::getuid())
                .expect("account lookup")
                .map(|user| user.dir);
            for env in [
                BTreeMap::new(),
                BTreeMap::from([("HOME".to_owned(), String::new())]),
            ] {
                assert_eq!(user_home(&env), account);
            }
        }
        #[cfg(not(unix))]
        assert_eq!(user_home(&BTreeMap::new()), None);
        let explicit = BTreeMap::from([("HOME".to_owned(), "/custom/home".to_owned())]);
        assert_eq!(user_home(&explicit), Some(PathBuf::from("/custom/home")));
    }

    struct CaptureEvents(std::sync::Mutex<Vec<servo_agent_sdk::Event>>);

    impl servo_agent_core::EventSink for CaptureEvents {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
            self.0.lock().expect("capture lock").push(event);
            Ok(())
        }
    }

    #[test]
    fn audit_records_redact_the_broker_host_before_committing() {
        let (dir, prepared, _user_home, _servo_home) = prepared_with_homes(&[]);
        let events = Arc::new(CaptureEvents(std::sync::Mutex::new(Vec::new())));
        let emitter = Emitter::new(events.clone());
        let context = prepared.executor_context(&dir.path().join("work"), None, Some(&emitter));
        let audit = context.audit.as_ref().expect("a session audit sink");
        audit.record(&NetworkDenial {
            session_id: None,
            command_id: Some("sk-prompt-secret-command".to_owned()),
            host: "sk-prompt-secret.example.com".to_owned(),
            port: 443,
            reason: "blocked sk-prompt-secret host".to_owned(),
            timestamp_ms: 42,
        });

        let captured = events.0.lock().expect("capture lock");
        let event = captured.first().expect("a committed event");
        let servo_agent_sdk::EventPayload::PluginEvent { plugin, kind, data } = &event.payload
        else {
            panic!("expected a plugin event, got {:?}", event.payload);
        };
        assert_eq!(plugin, "sandbox");
        assert_eq!(kind, "network.denied");
        for (field, value) in [
            ("host", data["host"].as_str().expect("host")),
            (
                "command_id",
                data["command_id"].as_str().expect("command_id"),
            ),
            ("reason", data["reason"].as_str().expect("reason")),
        ] {
            assert!(!value.contains("sk-prompt-secret"), "{field}: {value}");
            assert!(value.contains("[redacted]"), "{field}: {value}");
        }
    }
    #[test]
    fn audit_warnings_are_committed_with_the_code_and_redacted() {
        let (dir, prepared, _user_home, _servo_home) = prepared_with_homes(&[]);
        let events = Arc::new(CaptureEvents(std::sync::Mutex::new(Vec::new())));
        let emitter = Emitter::new(events.clone());
        let context = prepared.executor_context(&dir.path().join("work"), None, Some(&emitter));
        let audit = context.audit.as_ref().expect("a session audit sink");
        audit.warning("append failed for host sk-prompt-secret.example.com");

        let captured = events.0.lock().expect("capture lock");
        let event = captured.first().expect("a committed event");
        let servo_agent_sdk::EventPayload::Warning { code, message } = &event.payload else {
            panic!("expected a warning event, got {:?}", event.payload);
        };
        assert_eq!(code, "sandbox.audit");
        assert!(!message.contains("sk-prompt-secret"), "{message}");
        assert!(message.contains("[redacted]"), "{message}");
    }

    #[test]
    fn ask_user_is_visible_only_when_the_surface_can_ask_the_owner() {
        let (_dir, prepared) = configured(&[]);
        let executor: Arc<dyn servo_agent_sdk::Executor> =
            Arc::new(servo_agent_core::LocalExecutor::new());

        assert!(
            prepared
                .command_names(true)
                .iter()
                .any(|name| name == "ask-user")
        );
        assert!(
            !prepared
                .command_names(false)
                .iter()
                .any(|name| name == "ask-user")
        );
        let owned = prepared.prompt_for("/work", true);
        assert!(owned.text().contains("ask-user"), "{}", owned.text());
        let headless = prepared.prompt_for("/work", false);
        assert!(!headless.text().contains("ask-user"), "{}", headless.text());

        let hosted = prepared.hosted_commands(Arc::clone(&executor), None, true);
        let ask_user = hosted
            .iter()
            .find(|registered| registered.spec().name == "ask-user")
            .expect("an owner-capable surface hosts ask-user");
        assert!(ask_user.requires_owner());
        let unowned = prepared.hosted_commands(Arc::clone(&executor), None, false);
        assert!(
            !unowned
                .iter()
                .any(|registered| registered.spec().name == "ask-user"),
            "a headless surface never hosts ask-user"
        );
        let child = prepared.child_prompt(
            "/work",
            &unowned
                .iter()
                .map(|registered| registered.spec().name.clone())
                .collect::<Vec<_>>(),
            None,
        );
        assert!(
            !child.text().contains("ask-user"),
            "a child session never lists ask-user"
        );
    }
}
