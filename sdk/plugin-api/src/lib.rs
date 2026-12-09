//! The interface a servo plugin is written against: the `Plugin` contract, the
//! registry a plugin registers into, and the contribution traits for commands,
//! hooks, providers, executors, and frontends.
//!
//! Like `servo-protocol`, this crate is MIT so third-party plugins can depend on
//! it freely (see `spec/adr/0006-license-split.md`). The contract is specified in
//! `spec/tech/plugin-system.md`; nothing is implemented yet.
