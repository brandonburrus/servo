//! `servo worktree`: list a repository's worktrees and remove one Servo made,
//! without a session.
//!
//! The listing and the account of what a removal loses are the `worktree`
//! plugin's, so both read as `/worktree` does. The removal itself is
//! [`Worktrees::remove`], as for a session.

use servo_agent_sdk::json::sorted;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::{ConfigOverride, SessionStore, load_sandbox_config};
use servo_agent_plugin_worktree::{assess, counts_of, git, removed_message};

use crate::args::{Fail, WorktreeArgs};
use crate::bare_hooks::{BareHooks, Removal, Said};
use crate::sandbox::SandboxPaths;
use crate::sessions::working::Working;
use crate::table::{Gives, column};
use crate::verbs::Verb;
use crate::worktree::Worktrees;
use crate::{app, manager, sessions, style, table};

/// What both commands read before they look at git.
struct Context {
    cwd: PathBuf,
    /// The person's home, which paths are shown from.
    home: Option<PathBuf>,
    worktrees: Worktrees,
    store: SessionStore,
    hooks: BareHooks,
}

impl Context {
    fn load(verb: &Verb, overrides: &[ConfigOverride]) -> Result<Self, Fail> {
        let sources = app::sources_for(verb.needs, overrides)?;
        let (setup, set) = app::load(verb, &sources)?;
        let sandbox = load_sandbox_config(&sources)
            .map_err(app::fail_from)?
            .sandbox;
        let servo_home = sources
            .servo_home()
            .map(|home| sessions::absolute_home(&home).unwrap_or(home));
        Ok(Self {
            cwd: sources.cwd.clone(),
            home: app::user_home(&sources.env),
            worktrees: Worktrees::read(&setup.plugins, true, &sources.env, servo_home)?,
            store: sessions::store_in(&sources)?.0,
            hooks: BareHooks::of(
                &setup,
                &Arc::new(set),
                sandbox,
                SandboxPaths::of(&sources)?,
                sources.env.clone(),
            ),
        })
    }

    fn entries(&self) -> Result<Vec<git::Entry>, Fail> {
        let entries = git::list(&self.cwd).map_err(|refusal| {
            Fail::new(
                refusal.problem.clone(),
                refusal
                    .hint
                    .clone()
                    .unwrap_or_else(|| "run it from inside a git repository".to_owned()),
            )
        })?;
        Ok(entries.into_iter().filter(|entry| !entry.bare).collect())
    }

    /// Whether Servo made the worktree at `entry`, which alone it removes.
    fn ours(&self, entry: &git::Entry) -> bool {
        !entry.main && self.worktrees.manages(&entry.path)
    }

    fn shown(&self, path: &Path) -> String {
        servo_agent_sdk::shown_path(path, self.home.as_deref())
    }
}

/// The worktrees `rm` may take, by the last part of their path, each with its branch.
pub(crate) fn removable(
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<Vec<(String, String)>, Fail> {
    let context = Context::load(verb, overrides)?;
    let entries = context.entries()?;
    Ok(entries
        .iter()
        .filter(|entry| context.ours(entry))
        .filter_map(|entry| {
            let name = entry.path.file_name()?.to_str()?.to_owned();
            Some((name, entry.branch.clone().unwrap_or_default()))
        })
        .collect())
}

/// Ask the person a question and answer what they typed.
pub(crate) type Ask<'a> = &'a mut dyn FnMut(&str) -> io::Result<String>;

/// Ask on standard output, and read a line from standard input.
pub(crate) fn on_terminal(question: &str) -> io::Result<String> {
    let mut out = io::stdout().lock();
    write!(out, "{question}")?;
    out.flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(answer)
}

pub(crate) fn run(
    args: WorktreeArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let context = Context::load(verb, overrides)?;
    let mut out = io::stdout().lock();
    match args {
        WorktreeArgs::Ls { json } => ls(&context, json, &mut out),
        WorktreeArgs::Rm { name, yes } => {
            let mut on_terminal = on_terminal;
            let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
                true => Some(&mut on_terminal),
                false => None,
            };
            drop(out);
            rm(&context, &name, yes, ask)
        }
    }
}

