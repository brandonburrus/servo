//! The service that starts the runs of the automations, as launchd or systemd runs it.
//!
//! It is this program too. While nothing is due it looks at a few small files every few
//! seconds, and it leaves the rest to a process of its own that then ends.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::Duration;

use servo_agent_core::sha256_hex;
use servo_agent_plugin_sdk::helpers::{files, program};
use servo_agent_plugin_sdk::{LOGS_DIR, SERVO_HOME_DIR};

use super::runner;
use crate::args::Fail;
use crate::{app, host, sessions};

mod environment;
mod serve;

pub(super) use serve::run as serve;

/// Says which part of the service a process is, when it is not all of it.
const PART: &str = "SERVO_AUTOMATIONS_PART";
/// The one that prints its environment.
const ENVIRONMENT: &str = "environment";
/// The one that has the owner's environment already.
const LOOP: &str = "loop";
/// The same without it, because the owner's shell did not say what that is.
const BARE: &str = "bare";
/// The one that does what is due now. After it stands since when the service has looked
/// without a break, in seconds.
const ONCE: &str = "once";

/// What the service is called, to launchd and in its file.
const LABEL: &str = "dev.getservo.automations";
/// The same for systemd, whose names of units have no dots in them.
const UNIT: &str = "servo-automations";

/// The file in the folder of logs that the service writes to on a Mac. It says something only
/// when something is wrong.
pub(crate) const LOG_FILE: &str = "automations.log";

/// How often and how far apart launchd is asked to take a service while it is still giving up
/// the one before.
const TRIES: u32 = 20;
const NEXT_TRY: Duration = Duration::from_millis(100);

/// What runs services for the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeper {
    Launchd,
    Systemd,
}

impl Keeper {
    const HERE: Self = if cfg!(target_os = "macos") {
        Self::Launchd
    } else {
        Self::Systemd
    };

    /// The program that talks to it.
    fn program(self) -> &'static str {
        match self {
            // A folder of a project can come first on `PATH`.
            Self::Launchd if !host::is_by_name() => "/bin/launchctl",
            Self::Launchd => "launchctl",
            Self::Systemd => "systemctl",
        }
    }
}

/// The service of one Servo home.
#[derive(Clone, Debug)]
pub(crate) struct Service {
    keeper: Keeper,
    /// The program that talks to `keeper`.
    control: PathBuf,
    /// Servo's home, which is all that the service has to be told.
    home: PathBuf,
    /// What it is called.
    name: String,
    /// The file that describes it.
    file: PathBuf,
    /// The `servo` that it is, wherever that is updated.
    program: PathBuf,
    /// The owner's number, by which launchd knows them.
    owner: u32,
}

impl Service {
    /// The one of the Servo home that this process uses.
    pub(crate) fn of_this_home() -> Result<Self, Fail> {
        Self::of(&sessions::home()?)
    }

