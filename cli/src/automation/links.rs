//! Which libraries a program of macOS is linked to, read from the program itself. `otool`
//! says the same, and is not on every Mac.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The files that hold it: for one processor of 64 bits, and for several.
const ONE: u32 = 0xfeed_facf;
const SEVERAL: u32 = 0xcafe_babe;

const LOAD_DYLIB: u32 = 0xc;
const LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const REEXPORT_DYLIB: u32 = 0x8000_001f;
const LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;
const RPATH: u32 = 0x8000_001c;

/// Where the libraries of the system are, which come from its cache.
const SYSTEM: [&str; 2] = ["/usr/lib/", "/System/"];

/// How many files are followed. Python with all of its modules has about a hundred.
const MOST: usize = 2_000;

/// What one file names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Named {
    libraries: Vec<String>,
    /// Where names that begin with `@rpath` are looked for.
    places: Vec<String>,
}

/// Every library that `program` and `modules`, which it loads later, are linked to, and those
/// that these are linked to in turn. Each has the path by which it is found, so there can be
/// links on the way to it.
pub(super) fn libraries(program: &Path, modules: &[PathBuf]) -> BTreeSet<PathBuf> {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let beside = real(program).parent().map(Path::to_path_buf);
    let mut found = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut left = vec![program.to_path_buf()];
    left.extend_from_slice(modules);
    // Where the program says that libraries are holds for what it loads as well.
    let mut inherited = Vec::new();
    while let Some(path) = left.pop() {
        let path = real(&path);
        if seen.len() >= MOST || !seen.insert(path.clone()) {
            continue;
        }
        let Some(named) = fs::read(&path).ok().and_then(|bytes| read(&bytes)) else {
            continue;
        };
        let full = |name: &str| -> Option<PathBuf> {
            for (start, folder) in [
                ("@loader_path/", path.parent()),
                ("@executable_path/", beside.as_deref()),
            ] {
                if let Some(rest) = name.strip_prefix(start) {
                    return folder.map(|folder| folder.join(rest));
                }
            }
            name.starts_with('/').then(|| PathBuf::from(name))
        };
        let places: Vec<_> = named
            .places
            .iter()
            .filter_map(|place| full(place))
            .collect();
        if beside.as_deref() == path.parent() {
            inherited.extend(places.iter().cloned());
        }
        for name in &named.libraries {
            if SYSTEM.iter().any(|system| name.starts_with(system)) {
                continue;
            }
            let library = match name.strip_prefix("@rpath/") {
                Some(rest) => {
                    let mut places = places.iter().chain(&inherited);
                    places.find_map(|place| Some(place.join(rest)).filter(|path| path.exists()))
                }
                None => full(name).filter(|path| path.exists()),
            };
            if let Some(library) = library {
                left.push(library.clone());
                found.insert(library);
            }
        }
    }
    found
}

/// What the file `bytes` names, for every processor it is for. `None` when it is no program.
fn read(bytes: &[u8]) -> Option<Named> {
    let mut named = Named::default();
    // The list of processors is the only part with the large end first.
    if number(bytes, 0).map(u32::swap_bytes) == Some(SEVERAL) {
        let count = number(bytes, 4)?.swap_bytes();
        for at in 0..count.min(16) as usize {
            let from = number(bytes, 8 + at * 20 + 8)?.swap_bytes() as usize;
            read_one(bytes.get(from..)?, &mut named)?;
        }
    } else {
        read_one(bytes, &mut named)?;
    }
    Some(named)
}

fn read_one(bytes: &[u8], named: &mut Named) -> Option<()> {
    if number(bytes, 0)? != ONE {
        return None;
    }
    let count = number(bytes, 16)?;
    let mut at = 32;
    for _ in 0..count {
        let (kind, size) = (number(bytes, at)?, number(bytes, at + 4)? as usize);
        let command = bytes.get(at..at.checked_add(size)?)?;
        let into = match kind {
            LOAD_DYLIB | LOAD_WEAK_DYLIB | REEXPORT_DYLIB | LOAD_UPWARD_DYLIB => {
                Some(&mut named.libraries)
            }
            RPATH => Some(&mut named.places),
            _ => None,
        };
        if let Some(into) = into {
            let text = command.get(number(command, 8)? as usize..)?;
            let end = text.iter().position(|byte| *byte == 0);
            let text = std::str::from_utf8(&text[..end.unwrap_or(text.len())]).ok()?;
            if !into.iter().any(|known| known == text) {
                into.push(text.to_owned());
            }
        }
        // One that is too small would be read forever.
        at += size.max(8);
    }
    Some(())
}

/// The number at `at`, with its small end first, as every Mac of today has it.
fn number(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(four.try_into().ok()?))
}

#[cfg(test)]
mod tests;
