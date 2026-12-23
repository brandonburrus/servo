//! Support code for the end-to-end suite: spawning `servo` in a scratch
//! directory, replaying a scripted model over HTTP, and snapshotting the session
//! log that comes back.
//!
//! The scenarios themselves live in `tests/` as Rust tests and in `scenarios/` as
//! the YAML descriptions of what each one exercises. The unit tests already run
//! the loop against a scripted provider in process; these tests are for what only
//! a process can show — how a signal lands, what a real child shell does, and
//! whether the events a run emits are the ones the spec promises.
//!
//! The `common` module holds the drivers (process runner, mock server, screen
//! reader), compiled once into this library and shared by every integration test.

#![cfg(unix)]

pub mod common;
