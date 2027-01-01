//! When a change to one key reaches a running `servo`.
//!
//! Each entry of the key tree (`schema.rs`) states its timing, following where
//! the key is read, so the answer a write prints is what will actually happen:
//!
//! - **After `/reload`.** The reload refresher (`cli/src/assemble.rs`) loads the
//!   config again and rebuilds the provider and its endpoint, the executor
//!   (`sandbox`), the shell (`bash`), the prompt and its budget warning, every
//!   plugin with its settings and hook timeouts, the providers the model roles
//!   resolve through, and the headless approval policy.
//! - **Next session.** The session's own model is kept across a reload (`/model`
//!   changes it), the terminal surface reads its presentation keys when it opens
//!   or switches to a session, and logging and trace content follow the config
//!   each session is created or resumed with.
//! - **Restart.** The trace exporter is one per process, the trust question is
//!   asked once at startup, and `experimental` as a whole can hold either. A root
//!   nothing reads is placed here too, and a key the tree does not name takes the timing of the
//!   block above it, so the answer can be late but never early.
//!
//! The terminal frontend is the one plugin that owns a surface, so `tui.disabled`
//! takes effect in the next session, as `/plugin` reports it.

use servo_agent_plugin_sdk::ConfigApply;

use super::experimental::ROOT;
use super::schema::deepest;

/// When a change to `key`, or to anything under it, reaches a running `servo`.
///
/// For a key that names a block, it is the latest of the keys the block holds:
/// setting `telemetry` can move the exporter, so it waits for a restart.
#[must_use]
pub fn applies(key: &[String]) -> ConfigApply {
    // A setting under `experimental` is read when the one it stands for is.
    if let [root, rest @ ..] = key
        && root == ROOT
        && !rest.is_empty()
    {
        return applies(rest);
    }
    deepest(key).map_or(ConfigApply::Restart, |entry| entry.applies)
}

#[cfg(test)]
mod tests;
