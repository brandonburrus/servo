//! `servo uninstall`: removes the program, and with `--data` what Servo made in its home.
//!
//! The program goes last, so that a removal that fails can be run again. What is not
//! Servo's stays, and so does a worktree with work that is nowhere else.

mod made;
mod worktrees;

use std::fs;
use std::io::{self, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::{SessionStore, StoreError, storage};
use servo_agent_sdk::{SecretStore, SessionId, StatusContribution, WORKTREES_DIR};

use crate::args::{Fail, UninstallArgs};
use crate::out::Out;
use crate::sessions::exporting::FOLDER as EXPORTS_DIR;
use crate::sessions::running::{self, Running};
use crate::table::printable;
use crate::update::installed::{By, Installed};
use crate::update::outside_a_session;
use crate::verbs::Load;
use crate::waits::Waits;
use crate::worktree_cmd::{Ask, on_terminal};
use crate::{app, plugins, secrets, sessions, style};
use made::Made;
use worktrees::Worktrees;

fn failed(problem: String, hint: &str) -> Fail {
    Fail::new(problem, hint).exiting(1)
}

fn counted(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        many => format!("{many} {what}s"),
    }
}

/// The secrets in the OS keychain. The plugin that keeps them is loaded alone, so that they
/// can be removed when the config does not read or turns it off.
struct Secrets {
    store: Arc<dyn SecretStore>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    names: Vec<String>,
}

impl Secrets {
    fn read() -> Result<Self, Fail> {
        let policy = servo_agent_core::ProjectConfigPolicy::IgnoreUntrusted;
        // Plugins are told how far the folder is trusted, which reads all of it. This has
        // nothing in it.
        let empty = tempfile::tempdir().map_err(|error| {
            failed(
                format!("a temporary folder could not be made: {error}"),
                "check that there is space in the folder for temporary files",
            )
        })?;
        let sources = app::sources_at(Some(empty.path()), policy, &app::Given::default())?;
        let needed: Vec<_> = plugins::builtins()
            .into_iter()
            .filter(|plugin| ["core", "secrets"].contains(&&*plugin.manifest().id))
            .collect();
        let set = plugins::register_from(
            &needed,
            &Default::default(),
            &Default::default(),
            &sources,
            Load::Listing,
        )
        .map_err(app::fail_plugin)?;
        let store = secrets::store_of(&set)?;
        let entries = store.list().map_err(secrets::store_error)?;
        Ok(Self {
            store,
            statuses: plugins::statuses(&set),
            names: entries.into_iter().map(|entry| entry.name).collect(),
        })
    }

    fn remove(&self) -> Result<(), Fail> {
        let _waits = Waits::say(self.statuses.clone());
        for name in &self.names {
            self.store
                .remove(name)
                .map_err(|error| secrets::store_error(error).exiting(1))?;
        }
        Ok(())
    }
}

/// What `--data` removes.
struct Data {
    secrets: Secrets,
    worktrees: Worktrees,
    made: Made,
}

impl Data {
    fn read(home: &Path) -> Result<Self, Fail> {
        Ok(Self {
            secrets: Secrets::read()?,
            worktrees: Worktrees::read(&home.join(WORKTREES_DIR)),
            made: made::read(home).map_err(|error| {
                failed(
                    format!("{} could not be read: {error}", home.display()),
                    "check that the folder is yours",
                )
            })?,
        })
    }

    fn remove(&self, home: &Path) -> Result<(), Fail> {
        let again = "nothing after it was removed; run it again when that is fixed";
        self.secrets.remove()?;
        for worktree in &self.worktrees.goes {
            worktree.remove().map_err(|refusal| {
                let path = worktree.path.display();
                failed(
                    format!(
                        "the worktree {path} could not be removed: {}",
                        refusal.problem
                    ),
                    again,
                )
            })?;
        }
        worktrees::remove_empty(&home.join(WORKTREES_DIR));
        for path in &self.made.goes {
            storage::remove(path).map_err(|error| {
                failed(
                    format!("{} could not be removed: {error}", path.display()),
                    again,
                )
            })?;
        }
        // Each refuses to go while something is in it, which was listed as what stays.
        for folder in self.made.folders.iter().map(PathBuf::as_path).chain([home]) {
            let _ = fs::remove_dir(folder);
        }
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.secrets.names.is_empty() && self.worktrees.goes.is_empty() && self.made.goes.is_empty()
    }
}

