//! Who writes what belongs to a project's trust: its config, its agents and its skills.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandHook, ConfigAdmin, ConfigDraft, Error, Result, SessionHandle, StricterRule,
};

/// Writes files that the trust in a project rests on, so that it stays trusted. Only for what
/// the owner asked for.
#[async_trait]
pub trait ProjectConfig: Send + Sync {
    /// What `rule` would change. `None` when it holds already.
    async fn draft_rule(&self, rule: &StricterRule) -> Result<Option<ConfigDraft>>;

    /// Write `rule` when that changes exactly what `draft` says, and say whether it did.
    async fn add_rule(&self, rule: &StricterRule, draft: &ConfigDraft) -> Result<bool>;

    /// What `hook` would change. `None` when it is there.
    async fn draft_hook(&self, hook: &CommandHook) -> Result<Option<ConfigDraft>>;

    /// Write `hook` as [`add_rule`](Self::add_rule) does a rule.
    async fn add_hook(&self, hook: &CommandHook, draft: &ConfigDraft) -> Result<bool>;

    /// Change the agent definition or the `SKILL.md` at `file` from `old` to `new`, and say
    /// whether it was as `old` says.
    async fn write_part(&self, file: &Path, old: Option<&str>, new: &str) -> Result<bool>;

    /// Put back what one of these files said, where `None` is no file, when it still says
    /// `now`.
    async fn restore(&self, file: &Path, now: &str, was: Option<&str>) -> Result<bool>;
}

/// The project of a session, by what its host offers.
pub(crate) struct OfSession {
    pub(crate) config: Arc<dyn ConfigAdmin>,
    pub(crate) session: Arc<dyn SessionHandle>,
}

#[async_trait]
impl ProjectConfig for OfSession {
    async fn draft_rule(&self, rule: &StricterRule) -> Result<Option<ConfigDraft>> {
        self.config.draft_project_rule(&self.session, rule).await
    }

    async fn add_rule(&self, rule: &StricterRule, draft: &ConfigDraft) -> Result<bool> {
        let added = self.config.add_project_rule(&self.session, rule, draft);
        added.await
    }

    async fn draft_hook(&self, hook: &CommandHook) -> Result<Option<ConfigDraft>> {
        self.config.draft_project_hook(&self.session, hook).await
    }

    async fn add_hook(&self, hook: &CommandHook, draft: &ConfigDraft) -> Result<bool> {
        let added = self.config.add_project_hook(&self.session, hook, draft);
        added.await
    }

    async fn write_part(&self, file: &Path, old: Option<&str>, new: &str) -> Result<bool> {
        let written = self
            .config
            .write_project_part(&self.session, file, old, new);
        written.await
    }

    async fn restore(&self, file: &Path, now: &str, was: Option<&str>) -> Result<bool> {
        let is_part = file.extension().is_some_and(|ending| ending == "md");
        match was.filter(|_| is_part) {
            Some(was) => self.write_part(file, Some(now), was).await,
            None => Err(Error::Other(format!(
                "Servo does not take {} back in a session, because the trust in the project \
                 rests on it. Change it in your editor",
                file.display()
            ))),
        }
    }
}
