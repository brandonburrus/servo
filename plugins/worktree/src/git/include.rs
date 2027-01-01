//! The files that git ignores and a new worktree gets all the same, because
//! `.worktreeinclude` in the main checkout names them.
//!
//! The file has the format of `.gitignore`. Claude Code and Codex read it too.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{joined, open_unlinked, read_unlinked};

use super::agent::Repo;
use super::{Checkout, Refusal};

/// The file, in the root of the main checkout.
pub const INCLUDE_FILE: &str = ".worktreeinclude";
const MOST_PATTERN_BYTES: u64 = 1024 * 1024;
/// How much one worktree gets.
const MOST: Room = Room {
    files: 50_000,
    bytes: 2_000_000_000,
};
/// Where a worktree keeps what each copy was like, in its git directory.
const RECORD: &str = "servo-included.json";
/// The largest record, which is one of [`MOST`] files with long names.
const MOST_RECORD_BYTES: u64 = 32 * 1024 * 1024;
/// How many copies a text names.
const NAMED: usize = 10;

#[derive(Clone, Copy, Debug)]
struct Room {
    files: usize,
    bytes: u64,
}

/// What a copy was like when it was made: its size, and when its text last changed.
type Look = (u64, u64);

/// What a new worktree got.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Included {
    /// The copies, from the root of the worktree and in order.
    pub files: Vec<String>,
    /// Why there are not more.
    pub problems: Vec<String>,
}

impl Included {
    /// The copies in a few words: their names, or the folders they are in when they are many.
    #[must_use]
    pub fn named(&self) -> Vec<String> {
        if self.files.len() <= NAMED {
            return self.files.clone();
        }
        let tops = self.files.iter().map(|file| match file.split_once('/') {
            Some((folder, _)) => format!("{folder}/"),
            None => file.clone(),
        });
        let tops: BTreeSet<String> = tops.collect();
        let more = tops.len().saturating_sub(NAMED);
        let mut named: Vec<String> = tops.into_iter().take(NAMED).collect();
        named.extend((more > 0).then(|| format!("{more} more")));
        named
    }

    /// What the person is told of the copies.
    #[must_use]
    pub fn line(&self) -> Option<String> {
        (!self.files.is_empty()).then(|| {
            format!(
                "Copied {}, which git ignores and {INCLUDE_FILE} names",
                joined(&self.named())
            )
        })
    }
}

/// Copy into the new worktree at `to` the files of the main checkout `main` that git ignores
/// and `.worktreeinclude` names. The project has to be trusted, which the caller knows.
///
/// No link is followed or copied, a file that is there already stays, and one that `closed`
/// says the model may not read is left out: a rule could name the original and not the copy.
pub fn copy_included(main: &Path, to: &Path, closed: &dyn Fn(&Path) -> bool) -> Included {
    copy_within(main, to, closed, MOST).unwrap_or_else(|refusal| Included {
        problems: vec![format!(
            "The files that {INCLUDE_FILE} names were not copied: {refusal}"
        )],
        ..Included::default()
    })
}