fn ls(context: &Context, json: bool, out: &mut dyn Write) -> Result<u8, Fail> {
    let entries = context.entries()?;
    let main = entries
        .iter()
        .find(|entry| entry.main)
        .map(|entry| entry.path.clone());
    let working = Working::read(&context.store, &[]).map_err(sessions::fail)?;
    let mut rows = Vec::with_capacity(entries.len());
    for entry in &entries {
        let held = working.holder(&context.store, &entry.path);
        let held = held.map_err(sessions::fail)?;
        let counts = counts_of(
            &entry.path,
            entry.branch.as_deref(),
            main.as_deref(),
            entry.main,
        );
        rows.push((entry, held, counts));
    }
    let text = if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(entry, held, counts)| {
                serde_json::json!({
                    "path": entry.path.to_string_lossy(),
                    "branch": entry.branch,
                    "main": entry.main,
                    "created_by_servo": context.ours(entry),
                    "session": held.as_ref().map(|(id, _)| id.to_string()),
                    "pid": held.as_ref().map(|(_, pid)| *pid),
                    "dirty": counts.dirty.map(|(count, _)| count),
                    "dirty_is_lower_bound": counts.dirty.is_some_and(|(_, more)| more),
                    "unmerged": counts.unmerged,
                })
            })
            .collect();
        format!("{}\n", sorted(serde_json::Value::Array(rows)))
    } else {
        let headers = vec![
            column("PATH", Gives::Start),
            column("BRANCH", Gives::End),
            column("SERVO", Gives::Nothing),
            column("SESSION", Gives::Id),
            column("DIRTY", Gives::Nothing),
            column("UNMERGED", Gives::Nothing),
        ];
        let rows = rows
            .iter()
            .map(|(entry, held, counts)| {
                let main = if entry.main { " (main)" } else { "" };
                vec![
                    format!("{}{main}", context.shown(&entry.path)),
                    entry
                        .branch
                        .clone()
                        .unwrap_or_else(|| "detached".to_owned()),
                    if context.ours(entry) { "yes" } else { "no" }.to_owned(),
                    held.as_ref().map_or_else(
                        || "-".to_owned(),
                        |(id, pid)| format!("{id} (process {pid})"),
                    ),
                    match counts.dirty {
                        Some((count, true)) => format!("{count}+"),
                        Some((count, false)) => count.to_string(),
                        None => "?".to_owned(),
                    },
                    counts
                        .unmerged
                        .map_or_else(|| "-".to_owned(), |count| count.to_string()),
                ]
            })
            .collect();
        table::render(headers, rows)
    };
    write!(out, "{text}").map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// The worktree `asked` names: a path to it, or the end of one.
fn chosen<'a>(
    entries: &'a [git::Entry],
    cwd: &Path,
    asked: &str,
    ours: impl Fn(&git::Entry) -> bool,
) -> Result<&'a git::Entry, Fail> {
    let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Ok(path) = fs::canonicalize(cwd.join(asked))
        && let Some(entry) = entries.iter().find(|entry| canonical(&entry.path) == path)
    {
        return Ok(entry);
    }
    let mut named: Vec<&git::Entry> = entries
        .iter()
        .filter(|entry| entry.path.ends_with(asked))
        .collect();
    // A name Servo drew wins over another checkout whose folder happens to share it.
    if named.iter().any(|entry| ours(entry)) {
        named.retain(|entry| ours(entry));
    }
    match named[..] {
        [only] => Ok(only),
        [] => Err(Fail::new(
            format!("there is no worktree named {asked}"),
            "servo worktree ls lists them",
        )),
        _ => {
            let paths: Vec<String> = named
                .iter()
                .map(|entry| entry.path.display().to_string())
                .collect();
            Err(Fail::new(
                format!("{asked} names more than one worktree: {}", paths.join(", ")),
                "give the path of the one to remove",
            ))
        }
    }
}

/// A removal Servo will not do: the two lines, and exit `1`.
fn refuse(problem: &str, hint: &str) -> Result<u8, Fail> {
    style::say(style::error(problem));
    style::say(style::hint(hint));
    Ok(1)
}

fn say(line: &str) -> Result<(), Fail> {
    let mut out = io::stdout().lock();
    writeln!(out, "{}", style::stdout(line)).map_err(write_error)
}

