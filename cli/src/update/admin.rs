//! Updates as a terminal has them: `/update`, and the update that nobody asked for.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use servo_agent_core::{LoadedConfig, ProjectConfigPolicy, written_config_key};
use servo_agent_plugin_sdk::{
    AutoUpdates, ConfigAdmin as _, Error, Result, UpdateAdmin, UpdateCheck, Warning,
};

use super::installed::{By, Installed};
use super::moving::Moving;
use super::release::Releases;
use super::version::Version;
use super::{Versions, outside_a_session, replace};
use crate::app::{self, Given};
use crate::args::Fail;
use crate::host::open::Hosts;
use crate::manager::{Manager, failed};

/// The setting that has updates installed without being asked for.
const AUTO: &str = "update.auto";

/// What is said of the session of a terminal that goes on in the new version by itself.
pub(crate) const MOVES: &str = "This session moves to it the next time it is idle";

/// The updates of one terminal.
pub(crate) struct Updates {
    manager: Manager,
    hosts: Arc<Hosts>,
    /// Read once: when it was replaced, the system may no longer say where the program that
    /// runs was.
    installed: OnceLock<Installed>,
    moving: Moving,
}

/// What the owner set.
#[derive(Clone, Copy)]
pub(super) struct Wanted {
    /// Whether to look for a newer version.
    pub(super) look: bool,
    /// Whether to install it.
    pub(super) auto: bool,
}

/// What an install came to.
pub(super) enum Put {
    /// The version is in place.
    New,
    /// It was already, or a newer one was.
    Already(Version),
}

/// Why nothing can be put in the place of what `by` installed.
fn cannot(by: &By) -> Option<Warning> {
    match by {
        By::Release => None,
        By::Cargo { .. } => Some(Warning::new(
            "Servo was installed with cargo, so it cannot update itself",
            format!(
                "update it with {}",
                by.update_command(None).unwrap_or_default()
            ),
        )),
        By::Package => Some(Warning::new(
            "this Servo is part of the Servo app, so it cannot update itself",
            format!(
                "update both with {}",
                by.update_command(None).unwrap_or_default()
            ),
        )),
        By::Source => Some(Warning::new(
            "this Servo was built from source, so it cannot update itself",
            "build the new version, or install a release from https://getservo.dev/docs/install/",
        )),
    }
}

/// `said` as a line of the terminal, which ends without a full stop.
fn line(said: &str) -> String {
    said.trim_end_matches('.').to_owned()
}

impl Updates {
    pub(crate) fn new(manager: Manager, hosts: Arc<Hosts>) -> Self {
        Self {
            manager,
            hosts,
            installed: OnceLock::new(),
            moving: Moving::default(),
        }
    }

    pub(super) fn installed(&self) -> std::result::Result<&Installed, Fail> {
        if let Some(installed) = self.installed.get() {
            return Ok(installed);
        }
        let installed = Installed::read()?;
        Ok(self.installed.get_or_init(|| installed))
    }

    /// Take `program` for the installed one, which came `by` that way.
    #[cfg(test)]
    pub(crate) fn is_installed_at(&self, program: std::path::PathBuf, by: By) {
        let installed = Installed { program, by };
        assert!(self.installed.set(installed).is_ok(), "nobody has looked");
    }

    pub(super) fn moving(&self) -> &Moving {
        &self.moving
    }

