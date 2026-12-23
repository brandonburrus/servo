//! Support code shared by the scenario drivers: spawn `servo` in a scratch
//! directory, replay a scripted model over HTTP, and check what the run left
//! behind.
//!
//! This lives in the library rather than beside the tests because integration
//! tests link the library without its dev-dependencies, so compiling the drivers
//! into each test binary duplicated them fourteen times.

pub mod agents;
pub mod harness;
pub mod mock;
pub mod scenario;
pub mod screen;

pub use harness::run;