fn rm(context: &Context, asked: &str, yes: bool, ask: Option<Ask<'_>>) -> Result<u8, Fail> {
    let entries = context.entries()?;
    let entry = chosen(&entries, &context.cwd, asked, |entry| context.ours(entry))?;
    let shown = context.shown(&entry.path);
    let Some(main) = entries.iter().find(|entry| entry.main) else {
        return refuse(
            "this repository has no main checkout to remove a worktree from",
            "remove it with git worktree remove",
        );
    };
    if entry.main {
        return refuse(
            &format!("{shown} is the repository's main checkout, which is never removed"),
            "servo worktree ls lists the others",
        );
    }
    if !context.ours(entry) {
        return refuse(
            &format!("Servo did not create {shown}"),
            "remove it with git worktree remove if it should go",
        );
    }
    if let Some(reason) = &entry.locked {
        let because = match reason.is_empty() {
            true => String::new(),
            false => format!(" ({reason})"),
        };
        return refuse(
            &format!("{shown} is locked{because}"),
            &format!("run git worktree unlock {}", entry.path.display()),
        );
    }
    let path = fs::canonicalize(&entry.path).unwrap_or_else(|_| entry.path.clone());
    if fs::canonicalize(&context.cwd).is_ok_and(|cwd| cwd.starts_with(&path)) {
        return Err(Fail::new(
            format!("you are in {shown}"),
            format!(
                "run it from another folder, such as {}",
                main.path.display()
            ),
        ));
    }
    if let Some((id, pid)) = manager::holder_of(&context.store, &[], &path)? {
        return refuse(
            &format!("session {id} (process {pid}) works in {shown}"),
            "close that session first",
        );
    }
    let (removal, listed) = match assess(&shown, entry, &main.path) {
        Ok(assessed) => assessed,
        Err(refusal) => return refuse(&refusal.problem, "check it with git status"),
    };
    if !removal.notes.is_empty() {
        say(&removal.notes.join("\n\n"))?;
    }
    let name = entry.branch.clone().unwrap_or_else(|| {
        entry
            .path
            .file_name()
            .map_or_else(String::new, |leaf| leaf.to_string_lossy().into_owned())
    });
    if yes {
        // A flag cannot agree to a loss nobody has read.
        if removal.force || !removal.lost.is_empty() {
            let lost = match removal.lost.is_empty() {
                true => "changes git did not finish listing".to_owned(),
                false => removal.lost.join(" and "),
            };
            return Err(Fail::new(
                format!("removing {shown} would delete {lost}"),
                "run it without --yes, and answer once you have read what goes",
            ));
        }
    } else {
        let Some(ask) = ask else {
            return Err(Fail::new(
                "there is no terminal to ask on",
                "pass --yes, which removes a worktree with nothing to lose",
            ));
        };
        let question = style::stdout(format_args!("Remove worktree {name}? [y/N] ")).to_string();
        let answer = ask(&question).map_err(|error| {
            Fail::new(
                format!("the answer could not be read: {error}"),
                "run it in a terminal",
            )
        })?;
        if !["y", "yes"]
            .iter()
            .any(|yes| answer.trim().eq_ignore_ascii_case(yes))
        {
            say("Nothing was removed")?;
            return Ok(0);
        }
    }
    let mut faults = Vec::new();
    let said = context.hooks.may_remove(
        Removal {
            path: &entry.path,
            branch: entry.branch.as_deref(),
            root: context.worktrees.resolved_root(),
            cwd: &context.cwd,
        },
        &mut faults,
    );
    for fault in faults {
        style::say(style::literal(format_args!("warning: {fault}")));
    }
    match said {
        Said::Go => {}
        Said::Blocked(reason) => {
            return refuse(
                &format!("a worktree_remove hook blocked the removal of {shown}: {reason}"),
                "nothing was removed; hooks.handlers in the config names the hook",
            );
        }
        Said::Interrupted => {
            return refuse(
                "stopped before the worktree_remove hooks had answered",
                "nothing was removed",
            );
        }
    }
    // Forcing deletes whatever is there now, and the files may have changed while
    // the question waited or a hook ran.
    if removal.force && git::uncommitted(&path).ok() != Some(listed) {
        return refuse(
            &format!("{shown} changed after you answered, so it is not removed"),
            "run it again to see what it holds now",
        );
    }
    let holder = |path: &Path| manager::holder_of(&context.store, &[], path);
    match context.worktrees.remove(&path, removal.force, holder) {
        Ok(removed) => {
            say(&removed_message(&shown, &removed))?;
            Ok(0)
        }
        Err(fail) => {
            fail.print();
            Ok(1)
        }
    }
}

fn write_error(error: io::Error) -> Fail {
    Fail::new(
        format!("the output could not be written: {error}"),
        "redirect stdout to a file or pipe",
    )
}

#[cfg(test)]
mod tests;
