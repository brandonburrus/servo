//! `servo update`: replaces the running servo with a newer release.
//!
//! Only a release binary is replaced. What Cargo installed is Cargo's to update, and a
//! build from source has nothing to be updated to, so for those the command says what to
//! run.

pub(crate) mod admin;
pub(crate) mod daily;
pub(crate) mod installed;
mod moving;
mod release;
mod replace;
pub(crate) mod version;

use std::io::{self, IsTerminal as _};
use std::path::Path;

use serde_json::json;
use servo_agent_plugin_sdk::signals::SignalWatcher;

use crate::args::{Fail, UpdateArgs};
use crate::host::newest;
use crate::out::Out;
use crate::sessions::running::Running;
use crate::table::printable_json;
use crate::verbs::Needs;
use crate::worktree_cmd::{Ask, on_terminal};
use crate::{sessions, style};
use installed::{By, Installed};
use release::Releases;
use version::Version;

/// What `--check` exits with when there is a newer version.
const NEWER: u8 = 7;
/// What a shell gives a command that Ctrl+C ended.
const INTERRUPTED: u8 = 130;

/// Take releases from `base`, and this build for one of them when `release` says so.
pub(crate) fn stand_in(base: String, release: bool) {
    release::stand_in(base);
    if release {
        installed::mark();
    }
}

/// Refuse `command` in a session's own shell. There servo is the copy that the session
/// runs, and the one that is installed is out of reach.
pub(crate) fn outside_a_session(command: &str) -> Result<(), Fail> {
    match std::env::var_os("SERVO_SOCKET").is_some_and(|socket| !socket.is_empty()) {
        true => Err(Fail::new(
            format!("{command} does not work inside a session"),
            format!("run {command} in another terminal"),
        )),
        false => Ok(()),
    }
}

/// Which versions there are, and which one runs.
struct Versions {
    current: Version,
    latest: Version,
}

impl Versions {
    fn newer(&self) -> bool {
        self.latest > self.current
    }

    fn json(&self, by: &By, updated: bool) -> String {
        let object = json!({
            "current": self.current.to_string(),
            "latest": self.latest.to_string(),
            "update_available": self.newer(),
            "installed_by": by.name(),
            "updated": updated,
        });
        printable_json(object.to_string())
    }

    /// What `--check` says.
    fn checked(&self, by: &By) -> String {
        let Self { current, latest } = self;
        if !self.newer() {
            return self.up_to_date();
        }
        let how = match by.update_command(None) {
            Some(command) => format!("Update with {command}"),
            None => "This servo was built from source, so build the new version".to_owned(),
        };
        format!("Servo {latest} is available, and this is {current}. {how}")
    }

    fn up_to_date(&self) -> String {
        let Self { current, latest } = self;
        match current == latest {
            true => format!("Servo {current} is the newest version."),
            false => format!("Servo {current} is newer than the newest release, {latest}."),
        }
    }
}

/// Whether the servo that runs is the one in the package of the Linux app.
pub(crate) fn is_of_the_app() -> bool {
    Installed::read().is_ok_and(|it| it.by == By::Package)
}

/// Refuse what is not this command's to replace.
fn refuse(by: &By, version: Option<Version>) -> Result<(), Fail> {
    match by {
        By::Release => Ok(()),
        By::Cargo { .. } => {
            let command = by.update_command(version).unwrap_or_default();
            Err(Fail::new(
                format!("Servo was installed with cargo. Update it with: {command}"),
                "repeat any feature options you installed it with",
            ))
        }
        By::Package => Err(Fail::new(
            "This servo belongs to the Servo app, and is updated with it",
            format!(
                "update both with: {}",
                by.update_command(None).unwrap_or_default()
            ),
        )),
        By::Source => Err(Fail::new(
            "This servo was built from source, so there is nothing to update",
            "build the new version from its source, or install a release from \
             https://getservo.dev/docs/install/",
        )),
    }
}

