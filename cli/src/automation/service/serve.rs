//! The loop of the service, and the process that it leaves the work to.

use std::collections::BTreeSet;
use std::fs;
use std::io::IsTerminal as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use jiff::{Timestamp, ZonedDateTime};
use servo_agent_core::ConfigOverride;
use servo_agent_plugin_automations::Automations;

use super::super::host::{Runs, tell};
use super::{BARE, ENVIRONMENT, LOOP, ONCE, PART, Service, environment};
use crate::args::Fail;
use crate::verbs::Verb;
use crate::{host, sessions, style};

/// How often the service looks whether something is to be done.
const LOOK: Duration = Duration::from_secs(5);

/// How long it waits when there is something to do right after all of it was done twice, as
/// when a file cannot be written.
const REST: Duration = Duration::from_secs(60);

/// How long doing all that is due may take, which starts sessions one after the other.
const PATIENCE: Duration = Duration::from_secs(15 * 60);

/// How long the service has not looked when the machine was asleep. It does so at least once
/// in [`REST`] otherwise, also while a process does what is due.
const ASLEEP: jiff::SignedDuration = jiff::SignedDuration::from_secs(2 * 60);

/// How long after the owner's shell did not say what the environment is it is asked again. Each
/// time is twice as long as the one before, up to the longest.
const ASK_AGAIN: Duration = Duration::from_secs(60);
const LONGEST: Duration = Duration::from_secs(60 * 60);

/// How long the program may be gone while something replaces it.
const REPLACING: Duration = Duration::from_secs(60);

const HINT: &str = "servo doctor says whether the service runs";

/// The folders in a home that macOS lets a program read only once the owner allows it.
const GUARDED: [&str; 3] = ["Desktop", "Documents", "Downloads"];

/// Be the service, until nothing is left for it to do, or the part of it that this process
/// was started for.
pub(in crate::automation) fn run(verb: &Verb, given: &[ConfigOverride]) -> Result<u8, Fail> {
    let program = program()?;
    let part = std::env::var(PART).unwrap_or_default();
    let (part, awake) = part.split_once(' ').unwrap_or((&part, ""));
    match part {
        ENVIRONMENT => {
            let printed = environment::print();
            // Whoever asked may have given up on it.
            return Ok(if printed.is_ok() { 0 } else { 1 });
        }
        ONCE => return once(verb, given, awake.parse().ok()),
        LOOP | BARE => {}
        // Somebody who starts it by hand has their environment already.
        _ if std::io::stdin().is_terminal() => {}
        _ => {
            let shell = environment::shell();
            let theirs = environment::of_shell(&shell, &program, environment::PATIENCE);
            let mut again = again(&program);
            let part = if theirs.is_ok() { LOOP } else { BARE };
            match theirs {
                Ok(theirs) => drop(again.envs(theirs)),
                Err(why) => style::say(style::error(format!(
                    "The environment of {} could not be read, so what runs has no PATH and no \
                     keys of yours for now: {why}",
                    shell.display()
                ))),
            }
            // Its own home is the one that the service was installed for.
            again.env("SERVO_HOME", sessions::home()?).env(PART, part);
            return Err(not_again(&program, &again.exec()));
        }
    }
    let automations = Automations::new(Arc::new(Runs), 0)
        .map_err(|error| Fail::read(error.message(), "set HOME to your home folder"))?;
    let failed = |why: String| Fail::new(why, HINT).exiting(1);
    let Some(_alone) = automations.serve_alone().map_err(failed)? else {
        style::say(style::stderr("The service runs already."));
        return Ok(0);
    };
    let mut looks = Looks::new(program, automations, Service::of_this_home()?);
    if part == BARE {
        looks.bare = Some(Bare::new(environment::shell()));
    }
    loop {
        match looks.look() {
            Next::In(wait) => sleep(wait),
            Next::Again => {
                let mut again = again(&looks.program);
                again.env_remove(PART);
                return Err(not_again(&looks.program, &again.exec()));
            }
            Next::End => return Ok(0),
        }
    }
}