/// Everything there is to say and do.
struct Plan {
    installed: Installed,
    home: PathBuf,
    /// What paths are shown from.
    user: Option<PathBuf>,
    data: Option<Data>,
}

impl Plan {
    fn removes_program(&self) -> bool {
        self.installed.by == By::Release
    }

    fn shown(&self, path: &Path) -> String {
        let user = self.user.as_deref();
        match user.and_then(|user| path.strip_prefix(user).ok()) {
            Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
            Some(rest) => printable(&format!("~/{}", rest.display())),
            None => printable(&path.display().to_string()),
        }
    }

    /// What goes, a line each. A folder's are one line.
    fn goes(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.removes_program() {
            lines.push(self.shown(&self.installed.program));
        }
        let Some(data) = &self.data else {
            return lines;
        };
        let in_home = |path: &&PathBuf| path.parent() == Some(self.home.as_path());
        let goes = || data.made.goes.iter();
        let mut made: Vec<_> = goes()
            .filter(in_home)
            .map(|path| (path, self.shown(path)))
            .collect();
        made.extend(data.made.folders.iter().filter_map(|folder| {
            let below: Vec<_> = goes().filter(|path| path.starts_with(folder)).collect();
            let sizes = below.iter().map(|path| storage::space(path).unwrap_or(0));
            let size = crate::storage::size(sizes.sum());
            let line = format!(
                "{}, {}, {size}",
                self.shown(folder),
                counted(below.len(), "item")
            );
            (!below.is_empty()).then_some((folder, line))
        }));
        made.sort();
        lines.extend(made.into_iter().map(|(_, line)| line));
        lines.extend(data.worktrees.goes.iter().map(|worktree| {
            format!(
                "{}, a worktree with nothing of its own",
                self.shown(&worktree.path)
            )
        }));
        let names = &data.secrets.names;
        if !names.is_empty() {
            let secrets = counted(names.len(), "secret");
            lines.push(format!(
                "{secrets} in the OS keychain: {}",
                printable(&names.join(", "))
            ));
        }
        lines
    }

    /// What stays, a line each.
    fn stays(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let program = self.shown(&self.installed.program);
        match &self.installed.by {
            By::Release => {}
            By::Cargo { .. } => lines.push(format!("{program}, which Cargo installed")),
            By::Source => lines.push(format!("{program}, which was built from source")),
        }
        let Some(data) = &self.data else {
            if self.home.exists() {
                let home = self.shown(&self.home);
                lines.push(format!("{home}, with your config and sessions"));
            }
            lines.push("your secrets, in the OS keychain".to_owned());
            return lines;
        };
        let worktrees = data.worktrees.stays.iter();
        lines.extend(worktrees.map(|(path, why)| format!("{}: {why}", self.shown(path))));
        let made = data.made.stays.iter();
        lines.extend(made.map(|path| {
            let what = match *path == self.home.join(EXPORTS_DIR) {
                true => "with the sessions you exported",
                false => "which Servo did not make",
            };
            format!("{}, {what}", self.shown(path))
        }));
        lines
    }

    fn text(&self) -> String {
        let list = |title: &str, lines: Vec<String>| match lines.is_empty() {
            true => String::new(),
            false => format!("{title}\n  {}\n", lines.join("\n  ")),
        };
        list("This goes:", self.goes()) + &list("This stays:", self.stays())
    }

    /// The last thing that is said.
    fn end(&self) -> String {
        let mut said = match (self.removes_program(), &self.data) {
            (true, _) => "Servo is removed.".to_owned(),
            (false, Some(data)) if !data.is_empty() => "Servo's data is removed.".to_owned(),
            (false, _) => String::new(),
        };
        let mut add = |line: String| {
            if !said.is_empty() {
                said.push(' ');
            }
            said.push_str(&line);
        };
        if let Some(command) = self.installed.by.uninstall_command() {
            add(format!(
                "Cargo installed the program. Remove it with: {command}"
            ));
        }
        if self.installed.by == By::Source {
            let program = self.shown(&self.installed.program);
            add(format!(
                "The program was built from source. Delete {program} to remove it."
            ));
        }
        if self.home.exists() {
            let home = self.shown(&self.home);
            add(match self.data {
                None => format!("Your config and sessions are still in {home}."),
                Some(_) => {
                    format!("What Servo did not make, or holds your work, is still in {home}.")
                }
            });
        }
        said
    }
}

