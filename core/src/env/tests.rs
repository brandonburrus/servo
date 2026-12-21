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