fn copy_within(
    main: &Path,
    to: &Path,
    closed: &dyn Fn(&Path) -> bool,
    room: Room,
) -> Result<Included, Refusal> {
    let patterns = match read_unlinked(main, Path::new(INCLUDE_FILE), MOST_PATTERN_BYTES) {
        Ok(patterns) => patterns,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Included::default()),
        Err(error) => return Err(Refusal::new(format!("it could not be read: {error}"))),
    };
    if patterns.iter().all(u8::is_ascii_whitespace) {
        return Ok(Included::default());
    }
    let mut included = Included::default();
    let mut looks = BTreeMap::new();
    let mut made = Folders::new(to);
    let (mut bytes, mut failed) = (0, Vec::new());
    for name in ignored_and_named(main)? {
        let file = Path::new(std::ffi::OsStr::from_bytes(&name));
        if closed(&main.join(file)) || !is_plain(&main.join(file)) {
            continue;
        }
        let Some(shown) = file.to_str().map(str::to_owned) else {
            // The record could not say which file it is.
            failed.push(format!("{}: its name is not UTF-8", file.display()));
            continue;
        };
        let copied = open_unlinked(main, file)
            .and_then(|from| Ok((from.metadata()?.len(), from)))
            .and_then(|(size, from)| {
                if included.files.len() >= room.files || bytes + size > room.bytes {
                    return Ok(None);
                }
                bytes += size;
                made.above(file)?;
                copy(from, &to.join(file)).map(Some)
            });
        match copied {
            Ok(Some(look)) => {
                looks.insert(shown.clone(), look);
                included.files.push(shown);
            }
            Ok(None) => {
                included.problems.push(format!(
                    "Copying what {INCLUDE_FILE} names stopped after {} files, because at most \
                     {} files and {} GB are copied",
                    included.files.len(),
                    room.files,
                    room.bytes / 1_000_000_000,
                ));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => failed.push(format!("{shown}: {error}")),
        }
    }
    if let Some(first) = failed.first() {
        included.problems.push(format!(
            "{} of the files that {INCLUDE_FILE} names could not be copied, the first of them {first}",
            failed.len()
        ));
    }
    if !included.files.is_empty() {
        settle(to, &mut included, &mut looks)?;
    }
    Ok(included)
}

/// The names of the untracked files at `main` that are ignored and that the patterns name.
fn ignored_and_named(main: &Path) -> Result<Vec<Vec<u8>>, Refusal> {
    let patterns = format!("--exclude-from={}", main.join(INCLUDE_FILE).display());
    let named = listed(main, &["--ignored", &patterns])?;
    if named.is_empty() {
        return Ok(Vec::new());
    }
    // Those that git does not ignore are few, because it passes over an ignored folder.
    let kept: HashSet<Vec<u8>> = listed(main, &["--exclude-standard"])?.into_iter().collect();
    let named = named.into_iter().filter(|name| !kept.contains(name));
    // A name that ends so is a repository inside this one.
    Ok(named.filter(|name| !name.ends_with(b"/")).collect())
}

/// The untracked files at `root` that `args` ask for.
fn listed(root: &Path, args: &[&str]) -> Result<Vec<Vec<u8>>, Refusal> {
    let all = [&["ls-files", "--others", "-z"], args].concat();
    let printed = Repo::at(root)?.answer(&all, b"")?;
    let names = printed.split(|byte| *byte == 0);
    Ok(names
        .filter(|name| !name.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// Whether the file is one, and no link, pipe, or socket.
fn is_plain(file: &Path) -> bool {
    file.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

/// The folders of the worktree that copies go into.
struct Folders<'a> {
    root: &'a Path,
    ready: HashSet<PathBuf>,
}

impl<'a> Folders<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            ready: HashSet::new(),
        }
    }

    /// Make the folders above `file`, none of which may be a link.
    fn above(&mut self, file: &Path) -> io::Result<()> {
        let mut folders: Vec<&Path> = file.ancestors().skip(1).collect();
        folders.reverse();
        for folder in folders {
            if folder.as_os_str().is_empty() || self.ready.contains(folder) {
                continue;
            }
            let at = self.root.join(folder);
            match at.symlink_metadata() {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return Err(io::Error::other("a link or a file is in its way")),
                Err(_) => fs::create_dir(&at)?,
            }
            self.ready.insert(folder.to_path_buf());
        }
        Ok(())
    }
}

/// Copy `from` to `to`, where nothing may be yet, and say what the copy is like. It shares the
/// blocks of the original where the file system can do that.
fn copy(mut from: File, to: &Path) -> io::Result<Look> {
    let meta = from.metadata()?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    let done = write(&mut from, &mut target, to)
        .and_then(|()| {
            fs::set_permissions(
                to,
                fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
            )
        })
        .and_then(|()| File::open(to)?.set_modified(meta.modified()?))
        .and_then(|()| look(to));
    if done.is_err() {
        let _ = fs::remove_file(to);
    }
    done
}

