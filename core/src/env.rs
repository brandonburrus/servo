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
mod tests {
    use std::ffi::OsString;

    use super::decode;

    #[test]
    fn a_value_that_is_not_utf8_is_decoded_rather_than_refused() {
        // The bytes a shell command substitution puts in a variable when it reads
        // a file that is not text, and what `std::env::vars` panics on.
        let value = OsString::from_vec(b"\xff\xfe".to_vec());
        let key = OsString::from_vec(b"BLOB\xff".to_vec());
        let (key, value) = decode(key, value);
        assert_eq!(key, "BLOB\u{fffd}");
        assert_eq!(value, "\u{fffd}\u{fffd}");
    }

    use std::os::unix::ffi::OsStringExt as _;
}
