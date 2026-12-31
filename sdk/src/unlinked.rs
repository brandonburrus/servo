//! Reading a file that somebody else may have put a link in the place of.

use std::fs::File;
use std::io::{Error, ErrorKind, Read as _, Result};
use std::path::{Component, Path};

use nix::fcntl::{OFlag, open, openat};
use nix::sys::stat::Mode;

/// The bytes of the file at `file` below `folder`, when it is a regular file of at most
/// `most` bytes and nothing between `folder` and it is a link: see [`open_unlinked`].
///
/// # Errors
///
/// There is no such file, or it cannot be read.
pub fn read_unlinked(folder: &Path, file: &Path, most: u64) -> Result<Vec<u8>> {
    let file = open_unlinked(folder, file)?;
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    match bytes.len() as u64 > most {
        true => Err(refused("it is too large")),
        false => Ok(bytes),
    }
}

/// The file at `file` below `folder`, to read, when it is a regular file and nothing between
/// `folder` and it is a link.
///
/// Each part is opened through the one before it, so a link that is put there meanwhile is
/// refused too. A pipe is not waited on. Links on the way to `folder` are followed.
///
/// # Errors
///
/// There is no such file, or it cannot be read.
pub fn open_unlinked(folder: &Path, file: &Path) -> Result<File> {
    let pass = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC;
    let mut held = open(folder, pass, Mode::empty())?;
    let mut names = file.components().peekable();
    while let Some(name) = names.next() {
        let Component::Normal(name) = name else {
            return Err(refused("it is not a path below the folder"));
        };
        if names.peek().is_some() {
            held = openat(&held, name, pass | OFlag::O_NOFOLLOW, Mode::empty())?;
            continue;
        }
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let file = File::from(openat(&held, name, flags, Mode::empty())?);
        return match file.metadata()?.is_file() {
            true => Ok(file),
            false => Err(refused("it is not a file")),
        };
    }
    Err(refused("it names no file"))
}

fn refused(why: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, why)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn only_a_plain_file_with_no_link_on_the_way_is_read() {
        let temp = tempfile::tempdir().expect("temp");
        let base = temp.path();
        let read = |file: &str| read_unlinked(&base.join("in"), Path::new(file), 5);
        fs::create_dir_all(base.join("in/a")).expect("folders");
        fs::create_dir(base.join("out")).expect("folder");
        fs::write(base.join("in/a/file"), "words").expect("file");
        fs::write(base.join("in/a/long"), "words.").expect("file");
        fs::write(base.join("out/file"), "other").expect("file");
        symlink(base.join("out/file"), base.join("in/a/link")).expect("link");
        symlink(base.join("out"), base.join("in/b")).expect("link");
        symlink(base.join("in"), base.join("alias")).expect("link");
        nix::unistd::mkfifo(&base.join("in/pipe"), Mode::S_IRWXU).expect("pipe");

        assert_eq!(read("a/file").expect("a file"), b"words");
        let alias = read_unlinked(&base.join("alias"), Path::new("a/file"), 5);
        assert_eq!(alias.expect("a file"), b"words");
        for refused in [
            "a/link",
            "b/file",
            "a",
            "a/long",
            "pipe",
            "none",
            "../out/file",
            "",
        ] {
            assert!(read(refused).is_err(), "{refused}");
        }
    }
}