/// The path that this program was started by, which is where an update puts the next one.
fn program() -> Result<PathBuf, Fail> {
    let named = std::env::args_os().next().map(PathBuf::from);
    let named = named.filter(|path| path.is_absolute() && path.is_file());
    named.map_or_else(host::program, Ok).map_err(|error| {
        Fail::new(
            format!("the servo that runs could not be found: {error}"),
            "run it again from a new terminal",
        )
    })
}

/// Do all that is due, once.
fn once(verb: &Verb, given: &[ConfigOverride], awake: Option<i64>) -> Result<u8, Fail> {
    let awake = awake.and_then(|since| Timestamp::from_second(since).ok());
    let automations = crate::automation::load(verb, given)?.awake_since(awake);
    let done = crate::driving_runtime()?.block_on(automations.tick(&ZonedDateTime::now()));
    done.map_err(|why| Fail::new(why, HINT).exiting(1))?;
    Ok(0)
}

fn again(program: &Path) -> Command {
    let mut again = Command::new(program);
    again.args(["automation", "serve"]);
    again
}

fn not_again(program: &Path, error: &std::io::Error) -> Fail {
    let program = program.display();
    let problem = format!("{program} could not be started again: {error}");
    Fail::new(problem, HINT).exiting(1)
}

/// What the service does after a look.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    In(Duration),
    /// Its program is another one now, which goes on.
    Again,
    End,
}

/// Which file a program is.
type Version = (u64, u64, i64, i64);

fn version(program: &Path) -> Option<Version> {
    let meta = fs::metadata(program).ok()?;
    Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec()))
}

/// Since when the service has looked without a break.
struct Awake {
    since: Timestamp,
    last: Timestamp,
}

impl Awake {
    fn new(now: Timestamp) -> Self {
        Self {
            since: now,
            last: now,
        }
    }

    /// It looks `now`.
    fn look(&mut self, now: Timestamp) {
        if now.duration_since(self.last) > ASLEEP {
            self.since = now;
        }
        self.last = now;
    }
}

/// An environment that the owner's shell has yet to say.
struct Bare {
    shell: PathBuf,
    next: Instant,
    gap: Duration,
}

impl Bare {
    fn new(shell: PathBuf) -> Self {
        Self {
            shell,
            next: Instant::now() + ASK_AGAIN,
            gap: ASK_AGAIN,
        }
    }
}

/// What the service keeps from one look to the next.
struct Looks {
    program: PathBuf,
    was: Option<Version>,
    gone: Option<Instant>,
    automations: Automations,
    service: Service,
    /// What was said to be wrong last.
    said: Option<String>,
    /// The folders that were tried.
    tried: BTreeSet<PathBuf>,
    awake: Awake,
    /// Whether something was still to be done at the last look, right after it was done.
    twice: bool,
    bare: Option<Bare>,
    /// What the shell said later on, for what is started from then on.
    theirs: environment::Environment,
}

impl Looks {
    fn new(program: PathBuf, automations: Automations, service: Service) -> Self {
        Self {
            was: version(&program),
            program,
            gone: None,
            automations,
            service,
            said: None,
            tried: BTreeSet::new(),
            awake: Awake::new(Timestamp::now()),
            twice: false,
            bare: None,
            theirs: environment::Environment::new(),
        }
    }

