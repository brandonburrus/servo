//! Which machine a setting is written on.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use servo_agent_core::parse_config_value;
use servo_agent_plugin_sdk::protocol::rpc::{ListSettings, SetSetting, UnsetSetting};
use servo_agent_plugin_sdk::{
    ConfigAdmin, ConfigChange, ConfigEntry, ConfigSetting, Result, SessionHandle, Theme,
    ThemeAdmin, ThemeList,
};

use super::link::Connection;
use crate::manager::Manager;

/// The settings of a terminal that shows another machine: how it looks is set on this one, and
/// what its sessions do on the other.
pub(super) struct Settings {
    machine: Arc<Connection>,
    here: Arc<Manager>,
}

impl Settings {
    pub(super) fn new(machine: Arc<Connection>, here: Arc<Manager>) -> Self {
        Self { machine, here }
    }

    async fn theirs(&self) -> Result<Vec<ConfigSetting>> {
        let link = self.machine.now();
        Ok(link.call(&ListSettings::default()).await?.settings)
    }
}

/// Whether `key` is about the terminal itself.
pub(super) fn is_of_the_terminal(key: &str) -> bool {
    let first = key.split(['.', '[']).next().unwrap_or(key);
    matches!(first, "tui" | "theme")
}

#[async_trait]
impl ThemeAdmin for Settings {
    async fn themes(&self) -> Result<ThemeList> {
        self.here.themes().await
    }

    async fn theme(&self, name: &str) -> Result<Theme> {
        self.here.theme(name).await
    }
}

#[async_trait]
impl ConfigAdmin for Settings {
    /// Nothing that a terminal has for another machine lists settings by where they are from.
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        self.here.config_list().await
    }

    async fn config_settings(&self, _: &Arc<dyn SessionHandle>) -> Result<Vec<ConfigSetting>> {
        self.theirs().await
    }

    async fn config_get(&self, key: &str) -> Result<Option<Value>> {
        if is_of_the_terminal(key) {
            return self.here.config_get(key).await;
        }
        let mut theirs = self.theirs().await?.into_iter();
        Ok(theirs
            .find(|setting| setting.key == key)
            .and_then(|setting| setting.set))
    }

    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
        if is_of_the_terminal(key) {
            return self.here.config_set(key, value).await;
        }
        let asked = SetSetting::new(key, parse_config_value(value));
        self.machine.now().call(&asked).await
    }

    async fn config_unset(&self, key: &str) -> Result<ConfigChange> {
        if is_of_the_terminal(key) {
            return self.here.config_unset(key).await;
        }
        self.machine.now().call(&UnsetSetting::new(key)).await
    }

    /// What a session there makes of the change it sees to itself.
    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.config_set(key, value).await
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        self.config_unset(key).await
    }
}
