//! The files of a session that can go while its conversation stays.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use servo_agent_sdk::{
    JOBS_DIR, Manifest, OUTPUTS_DIR, PLUGIN_STATE_DIR, SESSION_PLAN_DIR, SESSION_SCRATCH_DIR,
};

use super::record::{Record, Trimmed};
use crate::durable;
use crate::store::{SESSION_TMP_DIR, ensure_private_dir, ensure_session_tmp, remove_tree};

pub(crate) const OUTPUTS: &str = "outputs";
const JOBS: &str = "jobs";

/// What is left in the file with the highest number.
///
/// The next output or job of a session is numbered after the highest file there is, so
/// with none left it would take a number that the conversation has already used for
/// something else.
const GONE: &str = "Servo removed this to free disk space.\n";

/// The space the note takes: a block, on the file systems people use.
const NOTE_SPACE: u64 = 4096;

/// Numbered files in one folder of a session, which are the host's own.
struct Series {
    name: &'static str,
    dir: &'static str,
    prefix: &'static str,
    suffix: &'static str,
}

const SERIES: [Series; 2] = [
    Series {
        name: OUTPUTS,
        dir: OUTPUTS_DIR,
        prefix: "bash-",
        suffix: ".txt",
    },
    Series {
        name: JOBS,
        dir: JOBS_DIR,
        prefix: "",
        suffix: ".log",
    },
];

/// What the model wrote to keep, each kind in the folder of its name. It is removed from
/// closed sessions only, as a whole.
const KEPT: [&str; 2] = [SESSION_PLAN_DIR, SESSION_SCRATCH_DIR];

struct Numbered {
    number: u64,
    path: PathBuf,
    /// The space it takes on disk.
    bytes: u64,
    /// Whether it is only the note that keeps its number.
    gone: bool,
}

/// The number of the saved output called `name`.
pub(crate) fn output_number(name: &str) -> Option<u64> {
    SERIES[0].number(name)
}

/// The space a file takes on disk, which is not its length when it is sparse or small.
fn on_disk(meta: &fs::Metadata) -> u64 {
    meta.blocks().saturating_mul(512)
}

impl Series {
    fn number(&self, name: &str) -> Option<u64> {
        name.strip_prefix(self.prefix)?
            .strip_suffix(self.suffix)?
            .parse()
            .ok()
    }

    /// The files of this kind in `session`, the lowest number first.
    fn files(&self, session: &Path) -> io::Result<Vec<Numbered>> {
        let dir = session.join(self.dir);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            // A link leads to files that are not the session's.
            Ok(_) => return Ok(Vec::new()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let Some(number) = entry
                .file_name()
                .to_str()
                .and_then(|name| self.number(name))
            else {
                continue;
            };
            let meta = match entry.metadata() {
                Ok(meta) if meta.is_file() => meta,
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let path = entry.path();
            files.push(Numbered {
                number,
                gone: meta.len() == GONE.len() as u64
                    && fs::read(&path).is_ok_and(|text| text == GONE.as_bytes()),
                path,
                bytes: on_disk(&meta),
            });
        }
        files.sort_by_key(|file| file.number);
        Ok(files)
    }

    fn remove(&self, session: &Path, at: &str) -> io::Result<u64> {
        let files = self.files(session)?;
        let Some((last, rest)) = files.split_last() else {
            return Ok(0);
        };
        let freed = freed(&files);
        if freed == 0 && rest.is_empty() {
            return Ok(0);
        }
        record(session, self.name, at, last.number)?;
        if !last.gone {
            durable::atomic_write(&last.path, GONE.as_bytes())?;
        }
        for file in rest {
            match fs::remove_file(&file.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(freed)
    }
}

/// Everything that can be trimmed in this build: what the host saves, and what the
/// plugins declare in their manifests.
#[derive(Clone, Debug, Default)]
pub struct Kinds {
    /// The files and folders of each plugin's extra, relative to a session's directory.
    declared: Vec<(String, Vec<PathBuf>)>,
}

impl Kinds {
    /// The kinds of a build with these plugins, turned on or not.
    ///
    /// # Errors
    ///
    /// A plugin declares a name that is taken or that nobody could write in a config, or
    /// a path that is not inside its own folder.
    pub fn of<'a>(plugins: impl IntoIterator<Item = &'a Manifest>) -> Result<Self, String> {
        let mut kinds = Self::default();
        for plugin in plugins {
            for extra in &plugin.extras {
                let name = &*extra.name;
                if !Manifest::is_valid_id(name) || kinds.names().any(|taken| taken == name) {
                    return Err(format!(
                        "the {} plugin calls something that can be trimmed {name:?}, which is \
                         taken or not a name",
                        plugin.id
                    ));
                }
                let own = Path::new(PLUGIN_STATE_DIR).join(&*plugin.id);
                let mut paths = Vec::new();
                for path in &extra.paths {
                    let path = Path::new(&**path);
                    let plain = |part| matches!(part, Component::Normal(_));
                    if path.as_os_str().is_empty() || !path.components().all(plain) {
                        return Err(format!(
                            "the {} plugin lists {}, which is not inside its own folder",
                            plugin.id,
                            path.display()
                        ));
                    }
                    paths.push(own.join(path));
                }
                kinds.declared.push((name.to_owned(), paths));
            }
        }
        Ok(kinds)
    }

    /// What the kinds are called: the plugins', what the host saves, and what the model kept.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.declared
            .iter()
            .map(|(name, _)| name.as_str())
            .chain(SERIES.iter().map(|series| series.name))
            .chain(KEPT)
    }

    /// The kinds that plugins declare.
    pub(super) fn plugin_kinds(&self) -> impl Iterator<Item = &str> {
        self.declared.iter().map(|(name, _)| name.as_str())
    }

    /// The kinds that `plugin` declares.
    pub(super) fn of_plugin(&self, plugin: &str) -> impl Iterator<Item = &str> {
        let own = Path::new(PLUGIN_STATE_DIR).join(plugin);
        self.declared
            .iter()
            .filter(move |(_, paths)| paths.iter().any(|path| path.starts_with(&own)))
            .map(|(name, _)| name.as_str())
    }

    /// Whether `name` is something the host itself saves.
    pub(super) fn is_hosts(name: &str) -> bool {
        series(name).is_some()
    }

    /// Whether there is a kind called `name`.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.names().any(|kind| kind == name)
    }

