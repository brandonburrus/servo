use std::ffi::OsString;

use super::{HELD_KEY, decode, hold_key, inherited, vars};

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

#[test]
fn a_key_from_a_file_is_for_config_and_for_no_command() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("key");
    std::fs::write(&path, "made-up-key\n").expect("the key");
    hold_key(&path).expect("read");
    assert!(!path.exists());
    let key = (HELD_KEY.to_owned(), "made-up-key".to_owned());
    assert!(vars().any(|entry| entry == key));
    assert!(!inherited().any(|(name, _)| name == HELD_KEY));
    // A second start finds nothing, and that is no error.
    hold_key(&path).expect("gone");
    let shown = crate::redact::Redactions::default().sanitize("it is made-up-key");
    assert!(!shown.contains("made-up-key"), "{shown}");
}

use std::os::unix::ffi::OsStringExt as _;
