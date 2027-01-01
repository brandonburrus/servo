//! What git brought into the checkout: commits that arrived by a pull, a merge, a rebase,
//! or a branch switch.
//!
//! A snapshot holds files, and two of them differ by a pull just as they differ by an edit.
//! So each one remembers the commit the checkout was at. When that commit is another one
//! later, the earlier snapshot is brought to it first: it gets every change that came with
//! commits made elsewhere, and none of a commit made here since. What is left between the
//! two is what was edited.
//!
//! The checkout's git is not run for this. Its `HEAD`, its log, and its refs are read as
//! files, and the commits through the objects the shadow borrows. Where one of them cannot
//! be read, the snapshot stays as it is, and what a pull brought counts as a change.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use servo_agent_plugin_sdk::read_unlinked;

use super::{Change, Shadow, State, Status, io_refusal, paths};
use crate::git::Refusal;

/// The most that is read of one of git's own files. A repository with a hundred thousand
/// refs stays below it.
const MOST: u64 = 32 * 1024 * 1024;

/// How deep the names of remote branches are followed.
const DEEPEST: usize = 16;

/// Whether `text` is a whole object id, and not a name or an option.
fn is_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// One line of the checkout's log of where its `HEAD` was.
#[derive(Debug, PartialEq, Eq)]
struct Move<'a> {
    from: &'a str,
    to: &'a str,
    at: i64,
    what: &'a str,
}

impl<'a> Move<'a> {
    /// `<old> <new> <name> <<email>> <seconds> <zone>\t<what>`
    fn parse(line: &'a str) -> Option<Self> {
        let (line, what) = line.split_once('\t').unwrap_or((line, ""));
        let (ids, when) = line.rsplit_once("> ")?;
        let mut ids = ids.splitn(3, ' ');
        let (from, to) = (ids.next()?, ids.next()?);
        let at = when.split(' ').next()?.parse().ok()?;
        (is_id(from) && is_id(to)).then_some(Self { from, to, at, what })
    }

    /// Whether git made the commit just then, and did not only go to one that was there.
    fn made(&self) -> bool {
        let starts = ["commit", "cherry-pick", "revert", "am"];
        let steps = [
            "Merge made by",
            "(pick)",
            "(reword)",
            "(edit)",
            "(squash)",
            "(fixup)",
            "(continue)",
        ];
        starts.iter().any(|start| self.what.starts_with(start))
            || steps.iter().any(|step| self.what.contains(step))
    }
}

/// A commit, as far as it matters who made it.
struct Commit {
    committed: i64,
    authored: i64,
    parents: Vec<String>,
}

