//! Finding the files of a project by name.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use super::{Browse, FRESH, Folder, Ignored};
use crate::names::index::{Index, ROWS, SCAN_LIMIT, scan_with};

/// What was looked at, for the next key that is typed.
pub(super) struct Names {
    by_name: bool,
    own: Index,
    /// What git ignores, once somebody asked for it.
    ignored: Option<Index>,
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

    fn names(&self, by_name: bool, ignored: bool) -> Arc<Names> {
        let held = || self.names.lock().unwrap_or_else(PoisonError::into_inner);
        let known = held().as_ref().and_then(|(at, names)| {
            let fits = names.by_name == by_name && (names.ignored.is_some() || !ignored);
            (fits && at.elapsed() < FRESH).then(|| Arc::clone(names))
        });
        known.unwrap_or_else(|| {
            let folder = Folder {
                root: self.root.clone(),
                protected: self.denied.clone(),
            };
            let own = scan_with(&folder, by_name);
            let ignored = ignored.then(|| self.ignored(&own, by_name));
            let names = Arc::new(Names {
                by_name,
                own,
                ignored,
            });
            *held() = Some((Instant::now(), Arc::clone(&names)));
            names
        })
    }

    /// What git ignores, beside what is in `own`. The folders nearest to the top come first, so
    /// that one with very many files, such as `node_modules`, doesn't keep the others out.
    fn ignored(&self, own: &Index, by_name: bool) -> Index {
        let own: HashSet<&str> = own.paths().collect();
        let real = |path: &std::path::PathBuf| path.canonicalize().unwrap_or_else(|_| path.clone());
        let denied: Vec<_> = self.denied.iter().map(real).collect();
        let mut found = Vec::new();
        // Each folder with a `/` at its end, and whether it is ignored itself.
        let mut folders = VecDeque::from([(String::new(), false)]);
        while let Some((above, is_ignored)) = folders.pop_front() {
            let Ok(entries) = fs::read_dir(self.root.join(&above)) else {
                continue;
            };
            let mut entries: Vec<_> = entries
                .flatten()
                .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry)))
                .filter(|(name, _)| name != ".git" && (by_name || !name.starts_with('.')))
                .collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            // Read only for a folder that has something `own` lacks.
            let mut rules = None;
            for (name, entry) in entries {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let full = entry.path();
                if !(kind.is_dir() || kind.is_file())
                    || denied.iter().any(|path| full.starts_with(path))
                {
                    continue;
                }
                let path = format!("{above}{name}{}", if kind.is_dir() { "/" } else { "" });
                let covered = is_ignored
                    || !own.contains(path.as_str())
                        && rules
                            .get_or_insert_with(|| {
                                Ignored::on_the_way(self, above.trim_end_matches('/')).ok()
                            })
                            .as_ref()
                            .is_some_and(|rules| rules.covers(&full, kind.is_dir()));
                if covered {
                    found.push((path.clone(), kind.is_dir()));
                    if found.len() >= SCAN_LIMIT {
                        return Index::of(found);
                    }
                }
                if kind.is_dir() && (covered || own.contains(path.as_str())) {
                    folders.push_back((path, covered));
                }
            }
        }
        Index::of(found)
    }
}