/// Whether the owner takes `wanted` in place of the newer `current`.
fn accepts_older(wanted: Version, current: Version, ask: Option<Ask<'_>>) -> Result<bool, Fail> {
    let Some(ask) = ask else {
        return Err(Fail::new(
            format!("servo {wanted} is older than {current}, and nobody is there to ask"),
            "pass --yes to install it",
        ));
    };
    let question = format!(
        "Servo {wanted} is older than {current}. An older Servo cannot open sessions that a \
         newer one wrote in a newer format, and does not start with a config key it does not \
         know.\nInstall it? [y/N] "
    );
    let answer = ask(&question).map_err(|error| {
        Fail::new(
            format!("the answer could not be read: {error}"),
            "pass --yes to install it without a question",
        )
    })?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

/// The version that runs.
fn running() -> Result<Version, Fail> {
    Version::running().ok_or_else(|| {
        Fail::new(
            format!("{} is no version of a release", crate::version::VERSION),
            "this is a bug in servo",
        )
    })
}

/// Download `version` and put it in the place of `installed`.
async fn install(releases: &Releases, installed: &Installed, version: Version) -> Result<(), Fail> {
    let target = crate::version::target();
    let archive = releases.archive(version, target).await?;
    // Made before the download, so that nobody waits for one that cannot be used.
    replace::sweep(installed.folder());
    let new = replace::New::beside(installed)?;
    let bytes = releases.download(version, &archive).await?;
    let new = new.fill(bytes, version, target).await?;
    new.replace(installed)
}

/// Have the sessions of `home` go on in `version` once they have nothing to do, if it is newer
/// than theirs. Where that cannot be written, the next start of it does.
fn installed_now(home: &Path, version: Version) {
    let _ = newest::installed(home, version);
}

/// The first signal that asks this process to end.
async fn interrupted() {
    if let Some(mut signals) = SignalWatcher::install()
        && signals.recv().await.is_some()
    {
        return;
    }
    std::future::pending().await
}

/// What is said of the sessions that run.
fn open_sessions(count: usize, old: Version, new: Version) -> Option<String> {
    match count {
        0 => None,
        // An older one may not be able to open them.
        1 if new < old => Some(format!("1 open session goes on with {old}.")),
        many if new < old => Some(format!("{many} open sessions go on with {old}.")),
        1 => Some(format!(
            "1 open session moves to {new} the next time it is idle."
        )),
        many => Some(format!(
            "{many} open sessions move to {new} the next time they are idle."
        )),
    }
}

pub(crate) fn run(args: &UpdateArgs, needs: Needs) -> Result<u8, Fail> {
    outside_a_session("servo update")?;
    let installed = Installed::read()?;
    if !args.check {
        refuse(&installed.by, args.version)?;
        // Nobody should answer a question for a folder that cannot be written.
        drop(replace::New::beside(&installed)?);
    }
    let current = running()?;
    let runtime = crate::runtime(needs)?;
    let releases = Releases::new()?;
    let mut out = Out::stdout();
    let mut say = |text: String| out.line(text);

    let versions = match args.version {
        // Only the object has a place for the newest one then.
        Some(version) if !args.json => Versions {
            current,
            latest: version,
        },
        _ => Versions {
            current,
            latest: runtime.block_on(releases.newest())?,
        },
    };
    if args.check {
        say(match args.json {
            true => versions.json(&installed.by, false),
            false => versions.checked(&installed.by),
        })?;
        return Ok(if versions.newer() { NEWER } else { 0 });
    }
    let wanted = match args.version {
        Some(version) => version,
        None if versions.newer() => versions.latest,
        None => current,
    };
    if wanted == current {
        say(match (args.json, args.version) {
            (true, _) => versions.json(&installed.by, false),
            (false, Some(_)) => format!("Servo {current} is installed already."),
            (false, None) => versions.up_to_date(),
        })?;
        return Ok(0);
    }
    if wanted < current && !args.yes {
        let mut on_terminal = on_terminal;
        let can_ask = io::stdin().is_terminal() && !args.json;
        let ask: Option<Ask<'_>> = can_ask.then_some(&mut on_terminal);
        if !accepts_older(wanted, current, ask)? {
            say("Nothing was changed.".to_owned())?;
            return Ok(1);
        }
    }

    let home = sessions::home()?;
    let _lock = replace::lock(&home)?;
    if !args.json {
        style::say(style::stderr(format_args!("Downloading servo {wanted}")));
    }
    // An update that is stopped drops its file, which removes it.
    let done = runtime.block_on(async {
        tokio::select! {
            biased;
            () = interrupted() => None,
            done = install(&releases, &installed, wanted) => Some(done),
        }
    });
    let Some(done) = done else {
        style::say(style::error("stopped before anything was changed"));
        return Ok(INTERRUPTED);
    };
    done?;
    installed_now(&home, wanted);
    if args.json {
        say(versions.json(&installed.by, true))?;
        return Ok(0);
    }
    say(format!("Updated servo {current} to {wanted}."))?;
    // What cannot be counted is no reason to call the update a failure.
    let count = Running::read(&home).map_or(0, |running| running.len());
    if let Some(line) = open_sessions(count, current, wanted) {
        say(line)?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions(current: &str, latest: &str) -> Versions {
        let read = |text| Version::parse(text).expect("a version");
        Versions {
            current: read(current),
            latest: read(latest),
        }
    }

    #[test]
    fn a_check_names_what_to_run() {
        let newer = versions("0.20.0", "0.21.0");
        let cargo = By::Cargo { root: None };
        assert_eq!(
            newer.checked(&By::Release),
            "Servo 0.21.0 is available, and this is 0.20.0. Update with servo update"
        );
        assert!(
            newer
                .checked(&cargo)
                .ends_with("cargo install servo-agent --locked")
        );
        assert!(newer.checked(&By::Source).contains("built from source"));
        let same = versions("0.20.0", "0.20.0").checked(&By::Release);
        assert_eq!(same, "Servo 0.20.0 is the newest version.");
        let ahead = versions("0.21.0-rc.1", "0.20.0").checked(&By::Release);
        assert_eq!(
            ahead,
            "Servo 0.21.0-rc.1 is newer than the newest release, 0.20.0."
        );
    }

    #[test]
    fn an_older_version_is_installed_only_with_a_yes() {
        let both = versions("0.21.0", "0.20.0");
        let accepts = |ask: Option<Ask<'_>>| accepts_older(both.latest, both.current, ask);
        assert!(accepts(Some(&mut |_| Ok("Yes\n".to_owned()))).expect("an answer"));
        assert!(!accepts(Some(&mut |_| Ok(String::new()))).expect("an answer"));
        let fail = accepts(None).expect_err("nobody to ask");
        assert_eq!(fail.code(), 2);
        assert!(fail.hint().contains("--yes"));
    }

    #[test]
    fn what_did_not_come_from_a_release_is_refused() {
        assert!(refuse(&By::Release, None).is_ok());
        let cargo = By::Cargo { root: None };
        let fail = refuse(&cargo, Version::parse("0.21.0")).expect_err("cargo's");
        assert_eq!(fail.code(), 2);
        assert!(fail.problem().ends_with("--locked --version 0.21.0"));
        let app = refuse(&By::Package, None).expect_err("the app's");
        assert!(app.problem().contains("belongs to the Servo app"));
        assert_eq!(refuse(&By::Source, None).expect_err("a build").code(), 2);
    }
}
