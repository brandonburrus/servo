//! The one place the pieces are assembled: config, prompt, provider, shell.
//!
//! Both the headless run and `inspect` start here, so the prompt a person
//! prints is the prompt a session sends.

use std::path::{Path, PathBuf};

use servo_core::{
    AVAILABLE_APIS, CORE_BASE, ChatCompletions, Config, ConfigError, DEFAULT_SANDBOX_MODE,
    LocalExecutor, Prompt, Shell, ShellSettings, Sources, load, load_prompt_config, render, today,
};
use servo_protocol::PromptEnv;

use crate::args::Fail;

/// Everything a surface needs before it makes a session.
#[derive(Debug)]
pub(crate) struct Prepared {
    pub config: Config,
    pub cwd: PathBuf,
}

/// Read the config layers and resolve the model.
///
/// The prompt waits: a resumed session renders it for the directory it was
/// stored in, which is not always the one this process was started in.
pub(crate) fn prepare(model: Option<&str>) -> Result<Prepared, Fail> {
    let sources = Sources::from_process().map_err(fail_from)?;
    let config = load(&sources, model).map_err(fail_from)?;
    Ok(Prepared {
        config,
        cwd: sources.cwd,
    })
}

/// The prompt alone, which needs no model: `inspect` has to answer on a machine
/// that has not been pointed at an endpoint yet.
pub(crate) fn render_prompt() -> Result<Prompt, Fail> {
    let sources = Sources::from_process().map_err(fail_from)?;
    let config = load_prompt_config(&sources).map_err(fail_from)?;
    Ok(render_for(
        &sources.cwd.to_string_lossy(),
        config.soft_budget_tokens,
    ))
}

fn render_for(cwd: &str, soft_budget_tokens: u64) -> Prompt {
    let env = PromptEnv::new(std::env::consts::OS, std::env::consts::ARCH, cwd, today());
    // M0 installs no commands: the index section is omitted entirely until a
    // plugin contributes one.
    render(&env, &[], soft_budget_tokens)
}

impl Prepared {
    /// The prompt, rendered for a workspace other than this process's.
    ///
    /// A resumed session keeps the directory it was started in, so the prompt it
    /// gets back describes that directory and not wherever the resume was typed.
    pub(crate) fn prompt_for(&self, cwd: &str) -> Prompt {
        render_for(cwd, self.config.prompt.soft_budget_tokens)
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
    /// `workspace` is the root commands run in and `outputs` is where a
    /// truncated result's full text is saved; both come from the session, which
    /// on a resume is the stored one rather than this process's.
    pub(crate) fn shell(&self, workspace: &Path, outputs: Option<PathBuf>) -> Result<Shell, Fail> {
        let mode = &self.config.sandbox.mode;
        if mode != DEFAULT_SANDBOX_MODE {
            return Err(Fail::new(
                format!("this build has no executor for `{mode}`"),
                format!("use `{DEFAULT_SANDBOX_MODE}` until the next sandbox lands"),
            ));
        }
        let mut settings = ShellSettings::from_config(&self.config, workspace);
        settings.outputs_dir = outputs;
        Ok(Shell::new(
            std::sync::Arc::new(LocalExecutor::new()),
            settings,
        ))
    }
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

fn fail_from(error: ConfigError) -> Fail {
    let problem = match error.source() {
        Some(source) => format!("{source} {}", error.problem()),
        None => error.problem().to_owned(),
    };
    Fail::new(problem, error.hint())
}
