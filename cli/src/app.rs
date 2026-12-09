//! The one place the pieces are assembled: config, prompt, provider, shell.
//!
//! Both the headless run and `inspect` start here, so the prompt a person
//! prints is the prompt a session sends.

use std::path::PathBuf;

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
    pub prompt: Prompt,
    pub cwd: PathBuf,
}

/// Read the config layers, resolve the model, and render the prompt.
pub(crate) fn prepare(model: Option<&str>) -> Result<Prepared, Fail> {
    let sources = Sources::from_process().map_err(fail_from)?;
    let config = load(&sources, model).map_err(fail_from)?;
    let prompt = render_for(&sources, config.prompt.soft_budget_tokens);
    Ok(Prepared {
        config,
        prompt,
        cwd: sources.cwd,
    })
}

/// The prompt alone, which needs no model: `inspect` has to answer on a machine
/// that has not been pointed at an endpoint yet.
pub(crate) fn render_prompt() -> Result<Prompt, Fail> {
    let sources = Sources::from_process().map_err(fail_from)?;
    let config = load_prompt_config(&sources).map_err(fail_from)?;
    Ok(render_for(&sources, config.soft_budget_tokens))
}

fn render_for(sources: &Sources, soft_budget_tokens: u64) -> Prompt {
    let env = PromptEnv::new(
        std::env::consts::OS,
        std::env::consts::ARCH,
        sources.cwd.to_string_lossy(),
        today(),
    );
    // M0 installs no commands: the index section is omitted entirely until a
    // plugin contributes one.
    render(&env, &[], soft_budget_tokens)
}

impl Prepared {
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
    pub(crate) fn shell(&self) -> Result<Shell, Fail> {
        let mode = &self.config.sandbox.mode;
        if mode != DEFAULT_SANDBOX_MODE {
            return Err(Fail::new(
                format!("this build has no executor for `{mode}`"),
                format!("use `{DEFAULT_SANDBOX_MODE}` until the next sandbox lands"),
            ));
        }
        Ok(Shell::new(
            std::sync::Arc::new(LocalExecutor::new()),
            ShellSettings::from_config(&self.config, &self.cwd),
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
