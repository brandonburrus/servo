//! GitHub: issues and pull requests named in a prompt.
//!
//! `#123` in a line that the owner types stands for the issue or pull request with that
//! number in the project's repository. The plugin finds the repository, offers what is in it
//! while the owner types, and reads the title and the text of what a message names. It asks
//! on the host and with the owner's login, which no command of the model can read: their
//! sign-in, or the one of `gh`. So it only does so in a project that the owner trusts. For `#123` it
//! only reads; it changes something only for a plugin that the owner asked to. `/github` signs
//! the owner in and out.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    GitHubReader, GitHubRepository, HelpTopic, Manifest, NarrowRule, Plugin, PluginConfig,
    Registry, Result, SlashCommandOptions,
};

pub use crate::account::{Account, Entering, SignInProblem, Via};
use crate::asker::Asker;
use crate::gh::Gh;
use crate::reader::Reader;
use crate::references::References;
pub use crate::renewing::settle;
use crate::repository::{Finder, GITHUB, Repository};
use crate::settings::Settings;
use crate::slash::GitHubSlash;
pub use crate::worked::worked_on;

mod account;
mod api;
mod asker;
mod gh;
mod reader;
mod references;
#[cfg(unix)]
mod relay;
mod renewing;
mod repository;
mod settings;
mod signing;
mod slash;
mod text;
mod worked;
mod writer;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "github";

/// What a project may not decide, and what only a project may.
const NARROW: &[NarrowRule] = &[
    NarrowRule::project_only("repo"),
    NarrowRule::user_only("include_body"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(GitHub { gh: Gh::default() })
}

/// What reads `repository` with the login that the program `gh` has, for whoever works outside
/// of a session. It is `None` for a repository that is not on github.com.
#[must_use]
pub fn reader(gh: &Path, repository: &GitHubRepository) -> Option<Arc<dyn GitHubReader>> {
    let named = Repository::on_github(&repository.to_string());
    let named = named.filter(|_| repository.host == GITHUB)?;
    // Nothing is looked up there, because the repository is known.
    let folder = Path::new("/");
    let finder = Arc::new(Finder::new(folder, Some(named)));
    let github = Asker::new(Gh::at(gh), None);
    Some(Arc::new(Reader::new(finder, github, folder)))
}

#[derive(Clone, Debug)]
struct GitHub {
    gh: Gh,
}

#[async_trait]
impl Plugin for GitHub {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Brings in the issues and pull requests a prompt names.",
        );
        manifest.narrow = NARROW.into();
        manifest
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        let host = config.host();
        let account = Account::new(host.secrets(), host.servo_home());
        let slash = |folder: &Path, reader| {
            let account = account.clone();
            let folder = folder.to_owned();
            Arc::new(GitHubSlash {
                account,
                folder,
                reader,
            })
        };
        let options = || SlashCommandOptions::new().topic(HelpTopic::Setup);
        // A clone's own files say which repository the owner's login is used on.
        let Some(cwd) = host.cwd().filter(|_| host.project_trusted()) else {
            worked::register(registry, None);
            if let Some(folder) = host.cwd().or(host.servo_home()) {
                registry.slash_command_with(slash(folder, None), options());
            }
            return Ok(());
        };
        #[cfg(unix)]
        registry.service::<dyn servo_agent_plugin_sdk::PassageKeeper>(Arc::new(relay::Relay {
            gh: self.gh.clone(),
            account: account.clone(),
            folder: cwd.to_owned(),
            named: settings.repo.clone(),
        }));
        let finder = Arc::new(Finder::new(cwd, settings.repo));
        let github = Asker::new(self.gh.clone(), Some(account.clone()));
        let reader = Reader::new(Arc::clone(&finder), github.clone(), cwd);
        let reader = Arc::new(reader);
        registry.slash_command_with(slash(cwd, Some(Arc::clone(&reader))), options());
        worked::register(registry, Some(reader.clone()));
        registry.service::<dyn GitHubReader>(reader);
        registry.name_source(Arc::new(References::new(
            finder,
            github,
            cwd,
            settings.include_body,
        )));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
