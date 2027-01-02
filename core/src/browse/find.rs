//! Finding the files of a project by name.

use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use super::{Browse, FRESH, Ignored};
use crate::names::index::{Index, ROWS, SCAN_LIMIT};

/// What was looked at, for the next key that is typed.
pub(super) struct Names {
    by_name: bool,
    own: Index,
    /// What git ignores, once somebody asked for it.
    ignored: Option<Index>,
    /// Whether some of the own ones were left out, because there are too many.
    is_cut: bool,
}

/// The paths that a text finds, each folder with a `/` at its end.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The best first, and what git ignores after the rest.
    pub paths: Vec<String>,
    /// Those of `paths` that git ignores.
    pub ignored: Vec<String>,
}

impl Browse {
    /// The paths that `text` finds. With `by_name` they are files, hidden ones too, found by
    /// their own names first. What git ignores is only among them when asked for.
    pub fn find(&self, text: &str, by_name: bool, ignored: bool) -> Found {
        let names = self.names(by_name, ignored);
        let all = |index: &Index| -> Vec<String> {
            let found = match by_name {
                true => index.named(text),
                false => index.matching(text),
            };
            found.into_iter().map(str::to_owned).collect()
        };
        let mut paths = all(&names.own);
        let others = names.ignored.as_ref().filter(|_| ignored);
        let mut others = others.map(all).unwrap_or_default();
        others.truncate(ROWS - paths.len());
        paths.extend_from_slice(&others);
        Found {
            paths,
            ignored: others,
        }
    }

    /// The one file whose path ends with each of `ends`, such as `ui/page.ts`. Nothing where
    /// several do, or could, since the folder has more files than are looked at. What git ignores
    /// is not looked at.
    pub fn ending(&self, ends: &[&str]) -> Vec<Option<String>> {
        if ends.is_empty() {
            return Vec::new();
        }
        let names = self.names(true, false);
        if names.is_cut {
            return vec![None; ends.len()];
        }
        let only = |end: &&str| names.own.only_file(end).map(str::to_owned);
        ends.iter().map(only).collect()
    }

    /// Every file that git does not ignore, hidden ones too, by its path from the folder on.
    #[must_use]
    pub fn files(&self) -> Vec<String> {
        let names = self.names(true, false);
        names.own.files().map(str::to_owned).collect()
    }

    fn names(&self, by_name: bool, ignored: bool) -> Arc<Names> {
        let held = || self.names.lock().unwrap_or_else(PoisonError::into_inner);
        let known = held().as_ref().and_then(|(at, names)| {
            let fits = names.by_name == by_name && (names.ignored.is_some() || !ignored);
            (fits && at.elapsed() < FRESH).then(|| Arc::clone(names))
        });
        known.unwrap_or_else(|| {
            let names = Arc::new(self.walk(by_name, ignored));
            *held() = Some((Instant::now(), Arc::clone(&names)));
            names
        })
    }

    /// One walk over the folder, which puts each entry among the own ones or the ignored
    /// ones. The folders nearest to the top come first, so that one with very many files,
    /// such as `node_modules`, doesn't keep the others out. What git ignores is only gone
    /// into when asked for.
    fn walk(&self, by_name: bool, ignored: bool) -> Names {
        let real = |path: &std::path::PathBuf| path.canonicalize().unwrap_or_else(|_| path.clone());
        let denied: Vec<_> = self.denied.iter().map(real).collect();
        let (mut own, mut others) = (Vec::new(), Vec::new());
        let mut is_cut = false;
        // Each folder with a `/` at its end, and the rules in it unless it is ignored itself.
        let mut folders = VecDeque::from([(String::new(), Some(Ignored::at_root(self)))]);
        while let Some((above, mut rules)) = folders.pop_front() {
            if own.len() >= SCAN_LIMIT && (!ignored || others.len() >= SCAN_LIMIT) {
                is_cut = true;
                break;
            }
            let folder = self.root.join(&above);
            let Ok(entries) = fs::read_dir(&folder) else {
                continue;
            };
            let mut entries: Vec<_> = entries
                .flatten()
                .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry)))
                .collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            // Those of the root are among its rules already.
            if !above.is_empty()
                && entries.iter().any(|(name, _)| name == ".gitignore")
                && let Some(rules) = &mut rules
            {
                rules.add(self, &folder, &folder.join(".gitignore"));
            }
            for (name, entry) in entries {
                if name == ".git" || (!by_name && name.starts_with('.')) {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let full = entry.path();
                if !(kind.is_dir() || kind.is_file())
                    || denied.iter().any(|path| full.starts_with(path))
                {
                    continue;
                }
                let covered = rules
                    .as_ref()
                    .is_none_or(|rules| rules.covers(&full, kind.is_dir()));
                let list = match covered {
                    true if !ignored => continue,
                    true => &mut others,
                    false => &mut own,
                };
                if list.len() >= SCAN_LIMIT {
                    is_cut |= !covered;
                    continue;
                }
                let path = format!("{above}{name}{}", if kind.is_dir() { "/" } else { "" });
                list.push((path.clone(), kind.is_dir()));
                if kind.is_dir() {
                    let inside = rules.as_ref().filter(|_| !covered).cloned();
                    folders.push_back((path, inside));
                }
            }
        }
        Names {
            by_name,
            is_cut,
            own: match by_name {
                true => Index::of(own),
                false => Index::new(own),
            },
            ignored: ignored.then(|| Index::of(others)),
        }
    }
}
