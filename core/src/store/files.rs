use std::collections::BTreeMap;

use super::*;

/// Refuse an id that is not one plain directory name.
///
/// The id is joined onto the store root, so an empty id would name the root
/// itself and one with a separator or a `..` would escape it, letting `open`
/// create an index beside — or truncate the log of — an unrelated file. This
/// runs before anything touches the filesystem.
pub(super) fn validate_id(id: &SessionId) -> Result<(), StoreError> {
    let text = id.as_str();
    let mut components = Path::new(text).components();
    let plain = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if plain {
        Ok(())
    } else {
        Err(StoreError::InvalidId(id.clone()))
    }
}

/// Whether the log has the event that gives a session its identity.
/// Whether a stored `cwd` and the directory a caller asked about are the same
/// place.
///
/// A session records the directory it was started in, and a caller asks with the
/// one it is in: those are the same directory even when one spelling reached it
/// through a symlink. The strings are compared first because that always works,
/// including for a directory that has since been removed; resolving needs both
/// sides to exist and only says what the strings could not.
pub(super) fn same_workspace(
    stored: &str,
    asked: &str,
    resolved: Option<&Path>,
    resolved_stored: &mut BTreeMap<String, Option<PathBuf>>,
) -> bool {
    if stored == asked {
        return true;
    }
    let Some(asked) = resolved else {
        return false;
    };
    // A listing asks about one workspace across every session, and many
    // sessions share a stored cwd: resolving each distinct string once keeps
    // the walk from hashing the same directory per session.
    let candidate = resolved_stored
        .entry(stored.to_owned())
        .or_insert_with(|| fs::canonicalize(stored).ok());
    candidate
        .as_deref()
        .is_some_and(|candidate| candidate == asked)
}

pub(super) fn is_initialized(events: &[Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event.payload, EventPayload::SessionCreated { .. }))
}

/// Whether the log holds anything at all, without reading it.
///
/// A directory is made before its first event is committed, so an empty or
/// missing log names a session that was never started, and either is `false`.
/// Every other failure to stat it is an error the caller has to report: a
/// directory this process may not search answers `false` to a check that
/// swallows the reason, which would hide the session from the listing and from
/// the resume that promises to warn about what it passes over.
pub(super) fn has_committed_event(dir: &Path) -> Result<bool, StoreError> {
    let path = dir.join(EVENTS_FILE);
    match fs::metadata(&path) {
        Ok(meta) => Ok(meta.len() > 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(StoreError::io(&path, error)),
    }
}

/// Ensure a session's private scratch directory is a real, owner-only directory.
pub(crate) fn ensure_session_tmp(dir: &Path) -> io::Result<()> {
    let path = dir.join(SESSION_TMP_DIR);
    ensure_private_dir(&path)?;
    Ok(())
}

/// Check an existing directory is not a symlink, is owned by this process's
/// user, and is mode 0700; create it privately when it does not exist.
pub(crate) fn ensure_private_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => verify_private_dir(path, &meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            create_dir_private(path)?;
            let meta = fs::symlink_metadata(path)?;
            verify_private_dir(path, &meta)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn verify_private_dir(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    if !meta.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if meta.uid() != nix::unistd::Uid::effective().as_raw() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "directory is not owned by the current user",
            ));
        }
        if meta.mode() & 0o777 != 0o700 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Create a directory and any missing parents, owner-only on Unix.
///
/// The mode applies only to directories this call creates, so one that exists
/// already keeps whatever permissions it has.
pub(crate) fn create_dir_private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Make a new directory, owner-only on Unix, and never adopt one already there.
pub(crate) fn create_new_dir_private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Open a file, creating it owner-only when it is new (Unix only).
///
/// `O_NONBLOCK` makes opening a FIFO in place of the expected file return at
/// once instead of waiting for a writer, which no reader here wants. Other
/// non-regular files are rejected after the open, before any read.
pub(super) fn open_private(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
        options
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits());
    }
    options.open(path)
}

/// Open a session's log to read, without following a symlink planted in its place, and
/// only if it is a regular file.
///
/// A log can be of any length, so whoever reads it does so [line by line](each_line).
pub(super) fn open_log(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    let file = open_private(path, &mut options)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// Open any other session-owned file to read, as [`open_log`] does.
///
/// Only a file no larger than [`MAX_PRIVATE_FILE_BYTES`] is opened, and
/// the reader stops one byte past that even if the file grows after its size is
/// checked, which a caller refuses with [`within_limit`].
fn open_bounded(path: &Path) -> io::Result<io::Take<File>> {
    let file = open_log(path)?;
    if file.metadata()?.len() > MAX_PRIVATE_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file is too large to read",
        ));
    }
    Ok(file.take(MAX_PRIVATE_FILE_BYTES + 1))
}

/// Refuse a file that grew past the read limit while `read` bytes came from it.
fn within_limit(read: u64) -> io::Result<()> {
    if read > MAX_PRIVATE_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file grew past the read limit",
        ));
    }
    Ok(())
}

/// The whole of a session-owned file, under [`open_bounded`]'s rules.
pub(crate) fn read_private(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = open_bounded(path)?;
    let len = file.get_ref().metadata()?.len();
    let mut bytes = Vec::with_capacity(len as usize);
    file.read_to_end(&mut bytes)?;
    within_limit(bytes.len() as u64)?;
    Ok(bytes)
}
/// Copy a session-owned file into another session, owner-only and never over an
/// existing file, without following a symlink at either end.
pub(super) fn copy_private(from: &Path, to: &Path) -> Result<(), StoreError> {
    let mut read = OpenOptions::new();
    read.read(true);
    let mut source = open_private(from, &mut read).map_err(|error| StoreError::io(from, error))?;
    let mut write = OpenOptions::new();
    write.write(true).create_new(true);
    let mut target = open_private(to, &mut write).map_err(|error| StoreError::io(to, error))?;
    io::copy(&mut source, &mut target).map_err(|error| StoreError::io(to, error))?;
    target.sync_all().map_err(|error| StoreError::io(to, error))
}

/// Make a directory's entries durable: a file that was synced is only reachable
/// after a crash once the name it is under is on disk as well.
pub(super) fn sync_dir(path: &Path) -> Result<(), StoreError> {
    durable::sync_dir(path).map_err(|error| StoreError::io(path, error))
}