/// How many sessions something has open under `home`: a terminal, or a run.
fn open_sessions(home: &Path) -> Result<usize, Fail> {
    let running = Running::read(home).map_err(|error| running::unread(&error))?;
    let store = SessionStore::new(home);
    let entries = match fs::read_dir(store.root()) {
        Ok(entries) => entries,
        Err(_) => return Ok(running.len()),
    };
    let mut held = 0;
    for entry in entries.flatten() {
        let id = SessionId::from(entry.file_name().to_string_lossy().into_owned());
        // A session in a process of its own is held by that one.
        if running.of(&id).is_some() {
            continue;
        }
        match store.holder(&id) {
            Ok(None) | Err(StoreError::NotFound(_) | StoreError::InvalidId(_)) => {}
            Ok(Some(_)) => held += 1,
            Err(error) => return Err(sessions::fail(error)),
        }
    }
    Ok(running.len() + held)
}

fn refuse_open(home: &Path) -> Result<(), Fail> {
    match open_sessions(home)? {
        0 => Ok(()),
        count => Err(failed(
            format!(
                "{} still open",
                match count {
                    1 => "1 session is".to_owned(),
                    many => format!("{many} sessions are"),
                }
            ),
            "end them with servo session stop --all, and wait for a servo run to finish",
        )),
    }
}

/// Fail when the program cannot be taken out of its folder.
fn check_writable(installed: &Installed) -> Result<(), Fail> {
    let folder = installed.folder();
    let probe = tempfile::Builder::new()
        .prefix(".servo.")
        .tempfile_in(folder);
    probe.map(drop).map_err(|error| {
        failed(
            format!("Servo cannot write to {}: {error}", folder.display()),
            "remove it the way it was installed",
        )
    })
}

pub(crate) fn run(args: &UninstallArgs) -> Result<u8, Fail> {
    outside_a_session("servo uninstall")?;
    let mut on_terminal = on_terminal;
    let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
        true => Some(&mut on_terminal),
        false => None,
    };
    let installed = Installed::read()?;
    uninstall(args, installed, sessions::home()?, ask, &mut Out::stdout())
}

fn uninstall(
    args: &UninstallArgs,
    installed: Installed,
    home: PathBuf,
    ask: Option<Ask<'_>>,
    out: &mut Out<impl io::Write>,
) -> Result<u8, Fail> {
    if !args.dry_run {
        refuse_open(&home)?;
        if installed.by == By::Release {
            check_writable(&installed)?;
        }
    }
    let user = std::env::var_os("HOME").filter(|user| !user.is_empty());
    let plan = Plan {
        data: args.data.then(|| Data::read(&home)).transpose()?,
        user: user.map(PathBuf::from),
        installed,
        home,
    };
    let nothing = !plan.removes_program() && plan.data.as_ref().is_none_or(Data::is_empty);
    out.text(plan.text())?;
    if args.dry_run {
        let open = open_sessions(&plan.home)?;
        if open > 0 {
            let open = counted(open, "open session");
            out.line(format!("First end {open} with servo session stop --all."))?;
        }
        return Ok(0);
    }
    if !nothing {
        if !args.yes && !agreed(&plan, ask)? {
            out.line("Nothing was removed.")?;
            return Ok(1);
        }
        // One may have been opened while the question waited.
        refuse_open(&plan.home)?;
        if let Some(data) = &plan.data {
            data.remove(&plan.home)?;
        }
        if plan.removes_program() {
            fs::remove_file(&plan.installed.program).map_err(|error| {
                let program = plan.installed.program.display();
                failed(
                    format!("{program} could not be removed: {error}"),
                    "delete it yourself",
                )
            })?;
        }
    }
    out.line(style::stdout(plan.end()))?;
    Ok(0)
}

fn agreed(plan: &Plan, ask: Option<Ask<'_>>) -> Result<bool, Fail> {
    let Some(ask) = ask else {
        return Err(Fail::new(
            "servo uninstall asks before it removes anything, and nobody is there to ask",
            "pass --yes to remove it, or --dry-run to only see it",
        ));
    };
    let question = match plan.data {
        Some(_) => "Remove all of this? It cannot be brought back. [y/N] ",
        None => "Remove Servo? [y/N] ",
    };
    let answer = ask(question).map_err(|error| {
        Fail::new(
            format!("the answer could not be read: {error}"),
            "pass --yes to remove it without a question",
        )
    })?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

#[cfg(test)]
mod tests;
