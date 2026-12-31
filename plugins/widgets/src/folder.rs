//! The files of a widget, read once: what the owner is shown, what is kept, and what runs are
//! the same bytes.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;

use sha2::{Digest as _, Sha256};

use crate::manifest::{FILE, Manifest};

const FILES_MOST: usize = 32;
/// The most bytes of all files together.
const BYTES_MOST: u64 = 1024 * 1024;
/// How deep folders are in each other.
const DEEPEST: usize = 4;

/// Every file of a widget by its path in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folder {
    pub(crate) manifest: Manifest,
    pub(crate) files: BTreeMap<String, Vec<u8>>,
}

impl Folder {
    /// Read the widget in `at`. A folder with a link in it, or with more than a small program
    /// needs, is refused.
    pub(crate) fn read(at: &Path) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        let mut left = BYTES_MOST;
        gather(at, "", 0, &mut files, &mut left)?;
        let manifest = files
            .get(FILE)
            .ok_or_else(|| format!("{} has no {FILE}", at.display()))?;
        let manifest = std::str::from_utf8(manifest).map_err(|_| format!("{FILE} is not text"))?;
        Ok(Self {
            manifest: Manifest::parse(manifest)?,
            files,
        })
    }

    /// What tells these files from any others.
    pub(crate) fn digest(&self) -> String {
        let mut sum = Sha256::new();
        for (path, bytes) in &self.files {
            for part in [path.as_bytes(), bytes] {
                sum.update((part.len() as u64).to_le_bytes());
                sum.update(part);
            }
        }
        sum.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Write the files to `to`, in place of whatever is there.
    pub(crate) fn write(&self, to: &Path) -> io::Result<()> {
        let parent = to.parent().unwrap_or(to);
        make(parent)?;
        let name = to.file_name().unwrap_or_default().to_string_lossy();
        // Neither is the name of a widget, so none of them counts as one.
        let new = parent.join(format!(".{name}.new"));
        let old = parent.join(format!(".{name}.old"));
        for path in [&new, &old] {
            gone(path)?;
        }
        make(&new)?;
        for (path, bytes) in &self.files {
            let path = new.join(path);
            make(path.parent().unwrap_or(&new))?;
            let mut options = File::options();
            let mut file = options
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            file.write_all(bytes)?;
        }
        match fs::rename(to, &old) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        fs::rename(&new, to)?;
        gone(&old)
    }
}

/// Make the folder `at`, which only the owner can look into.
pub(crate) fn make(at: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(at)
}

/// Remove the folder `at`, if it is there.
pub(crate) fn gone(at: &Path) -> io::Result<()> {
    match fs::remove_dir_all(at) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn gather(
    at: &Path,
    below: &str,
    depth: usize,
    files: &mut BTreeMap<String, Vec<u8>>,
    left: &mut u64,
) -> Result<(), String> {
    let cannot = |error: io::Error| format!("{} could not be read: {error}", at.display());
    let meta = fs::symlink_metadata(at).map_err(cannot)?;
    if !meta.is_dir() {
        return Err(format!("{} is not a folder", at.display()));
    }
    if depth > DEEPEST {
        return Err(format!("its folders are more than {DEEPEST} deep"));
    }
    for entry in fs::read_dir(at).map_err(cannot)? {
        let entry = entry.map_err(cannot)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(format!("{} has a name that is not text", at.display()));
        };
        // What Python and macOS leave behind is no part of the program.
        if matches!(name, "__pycache__" | ".DS_Store") {
            continue;
        }
        let path = match below {
            "" => name.to_owned(),
            below => format!("{below}/{name}"),
        };
        let kind = entry.file_type().map_err(cannot)?;
        if kind.is_dir() {
            gather(&entry.path(), &path, depth + 1, files, left)?;
            continue;
        }
        if !kind.is_file() {
            return Err(format!("{path} is a link, or no file at all"));
        }
        let mut bytes = Vec::new();
        let mut options = File::options();
        // It can have become a link meanwhile, or a pipe that never ends.
        let file = options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(entry.path())
            .map_err(cannot)?;
        file.take(*left + 1)
            .read_to_end(&mut bytes)
            .map_err(cannot)?;
        *left = left
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| format!("its files are larger than {} KiB", BYTES_MOST / 1024))?;
        files.insert(path, bytes);
        if files.len() > FILES_MOST {
            return Err(format!("it has more than {FILES_MOST} files"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{BARE, folder};

    #[test]
    fn a_folder_is_read_and_written_as_it_is() {
        let home = tempfile::tempdir().unwrap();
        let from = home.path().join("from");
        folder(&from, BARE, "print(1)");
        fs::create_dir_all(from.join("lib/__pycache__")).unwrap();
        fs::write(from.join("lib/more.py"), "x = 1").unwrap();
        fs::write(from.join("lib/__pycache__/more.pyc"), "junk").unwrap();
        let read = Folder::read(&from).unwrap();
        let names: Vec<_> = read.files.keys().map(String::as_str).collect();
        assert_eq!(names, ["lib/more.py", "main.py", "widget.json"]);

        let to = home.path().join("widgets/clock");
        read.write(&to).unwrap();
        fs::write(to.join("left-over"), "x").unwrap();
        assert_ne!(Folder::read(&to).unwrap().digest(), read.digest());
        read.write(&to).unwrap();
        assert_eq!(Folder::read(&to).unwrap().digest(), read.digest());
        // Nothing else is left beside it.
        assert_eq!(
            fs::read_dir(home.path().join("widgets")).unwrap().count(),
            1
        );
    }

    #[test]
    fn a_digest_tells_where_one_file_ends() {
        let of = |files: &[(&str, &str)]| {
            let files = files
                .iter()
                .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()));
            Folder {
                manifest: Manifest::parse(BARE).unwrap(),
                files: files.collect(),
            }
            .digest()
        };
        assert_ne!(of(&[("a", "bc")]), of(&[("ab", "c")]));
        assert_eq!(of(&[("a", "bc")]), of(&[("a", "bc")]));
    }

    #[test]
    fn what_is_no_small_program_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let at = home.path().join("w");
        assert!(Folder::read(&at).unwrap_err().contains("could not be read"));
        fs::create_dir(&at).unwrap();
        assert!(
            Folder::read(&at)
                .unwrap_err()
                .contains("has no widget.json")
        );
        folder(&at, BARE, "");
        std::os::unix::fs::symlink("/etc/passwd", at.join("passwd")).unwrap();
        assert!(Folder::read(&at).unwrap_err().contains("is a link"));
        fs::remove_file(at.join("passwd")).unwrap();
        fs::write(at.join("big"), vec![0; 1024 * 1024 + 1]).unwrap();
        assert!(Folder::read(&at).unwrap_err().contains("larger than"));
        fs::remove_file(at.join("big")).unwrap();
        for number in 0..32 {
            fs::write(at.join(number.to_string()), "").unwrap();
        }
        assert!(Folder::read(&at).unwrap_err().contains("more than 32"));
    }
}
