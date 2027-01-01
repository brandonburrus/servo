//! JSON files that only the owner can open, replaced whole. One that cannot be read is never
//! taken for one that is not there, because what is written next would then have nothing of it.

use std::collections::BTreeMap;
use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub(crate) use servo_agent_plugin_sdk::helpers::files::private_dir;
use servo_agent_plugin_sdk::helpers::files::{self, FileLock};

/// The most bytes read of one file. Nothing written here comes near it.
const MOST: u64 = 16 * 1024 * 1024;

/// How often a lock is tried while another process has it, and how far apart.
const TRIES: u32 = 100;
const NEXT_TRY: Duration = Duration::from_millis(10);

/// What a file keeps of one project, or a thing that a later version of Servo wrote, which
/// stays as it is.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Kept<T> {
    Known(T),
    Later(Value),
}

/// Lists by project, as a file has them.
#[derive(Debug, Serialize, Deserialize)]
#[serde(default, bound(deserialize = "T: Deserialize<'de>"))]
pub(crate) struct ByProject<T> {
    projects: BTreeMap<String, Vec<Kept<T>>>,
}

impl<T> Default for ByProject<T> {
    fn default() -> Self {
        Self {
            projects: BTreeMap::new(),
        }
    }
}

impl<T> ByProject<T> {
    /// What there is of `project` that this version knows.
    pub(crate) fn of(mut self, project: &str) -> Vec<T> {
        let all = self.projects.remove(project).unwrap_or_default();
        let known = all.into_iter().filter_map(|one| match one {
            Kept::Known(one) => Some(one),
            Kept::Later(_) => None,
        });
        known.collect()
    }

    /// Change that, and keep the rest.
    pub(crate) fn change<D>(&mut self, project: &str, change: impl FnOnce(&mut Vec<T>) -> D) -> D {
        let all = self.projects.entry(project.to_owned()).or_default();
        let (mut known, mut later) = (Vec::new(), Vec::new());
        for one in std::mem::take(all) {
            match one {
                Kept::Known(one) => known.push(one),
                Kept::Later(_) => later.push(one),
            }
        }
        let done = change(&mut known);
        all.extend(later);
        all.extend(known.into_iter().map(Kept::Known));
        done
    }
}

/// Make the folder `path` in one that is there.
pub(crate) fn private_dir_in(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        made => made,
    }
}

/// What the JSON file at `path` holds, or `None` when there is none.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    files::read_json(path, MOST).map_err(|error| {
        let why = format!("{} could not be read: {error}", path.display());
        io::Error::new(error.kind(), why)
    })
}

/// Replace `path` with `value`, so that a reader has the old text or the new one.
pub(crate) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let mut text = serde_json::to_vec(value)?;
    text.push(b'\n');
    files::replace(path, &text)
}

/// Hold the lock at `path` until what this returns is dropped. `None` when another process or
/// pass holds it.
pub(crate) fn lock(path: &Path) -> io::Result<Option<FileLock>> {
    match files::lock(path, Duration::ZERO) {
        Ok(lock) => Ok(Some(lock)),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => Ok(None),
        Err(error) => Err(error),
    }
}

/// The same after a short wait for whoever has it. No thread is kept waiting.
pub(crate) async fn lock_soon(path: &Path) -> io::Result<FileLock> {
    for _ in 0..TRIES {
        if let Some(lock) = lock(path)? {
            return Ok(lock);
        }
        tokio::time::sleep(NEXT_TRY).await;
    }
    Err(io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Line {
        line: String,
    }

    #[test]
    fn what_a_later_version_wrote_stays() {
        let later = json!({ "kind": "picture" });
        let there = json!({ "projects": { "shop": [{ "line": "a" }, later], "web": [later] } });
        let mut all: ByProject<Line> = serde_json::from_value(there).unwrap();
        all.change("shop", |lines| {
            assert_eq!(lines.len(), 1);
            lines[0].line = "b".to_owned();
        });
        let now = serde_json::to_value(&all).unwrap();
        let shop = json!([later, { "line": "b" }]);
        assert_eq!(now["projects"], json!({ "shop": shop, "web": [later] }));
        assert_eq!(
            all.of("shop"),
            [Line {
                line: "b".to_owned()
            }]
        );
    }
}
