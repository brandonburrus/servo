//! The plugin contract: what a plugin is, and the registry it registers into.

use std::fmt;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::manifest::Manifest;
use crate::prompt::PromptContribution;
use crate::{Error, Result};

/// One compiled-in plugin.
///
/// The host calls [`register`](Plugin::register) once per process, before any
/// session exists, and never again: what a plugin contributes is fixed for the
/// life of the process (see [`Registry`]). A plugin that needs per-session state
/// keeps it in a session context keyed by its id, not by registering later.
pub trait Plugin: Send + Sync + 'static {
    /// Identity, version, and contribution priority.
    fn manifest(&self) -> Manifest;

    /// Add this plugin's contributions.
    ///
    /// Called in the order the build lists its plugins. An `Err` here stops startup
    /// and names the plugin, because a plugin that cannot register is a build
    /// problem, not something a session can work around.
    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()>;
}

/// The `plugin.<id>` object from config, handed to the plugin that owns the id.
///
/// Core reserves its own keys inside that object (`disabled`, `hook_timeout_s`)
/// and removes them before this is built, so everything here is the plugin's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginConfig {
    settings: Map<String, Value>,
}

impl PluginConfig {
    /// Wrap the settings a config layer provided for one plugin.
    #[must_use]
    pub fn new(settings: Map<String, Value>) -> Self {
        Self { settings }
    }

    /// Everything configured for the plugin, as written.
    #[must_use]
    pub fn settings(&self) -> &Map<String, Value> {
        &self.settings
    }

    /// The settings as the plugin's own type.
    ///
    /// Absent settings parse as `T::default()`, which is what makes a plugin
    /// usable with no configuration at all. A key the plugin does not understand is
    /// an error: a typo in a settings block should not be silently ignored any more
    /// than a typo anywhere else in the config.
    pub fn parse<T: DeserializeOwned + Default>(&self) -> Result<T> {
        if self.settings.is_empty() {
            return Ok(T::default());
        }
        serde_json::from_value(Value::Object(self.settings.clone()))
            .map_err(|error| Error::Invalid(format!("plugin settings: {error}")))
    }

    /// Reject any settings at all, for a plugin that reads none.
    ///
    /// A plugin with no settings still owns its block, so a key here is a key it
    /// never asked for. Silently ignoring it is how `plugin.core.disabeld` becomes a
    /// typo that looks like it worked.
    pub fn expect_no_settings(&self) -> Result<()> {
        if self.settings.is_empty() {
            return Ok(());
        }
        let keys: Vec<&str> = self.settings.keys().map(String::as_str).collect();
        Err(Error::Invalid(format!(
            "plugin settings: this plugin takes none, but was given `{}`",
            keys.join("`, `")
        )))
    }
}

/// The collector one plugin registers its contributions into.
///
/// One is created per plugin, for the length of one [`Plugin::register`] call. Each
/// contribution is tagged with [`plugin_id`](Registry::plugin_id) as it is added, so
/// the host can attribute a prompt block or a command to the plugin that added it
/// without the contribution having to know.
///
/// The registry is consumed when `register` returns. Nothing a plugin adds reaches
/// a session any other way, which is what "the registry is frozen after
/// registration" means in practice.
#[derive(Debug)]
pub struct Registry {
    plugin: String,
    contributions: Contributions,
}

impl Registry {
    /// A registry for one plugin, named by its manifest id.
    #[must_use]
    pub fn new(plugin: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
            contributions: Contributions::default(),
        }
    }

    /// The id of the plugin registering, for a contribution that wants to know.
    #[must_use]
    pub fn plugin_id(&self) -> &str {
        &self.plugin
    }

    /// Add a block to the system prompt.
    pub fn prompt(&mut self, contribution: Arc<dyn PromptContribution>) {
        self.contributions.prompts.push(RegisteredPrompt {
            plugin: self.plugin.clone(),
            contribution,
        });
    }

    /// What was registered, for the host to freeze.
    #[must_use]
    pub fn into_contributions(self) -> Contributions {
        self.contributions
    }
}