    /// What is said after the news of a new version, of this terminal.
    pub(super) fn what_now(&self) -> &'static str {
        match self.can_move() {
            true => MOVES,
            false => "Start servo again to use it",
        }
    }

    pub(super) fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    /// The `-c` options of this terminal.
    pub(super) fn given(&self) -> &Given {
        self.manager.given()
    }

    /// What the owner set. The keys are theirs alone, so they are read as from a folder with
    /// no project in it.
    pub(super) fn wanted(&self) -> std::result::Result<Wanted, Fail> {
        let policy = ProjectConfigPolicy::IgnoreUntrusted;
        let root = Some(std::path::Path::new("/"));
        let sources = app::sources_at(root, policy, self.manager.given())?;
        let update = LoadedConfig::read(&sources)?.update();
        Ok(Wanted {
            look: update.check,
            auto: update.auto,
        })
    }

    /// Put `version` in the place of the installed one, unless it is there already.
    pub(super) async fn put(&self, version: Version) -> std::result::Result<Put, Fail> {
        outside_a_session("/update")?;
        let installed = self.installed()?;
        super::refuse(&installed.by, Some(version))?;
        // The sessions that this terminal starts later run the version that it runs, so it
        // needs its copy of the program while that is still there.
        self.hosts.keep_program().await?;
        // What is there now has to be known too, for the session to move.
        self.can_move();
        let _lock = replace::lock(self.hosts.home())?;
        if let Some(there) = replace::version_at(&installed.program).await
            && there >= version
        {
            self.says_that_it_moves();
            return Ok(Put::Already(there));
        }
        super::install(&Releases::new()?, installed, version).await?;
        super::installed_now(self.hosts.home(), version);
        // By whoever asked for this.
        self.says_that_it_moves();
        Ok(Put::New)
    }

    async fn look(&self) -> std::result::Result<UpdateCheck, Fail> {
        outside_a_session("/update")?;
        let current = super::running()?;
        let installed = self.installed()?;
        if installed.by == By::Source {
            let said = super::refuse(&By::Source, None).map_err(|fail| fail.problem().to_owned());
            return Ok(UpdateCheck::ByHand(said.err().unwrap_or_default()));
        }
        let latest = Releases::new()?.newest().await?;
        let versions = Versions { current, latest };
        if !versions.newer() {
            return Ok(UpdateCheck::Current(line(&versions.up_to_date())));
        }
        if installed.by != By::Release {
            return Ok(UpdateCheck::ByHand(versions.checked(&installed.by)));
        }
        if let Some(there) = replace::version_at(&installed.program).await
            && there >= latest
        {
            return Ok(UpdateCheck::Current(already(there, self.what_now())));
        }
        Ok(UpdateCheck::Newer {
            current: current.to_string(),
            latest: latest.to_string(),
        })
    }
}

/// What is said when `there` is installed and an older one runs, and `what_now`.
pub(super) fn already(there: Version, what_now: &str) -> String {
    format!("Servo {there} is installed already. {what_now}")
}

#[async_trait]
impl UpdateAdmin for Updates {
    async fn check(&self) -> Result<UpdateCheck> {
        self.look().await.map_err(failed)
    }

    async fn install(&self, version: &str) -> Result<()> {
        let version = Version::parse(version)
            .ok_or_else(|| Error::Invalid(format!("{version} is no version of a release")))?;
        self.put(version).await.map(drop).map_err(failed)
    }

    fn sessions_move(&self) -> bool {
        self.can_move()
    }

    async fn auto(&self) -> Result<AutoUpdates> {
        let on = self.wanted().map_err(failed)?.auto;
        let cannot = match outside_a_session("/update") {
            Err(fail) => Some(Warning::new(fail.problem(), fail.hint())),
            Ok(()) => cannot(&self.installed().map_err(failed)?.by),
        };
        Ok(AutoUpdates::new(on).with_cannot(cannot))
    }

    async fn set_auto(&self, on: bool) -> Result<()> {
        let key = written_config_key(AUTO);
        let value = if on { "true" } else { "false" };
        self.manager.config_set(&key, value).await?;
        // A `-c` of this terminal wins over the file.
        match self.wanted().map_err(failed)?.auto == on {
            true => Ok(()),
            false => Err(Error::Invalid(format!(
                "{key} is now {value} in your config, but a -c option of this terminal sets it \
                 to {}",
                !on
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_release_can_update_itself() {
        assert_eq!(cannot(&By::Release), None);
        let cargo = cannot(&By::Cargo { root: None }).expect("cargo's");
        assert!(cargo.message.contains("cargo"));
        assert_eq!(
            cargo.hint,
            "update it with cargo install servo-agent --locked"
        );
        assert!(cannot(&By::Source).is_some());
    }
}
