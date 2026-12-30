//! One text file a message names, read once and only where it may be.

use std::path::{Path, PathBuf};

use super::MESSAGE_LIMIT;

/// The most one file may be, in bytes. A mention is for a file read in full, and a
/// file past this is one the model should be reading in pieces with a command.
pub(crate) const FILE_LIMIT: u64 = 256 * 1024;

/// How much of a file is looked at to decide it is text.
const SNIFF: usize = 8 * 1024;

/// Why a mention was not read.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    Missing,
    Outside,
    Protected,
    Directory,
    NotText,
    Large(u64),
    Over,
    /// The file was swapped for another, or its path was made to lead somewhere
    /// else, between being checked and being read.
    Changed,
    /// A name that cannot be written inside the block that carries the file.
    Name,
}

impl Refused {
    pub(super) fn said(&self) -> String {
        match self {
            Self::Missing => "there is no such file in this workspace".to_owned(),
            Self::Outside => "it is outside this workspace".to_owned(),
            Self::Protected => "the sandbox protects it".to_owned(),
            Self::Directory => "it is a directory".to_owned(),
            Self::NotText => "it is not a text file".to_owned(),
            Self::Large(bytes) => format!(
                "it is {} KiB and a mention reads at most {} KiB",
                bytes.div_ceil(1024),
                FILE_LIMIT / 1024
            ),
            Self::Over => format!(
                "the files this line names are already over {} KiB",
                MESSAGE_LIMIT / 1024
            ),
            Self::Changed => "it changed while it was being read".to_owned(),
            Self::Name => "its name has characters a mention cannot carry".to_owned(),
        }
    }

    /// What the person can do about it.
    pub(super) fn hint(&self) -> &'static str {
        match self {
            Self::Missing => {
                "check the path is relative to this workspace, or attach the file another way"
            }
            Self::Outside => "name a file inside this workspace, or attach it from outside",
            Self::Protected => {
                "the sandbox protects this file; mention a file it allows or change the sandbox policy"
            }
            Self::Directory => {
                "mention a file inside the directory instead of the directory itself"
            }
            Self::NotText => "attach the file from outside the prompt, or mention a text file",
            Self::Large(_) => "mention a smaller file, or attach it from outside the prompt",
            Self::Over => "mention fewer or smaller files in one line, or attach them separately",
            Self::Changed => "mention the file again once nothing else is writing it",
            Self::Name => "rename the file to plain path characters, or attach it another way",
        }
    }
}

/// Read `path` under `root`, if it may be: its canonical path, how the transcript
/// names it, and what it holds.
///
/// Checking a path and then reading it by name is a race a process that can write
/// in the workspace can win: it swaps the file for a link to a credential after the
/// check and before the read, and the credential is sent to the model. So the file
/// is opened once, without following a link at its end and without waiting on a
/// pipe, everything is asked of what was opened, at most the limit is read, and
/// afterwards the path must still lead to the same file inside the workspace.
///
/// Staying inside the workspace is the only guard, since the file is read on the host
/// and not through the executor. It is the test `contained` makes in the context
/// files plugin, which plugins cannot share.
pub(super) fn open(
    root: &Path,
    path: &str,
    protected: &[PathBuf],
) -> Result<(PathBuf, String, String), Refused> {
    open_within(root, path, protected, FILE_LIMIT)
}

/// [`open`] for a file of at most `most` bytes.
pub(super) fn open_within(
    root: &Path,
    path: &str,
    protected: &[PathBuf],
    most: u64,
) -> Result<(PathBuf, String, String), Refused> {
    let canonical = root
        .join(path)
        .canonicalize()
        .map_err(|_| Refused::Missing)?;
    let label = allowed(root, &canonical, protected)?;
    let (file, body) = read(&canonical, most)?;
    // The path has to lead where it did when it was checked, to the file that was
    // read: a swap that was undone before this point still shows in which file is
    // there now.
    if root.join(path).canonicalize().ok().as_deref() != Some(canonical.as_path())
        || !same_file(&file, &canonical)
    {
        return Err(Refused::Changed);
    }
    Ok((canonical, label, body))
}

/// How the transcript names the file at `canonical`, a path with no links in it, if it may
/// be read.
pub(super) fn allowed(
    root: &Path,
    canonical: &Path,
    protected: &[PathBuf],
) -> Result<String, Refused> {
    let Ok(relative) = canonical.strip_prefix(root) else {
        return Err(Refused::Outside);
    };
    if protected.iter().any(|kept| canonical.starts_with(kept)) {
        return Err(Refused::Protected);
    }
    // The name is written into an attribute and read back from it, so one that
    // could close it, or start another row, is not carried.
    let label = relative.to_string_lossy().replace('\\', "/");
    if label.contains(['"', '<', '>', '\n', '\r']) {
        return Err(Refused::Name);
    }
    Ok(label)
}

/// The text of the file at `canonical`, opened once and at most `most` bytes of it.
pub(super) fn read(canonical: &Path, most: u64) -> Result<(std::fs::Metadata, String), Refused> {
    use std::io::Read;
    #[cfg(unix)]
    let mut file = pinned(canonical).map_err(|_| Refused::Changed)?;
    #[cfg(not(unix))]
    let mut file = std::fs::File::open(canonical).map_err(|_| Refused::Changed)?;
    let meta = file.metadata().map_err(|_| Refused::Missing)?;
    if meta.is_dir() {
        return Err(Refused::Directory);
    }
    if !meta.is_file() {
        return Err(Refused::NotText);
    }
    if meta.len() > most {
        return Err(Refused::Large(meta.len()));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(most + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::Missing)?;
    // A file that grew past its size when it was looked at is over the limit too.
    if bytes.len() as u64 > most {
        return Err(Refused::Large(bytes.len() as u64));
    }
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return Err(Refused::NotText);
    }
    let body = String::from_utf8(bytes).map_err(|_| Refused::NotText)?;
    Ok((meta, body))
}

/// Open `canonical` one directory at a time, from the root, each through the one
/// before it and none by following a link.
///
/// The path was resolved a moment ago, so there is no link in it: one now is a swap,
/// and the walk refuses it where it stands. Opening the whole path by name would
/// follow a link in a directory above the file, and `O_NOFOLLOW` on the last name
/// does not look at those. Holding each directory open as the next is looked up in
/// it is what makes the file that is read the one under the directories that were
/// checked, whatever is renamed above them meanwhile. Not waiting for a writer: a
/// pipe would otherwise hold the turn until somebody opened the other end.
#[cfg(unix)]
fn pinned(canonical: &Path) -> std::io::Result<std::fs::File> {
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::Mode;
    use std::path::Component;

    let refused = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let mut names = canonical.components().peekable();
    if names.next() != Some(Component::RootDir) {
        return Err(refused());
    }
    let mut held = open(
        "/",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    while let Some(component) = names.next() {
        let Component::Normal(name) = component else {
            return Err(refused());
        };
        let last = names.peek().is_none();
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let flags = match last {
            true => flags | OFlag::O_NONBLOCK,
            false => flags | OFlag::O_DIRECTORY,
        };
        let opened = openat(&held, name, flags, Mode::empty())?;
        if last {
            return Ok(std::fs::File::from(opened));
        }
        held = opened;
    }
    Err(refused())
}

/// Whether the file at `path` is the one `opened` was taken from.
#[cfg(unix)]
pub(super) fn same_file(opened: &std::fs::Metadata, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|now| now.dev() == opened.dev() && now.ino() == opened.ino())
}

#[cfg(not(unix))]
pub(super) fn same_file(_opened: &std::fs::Metadata, path: &Path) -> bool {
    path.is_file()
}
