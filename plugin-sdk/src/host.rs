//! Host-only construction and session-state APIs.
//!
//! The host builds registries, host contexts, plugin configs, service slots, and
//! hook session state. A plugin receives values of these types, but never builds
//! or mutates them, so plugins depend on `servo-agent-plugin-sdk` without the `host`
//! feature. The host-only methods are compiled only with that feature.

pub use crate::hooks::SessionState;
pub use crate::plugin::{BuildInfo, HostContext, PluginConfig, Registry};
pub use crate::secrets::SecretsSlot;
pub use crate::service::ServiceSlot;
