//! The process environment, read in a way that a value which is not UTF-8
//! cannot take down.
//!
//! `std::env::vars` panics on a name or value that is not UTF-8 — it decodes
//! each entry into a `String` and unwraps. A shell's environment is not
//! guaranteed to be UTF-8: `export BLOB=$(cat binary)` or a working directory
//! whose name is not UTF-8 both put bytes there. Nothing servo does with the
//! environment needs those bytes to survive exactly, so they are decoded lossily
//! instead of the process dying on startup.

/// Every variable servo was started with.
pub(crate) fn vars() -> impl Iterator<Item = (String, String)> {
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