    fn look(&mut self) -> Next {
        self.awake.look(Timestamp::now());
        match version(&self.program) {
            None => {
                let gone = *self.gone.get_or_insert_with(Instant::now);
                return match gone.elapsed() > REPLACING {
                    true => Next::End,
                    false => Next::In(LOOK),
                };
            }
            now if now != self.was => return Next::Again,
            _ => self.gone = None,
        }
        if cfg!(target_os = "macos") {
            self.try_folders();
        }
        self.ask_again();
        let wants = |looks: &Self| looks.automations.wants(&ZonedDateTime::now());
        let done = match wants(self) {
            Ok(false) => return Next::In(LOOK),
            Ok(true) => self.work(),
            Err(why) => Err(why),
        };
        let done = done.and_then(|()| {
            let ends = !self.automations.any_on()? && self.service.installed().is_none();
            Ok((ends, wants(self)?))
        });
        match done {
            Ok((true, _)) => Next::End,
            Ok((false, more)) => {
                self.said = None;
                // Something can have become due while the rest was done.
                let before = std::mem::replace(&mut self.twice, more);
                Next::In(match (more, before) {
                    (true, true) => REST,
                    (true, false) => Duration::ZERO,
                    (false, _) => LOOK,
                })
            }
            Err(why) => {
                self.say(why);
                Next::In(REST)
            }
        }
    }

    /// Ask the owner's shell once more for the environment that it did not say before.
    fn ask_again(&mut self) {
        let Some(bare) = self
            .bare
            .as_mut()
            .filter(|bare| bare.next <= Instant::now())
        else {
            return;
        };
        let asked = environment::of_shell(&bare.shell, &self.program, environment::MORE);
        if let Ok(theirs) = asked {
            self.theirs = theirs;
            self.bare = None;
            style::say(style::stderr("The environment is read now."));
            return;
        }
        bare.gap = (bare.gap * 2).min(LONGEST);
        bare.next = Instant::now() + bare.gap;
    }

    /// Have a process of its own do all that is due.
    fn work(&mut self) -> Result<(), String> {
        let program = self.program.display().to_string();
        let failed = |error: std::io::Error| format!("{program} could not be run: {error}");
        let mut child = Command::new(&self.program)
            .args(["automation", "serve"])
            .envs(&self.theirs)
            .env(PART, format!("{ONCE} {}", self.awake.since.as_second()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(failed)?;
        let give_up = Instant::now() + PATIENCE;
        loop {
            self.awake.look(Timestamp::now());
            match child.try_wait().map_err(failed)? {
                Some(ended) if ended.success() => return Ok(()),
                Some(ended) => return Err(format!("what was due could not be done: {ended}")),
                None if Instant::now() > give_up => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("what was due took too long".to_owned());
                }
                None => sleep(Duration::from_millis(50)),
            }
        }
    }

    /// Say what is wrong, unless that was said last.
    fn say(&mut self, why: String) {
        if self.said.as_ref() != Some(&why) {
            style::say(style::error(&why));
            self.said = Some(why);
        }
    }

    /// Read each folder that macOS guards as soon as an automation works there. macOS asks
    /// the owner about that, who has just turned it on and is there to answer.
    fn try_folders(&mut self) {
        let Some(home) = crate::app::user_home(&std::env::vars().collect()) else {
            return;
        };
        for cwd in self.automations.folders().unwrap_or_default() {
            let Some(guarded) = guarded(&cwd, &home) else {
                continue;
            };
            if !self.tried.insert(cwd.clone()) {
                continue;
            }
            std::thread::spawn(move || {
                if fs::read_dir(&cwd).is_err_and(|error| closed(&error)) {
                    tell_closed(guarded);
                }
            });
        }
    }
}

/// The folder in `home` with `cwd` in it that macOS guards.
fn guarded(cwd: &Path, home: &Path) -> Option<&'static str> {
    let first = cwd.strip_prefix(home).ok()?.components().next()?;
    GUARDED.into_iter().find(|name| first.as_os_str() == *name)
}

fn closed(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
}

fn tell_closed(folder: &str) {
    let line = format!(
        "macOS does not let servo read {folder}. Allow it in System Settings, under Privacy & \
         Security, Files & Folders."
    );
    let Ok(runtime) = crate::driving_runtime() else {
        return;
    };
    runtime.block_on(tell("Automations", &line));
}

#[cfg(test)]
mod tests;