    fn folders(&self, name: &str) -> &[PathBuf] {
        self.declared
            .iter()
            .find(|(declared, _)| declared == name)
            .map_or(&[], |(_, paths)| paths)
    }

    /// The space that removing `name` from `session` would free.
    pub(super) fn removable(&self, session: &Path, name: &str) -> io::Result<u64> {
        if let Some(series) = series(name) {
            return Ok(freed(&series.files(session)?));
        }
        if KEPT.contains(&name) {
            return inside(&session.join(name));
        }
        let mut bytes = 0;
        for path in self.folders(name) {
            bytes += space(&session.join(path))?;
        }
        Ok(bytes)
    }

    /// Remove `name` from `session`, whose lock the caller holds, and answer the space
    /// that freed.
    ///
    /// The record is written first, so a crash leaves files that the next pass removes,
    /// and never a missing file that nothing explains.
    pub(super) fn remove(&self, session: &Path, name: &str, at: &str) -> io::Result<u64> {
        if let Some(series) = series(name) {
            return series.remove(session, at);
        }
        let bytes = self.removable(session, name)?;
        if bytes > 0 {
            record(session, name, at, 0)?;
        }
        if KEPT.contains(&name) {
            empty(&session.join(name))?;
        }
        for path in self.folders(name) {
            remove_tree(&session.join(path))?;
        }
        Ok(bytes)
    }
}

fn series(name: &str) -> Option<&'static Series> {
    SERIES.iter().find(|series| series.name == name)
}

/// The space that removing `files` frees, less what the note in the last one takes.
fn freed(files: &[Numbered]) -> u64 {
    let Some((last, rest)) = files.split_last() else {
        return 0;
    };
    let last = match last.gone {
        true => 0,
        false => last.bytes.saturating_sub(NOTE_SPACE),
    };
    rest.iter().map(|file| file.bytes).sum::<u64>() + last
}

/// Write down that `name` was removed from `session`, up to the file `through`.
fn record(session: &Path, name: &str, at: &str, through: u64) -> io::Result<()> {
    Record::update(session, |record| {
        let trimmed = record.trimmed.entry(name.to_owned()).or_default();
        *trimmed = Trimmed {
            at: at.to_owned(),
            through: trimmed.through.max(through),
        };
    })?;
    Ok(())
}

/// The space `path` and everything below it take on disk, which is none when it is not
/// there. A link counts as itself.
///
/// # Errors
///
/// Something below it cannot be read.
pub fn space(path: &Path) -> io::Result<u64> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        // Gone, or going while it is looked at.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut bytes = on_disk(&meta);
    if meta.is_dir() {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        for entry in entries {
            bytes += space(&entry?.path())?;
        }
    }
    Ok(bytes)
}

/// Remove `path` and everything below it, following no link. Nothing there is success, and
/// so is a folder that a command made read-only.
///
/// # Errors
///
/// Something below it cannot be removed.
pub fn remove(path: &Path) -> io::Result<()> {
    remove_tree(path)
}

/// The space the files that the commands of `session` left in its temporary folder take.
pub(super) fn temporary(session: &Path) -> io::Result<u64> {
    inside(&session.join(SESSION_TMP_DIR))
}

/// The space that what is in `folder` takes, without the folder's own.
pub(crate) fn inside(folder: &Path) -> io::Result<u64> {
    let own = match fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_dir() => on_disk(&meta),
        _ => 0,
    };
    Ok(space(folder)?.saturating_sub(own))
}

/// Remove what is in `folder`, and leave the folder if it is there.
fn empty(folder: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Ok(());
    }
    remove_tree(folder)?;
    ensure_private_dir(folder)
}

/// Empty the temporary folder of `session`, whose lock the caller holds, and answer the
/// space that freed.
pub(super) fn empty_temporary(session: &Path) -> io::Result<u64> {
    // A folder that cannot be measured can still be removed.
    let bytes = temporary(session).unwrap_or(0);
    let emptied = remove_tree(&session.join(SESSION_TMP_DIR));
    // The sandbox grants the folder, so it is there whatever stayed in it.
    ensure_session_tmp(session)?;
    emptied.map(|()| bytes)
}

/// Keep the number of the saved output `number` taken in `session`, a copy of one that
/// was trimmed.
pub(crate) fn hold_output_number(session: &Path, number: u64) -> io::Result<()> {
    let outputs = &SERIES[0];
    let name = format!("{}{number}{}", outputs.prefix, outputs.suffix);
    durable::atomic_write(&session.join(outputs.dir).join(name), GONE.as_bytes())
}
