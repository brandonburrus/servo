//! Unix sockets that only this user can reach.
//!
//! A socket is a way into a session, so it is bound in a folder nobody else can
//! look into or write to, and is itself closed to everyone else.

use std::collections::BTreeSet;
use std::io;
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::net::{UnixListener, UnixStream};

use crate::id;

#[cfg(any(test, feature = "testing"))]
mod strangers;

#[cfg(any(test, feature = "testing"))]
pub use strangers::Strangers;

/// The longest `sun_path` a Unix socket may have, with room for the terminating
/// NUL. A path over this is refused by the kernel, so it is what picks the
/// fallback directory.
pub(crate) const SUN_PATH_MAX: usize = 100;

/// What the name of every socket ends in.
const SUFFIX: &str = ".sock";

/// The step that kept a socket from being bound, and why it failed.
#[derive(Debug)]
pub(crate) enum BindError {
    /// The folder the socket goes in could not be made.
    Folder(io::Error),
    /// The folder is someone else's, or others can reach it.
    NotPrivate(io::Error),
    Bind(io::Error),
    /// The socket could not be closed to other users. It is removed again.
    Restrict(io::Error),
}

/// Listen at `socket`, where only this user can connect.
///
/// A file already there is taken for one a dead servo left and is replaced, so the
/// path has to be one nobody else can be serving. The listener belongs to the
/// runtime this is called in.
pub(crate) fn bind_private(socket: &Path) -> Result<UnixListener, BindError> {
    let listener = bind_for_any_runtime(socket)?;
    listener
        .set_nonblocking(true)
        .and_then(|()| UnixListener::from_std(listener))
        .map_err(BindError::Bind)
}

/// The same for a program in the sandbox to connect to, at a path of its own. The socket is
/// taken away with the others of this process.
pub fn private_listener() -> io::Result<(PathBuf, std::os::unix::net::UnixListener)> {
    let socket = socket_path();
    match bind_for_any_runtime(&socket) {
        Ok(listener) => Ok((socket, listener)),
        Err(
            BindError::Folder(error)
            | BindError::NotPrivate(error)
            | BindError::Bind(error)
            | BindError::Restrict(error),
        ) => Err(error),
    }
}

fn bind_for_any_runtime(socket: &Path) -> Result<std::os::unix::net::UnixListener, BindError> {
    let folder = socket.parent().unwrap_or(Path::new(""));
    crate::store::create_dir_private(folder).map_err(BindError::Folder)?;
    // The fallback root is `/tmp`, where any user can pre-create a directory
    // named after this one. A directory that is not ours, or that anyone else
    // can reach, is one whose socket could be replaced between the bind below
    // and the process that connects to it.
    check_private_dir(folder).map_err(BindError::NotPrivate)?;
    let _ = std::fs::remove_file(socket);
    let listener = std::os::unix::net::UnixListener::bind(socket).map_err(BindError::Bind)?;
    if let Err(error) = std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)) {
        // A socket others can reach is no better than no private directory:
        // remove it rather than leave it behind for a later start to trust.
        let _ = std::fs::remove_file(socket);
        return Err(BindError::Restrict(error));
    }
    Ok(listener)
}

/// Whether this same user is at the other end of `stream`.
///
/// The socket's mode already keeps others out. This is the check that does not
/// depend on the folder still being what it was when the socket was bound.
pub(crate) fn same_user(stream: &UnixStream) -> io::Result<bool> {
    #[cfg(any(test, feature = "testing"))]
    if strangers::are_expected() {
        return Ok(false);
    }
    Ok(stream.peer_cred()?.uid() == uid())
}

