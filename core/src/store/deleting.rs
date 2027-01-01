//! Taking a session out of the store.
//!
//! A session's directory is moved whole into [`DELETED_DIR`] and its files are
//! removed there. The move is one step, so no process ever finds half a session under
//! `sessions/`, and a crash after it leaves only files nothing lists.

use std::ffi::OsStr;
use std::os::fd::{AsFd as _, BorrowedFd};

use nix::fcntl::{OFlag, openat};
use nix::sys::stat::{FchmodatFlags, Mode, fchmodat};

use super::*;

/// How often a removal starts over because the tree changed under it.
const REMOVAL_ATTEMPTS: u32 = 64;

/// How often a removal opens up directories it may not change. More than once only
/// because a walk beside another removal can pass one over.
const OPENING_ATTEMPTS: u32 = 3;

impl SessionStore {
    /// Delete the session `locked` holds, for good.
    ///
    /// The lock is let go only when the files are gone, so a process that was
    /// waiting for it finds no session. A failure before the directory is moved
    /// leaves the session whole. A failure after leaves files in the directory
    /// deleted sessions pass through, which [`SessionStore::empty_deleted`] removes
    /// later.
    ///
    /// What it used stays countable: that is [written down](servo_agent_plugin_sdk::kept) before
    /// the session goes. A session goes also when that fails, since a full disk may be why it
    /// does, and the answer is then why.
    pub fn remove(&self, locked: LockedDir) -> Result<Option<StoreError>, StoreError> {
        let unkept = self.keep_usage(&locked).err();
        let removed = remove_session(&self.root, OsStr::new(locked.id.as_str()));
        drop(locked);
        removed.map(|()| unkept)
    }

    /// Finish the removals a crash or an error cut short.
    ///
    /// Safe beside a removal in another process, over the same files: whichever
    /// takes a file, both are done when it is gone. An entry that cannot be removed
    /// does not keep the others, and the first such failure is the answer.
    pub fn empty_deleted(&self) -> Result<(), StoreError> {
        let deleted = deleted_beside(&self.root);
        let failed = |error| StoreError::io(&deleted, error);
        let entries = match fs::symlink_metadata(&deleted) {
            Ok(meta) => {
                verify_private_dir(&deleted, &meta).map_err(failed)?;
                fs::read_dir(&deleted).map_err(failed)?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(failed(error)),
        };
        let mut first = Ok(());
        for entry in entries {
            let path = entry.map_err(failed)?.path();
            let removed = remove_moved(&path).map_err(|error| StoreError::io(&path, error));
            first = first.and(removed);
        }
        first
    }
}

/// Where a session under `root` goes before its files are removed: beside `root`, so
/// the move stays on one filesystem and nothing lists what was moved.
fn deleted_beside(root: &Path) -> PathBuf {
    root.with_file_name(DELETED_DIR)
}

/// Move the session `name` out of `root`, then remove its files. The caller holds
/// the session's lock.
pub(super) fn remove_session(root: &Path, name: &OsStr) -> Result<(), StoreError> {
    let dir = root.join(name);
    // First, so that a removal which fails leaves a session that says whose files they are.
    if let (Some(home), Some(id)) = (root.parent(), name.to_str()) {
        let chat = chats_folder(home).join(id);
        remove_tree(&chat).map_err(|error| StoreError::io(&chat, error))?;
    }
    let deleted = deleted_beside(root);
    ensure_private_dir(&deleted).map_err(|error| StoreError::io(&deleted, error))?;
    let target = deleted.join(name);
    let removed = |error| StoreError::io(&target, error);
    remove_tree(&target).map_err(removed)?;

    // Moving a directory to another parent takes write permission on the directory
    // itself, which a command may have taken away.
    fs::symlink_metadata(&dir)
        .and_then(|meta| verify_private_dir(&dir, &meta))
        .and_then(|()| fs::rename(&dir, &target))
        .map_err(|error| StoreError::io(&dir, error))?;
    sync_dir(&deleted)?;
    sync_dir(root)?;
    remove_moved(&target).map_err(removed)
}

/// Remove the session that was moved to `path`, what Servo wrote first. A command can
/// make a file in its scratch directory that does not go, such as one that is locked,
/// and that must not keep the conversation.
fn remove_moved(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            if entry.file_name() != SESSION_TMP_DIR {
                // What stays is tried again below, which says why.
                let _ = remove_tree(&entry.path());
            }
        }
    }
    remove_tree(path)
}

/// Remove `path` and everything below it, following no link. Nothing there is
/// success, and so is another process removing the same tree at the same time.
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let (mut attempts, mut openings) = (0, 0);
    loop {
        let removed = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => Err(error),
        };
        let Err(error) = removed else {
            return Ok(());
        };
        match error.kind() {
            io::ErrorKind::PermissionDenied if openings < OPENING_ATTEMPTS => {
                openings += 1;
                if let Some(parent) = path.parent() {
                    let mut options = OpenOptions::new();
                    options.read(true);
                    open_up(open_private(parent, &mut options)?.as_fd(), path);
                }
            }
            // What another removal takes away, and what a process still running in
            // the tree adds to it, both show up as one of these.
            io::ErrorKind::NotFound
            | io::ErrorKind::DirectoryNotEmpty
            | io::ErrorKind::NotADirectory
                if attempts < REMOVAL_ATTEMPTS =>
            {
                attempts += 1;
            }
            _ => return Err(error),
        }
    }
}

/// Give the owner every permission on the directory `path`, which is in the open
/// directory `parent`, and on every directory below it. A command can take them away,
/// as the Go module cache does, and entries can be removed only from a directory that
/// has them.
///
/// Each directory is reached through its parent's descriptor and never through a
/// link, so one swapped for a link while this runs leads nowhere: the path is used
/// only to learn names. Failures are left to the removal that follows, which reports
/// what it still cannot remove.
fn open_up(parent: BorrowedFd<'_>, path: &Path) {
    let Some(name) = path.file_name() else {
        return;
    };
    let _ = fchmodat(parent, name, Mode::S_IRWXU, FchmodatFlags::NoFollowSymlink);
    let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let Ok(dir) = openat(parent, name, flags, Mode::empty()) else {
        return;
    };
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            open_up(dir.as_fd(), &entry.path());
        }
    }
}