/// Everything the enabled plugins registered, tagged and ordered.
///
/// `Default` is the empty set: a build with no optional plugins, or one where every
/// plugin was disabled. Order is static list order, then registration order within a
/// plugin, so the same build and config always produce the same set.
#[derive(Debug, Default)]
pub struct Contributions {
    prompts: Vec<RegisteredPrompt>,
}

impl Contributions {
    /// Fold one plugin's registry into the set, keeping its tags.
    pub fn add(&mut self, registry: Registry) {
        let Contributions { prompts } = registry.contributions;
        self.prompts.extend(prompts);
    }

    /// Every prompt block, in the order the plugins registered them.
    #[must_use]
    pub fn prompts(&self) -> &[RegisteredPrompt] {
        &self.prompts
    }
}

/// A [`PromptContribution`] and the plugin that registered it.
pub struct RegisteredPrompt {
    plugin: String,
    contribution: Arc<dyn PromptContribution>,
}

impl RegisteredPrompt {
    /// The id of the plugin that added this block.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The block itself.
    #[must_use]
    pub fn contribution(&self) -> &dyn PromptContribution {
        self.contribution.as_ref()
    }
}

impl fmt::Debug for RegisteredPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The block's text can be long and is already in the prompt and the log;
        // what a debug dump needs is whose it is.
        f.debug_struct("RegisteredPrompt")
            .field("plugin", &self.plugin)
            .field("order", &self.contribution.order())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use servo_protocol::PromptEnv;

    struct Fixed {
        order: i32,
        text: String,
    }

    impl PromptContribution for Fixed {
        fn order(&self) -> i32 {
            self.order
        }

        fn render(&self, _: &PromptEnv) -> Option<String> {
            Some(self.text.clone())
        }
    }

    fn block(order: i32, text: &str) -> Arc<dyn PromptContribution> {
        Arc::new(Fixed {
            order,
            text: text.to_owned(),
        })
    }

    #[derive(Debug, Default, Deserialize, PartialEq, Eq)]
    #[serde(default, deny_unknown_fields)]
    struct Settings {
        root: String,
        watchers: u32,
    }

    #[test]
    fn absent_settings_parse_as_the_default() {
        let config = PluginConfig::default();
        assert_eq!(config.parse::<Settings>().unwrap(), Settings::default());
    }

    #[test]
    fn settings_parse_into_the_plugins_own_type() {
        let config = PluginConfig::new(
            serde_json::json!({ "root": "/repo", "watchers": 2 })
                .as_object()
                .cloned()
                .unwrap(),
        );
        assert_eq!(
            config.parse::<Settings>().unwrap(),
            Settings {
                root: "/repo".to_owned(),
                watchers: 2
            }
        );
    }

    #[test]
    fn a_key_the_plugin_does_not_know_is_refused() {
        let config = PluginConfig::new(
            serde_json::json!({ "root": "/repo", "watcher": 2 })
                .as_object()
                .cloned()
                .unwrap(),
        );
        let error = config.parse::<Settings>().unwrap_err();
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("watcher")),
            "{error}"
        );
    }

    #[test]
    fn the_host_reads_the_tags_it_adds() {
        let mut first = Registry::new("core");
        first.prompt(block(0, "base"));
        let mut second = Registry::new("agents-md");
        second.prompt(block(150, "agents"));
        second.prompt(block(200, "skills"));

        let mut contributions = Contributions::default();
        contributions.add(first);
        contributions.add(second);

        let tags: Vec<&str> = contributions
            .prompts()
            .iter()
            .map(RegisteredPrompt::plugin)
            .collect();
        assert_eq!(tags, ["core", "agents-md", "agents-md"]);
        let orders: Vec<i32> = contributions
            .prompts()
            .iter()
            .map(|prompt| prompt.contribution().order())
            .collect();
        assert_eq!(orders, [0, 150, 200], "registration order is kept");
    }

    #[test]
    fn a_registry_names_the_plugin_registering_into_it() {
        let mut registry = Registry::new("jobs");
        assert_eq!(registry.plugin_id(), "jobs");
        registry.prompt(block(100, "index"));
        assert_eq!(registry.into_contributions().prompts().len(), 1);
    }

    #[test]
    fn the_empty_set_is_the_default() {
        assert!(Contributions::default().prompts().is_empty());
    }
}
