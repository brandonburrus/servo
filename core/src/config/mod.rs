//! Layered JSON configuration, and the model string resolved against it.
//!
//! Layers, lowest first: the user file, every project `.servo.json` from the
//! repository root down to the working directory, the `SERVO_*` overrides, the
//! `-c key=value` overrides, and the dedicated flags such as `-m`. Objects merge key by key; scalars and arrays replace. What a
//! user file or `-c` sets under `experimental` is applied within its own layer, below that
//! layer's root. The full rules are in `spec/tech/config.md`.
//!
//! Two decisions are load-bearing and worth stating here:
//!
//! - **A project file cannot choose where the key goes.** `providers.*.base_url`,
//!   `providers.*.api_key_env`, `providers.*.api_key_secret`, `providers.*.api`,
//!   `providers.*.headers`, `sandbox.*`,
//!   `plugin.*.disabled`, `bash.env_strip`, and `telemetry.*` come only from user
//!   config, environment, or flags. A cloned repository could otherwise redirect the
//!   API key, send a header of its choosing, or weaken the sandbox.
//! - **Nothing fails late.** Every check runs here, at startup, so a missing key or
//!   an unset variable never turns into a failure on the first request.

mod apply;
mod backup;
mod diagnose;
mod edit;
mod entries;
mod env;
mod error;
mod experimental;
mod extract;
mod facts;
mod files;
mod keys;
mod listings;
mod load;
mod loaded;
mod model;
mod models_dev;
mod names;
mod narrow;
mod packages;
mod permissions;
mod presets;
mod request;
mod resolved;
mod rows;
mod schema;
mod settings;
pub(crate) mod source;
mod theme;
mod types;
mod write;

pub(crate) use error::path_name;
pub(crate) use extract::PLUGIN_LAYERS_KEY;
pub(crate) use schema::{CORE_ROOTS, is_reserved_root};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    CacheRates, CacheTtl, CommandGlob, CommandLevel, Dialect, EditingMode, EndpointSecrets,
    FileRule, HostPort, KeyNames, Logo, NetworkMode, NetworkPolicy, Notifications, PermissionMode,
    PermissionModeSource, PermissionVerdict, PriceCatalog, PriceTable, Pricing, PromptLights,
    ReasoningEcho, ReasoningEffort, ReviewContext, Rows, SubmitWhileRunning, SystemRole,
    ThinkingVerbosity, TranscriptVerbosity, redacted_url,
};

use crate::trust::{
    KnownFiles, PendingSearch, ProjectContent, ProjectRoot, ProjectTrust, ProjectWalk, RunTrust,
    SLOW_SEARCH, TrustError, TrustReview, TrustStore,
};
use files::Origins;
pub use files::{ConfigEdit, parse_jsonc};
use servo_agent_sdk::{ApprovalPolicy, ConfigScope, SettingChange, SettingEdit, SettingEditReport};

pub use apply::applies;
pub use backup::{BackupSwitch, Backups};
pub use diagnose::{
    ConfigDiagnosis, ConfigDiagnosisSettings, ConfigLayerDiagnosis, ConfigLayerState,
    ProviderDiagnosis, RoleDiagnosis, diagnose,
};
pub use error::{ConfigError, ProjectTrustGate};
pub use experimental::{PluginsCheck, written_key};
pub use facts::KnownFacts;
pub(crate) use facts::published;
pub(crate) use files::{canonical_parent, servo_home};
pub use keys::{display as key_text, parse_value};
pub(crate) use listings::Rejections;
pub use listings::{ModelListing, ModelListings};
pub use loaded::LoadedConfig;
pub use model::ResolvedModel;
pub use models_dev::{
    CatalogProvider, DEFAULT_URL as MODELS_DEV_URL, MAX_AGE as MODELS_DEV_MAX_AGE, ModelCatalog,
    ModelFacts, URL_VARIABLE as MODELS_DEV_URL_VARIABLE, refresh as refresh_models_dev,
};
pub use packages::{
    change_package, forget_package, grant_to_package, load_packages_config, packages_key,
    set_package_disabled,
};
pub(crate) use presets::by_glob;
pub use presets::{PRESETS, Preset};
pub use request::{RequestKnobs, RequestParam, ResponseFormat, ToolChoice};
pub use resolved::{LayerRule, ResolvedSetting, resolved_value};
pub use schema::{KeyOwner, config_json_schema, locate as locate_key};
pub use settings::settings;
pub use source::FactSource;
pub use theme::{list_themes, load_theme};

/// Where the JSON Schema of a config file is published (ADR-0077).
const SCHEMA_URL: &str = "https://getservo.dev/config.json";

/// What a config file Servo creates holds before its first setting: the line naming
/// the schema an editor checks it against.
pub(crate) const NEW_CONFIG_FILE: &str =
    "{\n  \"$schema\": \"https://getservo.dev/config.json\"\n}\n";

pub use edit::*;
pub use entries::{
    NewProvider, add_provider, check_provider_name, remove_provider, save_plugin_settings,
    set_default_model, set_provider_key,
};
pub use load::*;
use narrow::*;
use rows::narrow_project_rows;
pub use types::*;

#[cfg(test)]
mod capability_tests;

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod reviewer_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod user_only_tests;