/// On a Mac only a file that is not there yet can be a clone, and the standard library makes
/// one. It is given the opened file rather than its name, which could be a link by now.
#[cfg(target_os = "macos")]
fn write(from: &mut File, _: &mut File, to: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    fs::remove_file(to)?;
    fs::copy(format!("/dev/fd/{}", from.as_raw_fd()), to).map(drop)
}

/// Linux shares the blocks in `copy_file_range`, which this comes to.
#[cfg(not(target_os = "macos"))]
fn write(from: &mut File, target: &mut File, _: &Path) -> io::Result<()> {
    io::copy(from, target).map(drop)
}

fn look(file: &Path) -> io::Result<Look> {
    let meta = file.symlink_metadata()?;
    let changed = meta.modified()?.duration_since(UNIX_EPOCH);
    let changed = changed.map_or(0, |since| since.as_nanos() as u64);
    Ok((meta.len(), changed))
}

/// Take back the copies that git would not ignore in the worktree, whose ignore files can be
/// others: the next commit there would have them. Then write down what the rest are like. When
/// that fails they all go, because nothing would tell later whether the owner changed one.
fn settle(
    to: &Path,
    included: &mut Included,
    looks: &mut BTreeMap<String, Look>,
) -> Result<(), Refusal> {
    let seen = listed(to, &["--exclude-standard"]);
    let names = seen.as_ref().ok().map(|seen| {
        let names = seen.iter().map(|name| String::from_utf8_lossy(name));
        names.collect::<HashSet<_>>()
    });
    let is_seen = |file: &str| names.as_ref().is_none_or(|names| names.contains(file));
    let (back, files): (Vec<String>, Vec<String>) =
        included.files.drain(..).partition(|file| is_seen(file));
    take_back(to, &back);
    seen?;
    for file in &back {
        looks.remove(file);
    }
    if let Err(error) = write_down(to, looks) {
        take_back(to, &files);
        return Err(Refusal::new(format!(
            "what they were like could not be written down: {error}"
        )));
    }
    included.files = files;
    Ok(())
}

/// Remove the copies `files`, and the folders that then have nothing in them.
fn take_back(to: &Path, files: &[String]) {
    for file in files {
        let _ = fs::remove_file(to.join(file));
        for folder in Path::new(file).ancestors().skip(1) {
            // One that holds something else stays.
            if folder.as_os_str().is_empty() || fs::remove_dir(to.join(folder)).is_err() {
                break;
            }
        }
    }
}

/// Where the record of the worktree at `path` is.
fn record_of(path: &Path) -> io::Result<PathBuf> {
    let checkout = Checkout::detect(path).filter(|checkout| checkout.root == path);
    let checkout = checkout.ok_or_else(|| io::Error::other("git does not know the worktree"))?;
    Ok(checkout.git_dir.join(RECORD))
}

fn write_down(to: &Path, looks: &BTreeMap<String, Look>) -> io::Result<()> {
    let text = serde_json::to_vec(looks)?;
    if text.len() as u64 > MOST_RECORD_BYTES {
        return Err(io::Error::other("their names are too long"));
    }
    files::replace(&record_of(to)?, &text)
}

/// The copies in the worktree at `path` that are as they were made, or `None` when one is not
/// or that cannot be told. One that is gone is neither.
///
/// Every copy is looked at, because git names only the folder of those in an ignored one.
pub(super) fn unchanged(path: &Path) -> Option<HashSet<String>> {
    // Like git's own files there, it is read with a limit and not through a link.
    let looks = files::read_json(&record_of(path).ok()?, MOST_RECORD_BYTES).ok()?;
    let looks: BTreeMap<String, Look> = looks.unwrap_or_default();
    let mut same = HashSet::new();
    for (file, was) in looks {
        let is_inside = Path::new(&file)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if !is_inside {
            return None;
        }
        match look(&path.join(&file)) {
            Ok(is) if is == was => {
                same.insert(file);
            }
            Err(error) if is_gone(&error) => {}
            _ => return None,
        }
    }
    Some(same)
}

fn is_gone(error: &io::Error) -> bool {
    use io::ErrorKind::{NotADirectory, NotFound};
    matches!(error.kind(), NotFound | NotADirectory)
}

#[cfg(test)]
mod tests;
