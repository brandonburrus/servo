//! Support code for the end-to-end suite: spawning `servo` in a scratch
//! directory, replaying a scripted model over HTTP, and snapshotting the session
//! log that comes back.
//!
//! The scenarios themselves live in `tests/` as Rust tests and in `scenarios/` as
//! the YAML descriptions of what each one exercises.