    /// The one of the Servo home `home`.
    pub(crate) fn of(home: &Path) -> Result<Self, Fail> {
        let env = app::process_env();
        let Some(user_home) = app::user_home(&env) else {
            return Err(Fail::new(
                "your home folder is not known",
                "set HOME to your home folder",
            ));
        };
        let config = env.get("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.filter(|path| path.is_absolute());
        Ok(Self::at(
            Keeper::HERE,
            home,
            &user_home,
            config.as_deref(),
            host::program().map_err(|error| {
                Fail::new(
                    format!("the servo that runs could not be found: {error}"),
                    "run it again from a new terminal",
                )
            })?,
        ))
    }

    fn at(
        keeper: Keeper,
        home: &Path,
        user_home: &Path,
        config: Option<&Path>,
        program: PathBuf,
    ) -> Self {
        let own = home != user_home.join(SERVO_HOME_DIR);
        let key = sha256_hex(home.as_os_str().as_encoded_bytes());
        let key = own.then(|| key.as_str()[..8].to_owned());
        let (name, file) = match keeper {
            Keeper::Launchd => {
                let name = [Some(LABEL.to_owned()), key];
                let name = name.into_iter().flatten().collect::<Vec<_>>().join(".");
                let folder = user_home.join("Library").join("LaunchAgents");
                let file = folder.join(format!("{name}.plist"));
                (name, file)
            }
            Keeper::Systemd => {
                let name = [Some(UNIT.to_owned()), key];
                let name = name.into_iter().flatten().collect::<Vec<_>>().join("-");
                let name = format!("{name}.service");
                let config = config.map_or_else(|| user_home.join(".config"), Path::to_path_buf);
                let file = config.join("systemd").join("user").join(&name);
                (name, file)
            }
        };
        Self {
            keeper,
            control: keeper.program().into(),
            home: home.to_path_buf(),
            name,
            file,
            program,
            owner: nix::unistd::getuid().as_raw(),
        }
    }

    /// The `servo` that the installed one starts, or nothing when none is installed.
    pub(crate) fn installed(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(&self.file).ok()?;
        let line = match self.keeper {
            Keeper::Launchd => {
                let (_, after) = text.split_once("<key>ProgramArguments</key>")?;
                let (_, after) = after.split_once("<string>")?;
                let (program, _) = after.split_once("</string>")?;
                from_xml(program)
            }
            Keeper::Systemd => {
                let line = text
                    .lines()
                    .find_map(|line| line.strip_prefix("ExecStart="))?;
                let quoted = line.strip_prefix('"')?;
                let (program, _) = quoted.rsplit_once("\" automation serve")?;
                from_unit(program)
            }
        };
        Some(line.into())
    }

    pub(crate) fn file(&self) -> &Path {
        &self.file
    }

    /// Whether it runs now, or nothing when that is not known.
    pub(crate) fn runs(&self) -> Option<bool> {
        let said = match self.keeper {
            Keeper::Launchd => self.control(&["print", &self.target()]).ok()?,
            Keeper::Systemd => self.control(&["--user", "is-active", &self.name]).ok()?,
        };
        let text = String::from_utf8_lossy(&said.stdout);
        Some(match self.keeper {
            Keeper::Launchd => text.lines().any(|line| line.trim() == "state = running"),
            Keeper::Systemd => text.trim() == "active",
        })
    }

    /// Say no when a command of a session could put another program in the place of the one that
    /// the service is, which runs with nobody there and outside of any sandbox.
    pub(crate) fn may_run(&self) -> Result<(), Fail> {
        let refused = runner::out_of_reach(&self.program, &self.home);
        refused.map_err(|why| {
            Fail::new(
                why,
                "install servo outside of your projects, and turn the automation on with that one",
            )
        })
    }

    /// Have it run from now on, whenever the owner is logged in.
    pub(crate) fn install(&self) -> Result<(), Fail> {
        let text = self.text();
        let is_new = fs::read_to_string(&self.file).ok().as_deref() != Some(text.as_str());
        if is_new {
            self.write(&text)?;
        }
        match self.keeper {
            Keeper::Launchd => self.bootstrap(is_new),
            Keeper::Systemd => {
                if is_new {
                    self.ask(&["--user", "daemon-reload"])?;
                }
                self.ask(&["--user", "enable", &self.name])?;
                // One that runs has the old text.
                let start = if is_new { "restart" } else { "start" };
                self.ask(&["--user", start, &self.name])
            }
        }
    }

    fn bootstrap(&self, is_new: bool) -> Result<(), Fail> {
        let target = self.target();
        let loaded = |service: &Self| {
            let said = service.control(&["print", &target]);
            said.is_ok_and(|said| said.status.success())
        };
        let mut there = loaded(self);
        if there && is_new {
            let _ = self.control(&["bootout", &target]);
            there = false;
        }
        if !there {
            let domain = format!("gui/{}", self.owner);
            let file = self.file.to_string_lossy();
            let mut tries = 0;
            while let Err(error) = self.ask(&["bootstrap", &domain, &file]) {
                tries += 1;
                if tries == TRIES {
                    return Err(error);
                }
                sleep(NEXT_TRY);
            }
        }
        // It may have ended by itself, as it does when its program is gone.
        self.ask(&["kickstart", &target])
    }

    /// Stop it and take it away.
    pub(crate) fn remove(&self) -> Result<(), Fail> {
        // First, because the service can be what does this, and is stopped by what follows.
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(self.untouched("removed", &error)),
            Ok(()) => {}
        }
        match self.keeper {
            Keeper::Launchd => {
                let gone = self.control(&["bootout", &self.target()]);
                gone.map(drop).map_err(|error| self.unasked(&error))
            }
            Keeper::Systemd => {
                let wanted = self.file.parent().map(|folder| {
                    let wants = folder.join("default.target.wants");
                    wants.join(&self.name)
                });
                // `disable` finds the link by the file, which is gone.
                if let Some(link) = wanted {
                    let _ = fs::remove_file(link);
                }
                let reload = self.control(&["--user", "daemon-reload"]);
                reload.map_err(|error| self.unasked(&error))?;
                let stopped = self.control(&["--user", "stop", &self.name]);
                stopped.map(drop).map_err(|error| self.unasked(&error))
            }
        }
    }

