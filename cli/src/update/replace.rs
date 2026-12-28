//! Puts a new servo in the place of the one that runs.
//!
//! The new file is written beside the old one, started once to see that it works, and
//! renamed over it, which is one step. Whatever goes wrong before that changes nothing.

use std::fs::{self, File, Permissions, TryLockError};
use std::io::{self, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use flate2::read::GzDecoder;
use tempfile::NamedTempFile;
use tokio::io::AsyncReadExt as _;

use super::installed::Installed;
use super::version::Version;
use crate::args::Fail;

/// The largest program that is taken out of an archive.
const MAX_PROGRAM: u64 = 200 * 1024 * 1024;
/// How long the new program has to say its version.
const ANSWERS: Duration = Duration::from_secs(10);
/// More than a version line has.
const MAX_LINE: u64 = 256;

/// How the name of a new servo starts until it is in place.
const PREFIX: &str = ".servo-update.";
/// After how long a new servo that is not in place was left by an update that was killed.
const LEFT: Duration = Duration::from_secs(60 * 60);

const OLD_STAYS: &str = "the servo you have stays as it is";

fn failed(problem: String) -> Fail {
    Fail::new(problem, OLD_STAYS).exiting(1)
}

/// Let one update run at a time. The lock lasts as long as what this returns.
pub(crate) fn lock(home: &Path) -> Result<File, Fail> {
    let dir = home.join("locks");
    let open = || {
        fs::create_dir_all(&dir)?;
        File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("update.lock"))
    };
    let cannot = |error: io::Error| {
        failed(format!(
            "the lock for updates in {} could not be taken: {error}",
            dir.display()
        ))
    };
    let file = open().map_err(cannot)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Fail::new(
            "another update is running",
            "wait for it to finish, and run servo --version to see what it installed",
        )
        .exiting(1)),
        Err(TryLockError::Error(error)) => Err(cannot(error)),
    }
}

/// Remove what updates left in `folder` whose process ended in the middle, as a terminal that
/// is closed does. What cannot be removed is no reason not to update.
pub(crate) fn sweep(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let ours = entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(PREFIX.as_bytes());
        // Of the entry itself, so that no link is followed.
        let left = ours
            && entry.metadata().is_ok_and(|meta| {
                let age = meta.modified().ok().and_then(|at| at.elapsed().ok());
                meta.is_file() && age.is_some_and(|age| age >= LEFT)
            });
        if left {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The version of the program at `path`, if it is a servo that starts.
pub(crate) async fn version_at(path: &Path) -> Option<Version> {
    let line = tokio::time::timeout(ANSWERS, version_line(path)).await;
    Version::parse(line.ok()?.ok()?.split(' ').next()?)
}

/// The file the new servo is written to, which is gone again unless it is
/// [put in place](New::replace). Its folder is where the servo that runs is.
pub(crate) struct New(NamedTempFile);

impl New {
    pub(crate) fn beside(installed: &Installed) -> Result<Self, Fail> {
        let folder = installed.folder();
        let made = tempfile::Builder::new()
            .prefix(PREFIX)
            .permissions(Permissions::from_mode(0o700))
            .tempfile_in(folder);
        made.map(Self).map_err(|error| match error.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Fail::new(
                format!("Servo cannot write to {}", folder.display()),
                "update it the way it was installed",
            ),
            _ => failed(format!(
                "a file could not be made in {}: {error}",
                folder.display()
            )),
        })
    }

    /// Fill it with the program in `archive`, and see that it is `version` and starts.
    pub(crate) async fn fill(
        self,
        archive: Vec<u8>,
        version: Version,
        target: &str,
    ) -> Result<Filled, Fail> {
        let (mut file, path) = self.0.into_parts();
        // The file is closed when this is through: a program that is open for writing
        // cannot be started.
        let written = tokio::task::spawn_blocking(move || {
            unpack(&archive, &mut file)?;
            file.sync_all()
        });
        let written = written
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)));
        written.map_err(|error| failed(format!("the new servo could not be unpacked: {error}")))?;
        let said = tokio::time::timeout(ANSWERS, version_line(&path)).await;
        let said = said
            .unwrap_or_else(|_| {
                let limit = ANSWERS.as_secs();
                Err(io::Error::other(format!("no answer in {limit} seconds")))
            })
            .map_err(|error| failed(format!("the new servo does not start here: {error}")))?;
        match said == format!("{version} ({target})") {
            true => Ok(Filled(path)),
            false => Err(failed(format!(
                "the new servo says it is {said:?} and not {version} ({target})"
            ))),
        }
    }
}

/// A new servo that works.
#[derive(Debug)]
pub(crate) struct Filled(tempfile::TempPath);

impl Filled {
    /// Put it in the place of `installed`, with the same permissions.
    pub(crate) fn replace(self, installed: &Installed) -> Result<(), Fail> {
        let placed = fs::metadata(&installed.program)
            .and_then(|old| {
                let mode = old.permissions().mode() & 0o777;
                fs::set_permissions(&self.0, Permissions::from_mode(mode))
            })
            .and_then(|()| {
                self.0
                    .persist(&installed.program)
                    .map_err(|error| error.error)
            });
        placed.map_err(|error| {
            failed(format!(
                "{} could not be replaced: {error}",
                installed.program.display()
            ))
        })?;
        // It is in place already. This only makes that outlast a power cut.
        let _ = File::open(installed.folder()).and_then(|folder| folder.sync_all());
        Ok(())
    }
}