impl Shadow {
    fn git_file(&self, dir: &Path, name: &str) -> Option<String> {
        let bytes = read_unlinked(dir, Path::new(name), MOST).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The commit the checkout is at. `None` before its first one, and where its refs are not
    /// kept in files.
    pub(super) fn checkout(&self) -> Option<String> {
        let head = self.git_file(&self.git_dir, "HEAD")?;
        let head = head.trim();
        let Some(name) = head.strip_prefix("ref: ") else {
            return is_id(head).then(|| head.to_owned());
        };
        if let Some(id) = self.git_file(&self.common, name) {
            return Some(id.trim().to_owned()).filter(|id| is_id(id));
        }
        let packed = self.git_file(&self.common, "packed-refs")?;
        packed.lines().find_map(|line| {
            let (id, named) = line.split_once(' ')?;
            (named == name && is_id(id)).then(|| id.to_owned())
        })
    }

    /// What other repositories have, as far as this one was told.
    fn remote_commits(&self) -> HashSet<String> {
        let mut found = HashSet::new();
        let packed = self.git_file(&self.common, "packed-refs");
        for line in packed.as_deref().unwrap_or_default().lines() {
            if let Some((id, name)) = line.split_once(' ')
                && name.starts_with("refs/remotes/")
                && is_id(id)
            {
                found.insert(id.to_owned());
            }
        }
        // Each line starts with an id. The latest fetch may have been of no remote.
        let fetched = self.git_file(&self.git_dir, "FETCH_HEAD");
        for line in fetched.as_deref().unwrap_or_default().lines() {
            let id = line.split('\t').next().unwrap_or_default();
            if is_id(id) {
                found.insert(id.to_owned());
            }
        }
        self.loose_refs("refs/remotes", DEEPEST, &mut found);
        found
    }

    fn loose_refs(&self, folder: &str, deep: usize, found: &mut HashSet<String>) {
        for entry in fs::read_dir(self.common.join(folder))
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let name = format!("{folder}/{name}");
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && deep > 0 => self.loose_refs(&name, deep - 1, found),
                Ok(kind) if kind.is_file() => {
                    let id = self.git_file(&self.common, &name).unwrap_or_default();
                    if is_id(id.trim()) {
                        found.insert(id.trim().to_owned());
                    }
                }
                _ => {}
            }
        }
    }

    /// The tree of `state` with everything that commits from elsewhere brought until the
    /// checkout was at `to`, or until now when that is `None`.
    pub(super) fn brought_to(&self, state: &State, to: Option<&str>) -> Result<String, Refusal> {
        let now = self.checkout();
        let same = || Ok(state.tree.clone());
        let Some(at) = to.or(now.as_deref()) else {
            return same();
        };
        // The other side of a merge that waits for its conflicts to be solved is in the files.
        let merging = (to.is_none() || to == now.as_deref())
            .then(|| self.git_file(&self.git_dir, "MERGE_HEAD"))
            .flatten();
        let merging = merging.as_deref().unwrap_or_default();
        let merging = merging.lines().map(str::trim).filter(|id| is_id(id));
        let mut tips = vec![at];
        tips.extend(merging);
        if tips.len() == 1 && state.checkout.as_deref() == Some(at) {
            return same();
        }
        let Some(from) = self.checkout_of(state) else {
            return same();
        };
        // A shallow clone can lack a commit that git asks for.
        let Ok(Some(brought)) = self.brought(&from, &tips, state.at) else {
            return same();
        };
        self.merged(&from, &state.tree, &brought)
    }

    /// The commit the checkout was at when `state` was kept. A Servo that did not write it
    /// down leaves it to the checkout's log.
    pub(super) fn checkout_of(&self, state: &State) -> Option<String> {
        state.checkout.clone().or_else(|| {
            let log = self.git_file(&self.git_dir, "logs/HEAD")?;
            let mut moves = log.lines().rev().filter_map(Move::parse);
            let last = moves.find(|line| line.at <= state.at)?;
            Some(last.to.to_owned())
        })
    }

    /// The state that `tips` have without the commits that were made here since `since`, as
    /// something git reads a tree from. `None` when that is `from`, or cannot be told.
    fn brought(&self, from: &str, tips: &[&str], since: i64) -> Result<Option<String>, Refusal> {
        // One that the checkout's git has deleted. Without it there is no end to the walk.
        let known = self
            .repo
            .output(&["cat-file", "-e", &format!("{from}^{{commit}}")], b"")?;
        if !known.success {
            return Ok(None);
        }
        let log = self.git_file(&self.git_dir, "logs/HEAD");
        let log = log.as_deref().unwrap_or_default().lines();
        let log: Vec<Move<'_>> = log.filter_map(Move::parse).collect();
        let log = || log.iter().filter(|line| line.at >= since);
        let made: HashSet<&str> = log()
            .filter(|line| line.made())
            .map(|line| line.to)
            .collect();
        // What an amended commit took the place of, which stands for its parents here.
        let amended: HashMap<&str, &str> = log()
            .filter(|line| line.what.starts_with("commit (amend)") && line.from != line.to)
            .map(|line| (line.to, line.from))
            .collect();

        let mut asked: String = tips.iter().map(|tip| format!("{tip}\n")).collect();
        for old in amended.values() {
            asked.push_str(&format!("{old}\n"));
        }
        asked.push_str(&format!("^{from}\n"));
        let format = "--format=%H %ct %at %P";
        let args = [
            "log",
            "--ignore-missing",
            "--no-show-signature",
            format,
            "--stdin",
        ];
        let listed = self.repo.run_stdin(&args, asked.as_bytes())?;
        let mut commits = HashMap::new();
        for line in listed.lines() {
            let mut fields = line.split(' ');
            let number = |field: Option<&str>| field.and_then(|field| field.parse().ok());
            if let Some(id) = fields.next()
                && let Some(committed) = number(fields.next())
                && let Some(authored) = number(fields.next())
            {
                let commit = Commit {
                    committed,
                    authored,
                    parents: fields.filter(|id| is_id(id)).map(str::to_owned).collect(),
                };
                commits.insert(id, commit);
            }
        }
        for remote in self.remote_commits() {
            asked.push_str(&format!("^{remote}\n"));
        }
        let args = ["rev-list", "--ignore-missing", "--stdin"];
        let local = self.repo.run_stdin(&args, asked.as_bytes())?;
        let local: HashSet<&str> = local.lines().collect();

        // Made here: by this checkout, or by another worktree of the repository, such as an
        // agent's. A commit that a rebase only moved, or that was picked from elsewhere, keeps
        // the date it was written at.
        let made_here = |id: &str, commit: &Commit| {
            commit.committed >= since
                && (amended.contains_key(id)
                    || commit.authored >= since && (made.contains(id) || local.contains(id)))
        };
        let mut left: Vec<&str> = tips.to_vec();
        let mut seen = HashSet::new();
        let mut ends: Vec<&str> = Vec::new();
        while let Some(id) = left.pop() {
            if !seen.insert(id) {
                continue;
            }
            match commits.get(id) {
                Some(commit) if made_here(id, commit) => match amended.get(id) {
                    Some(old) => left.push(old),
                    None => left.extend(commit.parents.iter().rev().map(String::as_str)),
                },
                _ => ends.push(id),
            }
        }
        if ends.len() > 1 {
            let mut args = vec!["merge-base", "--independent"];
            args.extend(&ends);
            let kept = self.repo.run(&args)?;
            ends.retain(|end| kept.lines().any(|kept| kept == *end));
        }
        // What was made here joined them, so they are joined here too.
        let mut ends = ends.into_iter();
        let Some(first) = ends.next() else {
            return Ok(None);
        };
        let mut brought = first.to_owned();
        for end in ends {
            let base = self.repo.output(&["merge-base", first, end], b"")?;
            if base.success {
                let base = base.text()?;
                brought = self.merged(base.trim(), &brought, end)?;
            }
        }
        Ok((brought != from).then_some(brought))
    }

    /// `ours` with what `theirs` changed of `old`, as a tree. Lines that both changed stay as
    /// `ours` has them, and so does a file without lines. What a rule ignores is not added,
    /// since no capture has it.
    fn merged(&self, old: &str, ours: &str, theirs: &str) -> Result<String, Refusal> {
        let whole = |change: &Change| !change.lossy && !change.gitlink;
        let mine = self.changes(old, ours)?;
        let mine: HashMap<&str, &Change> = mine
            .iter()
            .map(|change| (change.path.as_str(), change))
            .collect();
        let mut entries = String::new();
        let mut added = Vec::new();
        let mut taken = HashSet::new();
        let changed = self.changes(old, theirs)?;
        // What goes comes first, so that a folder can take the place of a file.
        let (gone, there): (Vec<&Change>, Vec<&Change>) = changed
            .iter()
            .filter(|change| whole(change))
            .partition(|change| change.status == Status::Deleted);
        for change in gone.into_iter().chain(there) {
            let (mode, id) = match mine.get(change.path.as_str()) {
                None => (change.new_mode.clone(), change.new_oid.clone()),
                Some(mine) => match self.merged_file(mine, change)? {
                    Some(id) => (mine.new_mode.clone(), id),
                    None => continue,
                },
            };
            // Mode 0 takes the file out.
            let mode = mode.trim_start_matches('0');
            let mode = if mode.is_empty() { "0" } else { mode };
            entries.push_str(&format!("{mode} {id}\t{}\0", change.path));
            if change.status != Status::Deleted {
                taken.insert(change.path.as_bytes());
            }
        }
        let scratch = self.repo.with_index(self.plugin_dir.join("restore-index"));
        scratch.run(&["read-tree", ours])?;
        let args = ["update-index", "--replace", "-z", "--index-info"];
        scratch.output(&args, entries.as_bytes())?.bytes()?;
        let args = [
            "ls-files",
            "--cached",
            "--ignored",
            "--exclude-standard",
            "-z",
        ];
        let ignored = scratch.output(&args, b"")?.bytes()?;
        for path in paths(&ignored).filter(|path| taken.contains(path)) {
            added.extend_from_slice(path);
            added.push(0);
        }
        if !added.is_empty() {
            let args = ["update-index", "--force-remove", "-z", "--stdin"];
            scratch.output(&args, &added)?.bytes()?;
        }
        let tree = scratch.run(&["write-tree", "--missing-ok"])?;
        Ok(tree.trim().to_owned())
    }

    /// The content of a file that both sides changed. `None` when it stays as it is in ours.
    fn merged_file(&self, ours: &Change, theirs: &Change) -> Result<Option<String>, Refusal> {
        let is_file = |mode: &str| mode.starts_with("100");
        let same = ours.old_oid == ours.new_oid || ours.new_oid == theirs.new_oid;
        let modes = [&ours.old_mode, &ours.new_mode, &theirs.new_mode];
        if !modes.into_iter().all(|mode| is_file(mode)) || same {
            // Only the mode is ours, and the content theirs.
            let only_mode = ours.old_oid == ours.new_oid && is_file(&theirs.new_mode);
            return Ok(only_mode.then(|| theirs.new_oid.clone()));
        }
        let mut files = Vec::new();
        for (name, id) in [
            ("merge-ours", &ours.new_oid),
            ("merge-old", &ours.old_oid),
            ("merge-theirs", &theirs.new_oid),
        ] {
            let path = self.plugin_dir.join(name);
            let content = self.repo.output(&["cat-file", "blob", id], b"")?.bytes()?;
            fs::write(&path, content).map_err(|error| io_refusal("write", &path, &error))?;
            files.push(path);
        }
        let names: Vec<_> = files.iter().map(|path| path.to_string_lossy()).collect();
        let args = [
            "merge-file",
            "-p",
            "-q",
            "--ours",
            &names[0],
            &names[1],
            &names[2],
        ];
        let merged = self.repo.output(&args, b"");
        for path in &files {
            let _ = fs::remove_file(path);
        }
        // It fails for a file without lines.
        let merged = merged?;
        if !merged.success {
            return Ok(None);
        }
        let args = ["hash-object", "-w", "--no-filters", "--stdin"];
        let id = self.repo.output(&args, &merged.stdout)?.text()?;
        Ok(Some(id.trim().to_owned()))
    }
}

#[cfg(test)]
mod tests;
