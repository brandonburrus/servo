//! What changed since the last turn, or the session, started.
//!
//! These states have refs of their own, which the history a person can undo to does not
//! push out: a turn with more commands than `max_history` is still compared whole.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use servo_agent_plugin_sdk::changes::git::{self as compare, Problem};
use servo_agent_plugin_sdk::{ChangeCause, ChangeSide, ChangedFile, FileDiff, TurnId};

use super::{Kind, Row, Shadow, Synced, checkout_line, io_refusal, rows_of, unix_now};
use crate::git::{Refusal, Repo};

/// The files before the session's first turn.
const SESSION_REF: &str = "refs/servo/session";

/// The files when the last turn started, and when it ended.
const TURN_START_REF: &str = "refs/servo/turn-start";
const TURN_END_REF: &str = "refs/servo/turn-end";

/// The same of the turn before that one, for whoever asks once the next one has started.
const EARLIER_START_REF: &str = "refs/servo/earlier-turn-start";
const EARLIER_END_REF: &str = "refs/servo/earlier-turn-end";

/// The file in the plugin's directory that has the first line of what the last turn was
/// asked.
const PROMPT: &str = "turn-prompt";

/// From when until now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Since {
    Turn,
    /// This turn, while it is one of the last two.
    OneTurn(TurnId),
    Session,
}

/// The files that differ since a state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Compared {
    pub(crate) files: Vec<ChangedFile>,
    /// Whether they are compared with the files as the turn left them, and not with the
    /// files now.
    pub(crate) ended: bool,
}

/// The files at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Now {
    tree: String,
    /// How many files changed since the newest restore point, which a restore keeps in one
    /// of their own first.
    pub(crate) unkept: usize,
}

fn refused(problem: Problem<Refusal>) -> Refusal {
    match problem {
        Problem::Git(refusal) => refusal,
        Problem::Unreadable(what) => Refusal::new(what),
        _ => Refusal::new("git could not compare the files"),
    }
}

/// The id of a call, and the files that its command changed.
pub(crate) type ByCommand = (String, Vec<ChangedFile>);

/// What those of the commands of `calls` changed that still have a row in `repo`. Only what
/// is kept there is read, and not the files as they are now.
pub(crate) fn commands(repo: &Repo, calls: &[String]) -> Result<Vec<ByCommand>, Refusal> {
    let calls: HashSet<&str> = calls.iter().map(String::as_str).collect();
    let mut rows = rows_of(repo)?;
    rows.retain(|row| {
        let call = row.call.as_deref();
        row.kind == Kind::Call && call.is_some_and(|call| calls.contains(call))
    });
    // A provider may use an id again, and then nobody can tell which of them is meant.
    let mut times: HashMap<String, usize> = HashMap::new();
    for call in rows.iter().filter_map(|row| row.call.clone()) {
        *times.entry(call).or_default() += 1;
    }
    rows.retain(|row| row.call.as_ref().is_some_and(|call| times[call] == 1));
    let pairs: Vec<_> = rows
        .iter()
        .map(|row| (row.before.as_str(), row.after.as_str()))
        .collect();
    let run = |args: &[&str], stdin: &[u8]| repo.output(args, stdin)?.bytes();
    let whole = compare::files_of_each(run, &pairs).map_err(refused);
    let files: Vec<_> = match whole {
        Ok(files) => files.into_iter().map(Some).collect(),
        Err(refusal) => {
            // Git may have pruned what one of them needs, which the others don't.
            let each = pairs.chunks(1).map(|pair| {
                let files = compare::files_of_each(run, pair).ok()?;
                files.into_iter().next()
            });
            let each: Vec<_> = each.collect();
            if each.iter().all(Option::is_none) {
                return Err(refusal);
            }
            each
        }
    };
    let calls = rows.iter().filter_map(|row| row.call.clone());
    let found = calls.zip(files);
    Ok(found
        .filter_map(|(call, files)| Some((call, files?)))
        .collect())
}

/// How a file that was compared in `repo` differs.
pub(crate) fn hunks(repo: &Repo, file: &ChangedFile, around: u32) -> Result<FileDiff, Refusal> {
    let run = |args: &[&str], stdin: &[u8]| repo.output(args, stdin)?.bytes();
    compare::hunks(run, file, around).map_err(refused)
}

