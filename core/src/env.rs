//! The process environment, read in a way that a value which is not UTF-8
//! cannot take down.
//!
//! `std::env::vars` panics on a name or value that is not UTF-8 — it decodes
//! each entry into a `String` and unwraps. A shell's environment is not
//! guaranteed to be UTF-8: `export BLOB=$(cat binary)` or a working directory
//! whose name is not UTF-8 both put bytes there. Nothing servo does with the
//! environment needs those bytes to survive exactly, so they are decoded lossily
//! instead of the process dying on startup.

use std::io::Read as _;
use std::path::Path;
use std::sync::OnceLock;

/// The name that config gives a key that came in a file, as if it were a variable.
pub(crate) const HELD_KEY: &str = "SERVO_API_KEY";

/// The most a file with a key may hold.
const MAX_KEY_BYTES: u64 = 64 << 10;

static HELD: OnceLock<String> = OnceLock::new();

/// Take the provider's key from the file at `path`, and remove the file.
///
/// The key is then only in this process's memory. A program that Servo starts, such as
/// `git`, inherits its variables, and a command of the model can decide which program
/// that is where nothing contains it. A file that is not there is one that was read before.
pub fn hold_key(path: &Path) -> std::io::Result<()> {
    if read_key(path)? {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Read the key at `path` and leave the file, for a command that starts no session. Says
/// whether there was a file.
pub fn read_key(path: &Path) -> std::io::Result<bool> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut key = String::new();
    file.by_ref().take(MAX_KEY_BYTES).read_to_string(&mut key)?;
    keep_key(key.trim());
    Ok(true)
}

/// Hold `key` as one that was read from a file, which is how a session's own process gets
/// it from the command that started it.
pub fn keep_key(key: &str) {
    if !key.is_empty() {
        let _ = HELD.set(key.to_owned());
    }
}

/// The key that is held.
pub fn held_key() -> Option<&'static str> {
    HELD.get().map(String::as_str)
}

/// What config may name: every variable servo was started with, and the held key.
pub(crate) fn vars() -> impl Iterator<Item = (String, String)> {
    let held = held_key().map(|key| (HELD_KEY.to_owned(), key.to_owned()));
    inherited().chain(held)
}

/// Every variable servo was started with, which is what a command may get.
pub(crate) fn inherited() -> impl Iterator<Item = (String, String)> {
    std::env::vars_os().map(|(key, value)| decode(key, value))
}

fn decode(key: std::ffi::OsString, value: std::ffi::OsString) -> (String, String) {
    (
        key.to_string_lossy().into_owned(),
        value.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests;
