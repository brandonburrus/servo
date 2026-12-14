//! The interface a servo plugin is written against: the `Plugin` contract, the
//! registry a plugin registers into, and the contribution traits for commands,
//! hooks, providers, executors, and frontends.
//!
//! Like `servo-protocol`, this crate is MIT so third-party plugins can depend on
//! it freely (see `spec/adr/0006-license-split.md`). The contract is specified in
//! `spec/tech/plugin-system.md`.
//!
//! This crate only declares the seams. A plugin states who it is in a [`Manifest`],
//! registers through [`Plugin::register`] into a [`Registry`], and the host freezes
//! what came back. The contributions here are the ones a session can run on today:
//! the loop cannot make a model call without a [`Provider`], cannot run `bash`
//! without an [`Executor`], cannot start a session without a system prompt, and
//! cannot be observed or interrupted mid-turn except through a [`Hook`].
//!
//! A person reaches all of that through a [`Frontend`], which opens a session
//! through a [`SessionManager`], drives it through its [`SessionHandle`], and routes
//! the `/name` lines typed at it to the [`SlashCommand`]s the build registered.

mod command;
mod error;
mod executor;
mod frontend;
mod hooks;
mod manager;
mod manifest;
mod plugin;
mod prompt;
mod provider;
mod session;

pub use command::{Command, CommandIo, CommandSpec, Invocation};
pub use error::{Error, Result};
pub use executor::{
    ExecChild, Executor, ExecutorInfo, ExitStatus, Reaped, Signal, SpawnSpec, Stdin,
};
pub use frontend::{
    CommandDoc, CommandLevel, Frontend, FrontendServices, FrontendStart, PickItem, SlashCommand,
};
pub use hooks::{
    BashCall, BashOutput, EndReason, Hook, HookEvent, HookOutcome, RegisteredHook, SessionCtx,
    SessionState,
};
pub use manager::{
    CreateOpts, ListFilter, Listing, Opened, ResumeOpts, ResumeTarget, SessionManager,
};
pub use manifest::{API_VERSION, Manifest};
pub use plugin::{
    Contributions, Plugin, PluginConfig, RegisteredCommand, RegisteredFrontend, RegisteredPrompt,
    RegisteredSlashCommand, Registry,
};
pub use prompt::PromptContribution;
pub use provider::Provider;
pub use session::{
    ChildSpec, CommandFilter, DEFAULT_MAX_DEPTH, EventStream, ModelInfo, SessionHandle, Spawned,
    StreamItem, TurnOutcome,
};