/// What is kept in `plugin_dir` of the checkout at `root`, for who only reads what was
/// compared before. `None` when nothing is.
pub(crate) fn kept(plugin_dir: &Path, root: &Path) -> Option<Repo> {
    let git_dir = plugin_dir.join("repo");
    let index = plugin_dir.join("index");
    (git_dir.join("HEAD").is_file() && root.is_dir())
        .then(|| Repo::new(git_dir, root.to_owned(), index, None))
}

impl Shadow {
    /// Keep the files as they are at the start of a turn, with what it was asked. `None`
    /// when nobody here asked it anything. The files that are too large to be kept.
    pub(crate) fn turn_started(
        &self,
        turn: &TurnId,
        prompt: Option<&str>,
    ) -> Result<Vec<String>, Refusal> {
        let _guard = self.guard();
        // One line about a comparison, which reads without it.
        let _ = self.asked(prompt);
        let Synced { found, too_large } = self.sync()?;
        let tree = self.capture(found)?;
        let checkout = checkout_line(self.checkout().as_deref());
        let message = format!("turn {turn}\n\n{checkout}");
        let commit = self.commit(&tree, None, &message, unix_now())?;
        let mut commands = format!("update {TURN_START_REF} {commit}\n");
        let kept = [TURN_START_REF, TURN_END_REF].map(|name| self.kept(name));
        if let [Some((start, _)), Some((end, _))] =
            &kept.into_iter().collect::<Result<Vec<_>, _>>()?[..]
        {
            commands.push_str(&format!(
                "update {EARLIER_START_REF} {start}\nupdate {EARLIER_END_REF} {end}\n\
                 delete {TURN_END_REF}\n"
            ));
        } else {
            commands.push_str(&self.without(&[
                TURN_END_REF,
                EARLIER_START_REF,
                EARLIER_END_REF,
            ])?);
        }
        if self.state(SESSION_REF)?.is_none() {
            commands.push_str(&format!("create {SESSION_REF} {commit}\n"));
        }
        // What a person edits before the first command is then a change of its own.
        if self.head()?.is_none() {
            commands.push_str(&format!("create {} {commit}\n", super::HEAD_REF));
        }
        self.update_refs(&commands)?;
        Ok(too_large)
    }

    /// Forget the last turn when there is no room to keep the start of the next, which
    /// would otherwise be compared with it.
    pub(crate) fn turn_not_kept(&self) -> Result<(), Refusal> {
        let _guard = self.guard();
        let commands = self.without(&[
            TURN_START_REF,
            TURN_END_REF,
            EARLIER_START_REF,
            EARLIER_END_REF,
        ])?;
        self.update_refs(&commands)
    }

    /// What deletes those of `names` that there are.
    fn without(&self, names: &[&str]) -> Result<String, Refusal> {
        let mut commands = String::new();
        for name in names {
            if self.state(name)?.is_some() {
                commands.push_str(&format!("delete {name}\n"));
            }
        }
        Ok(commands)
    }

    /// The commit that `name` points to, with the first line of its message.
    fn kept(&self, name: &str) -> Result<Option<(String, String)>, Refusal> {
        let format = "--format=%(objectname) %(contents:subject)";
        let found = self.repo.run(&["for-each-ref", format, name])?;
        let found = found.trim().split_once(' ');
        Ok(found.map(|(commit, subject)| (commit.to_owned(), subject.to_owned())))
    }

    /// Whether a turn was kept at all, so that one that is missing had no room.
    pub(crate) fn kept_a_turn(&self) -> Result<bool, Refusal> {
        let _guard = self.guard();
        Ok(self.state(SESSION_REF)?.is_some())
    }

    /// Keep the files as they are at the end of the turn that started last. The files that
    /// are too large to be kept.
    pub(crate) fn turn_ended(&self) -> Result<Vec<String>, Refusal> {
        let _guard = self.guard();
        if self.state(TURN_START_REF)?.is_none() {
            return Ok(Vec::new());
        }
        let Synced { found, too_large } = self.sync()?;
        let tree = self.capture(found)?;
        let checkout = checkout_line(self.checkout().as_deref());
        let commit = self.commit(&tree, None, &format!("turn\n\n{checkout}"), unix_now())?;
        self.update_refs(&format!("update {TURN_END_REF} {commit}\n"))?;
        Ok(too_large)
    }

