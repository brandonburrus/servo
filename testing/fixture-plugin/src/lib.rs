//! A plugin that exists to be installed by the tests.
//!
//! The reference plugin used to ship as `plugins/hello`, which meant every build
//! carried a plugin no product used. This one is behind the `servo-cli`
//! `fixtures` feature instead: the end-to-end suite installs it so a hosted
//! command can be invoked for real, and no released binary does.

// The registry seam lands in the next slice; until then this crate is the
// workspace member that keeps `task deps:rule` honest about it.
