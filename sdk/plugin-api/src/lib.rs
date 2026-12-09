//! The interface a servo plugin is written against: the `Plugin` contract, the
//! registry a plugin registers into, and the contribution traits for commands,
//! hooks, providers, executors, and frontends.
//!
//! Like `servo-protocol`, this crate is MIT so third-party plugins can depend on
//! it freely (see `spec/adr/0006-license-split.md`). The contract is specified in
//! `spec/tech/plugin-system.md`.
//!
//! This crate only declares the seams. The command, hook, and frontend
//! contributions arrive with the milestone that needs them; the two here are what
//! the headless skeleton runs on, because the loop cannot make a model call
//! without a [`Provider`] and cannot run `bash` without an [`Executor`].

mod error;
mod executor;
mod provider;

pub use error::{Error, Result};
pub use executor::{ExecChild, Executor, ExecutorInfo, ExitStatus, Signal, SpawnSpec, Stdin};
pub use provider::Provider;
