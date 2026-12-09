//! In-process test doubles for the harness: a scriptable model provider, a fake
//! executor that never spawns a real process, and helpers to build and fold a
//! session's event log.
//!
//! Unit tests that only need a deterministic provider belong here rather than in
//! `servo-e2e`, which pays for a real process and a real filesystem.
