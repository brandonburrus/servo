//! Files that changed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use servo_agent_plugin_sdk::RunItem;

use super::{Found, Known, Place, Source, listed, only};

const EXAMPLE: &str = "`files: { paths: [\"docs/**\"] }`";

/// How long files have to be still, so that a run does not start in the middle of a change.
const STILL: Duration = Duration::from_secs(10);

/// How much is looked at. More than this would keep the disk busy at each check.
const ENTRIES_MAX: usize = 200_000;
const MATCHES_MAX: usize = 20_000;

/// When a file changed, in milliseconds, and how large it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp(i64, u64);

pub(super) fn read(value: Value) -> Result<Source, String> {
    let paths = only(value, "paths", EXAMPLE).map_err(|why| format!("on: files: {why}"))?;
    let Value::Array(entries) = &paths else {
        return Err(format!("on: files: paths must be a list, as in {EXAMPLE}"));
    };
    let mut read = Vec::new();
    for entry in entries {
        match entry.as_str() {
            Some(path) if !path.is_empty() && !path.starts_with('/') && !path.contains("..") => {
                read.push(path.trim_start_matches("./").to_owned());
            }
            _ => {
                return Err(format!(
                    "on: files: {entry} is not a path in cwd, such as \"docs/**\""
                ));
            }
        }
    }
    if read.is_empty() {
        return Err(format!("on: files: paths is empty; write {EXAMPLE}"));
    }
    set(&read)?;
    Ok(Source::Files { paths: read })
}

/// What `paths` match. `*` stays in a folder and `**` does not.
fn set(paths: &[String]) -> Result<GlobSet, String> {
    let mut set = GlobSetBuilder::new();
    for path in paths {
        let glob = GlobBuilder::new(path).literal_separator(true).build();
        set.add(glob.map_err(|error| format!("on: files: {error}"))?);
    }
    set.build().map_err(|error| format!("on: files: {error}"))
}

pub(super) fn ask(
    place: &Place<'_>,
    paths: &[String],
    before: Option<&Known>,
) -> Result<Found, String> {
    let ways: Vec<_> = paths.iter().map(|path| Way::of(path)).collect();
    let is = matching(place.cwd, &set(paths)?, &ways)?;
    let Some(Known::Files(was)) = before else {
        return Ok(Found::nothing(Known::Files(is)));
    };
    let is_new = |(path, stamp): &(&PathBuf, &Stamp)| was.get(*path) != Some(*stamp);
    let changed: Vec<_> = is.iter().filter(is_new).collect();
    let still = place.now.as_millisecond() - i64::try_from(STILL.as_millis()).unwrap_or(i64::MAX);
    // One can change while this looks. A time far ahead says nothing about now.
    let soon = place.now.as_millisecond() + 60_000;
    let moves = |stamp: &Stamp| (still..=soon).contains(&stamp.0);
    if changed.iter().any(|(_, stamp)| moves(stamp)) {
        return Ok(Found {
            unsettled: true,
            ..Found::nothing(Known::Files(was.clone()))
        });
    }

    let mut lines = Vec::new();
    let mut ours = 0;
    for (path, stamp) in changed {
        let at = Timestamp::from_millisecond(stamp.0).unwrap_or(place.now);
        match place.is_our_change(at) {
            true => ours += 1,
            false if was.contains_key(path) => lines.push((path.clone(), "changed")),
            false => lines.push((path.clone(), "new")),
        }
    }
    let gone: Vec<_> = was.keys().filter(|path| !is.contains_key(*path)).collect();
    // Nothing says when a file went, so one is a run's if any worked since the last look.
    let since = place.before.unwrap_or(place.now);
    let away = |path: &&PathBuf| {
        let dir = place.cwd.join(path);
        let dir = dir
            .ancestors()
            .skip(1)
            .find_map(|dir| fs::metadata(dir).ok());
        let at = dir.and_then(|dir| dir.modified().ok());
        let at = at.and_then(|at| Timestamp::try_from(at).ok());
        place.is_our_change(at.unwrap_or(since).max(since))
    };
    for path in gone {
        match away(&path) {
            true => ours += 1,
            false => lines.push((path.clone(), "deleted")),
        }
    }

    let mut found = Found::nothing(Known::Files(is));
    if ours > 0 {
        let what = match ours {
            1 => "1 file".to_owned(),
            ours => format!("{ours} files"),
        };
        found
            .passed
            .push(format!("{what} changed while an automation worked there"));
    }
    lines.sort();
    let (path, title) = match lines.as_slice() {
        [] => return Ok(found),
        [(path, how)] => {
            let how = if *how == "new" { "is new" } else { how };
            let how = if how == "deleted" { "was deleted" } else { how };
            (path, format!("{} {how}", path.display()))
        }
        all => (&all[0].0, format!("{} files changed", all.len())),
    };
    let id = format!("{} {}", path.display(), place.now.as_millisecond());
    let lines: Vec<_> = lines
        .iter()
        .map(|(path, how)| format!("{} ({how})", path.display()))
        .collect();
    found
        .items
        .push(RunItem::new(id, title).with_text(listed(&lines)));
    Ok(found)
}

/// The folders in which a glob can match.
struct Way {
    /// Those that lead to the first part of it that is no plain name.
    through: PathBuf,
    /// How many names a match has, when that is known.
    names: Option<usize>,
}

impl Way {
    fn of(glob: &str) -> Self {
        let special = |part: &&str| part.contains(['*', '?', '[', ']', '{', '}', '\\']);
        let (folders, _) = glob.rsplit_once('/').unwrap_or_default();
        let folders = folders.split('/').filter(|part| !part.is_empty());
        let deep = glob.contains("**") || glob.contains('{');
        Self {
            through: folders.take_while(|part| !special(part)).collect(),
            names: (!deep).then(|| glob.split('/').count()),
        }
    }

    /// Whether something below `folder` can match.
    fn goes_into(&self, folder: &Path) -> bool {
        let leads = self.through.starts_with(folder) || folder.starts_with(&self.through);
        let names = folder.components().count();
        leads && self.names.is_none_or(|most| names < most)
    }
}

/// Every file below `cwd` that `set` matches, for which there are these `ways`. A link is not
/// followed.
fn matching(cwd: &Path, set: &GlobSet, ways: &[Way]) -> Result<BTreeMap<PathBuf, Stamp>, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![cwd.to_path_buf()];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if folder == cwd => {
                return Err(format!("{} cannot be read: {error}", cwd.display()));
            }
            // It can have gone meanwhile, or be closed.
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > ENTRIES_MAX {
                return Err(format!(
                    "{} has more than {ENTRIES_MAX} files and folders, which is too much to look \
                     through",
                    cwd.display()
                ));
            }
            let (path, Ok(kind)) = (entry.path(), entry.file_type()) else {
                continue;
            };
            let Ok(name) = path.strip_prefix(cwd) else {
                continue;
            };
            if kind.is_dir() {
                if entry.file_name() != ".git" && ways.iter().any(|way| way.goes_into(name)) {
                    folders.push(path);
                }
                continue;
            }
            if !set.is_match(name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let at = meta.modified().ok();
            let at = at.and_then(|at| Timestamp::try_from(at).ok());
            let at = at.map_or(0, Timestamp::as_millisecond);
            found.insert(name.to_path_buf(), Stamp(at, meta.len()));
            if found.len() > MATCHES_MAX {
                return Err(format!(
                    "more than {MATCHES_MAX} files match on: files, which is too much to look at"
                ));
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
