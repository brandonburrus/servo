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
//! what came back. The contributions themselves arrive with the milestone that
//! needs them; the ones here are what the headless skeleton runs on, because the
//! loop cannot make a model call without a [`Provider`], cannot run `bash` without
//! an [`Executor`], and cannot start a session without a system prompt.

mod command;
mod error;
mod executor;
mod manifest;
mod plugin;
mod prompt;
mod provider;

pub use command::{Command, CommandIo, CommandSpec, Invocation};
pub use error::{Error, Result};
pub use executor::{
    ExecChild, Executor, ExecutorInfo, ExitStatus, Reaped, Signal, SpawnSpec, Stdin,
};
pub use manifest::{API_VERSION, Manifest};
pub use plugin::{
    Contributions, Plugin, PluginConfig, RegisteredCommand, RegisteredPrompt, Registry,
};
pub use prompt::PromptContribution;
pub use provider::Provider;