    fn asked(&self, prompt: Option<&str>) -> Result<(), Refusal> {
        let file = self.plugin_dir.join(PROMPT);
        let kept = match prompt {
            Some(prompt) => fs::write(&file, prompt),
            None => fs::remove_file(&file).or_else(|error| match error.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            }),
        };
        kept.map_err(|error| io_refusal("write", &file, &error))
    }

    /// The first line of what the last turn was asked.
    pub(crate) fn prompt(&self) -> Option<String> {
        fs::read_to_string(self.plugin_dir.join(PROMPT)).ok()
    }

    /// The files that differ since then. `None` when there was no such moment yet.
    pub(crate) fn compare(&self, since: Since) -> Result<Option<Compared>, Refusal> {
        let _guard = self.guard();
        let found = self.sync()?.found;
        let (start, end) = match since {
            Since::Turn => (TURN_START_REF, Some(TURN_END_REF)),
            Since::OneTurn(turn) => {
                let subject = format!("turn {turn}");
                let is = |name| Ok(self.kept(name)?.is_some_and(|(_, of)| of == subject));
                if is(TURN_START_REF)? {
                    (TURN_START_REF, Some(TURN_END_REF))
                } else if is(EARLIER_START_REF)? {
                    (EARLIER_START_REF, Some(EARLIER_END_REF))
                } else {
                    return Ok(None);
                }
            }
            Since::Session => (SESSION_REF, None),
        };
        let Some(start) = self.state(start)? else {
            return Ok(None);
        };
        let end = match end {
            Some(end) => self.state(end)?,
            None => None,
        };
        let ended = end.is_some();
        // Neither did a pull change a file, nor a rule that ignores one since then.
        let at = end.as_ref().and_then(|end| self.checkout_of(end));
        let start = self.without_ignored(&self.brought_to(&start, at.as_deref())?)?;
        let end = match end {
            Some(end) => self.without_ignored(&end.tree)?,
            None => self.capture(found)?,
        };
        let files = compare::files(
            |args, stdin| self.repo.output(args, stdin)?.bytes(),
            &start,
            &end,
        )
        .map_err(refused)?;
        Ok(Some(Compared { files, ended }))
    }

    /// What those of the commands of `calls` changed that still have a row.
    pub(crate) fn commands(&self, calls: &[String]) -> Result<Vec<ByCommand>, Refusal> {
        let _guard = self.guard();
        commands(&self.repo, calls)
    }

    /// How one of the files that [`compare`](Self::compare) found differs.
    pub(crate) fn hunks(&self, file: &ChangedFile, around: u32) -> Result<FileDiff, Refusal> {
        let _guard = self.guard();
        hunks(&self.repo, file, around)
    }

    /// What one of the files that [`compare`](Self::compare) found held on `side`.
    pub(crate) fn content(&self, file: &ChangedFile, side: ChangeSide) -> Result<Vec<u8>, Refusal> {
        let _guard = self.guard();
        let run = |args: &[&str], stdin: &[u8]| self.repo.output(args, stdin)?.bytes();
        compare::content(run, file, side).map_err(refused)
    }

    /// The files as they are now, for [`restore`](Self::restore) to compare with.
    pub(crate) fn now(&self) -> Result<Now, Refusal> {
        let _guard = self.guard();
        let found = self.sync()?.found;
        let tree = self.capture(found)?;
        let unkept = match self.head()? {
            Some(head) => self.changes(&self.brought_to(&head, None)?, &tree)?.len(),
            None => 0,
        };
        Ok(Now { tree, unkept })
    }

    /// What going back to before `row` would do to the files as they are `now`: each file
    /// from how it is to how it would be. It changes nothing.
    pub(crate) fn restore(&self, now: &Now, row: &Row) -> Result<Vec<ChangedFile>, Refusal> {
        let _guard = self.guard();
        let target = self.restorable_tree(row)?;
        let files = compare::files(
            |args, stdin| {
                // A file with another name is one that goes and one that comes back.
                let args: Vec<&str> = args
                    .iter()
                    .map(|arg| match *arg {
                        "--find-renames" => "--no-renames",
                        arg => arg,
                    })
                    .collect();
                self.repo.output(&args, stdin)?.bytes()
            },
            &now.tree,
            &target,
        );
        let mut files = files.map_err(refused)?;
        // A nested repository, which a restore never enters.
        let nested = |content: &Option<String>| {
            let content = content.as_deref();
            content.is_some_and(|content| content.starts_with("commit:"))
        };
        files.retain(|file| !nested(&file.content.0) && !nested(&file.content.1));
        Ok(files)
    }

    /// The paths that each of `rows` changed.
    pub(crate) fn paths(&self, rows: &[Row]) -> Result<Vec<Vec<String>>, Refusal> {
        let _guard = self.guard();
        self.changed_by(rows)
    }

    /// What changed each of `paths` in this session, oldest first. `None` for one that no
    /// row holds when rows were dropped, since one of those may have, and for one that
    /// changed since the last row of a session that is `busy`: the command that runs may
    /// have, and it has no row until it ends.
    pub(crate) fn causes(
        &self,
        paths: &[String],
        busy: bool,
    ) -> Result<Vec<Option<Vec<ChangeCause>>>, Refusal> {
        let mut rows = self.rows()?;
        rows.reverse();
        // The first row since the owner's latest message can stay when the ones after it
        // were dropped. What it changed may have been changed again by those, so only the
        // rows after the last gap can tell.
        let gap = rows
            .windows(2)
            .rposition(|pair| pair[1].seq != pair[0].seq + 1);
        rows.drain(..gap.map_or(0, |at| at + 1));
        let whole = rows.first().is_none_or(|row| row.seq == 1)
            && !super::history_was_removed(&self.plugin_dir);
        let _guard = self.guard();
        let mut found: HashMap<String, Vec<ChangeCause>> = HashMap::new();
        for (row, changed) in rows.iter().zip(self.changed_by(&rows)?) {
            let label = match row.kind {
                Kind::Outside => String::new(),
                _ => row.label.clone(),
            };
            let at_ms = u64::try_from(row.at).unwrap_or_default() * 1000;
            for path in changed {
                let cause = ChangeCause::new(label.clone(), at_ms, row.call.clone());
                found.entry(path).or_default().push(cause);
            }
        }
        let mut unsaid = HashSet::new();
        // What was edited since the last command has no row until the next one.
        let synced = self.sync()?.found;
        if let Some(head) = self.head()? {
            let now = self.capture(synced)?;
            let at_ms = u64::try_from(unix_now()).unwrap_or_default() * 1000;
            for change in self.changes(&self.brought_to(&head, None)?, &now)? {
                if busy {
                    unsaid.insert(change.path);
                    continue;
                }
                let cause = ChangeCause::new("", at_ms, None);
                found.entry(change.path).or_default().push(cause);
            }
        }
        Ok(paths
            .iter()
            .map(|path| match found.get(path) {
                _ if unsaid.contains(path) => None,
                Some(causes) => Some(causes.clone()),
                None => whole.then(Vec::new),
            })
            .collect())
    }

    /// The paths each of `rows` changed, from one run of git for all of them.
    fn changed_by(&self, rows: &[Row]) -> Result<Vec<Vec<String>>, Refusal> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        // Each line has a commit and what to compare it with.
        let asked: String = rows
            .iter()
            .map(|row| format!("{} {}\n", row.after, row.before))
            .collect();
        let args = [
            "diff-tree",
            "--stdin",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--always",
        ];
        let printed = self.repo.output(&args, asked.as_bytes())?.bytes()?;
        let mut changed = vec![Vec::new(); rows.len()];
        // The commit stands before its paths, in a field of its own.
        let mut at = None;
        for field in printed
            .split(|byte| *byte == 0)
            .filter(|field| !field.is_empty())
        {
            let next = at.map_or(0, |at: usize| at + 1);
            if rows
                .get(next)
                .is_some_and(|row| field.trim_ascii_end() == row.after.as_bytes())
            {
                at = Some(next);
            } else if let Some(at) = at {
                changed[at].push(String::from_utf8_lossy(field).into_owned());
            }
        }
        Ok(changed)
    }
}