/// Where a socket of this process goes: a per-user directory under the host-owned servo
/// home, or under `/tmp` when that path is too long for a socket.
///
/// Every one is named after the process, so that whoever knows one of a process that is
/// gone knows them all, and can [take them away](remove_sockets_of).
pub(crate) fn socket_path() -> PathBuf {
    static PROCESS: LazyLock<String> = LazyLock::new(id::new_id_string);
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let name = format!("{}-{serial}{SUFFIX}", *PROCESS);
    let primary = socket_dir().join(&name);
    if primary.as_os_str().len() <= SUN_PATH_MAX {
        return primary;
    }
    // `sun_path` is 104 bytes and every socket path here holds a 26-character
    // id, so a deep servo home has to be shortened rather than guessed at.
    shared_socket_dir().join(name)
}

/// The process whose socket is named `socket`, as [`socket_path`] names one.
pub(crate) fn owner(socket: &Path) -> Option<&str> {
    let name = socket.file_name()?.to_str()?.strip_suffix(SUFFIX)?;
    let (process, serial) = name.rsplit_once('-')?;
    serial.parse::<u64>().is_ok().then_some(process)
}

/// Remove the sockets of `processes` that listened for the servo home `servo_home`. Each of
/// them has to be certainly gone.
///
/// Nothing is lost when that fails: nobody listens at one, and none of its name comes again.
pub(crate) fn remove_sockets_of(processes: &BTreeSet<String>, servo_home: &Path) {
    let own = socket_dir_from(Some(servo_home.as_os_str()), None);
    for folder in [own, shared_socket_dir()] {
        if check_private_dir(&folder).is_err() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_socket())
                && owner(&path).is_some_and(|process| processes.contains(process))
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// The directory the per-user socket lives in.
///
/// It sits under the host-owned servo home, outside every sandbox-writable
/// directory. The path reaches a shim as `SERVO_SOCKET`, which is a string, so a
/// home whose bytes are not UTF-8 cannot name its own socket: the shim would
/// connect somewhere that does not exist. Such a root is skipped rather than
/// spelled lossily, and `/tmp` answers instead.
pub(crate) fn socket_dir() -> PathBuf {
    socket_dir_from(
        std::env::var_os("SERVO_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

pub(crate) fn socket_dir_from(
    servo_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> PathBuf {
    let root = servo_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(servo_agent_plugin_sdk::SERVO_HOME_DIR))
        })
        .filter(|path| path.as_os_str().to_str().is_some());
    match root {
        Some(root) => socket_dir_of(&root),
        None => shared_socket_dir(),
    }
}

fn socket_dir_of(home: &Path) -> PathBuf {
    home.join(servo_agent_plugin_sdk::RUN_DIR)
        .join(format!("servo-{}", uid()))
}

/// Where a socket goes when the Servo home cannot name it.
fn shared_socket_dir() -> PathBuf {
    Path::new("/tmp").join(format!("servo-{}", uid()))
}

/// Whether `dir`, a canonical path, is one that Servo binds the sockets of `home` in and
/// nobody else can use.
pub(crate) fn check_socket_dir(home: &Path, dir: &Path) -> io::Result<()> {
    let ours = [socket_dir_of(home), shared_socket_dir()];
    if !ours
        .iter()
        .any(|ours| ours.canonicalize().is_ok_and(|ours| ours == dir))
    {
        return Err(io::Error::other("Servo keeps its sockets in another one"));
    }
    check_private_dir(dir)
}

pub(crate) fn uid() -> u32 {
    nix::unistd::Uid::current().as_raw()
}

/// Whether `dir` is one this user alone can use.
///
/// It has to be a real directory, owned by this user, that no group or other user
/// can write to. A directory this user cannot write to cannot be bound in at all,
/// so the case left to catch is one that is writable *and* shared: whoever owns it
/// could unlink this session's socket and answer in its place.
pub(crate) fn check_private_dir(dir: &Path) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::other("it is not a directory"));
    }
    use std::os::unix::fs::MetadataExt as _;
    if metadata.uid() != uid() {
        return Err(io::Error::other(format!(
            "it is owned by uid {}, not {}",
            metadata.uid(),
            uid()
        )));
    }
    let shared = metadata.permissions().mode() & 0o077;
    if shared != 0 {
        return Err(io::Error::other(format!(
            "its mode is {:o}",
            metadata.permissions().mode() & 0o777
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
