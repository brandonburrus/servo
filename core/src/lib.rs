//! The servo agent harness: the fixed loop, sessions, the command runtime, the
//! system prompt, and the built-in OpenAI-compatible provider and local executor.
//!
//! Nothing in this crate knows about a frontend. Surfaces (the terminal app, the
//! future desktop app, the headless `run` subcommand) drive a session through a
//! single handle, which is the only entry point the harness exposes.
//!
//! The design lives in `spec/tech-spec.md`; this crate holds the module layout,
//! the configuration loader, and the system prompt builder so far.

mod config;
mod prompt;

pub use config::{
    AVAILABLE_APIS, AVAILABLE_SANDBOX_MODES, BashConfig, Config, ConfigError, DEFAULT_API,
    DEFAULT_SANDBOX_MODE, Endpoint, PromptConfig, ProviderConfig, ResolvedModel, SandboxConfig,
    Sources, load,
};
pub use prompt::{
    BASE_PROMPT_MAX_TOKENS, CORE_BASE, CORE_INDEX, IndexEntry, Prompt, SOFT_BUDGET_TOKENS, Size,
    estimate_tokens, render,
};