    /// How launchd names it.
    fn target(&self) -> String {
        format!("gui/{}/{}", self.owner, self.name)
    }

    fn write(&self, text: &str) -> Result<(), Fail> {
        let folder = self.file.parent().unwrap_or(Path::new("/"));
        let written =
            fs::create_dir_all(folder).and_then(|()| files::replace(&self.file, text.as_bytes()));
        written.map_err(|error| self.untouched("written", &error))?;
        if self.keeper == Keeper::Launchd {
            // launchd does not make it.
            let _ = fs::create_dir_all(self.home.join(LOGS_DIR));
        }
        Ok(())
    }

    fn untouched(&self, what: &str, error: &io::Error) -> Fail {
        Fail::new(
            format!("{} could not be {what}: {error}", self.file.display()),
            "check that the folder is yours",
        )
    }

    fn unasked(&self, error: &io::Error) -> Fail {
        let control = self.control.display();
        Fail::new(format!("{control} could not be run: {error}"), self.hint())
    }

    fn hint(&self) -> &'static str {
        match self.keeper {
            Keeper::Launchd => "log in on the screen of this Mac, and try again",
            Keeper::Systemd => {
                "it needs systemd with a user session; servo automation serve does the same for \
                 as long as it runs"
            }
        }
    }

    fn control(&self, args: &[&str]) -> io::Result<Output> {
        // A full path is itself. A name is looked for where no command can write.
        let control = match self.control.to_str() {
            Some(name) if !name.contains('/') => program::find(name, Path::new("/"))?,
            _ => self.control.clone(),
        };
        let mut command = Command::new(control);
        command.args(args).current_dir("/").stdin(Stdio::null());
        command.output()
    }

    /// The same, for what has to go well.
    fn ask(&self, args: &[&str]) -> Result<(), Fail> {
        let said = self.control(args).map_err(|error| self.unasked(&error))?;
        if said.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&said.stderr);
        let why = text.lines().map(str::trim).find(|line| !line.is_empty());
        let why = why.unwrap_or("it did not say why");
        let asked = args.iter().find(|arg| !arg.starts_with('-'));
        let asked = asked.copied().unwrap_or_default();
        let control = self.control.file_name().unwrap_or_default();
        let control = control.to_string_lossy();
        Err(Fail::new(
            format!("{control} {asked} did not work: {why}"),
            self.hint(),
        ))
    }

    /// The text of its file.
    fn text(&self) -> String {
        let (program, home) = (self.program.to_string_lossy(), self.home.to_string_lossy());
        match self.keeper {
            Keeper::Launchd => {
                let log = self.home.join(LOGS_DIR).join(LOG_FILE);
                let log = in_xml(&log.to_string_lossy());
                let (name, program, home) = (in_xml(&self.name), in_xml(&program), in_xml(&home));
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{name}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{program}</string>
    <string>automation</string>
    <string>serve</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>SERVO_HOME</key>
    <string>{home}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>AbandonProcessGroup</key>
  <true/>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
                )
            }
            Keeper::Systemd => {
                let (program, home) = (in_unit(&program), in_unit(&home));
                // In a command a dollar sign names a variable, and elsewhere it does not.
                let program = program.replace('$', "$$");
                // The sessions it starts go on when it ends.
                format!(
                    r#"[Unit]
Description=Servo automations
StartLimitIntervalSec=0

[Service]
ExecStart="{program}" automation serve
Environment="SERVO_HOME={home}"
Restart=on-failure
RestartSec=10
KillMode=process
OOMPolicy=continue

[Install]
WantedBy=default.target
"#
                )
            }
        }
    }
}

fn in_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn from_xml(text: &str) -> String {
    text.replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

/// `text` as it stands between two quotes in the file of a unit.
fn in_unit(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
}

fn from_unit(text: &str) -> String {
    text.replace("$$", "$")
        .replace("%%", "%")
        .replace("\\\"", "\"")
        .replace("\\\\", "\\")
}

#[cfg(test)]
mod tests;
