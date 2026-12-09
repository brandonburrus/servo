//! Wire types for every boundary servo speaks across: dispatcher JSON-RPC
//! requests and replies, command contributions, the session event log, and the
//! `serve` protocol a desktop frontend drives.
//!
//! This crate is MIT so plugin authors can vendor it without inheriting the
//! harness license (see `spec/adr/0006-license-split.md`). Schemas live in
//! `spec/tech/protocols.md`; nothing is implemented yet.
