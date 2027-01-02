//! What a session needs to run in a process of its own, its host: the file by which that
//! process is found, and the private copy of the program that it runs from.
//!
//! The design is in `spec/tech/detached-sessions.md`. Both are kept under Servo's home,
//! where the sandbox lets no command write, and both are told to be in use by a lock, which
//! the kernel frees however a process ends. A lock is always on a file in the runtime
//! folder, which the sandbox lets no command open: whoever can read a file can lock it.
//! Everything here waits for the disk, and nothing without end for a lock.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};

use crate::store::is_at;

mod file;
mod program;
mod record;
mod teller;

pub use file::{HostError, HostFile, HostFiles, HostList};
pub use program::{ProgramCopies, ProgramCopy, ProgramError};
pub use record::{HostNews, HostRecord, HostState, NewsKind};
pub(crate) use record::{LINE_CHARS, one_line};
pub use teller::{BrowserLender, Teller};

/// Where to keep what is on its way to being at `path`, or away from there. Nobody looks for
/// it under that name but to clear what a crash left.
fn temp_beside(path: &Path) -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.{}.{serial}.tmp", std::process::id()))
}

/// The name that `name` was made from by [`temp_beside`], or `None` when it was not.
fn temp_target(name: &str) -> Option<&str> {
    let name = name.strip_prefix('.')?.strip_suffix(".tmp")?;
    let (name, serial) = name.rsplit_once('.')?;
    let (target, pid) = name.rsplit_once('.')?;
    let is_number = |text: &str| text.parse::<u64>().is_ok();
    (is_number(pid) && is_number(serial)).then_some(target)
}

/// The lock on `file`, which was opened at `path`, or `None` when it has to be looked at
/// again: another process has the lock, a signal came in between, or `file` is no longer
/// what is at `path`, and a lock on that keeps nobody out. To be asked for without a wait.
fn lock_at(file: File, path: &Path, how: FlockArg) -> io::Result<Option<Flock<File>>> {
    match Flock::lock(file, how) {
        Ok(lock) => Ok((is_at(&lock, path)? == Some(true)).then_some(lock)),
        Err((_, Errno::EWOULDBLOCK | Errno::EINTR)) => Ok(None),
        Err((_, error)) => Err(error.into()),
    }
}

/// Whether a program that this process starts gets no hold of `file`, and of a lock on it.
#[cfg(test)]
fn closes_on_exec(file: &File) -> bool {
    use nix::fcntl::{FcntlArg, FdFlag, fcntl};
    let flags = fcntl(file, FcntlArg::F_GETFD).expect("an open file");
    FdFlag::from_bits_retain(flags).contains(FdFlag::FD_CLOEXEC)
}