/// Write the one regular file `servo` of `archive` to `into`.
fn unpack(archive: &[u8], into: &mut File) -> io::Result<()> {
    let mut archive = tar::Archive::new(GzDecoder::new(archive));
    for entry in archive.entries()? {
        let entry = entry?;
        if entry.path_bytes().as_ref() != b"servo" {
            continue;
        }
        if !entry.header().entry_type().is_file() {
            return Err(io::Error::other(
                "what the archive calls servo is not a file",
            ));
        }
        if entry.size() > MAX_PROGRAM {
            return Err(io::Error::other("the servo in the archive is too large"));
        }
        io::copy(&mut entry.take(MAX_PROGRAM), into)?;
        return Ok(());
    }
    Err(io::Error::other("the archive has no servo"))
}

/// What the program at `path` prints as its version.
async fn version_line(path: &Path) -> io::Result<String> {
    let mut child = tokio::process::Command::new(path)
        // The name decides what a servo is started as.
        .arg0("servo")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut said = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout.take(MAX_LINE).read_to_end(&mut said).await?;
    }
    let status = child.wait().await?;
    match status.success() {
        true => Ok(String::from_utf8_lossy(&said).trim_end().to_owned()),
        false => Err(io::Error::other(format!("it ended with {status}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::installed::By;
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    const TARGET: &str = "a-target";

    fn archive(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, kind, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            // Written by hand, since the crate refuses to make a bad path.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o4777);
            header.set_cksum();
            archive.append(&header, *bytes).expect("an entry");
        }
        let archive = archive.into_inner().expect("an archive");
        archive.finish().expect("a compressed archive")
    }

    fn program(says: &str) -> Vec<u8> {
        format!("#!/bin/sh\n[ \"$1\" = --version ] && {says}\n").into_bytes()
    }

    fn installed(dir: &Path) -> Installed {
        let program = dir.join("servo");
        fs::write(&program, "old").expect("the old servo");
        fs::set_permissions(&program, Permissions::from_mode(0o751)).expect("its mode");
        Installed {
            program,
            by: By::Release,
        }
    }

    async fn update(installed: &Installed, archive: Vec<u8>) -> Result<(), Fail> {
        let version = Version::parse("1.2.3").expect("a version");
        let new = New::beside(installed)?;
        let filled = new.fill(archive, version, TARGET).await?;
        filled.replace(installed)
    }

    fn files(dir: &Path) -> usize {
        fs::read_dir(dir).expect("the folder").count()
    }

    #[tokio::test]
    async fn the_program_is_replaced_and_keeps_its_permissions() {
        let dir = tempfile::tempdir().expect("a folder");
        let installed = installed(dir.path());
        let new = program("echo '1.2.3 (a-target)'");
        let regular = tar::EntryType::Regular;
        let archive = archive(&[
            ("README.md", regular, b"read me"),
            ("../servo", regular, b"outside"),
            ("servo", regular, &new),
        ]);
        update(&installed, archive).await.expect("an update");
        assert_eq!(fs::read(&installed.program).expect("the new servo"), new);
        let mode = fs::metadata(&installed.program).expect("its mode");
        assert_eq!(mode.permissions().mode() & 0o7777, 0o751);
        assert_eq!(files(dir.path()), 1);
    }

    #[tokio::test]
    async fn whatever_is_wrong_with_the_archive_leaves_the_old_program() {
        let regular = tar::EntryType::Regular;
        let good = program("echo '1.2.3 (a-target)'");
        let cases = [
            (b"not an archive".to_vec(), "unpacked"),
            (archive(&[("bin/servo", regular, &good)]), "has no servo"),
            (
                archive(&[("servo", tar::EntryType::Symlink, b"")]),
                "not a file",
            ),
            (
                archive(&[("servo", regular, b"\x7fELF nonsense")]),
                "does not start",
            ),
            (
                archive(&[("servo", regular, &program("exit 3"))]),
                "does not start",
            ),
            (
                archive(&[("servo", regular, &program("echo '1.2.4 (a-target)'"))]),
                "1.2.4",
            ),
        ];
        for (archive, problem) in cases {
            let dir = tempfile::tempdir().expect("a folder");
            let installed = installed(dir.path());
            let fail = update(&installed, archive).await.expect_err(problem);
            assert!(fail.problem().contains(problem), "{problem}: {fail}");
            assert_eq!(fail.code(), 1);
            assert_eq!(fs::read(&installed.program).expect("the old servo"), b"old");
            assert_eq!(files(dir.path()), 1, "{problem}");
        }
    }

    #[test]
    fn what_a_killed_update_left_is_removed_once_it_is_old() {
        let dir = tempfile::tempdir().expect("a folder");
        let made = |name: &str, age: Duration| {
            let file = File::create(dir.path().join(name)).expect("a file");
            let at = std::time::SystemTime::now() - age;
            file.set_modified(at).expect("its time");
        };
        made(".servo-update.old", LEFT * 2);
        made(".servo-update.new", Duration::ZERO);
        made("servo", LEFT * 2);
        sweep(dir.path());
        let left = |name: &str| dir.path().join(name).exists();
        assert!(!left(".servo-update.old"));
        assert!(left(".servo-update.new") && left("servo"));
    }

    #[tokio::test]
    async fn a_program_is_asked_for_its_version() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("servo");
        assert_eq!(version_at(&path).await, None);
        fs::write(&path, program("echo '1.2.3 (a-target)'")).expect("a program");
        fs::set_permissions(&path, Permissions::from_mode(0o700)).expect("its mode");
        assert_eq!(version_at(&path).await, Version::parse("1.2.3"));
    }

    #[test]
    fn a_second_update_finds_the_lock() {
        let home = tempfile::tempdir().expect("a home");
        let held = lock(home.path()).expect("the lock");
        let fail = lock(home.path()).expect_err("it is held");
        assert_eq!(fail.problem(), "another update is running");
        drop(held);
        lock(home.path()).expect("it is free again");
    }
}
