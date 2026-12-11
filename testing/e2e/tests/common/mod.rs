//! Support code shared by the scenario drivers: spawn `servo` in a scratch
//! directory, replay a scripted model over HTTP, and check what the run left
//! behind.
//!
//! Integration tests link the library *without* the crate's dev-dependencies, so
//! this lives beside the tests rather than in `src/`. Each test file that needs it
//! declares `mod common;`, which is why unused helpers are allowed here.

// A test binary has no public surface to export, so everything here is
// `unreachable_pub` by construction.
#![allow(dead_code, unreachable_pub)]

pub mod harness;
pub mod mock;
pub mod scenario;
pub mod screen;

pub use harness::run;
