use std::fs;
use std::path::{Path, PathBuf};

use super::{LOAD_DYLIB, LOAD_WEAK_DYLIB, ONE, RPATH, SEVERAL, libraries, read};

/// A program for one processor with these `commands`.
fn program(commands: &[(u32, &str)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for number in [ONE, 0, 0, 2, commands.len() as u32, 0, 0, 0] {
        bytes.extend(number.to_le_bytes());
    }
    for (kind, text) in commands {
        // Where the text begins differs between the two.
        let start = if *kind == RPATH { 12 } else { 24 };
        let size = (start + text.len() + 1).next_multiple_of(8);
        let mut command = Vec::new();
        for number in [*kind, size as u32, start as u32] {
            command.extend(number.to_le_bytes());
        }
        command.resize(start, 0);
        command.extend(text.as_bytes());
        command.resize(size, 0);
        bytes.extend(command);
    }
    bytes
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().expect("a folder")).expect("made");
    fs::write(path, bytes).expect("written");
}

#[test]
fn what_a_program_links_to_is_found_with_what_that_links_to() {
    let home = tempfile::tempdir().expect("a folder");
    let home = fs::canonicalize(home.path()).expect("a path");
    let [bin, lib, other] =
        ["bin/python", "lib/libpython.dylib", "opt/libssl.dylib"].map(|name| home.join(name));
    let ssl = home.join("opt/current/libssl.dylib");
    write(
        &bin,
        &program(&[
            (RPATH, "@executable_path/../lib"),
            (LOAD_DYLIB, "@rpath/libpython.dylib"),
            (LOAD_DYLIB, "/usr/lib/libSystem.B.dylib"),
            (LOAD_WEAK_DYLIB, "@rpath/not-there.dylib"),
        ]),
    );
    write(&lib, &program(&[(LOAD_DYLIB, ssl.to_str().expect("text"))]));
    write(
        &other,
        &program(&[(LOAD_DYLIB, "@loader_path/../lib/libpython.dylib")]),
    );
    std::os::unix::fs::symlink(".", home.join("opt/current")).expect("a link");
    let module = home.join("lib/dynload/_ssl.so");
    write(&module, &program(&[(LOAD_DYLIB, "@rpath/libpython.dylib")]));

    let found = libraries(&bin, &[module]);
    let real: Vec<_> = found
        .iter()
        .map(|path| fs::canonicalize(path).expect("there"))
        .collect();
    assert!(real.contains(&lib) && real.contains(&other), "{found:?}");
    // By the name that the loader uses, link and all.
    assert!(found.contains(&ssl), "{found:?}");
    assert!(!found.iter().any(|path| path.starts_with("/usr/lib")));
}

#[test]
fn a_file_for_several_processors_is_read_for_each() {
    let [first, second] = ["/a.dylib", "/b.dylib"].map(|name| program(&[(LOAD_DYLIB, name)]));
    let mut bytes = Vec::new();
    let from = [100, 100 + first.len() as u32];
    for number in [SEVERAL, 2] {
        bytes.extend(number.to_be_bytes());
    }
    for (from, part) in from.into_iter().zip([&first, &second]) {
        for number in [0, 0, from, part.len() as u32, 0] {
            bytes.extend(number.to_be_bytes());
        }
    }
    bytes.resize(100, 0);
    bytes.extend(first);
    bytes.extend(second);
    let named = read(&bytes).expect("read");
    assert_eq!(named.libraries, ["/a.dylib", "/b.dylib"]);
}

#[test]
fn what_is_cut_off_or_no_program_names_nothing() {
    let whole = program(&[(RPATH, "/x"), (LOAD_DYLIB, "/y.dylib")]);
    assert!(read(&whole).is_some());
    for cut in 0..whole.len() {
        assert_eq!(read(&whole[..cut]), None, "{cut}");
    }
    assert_eq!(read(b"#!/bin/sh\n"), None);
    let mut endless = program(&[(LOAD_DYLIB, "/y.dylib")]);
    endless[36..40].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(read(&endless), None);
    assert!(libraries(&PathBuf::from("/not/there"), &[]).is_empty());
}
