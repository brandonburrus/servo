//! The one place the pieces are assembled: config, prompt, provider, shell.
//!
//! Both the headless run and `inspect` start here, so the prompt a person
//! prints is the prompt a session sends.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use servo_core::{
    AVAILABLE_APIS, CORE_BASE, ChatCompletions, Config, ConfigError, ConfiguredProviders,
    DEFAULT_SANDBOX_MODE, IndexEntry, LocalExecutor, PluginError, PluginSet, Prompt, Shell,
    ShellSettings, Sources, load_prompt_config, load_tui_config, load_with, render, render_with,
    today,
};
use servo_plugin_api::CommandLevel;
use servo_protocol::PromptEnv;

use crate::args::Fail;
use crate::plugins;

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
pub(crate) fn prepare(
    model: Option<&str>,
    inherited: Option<&str>,
    cwd: Option<&Path>,
) -> Result<Prepared, Fail> {
    let sources = with_cwd(Sources::from_process().map_err(fail_from)?, cwd);
    prepare_from(sources, model, inherited)
}

/// Point the project layers at `cwd`, leaving the user layer and environment
/// alone: those belong to the person running servo, not to the workspace.
fn with_cwd(mut sources: Sources, cwd: Option<&Path>) -> Sources {
    if let Some(cwd) = cwd {
        sources.cwd = cwd.to_path_buf();
    }
    sources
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
    let plugins = PluginSet::load(&plugins::builtins(), &config.plugin, plugins::REQUIRED)
        .map_err(fail_plugin)?;
    Ok(Prepared {
        config,
        cwd: sources.cwd,
        plugins,
        env: sources.env,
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
pub(crate) fn render_prompt() -> Result<Rendered, Fail> {
    let sources = Sources::from_process().map_err(fail_from)?;
    let setup = load_prompt_config(&sources).map_err(fail_from)?;
    let plugins = PluginSet::load(&plugins::builtins(), &setup.plugin, plugins::REQUIRED)
        .map_err(fail_plugin)?;
    let prompt = render_for(
        &sources.cwd.to_string_lossy(),
        setup.prompt.soft_budget_tokens,
        &plugins,
    );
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
    let sources = with_cwd(Sources::from_process().map_err(fail_from)?, cwd);
    let setup = load_prompt_config(&sources).map_err(fail_from)?;
    PluginSet::load(&plugins::builtins(), &setup.plugin, plugins::REQUIRED).map_err(fail_plugin)
}

/// The command level a surface starts on, read from a session's own workspace.
///
/// `cwd` is the same override [`load_plugins_at`] takes and for the same reason:
/// a resumed session runs where it was stored, so resuming project A from
/// project B shows A's `tui.commands` rather than B's. A config this cannot read
/// is a display setting's failure, not a reason to refuse to open, so it falls
/// back to the level a run with no setting shows.
pub(crate) fn commands_at(cwd: Option<&Path>) -> CommandLevel {
    Sources::from_process().map_or_else(
        |_| CommandLevel::default(),
        |sources| command_level(&with_cwd(sources, cwd)),
    )
}

/// The level one set of layers names, or the level a config that will not load
/// leaves the surface on.
fn command_level(sources: &Sources) -> CommandLevel {
    load_tui_config(sources).map_or_else(|_| CommandLevel::default(), |tui| tui.commands)
}

/// Render the prompt for a workspace from what the plugins contributed.
///
/// The plugin set is an argument rather than something this reads itself, so
/// `inspect` — which never builds a `Prepared` — renders the same prompt a
/// session would, from the same contributions.
fn render_for(cwd: &str, soft_budget_tokens: u64, plugins: &PluginSet) -> Prompt {
    render(
        &env_for(cwd),
        plugins.contributions(),
        &plugins.index(),
        soft_budget_tokens,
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
    pub(crate) fn prompt_for(&self, cwd: &str) -> Prompt {
        render_for(cwd, self.config.prompt.soft_budget_tokens, &self.plugins)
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
            .index()
            .into_iter()
            .filter(|entry| hosted.contains(&entry.name))
            .collect();
        render_with(
            &env_for(cwd),
            self.plugins.contributions(),
            &index,
            self.config.prompt.soft_budget_tokens,
            base,
        )
    }

    /// The models a session may switch to, resolved against this config.
    pub(crate) fn providers(&self) -> ConfiguredProviders {
        ConfiguredProviders::new(self.config.clone(), self.env.clone())
    }

    /// The provider the resolved endpoint names.
    pub(crate) fn provider(&self) -> Result<ChatCompletions, Fail> {
        let api = &self.config.endpoint.api;
        if !AVAILABLE_APIS.contains(&api.as_str()) {
            return Err(Fail::new(
                format!("this build has no provider for `{api}`"),
                format!("the apis in this build are: {}", AVAILABLE_APIS.join(", ")),
            ));
        }
        ChatCompletions::from_endpoint(&self.config.endpoint, &self.config.model.id).map_err(
            |error| {
                Fail::new(
                    format!("the provider could not be set up: {error}"),
                    format!(
                        "check `providers.{}.api_key_env` and the variable it names",
                        self.config.model.provider
                    ),
                )
            },
        )
    }

    /// The executor `sandbox.mode` names, and a shell over it.
    ///
    /// `workspace` is the root commands run in, and `session` is the stored one
    /// when there is one, which on a resume is not this process's: its `outputs/`
    /// takes the full text of a truncated result and its `run/` takes what a
    /// command that outlives this process has to be found by.
    pub(crate) fn shell(
        &self,
        workspace: &Path,
        session: Option<&servo_core::OpenSession>,
        extra_env: &[(String, String)],
    ) -> Result<Shell, Fail> {
        let mode = &self.config.sandbox.mode;
        if mode != DEFAULT_SANDBOX_MODE {
            return Err(Fail::new(
                format!("this build has no executor for `{mode}`"),
                format!("use `{DEFAULT_SANDBOX_MODE}` until the next sandbox lands"),
            ));
        }
        let mut settings = ShellSettings::from_config(&self.config, workspace);
        settings.outputs_dir = session.map(servo_core::OpenSession::outputs_dir);
        settings.guard_dir = session.map(servo_core::OpenSession::run_dir);
        // `$SESSION` is the directory those two live in: a result names a spilled
        // file through it, so the model reads `$SESSION/outputs/bash-1.txt`.
        settings.session_dir = session.map(|open| open.dir().to_path_buf());
        // What a plugin command needs to be reachable from inside a `bash` call:
        // the shim directory's place on `PATH`, the socket, and its token.
        settings.extra_env.extend(extra_env.iter().cloned());
        Ok(Shell::new(
            std::sync::Arc::new(LocalExecutor::new()),
            settings,
        ))
    }
}

/// A shell with nothing but the executor and the session's guard directory.
///
/// This is what a resume settles a killed servo's commands with, and it is built
/// from the `run/` directory alone, so it needs neither a config that loaded nor
/// an index or log that could be read. The rest of [`ShellSettings`] describes how
/// a command runs, which a reconcile never does: it only reads the records under
/// `run/` and stops the groups they name. The local executor settles them because
/// it is the only one this build has, and a record belongs to the executor that
/// wrote it, so a second one is chosen from the record rather than from a config
/// this cannot read.
pub(crate) fn reconcile_shell(run_dir: &Path) -> Shell {
    let mut settings = ShellSettings::new(run_dir.parent().unwrap_or(run_dir));
    settings.guard_dir = Some(run_dir.to_path_buf());
    Shell::new(std::sync::Arc::new(LocalExecutor::new()), settings)
}

/// The soft budget's own warning, or the one `Prompt` does not raise for the
/// base contribution: nothing else checks it, and it is the one that grows with
/// edits to `servo-core`.
pub(crate) fn budget_warning(prompt: &Prompt) -> Option<String> {
    prompt.budget_warning().or_else(|| {
        let over_base = prompt.base_tokens() > servo_core::BASE_PROMPT_MAX_TOKENS;
        over_base.then(|| {
            format!(
                "{CORE_BASE} is {} tokens, over its {} token budget",
                prompt.base_tokens(),
                servo_core::BASE_PROMPT_MAX_TOKENS
            )
        })
    })
}

fn fail_plugin(error: PluginError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

fn fail_from(error: ConfigError) -> Fail {
    let problem = match error.source() {
        Some(source) => format!("{source} {}", error.problem()),
        None => error.problem().to_owned(),
    };
    Fail::new(problem, error.hint())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const USER_CONFIG: &str = r#"{
        "model": "openai/gpt-5",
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
        let dir = tree(&[(".servo.json", r#"{"tui": {"commands": "output"}}"#)]);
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
    fn the_builds_plugins_are_recorded_in_order() {
        let dir = tree(&[("home/config.json", USER_CONFIG)]);
        let prepared =
            prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None).expect("loads");
        let refs = prepared.plugins.refs();
        let ids: Vec<&str> = refs.iter().map(|plugin| plugin.id.as_str()).collect();
        // A `fixtures` build appends the test plugin after these two, which is
        // what "in load order" means: the list decides, not `Manifest::priority`.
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
    fn a_configured_plugin_this_build_lacks_stops_startup() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".servo.json", r#"{"plugin": {"jobs": {"tail": 50}}}"#),
        ]);
        let fail = prepare_from(sources_in(dir.path(), "."), Some("openai/gpt-5"), None)
            .expect_err("a block naming no plugin is an error");
        assert!(
            fail.to_string()
                .contains("no plugin in this build is named `jobs`"),
            "{fail}"
        );
    }

    #[test]
    fn a_required_plugin_cannot_be_disabled_in_the_config() {
        // `disabled` is user-only: a project layer may not turn off what the
        // person running servo chose to install.
        let dir = tree(&[(
            "home/config.json",
            r#"{
                "model": "openai/gpt-5",
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    }
                },
                "plugin": {"headless": {"disabled": true}}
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
}
