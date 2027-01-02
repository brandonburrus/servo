//! The files of a project, read and saved for its owner and not for a session.
//!
//! No session need exist, no trust is asked, and nothing of the project runs: not even
//! `git`, whose config can name a program to start. So what is ignored is worked out here.
//!
//! Every file and folder is opened one name at a time from the top of the disk, none
//! through a link, and compared by what it is with what Servo keeps from being read. A
//! command that swaps something on the way for a link changes what is refused, never what
//! is read.

use std::collections::HashSet;
use std::ffi::{CStr, OsStr};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder, gitconfig_excludes_path};
use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, openat, renameat};
use nix::libc::{dev_t, ino_t};
use nix::sys::stat::{FileStat, Mode, SFlag, fchmod, fstat, fstatat};
use nix::unistd::{UnlinkatFlags, unlinkat};
use servo_agent_plugin_sdk::helpers::files::{FileId, open_pinned};
use servo_agent_plugin_sdk::protocol::connection::BLOB_PART_MOST;
use servo_agent_plugin_sdk::protocol::rpc::{
    ContentKind, EntryKind, FileContent, FileEntry, FilePart, FileToAttach,
};
use servo_agent_plugin_sdk::{AttachmentError, AttachmentKind, Error, ErrorCode, RpcError};

use crate::hash::sha256_hex;
use crate::names::files::FILE_LIMIT;
use crate::trust::read_git_pointer;

/// The most entries that one page of a folder has.
pub const PAGE: usize = 1_000;

/// The most entries of a folder that are looked at.
const ENTRIES_MOST: usize = 100_000;

/// The largest text that is read.
const TEXT_MOST: u64 = 4 * 1024 * 1024;

/// The largest picture that is read.
const PICTURE_MOST: u64 = 32 * 1024 * 1024;

/// As much of a file as says what kind it is.
const SNIFFED: u64 = 16;

/// The largest ignore file that is read.
const IGNORE_MOST: u64 = 1024 * 1024;

/// How long the names of a project's files are searched before they are read again.
const FRESH: Duration = Duration::from_secs(5);

/// Why something could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum BrowseError {
    /// It is not a path from the root down.
    Path(String),
    /// There is nothing there, or a link.
    Missing(String),
    /// Servo keeps it from being read.
    Denied(String),
    /// It is a folder where a file was asked for, or the other way around.
    Kind(String),
    /// It is not any more as its owner read it.
    Changed(String),
    /// It could not be saved.
    Unsaved(String, io::Error),
    /// No message can carry it, for this reason and with what to do about it.
    Unfit(String, &'static str),
    Io(String, io::Error),
}

impl fmt::Display for BrowseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(path) => write!(f, "{path} is not a path inside the project"),
            Self::Missing(path) => write!(f, "there is no {path}, or it is a link"),
            Self::Denied(path) => write!(f, "{path} is kept from being read"),
            Self::Kind(path) => write!(f, "{path} is not what was asked for"),
            Self::Changed(path) => write!(f, "{path} changed since it was read"),
            Self::Unsaved(path, error) => write!(f, "{path} could not be saved: {error}"),
            Self::Unfit(said, _) => write!(f, "{said}"),
            Self::Io(path, error) => write!(f, "{path} could not be read: {error}"),
        }
    }
}

impl std::error::Error for BrowseError {}

impl BrowseError {
    fn of(path: &Path, error: Errno) -> Self {
        let path = path.display().to_string();
        match error {
            // All but the first are what systems say of a link that is not to be followed.
            Errno::ENOENT | Errno::ELOOP | Errno::EMLINK | Errno::ENOTDIR => Self::Missing(path),
            error => Self::Io(path, error.into()),
        }
    }
}

impl From<BrowseError> for RpcError {
    fn from(error: BrowseError) -> Self {
        let said = error.to_string();
        match error {
            BrowseError::Missing(_) => {
                Self::of(ErrorCode::NotFound, said, "list the folder it was in again")
            }
            BrowseError::Denied(_) => Self::of(
                ErrorCode::Denied,
                said,
                "it holds secrets, or sandbox.read_deny names it",
            ),
            BrowseError::Unfit(_, hint) => Self::of(ErrorCode::Invalid, said, hint),
            BrowseError::Changed(_) => Self::of(
                ErrorCode::Changed,
                said,
                "read it again, and choose which of the two to keep",
            ),
            BrowseError::Io(..) | BrowseError::Unsaved(..) => Self::failed(&Error::Other(said)),
            BrowseError::Path(_) | BrowseError::Kind(_) => Self::failed(&Error::Invalid(said)),
        }
    }
}

type Result<T> = std::result::Result<T, BrowseError>;

/// What a file or a folder is, whatever it is called.
type Identity = (dev_t, ino_t);

/// What changes when a file or what is in a folder does.
pub type Stamp = (Identity, i64, i64, i64);

/// One folder that its owner reads.
pub struct Browse {
    root: PathBuf,
    /// What is kept from being read, as it is spelled.
    denied: Vec<PathBuf>,
    names: Mutex<Option<(Instant, Arc<find::Names>)>>,
}

pub use find::Found;

impl fmt::Debug for Browse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Browse")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// Something that was opened, with nothing on the way to it a link or kept from being read.
struct Opened {
    file: File,
    stat: FileStat,
}

impl Browse {
    /// The folder at `root`, without what is in `denied`. Links on the way to it are
    /// followed now and never again.
    pub fn new(root: &Path, denied: Vec<PathBuf>) -> Result<Self> {
        let said = || root.display().to_string();
        let real = root.canonicalize().map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => BrowseError::Missing(said()),
            _ => BrowseError::Io(said(), error),
        })?;
        // Whoever is told of it reads it as text.
        if real.to_str().is_none() {
            return Err(BrowseError::Path(said()));
        }
        let browse = Self {
            root: real,
            denied,
            names: Mutex::default(),
        };
        browse.folder("")?;
        Ok(browse)
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// What is in the folder at `path`: folders first, and after the entry `after`. Also
    /// whether there is more.
    pub fn list(&self, path: &str, after: Option<&str>) -> Result<(Vec<FileEntry>, bool)> {
        let full = self.full(path)?;
        let folder = self.folder(path)?;
        let denied = self.identities();
        let ignored = Ignored::on_the_way(self, path)?;
        let names = names_in(folder.file.as_fd(), &full)?;
        let mut entries = Vec::with_capacity(names.len());
        for name in names {
            // It went since the folder was read.
            let Ok(stat) = fstatat(&folder.file, name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW)
            else {
                continue;
            };
            let kind = kind_of(&stat);
            let is_folder = kind == EntryKind::Folder;
            let entry = FileEntry::new(name, kind);
            let bytes = u64::try_from(stat.st_size).ok();
            let ignored = ignored.covers(&full.join(&entry.name), is_folder);
            entries.push(
                entry
                    .with_bytes(bytes.filter(|_| kind == EntryKind::File))
                    .with_ignored(ignored)
                    .with_denied(denied.iter().any(|one| is_same(one, &stat))),
            );
        }
        entries.sort_by_cached_key(|entry| {
            let folder = entry.kind == EntryKind::Folder;
            (!folder, entry.name.to_lowercase(), entry.name.clone())
        });
        let from = match after {
            None => 0,
            Some(after) => {
                let at = entries.iter().position(|entry| entry.name == after);
                let gone = || BrowseError::Missing(full.join(after).display().to_string());
                at.ok_or_else(gone)? + 1
            }
        };
        let more = entries.len() > from + PAGE;
        let page = entries.into_iter().skip(from).take(PAGE).collect();
        Ok((page, more))
    }

    /// What is at `path`, unless nothing is, or a link, or what is kept from being read.
    #[must_use]
    pub fn kind(&self, path: &str) -> Option<EntryKind> {
        let opened = self.open(&self.full(path).ok()?).ok()?;
        Some(kind_of(&opened.stat))
    }

    /// What is in the file at `path`, if an app can show it.
    pub fn read(&self, path: &str) -> Result<FileContent> {
        let full = self.full(path)?;
        let opened = self.open(&full)?;
        let said = || full.display().to_string();
        if kind_of(&opened.stat) != EntryKind::File {
            return Err(BrowseError::Kind(said()));
        }
        content(opened, &full)
    }

    /// A stretch of the file at `path` from `offset` on, of at most `limit` bytes and never more
    /// than one answer has. `was` is the version of the parts before it: another file by now is
    /// refused, so that nobody puts two files together.
    pub fn part(&self, path: &str, offset: u64, limit: u64, was: Option<&str>) -> Result<FilePart> {
        use base64::Engine as _;
        let full = self.full(path)?;
        let opened = self.open(&full)?;
        let said = || full.display().to_string();
        if kind_of(&opened.stat) != EntryKind::File {
            return Err(BrowseError::Kind(said()));
        }
        let version = version_of(&opened.stat);
        if was.is_some_and(|was| was != version) {
            return Err(BrowseError::Changed(said()));
        }
        let size = u64::try_from(opened.stat.st_size).unwrap_or_default();
        let mut file = opened.file;
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(offset.min(size)))
            .and_then(|_| {
                let most = limit.min(BLOB_PART_MOST as u64);
                (&mut file).take(most).read_to_end(&mut bytes)
            })
            .map_err(|error| BrowseError::Io(said(), error))?;
        // It can have changed while it was read.
        let after = fstat(&file).map_err(|error| BrowseError::of(&full, error))?;
        if version_of(&after) != version {
            return Err(BrowseError::Changed(said()));
        }
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(FilePart::new(data, size, version))
    }

    /// Save `text` as the file at `path`, and say its hash. `was` is the hash of the text that its
    /// owner edited: a file that is another one by now stays as it is, as one does that is
    /// there when none was. What may not be read may not be written either.
    ///
    /// The text gets the name of the file only once all of it is on the disk, so whoever reads
    /// the file sees one or the other.
    pub fn write(&self, path: &str, text: &str, was: Option<&str>) -> Result<String> {
        let full = self.full(path)?;
        let said = || full.display().to_string();
        let (above, name) = path.rsplit_once('/').unwrap_or(("", path));
        if name.is_empty() {
            return Err(BrowseError::Kind(said()));
        }
        if self.denied.contains(&full) {
            return Err(BrowseError::Denied(said()));
        }
        if text.len() as u64 > TEXT_MOST || text.contains('\0') {
            return Err(BrowseError::Unfit(
                format!("{name} is over 4 MiB, or no text"),
                "save it with another editor",
            ));
        }
        let folder = self.folder(above)?;
        // As it is now, if it still is what the owner edited.
        let now = || match self.open(&full) {
            Ok(opened) => {
                let stat = opened.stat;
                if kind_of(&stat) != EntryKind::File {
                    return Err(BrowseError::Kind(said()));
                }
                let is = content(opened, &full)?;
                match is.sha256.as_deref() == was && is.kind == ContentKind::Text {
                    true => Ok(Some(stat)),
                    false => Err(BrowseError::Changed(said())),
                }
            }
            Err(BrowseError::Missing(_)) => match (was, self.is_there(&folder, name)) {
                (None, false) => Ok(None),
                (Some(_), false) => Err(BrowseError::Changed(said())),
                (_, true) => Err(BrowseError::Kind(said())),
            },
            Err(error) => Err(error),
        };
        let before = now()?;
        let failed = |error: io::Error| BrowseError::Unsaved(said(), error);
        let (temp, mut file) = temporary(&folder.file, name).map_err(failed)?;
        let saved = (|| {
            if let Some(stat) = &before {
                let mode = Mode::from_bits_truncate(stat.st_mode);
                fchmod(&file, mode).map_err(|error| failed(error.into()))?;
            }
            file.write_all(text.as_bytes()).map_err(failed)?;
            file.sync_all().map_err(failed)?;
            // A command of the session can have changed it meanwhile.
            now()?;
            renameat(&folder.file, temp.as_str(), &folder.file, name)
                .map_err(|error| failed(error.into()))
        })();
        if saved.is_err() {
            let _ = unlinkat(&folder.file, temp.as_str(), UnlinkatFlags::NoRemoveDir);
        }
        saved?;
        Ok(sha256_hex(text.as_bytes()).as_str().to_owned())
    }

    /// Whether `folder` has anything by this name, a link included.
    fn is_there(&self, folder: &Opened, name: &str) -> bool {
        fstatat(&folder.file, name, AtFlags::AT_SYMLINK_NOFOLLOW).is_ok()
    }

    /// The file at `path` for a message, from wherever its owner has it: absolute, from `home`
    /// on with `~/`, or from this folder on. A session reads no text from elsewhere, so a client
    /// sends what is in that itself. Links are followed, and what they lead to is what
    /// is compared with what is kept from being read.
    pub fn attach(&self, path: &str, home: Option<&Path>) -> Result<FileToAttach> {
        let missing = || BrowseError::Missing(path.to_owned());
        let place = match path.strip_prefix("~/") {
            Some(rest) => home.ok_or_else(missing)?.join(rest.trim_start_matches('/')),
            None => self.root.join(path),
        };
        let name = place.file_name().unwrap_or_default().to_string_lossy();
        let full = place.canonicalize().map_err(|_| missing())?;
        let opened = self.open(&full)?;
        let unfit = |why: &str, hint| BrowseError::Unfit(format!("{name} {why}"), hint);
        match kind_of(&opened.stat) {
            EntryKind::File => {}
            EntryKind::Folder => return Err(unfit("is a folder", "attach the files in it")),
            _ => return Err(unfit("is not a file", "attach a file")),
        }
        let inside = full.strip_prefix(&self.root).ok();
        let shown = inside.unwrap_or(&full).to_str();
        let shown = shown.ok_or_else(|| unfit("has a name that is not text", "rename the file"))?;
        let mut bytes = Vec::new();
        let size = u64::try_from(opened.stat.st_size).unwrap_or_default();
        let read = opened.file;
        // A large one is only looked at.
        let most = if size > PICTURE_MOST {
            SNIFFED
        } else {
            PICTURE_MOST + 1
        };
        let read = read.take(most).read_to_end(&mut bytes);
        read.map_err(|error| BrowseError::Io(full.display().to_string(), error))?;
        let content = if let Some(kind) = AttachmentKind::sniff(&bytes) {
            if size.max(bytes.len() as u64) > PICTURE_MOST {
                let error = AttachmentError::TooLarge {
                    name: name.into_owned(),
                    bytes: usize::try_from(size).unwrap_or(usize::MAX),
                };
                return Err(BrowseError::Unfit(error.to_string(), error.hint()));
            }
            carried(&bytes, kind)
        } else {
            let text = String::from_utf8(bytes).ok();
            let text = text.filter(|text| !text.contains('\0') && size <= PICTURE_MOST);
            let Some(text) = text else {
                return Err(unfit(
                    "is neither text, a picture, a PDF, nor a recording",
                    "name its path in the message instead",
                ));
            };
            if text.len() as u64 > FILE_LIMIT {
                let (is, most) = (text.len().div_ceil(1024), FILE_LIMIT / 1024);
                return Err(unfit(
                    &format!("is {is} KiB, and a message takes at most {most} KiB of a text"),
                    "name its path without an @, and Servo reads the parts it needs",
                ));
            }
            text_of(text)
        };
        Ok(FileToAttach::new(name, shown, content))
    }

    /// What tells whether the file or folder at `path` changed. Nothing for one that
    /// cannot be opened, which is a change too once it could.
    #[must_use]
    pub fn stamp(&self, path: &str) -> Option<Stamp> {
        let opened = self.open(&self.full(path).ok()?).ok()?;
        let stat = &opened.stat;
        Some((
            (stat.st_dev, stat.st_ino),
            stat.st_mtime,
            stat.st_mtime_nsec,
            stat.st_size,
        ))
    }

    /// Whether `path` could be one here, whatever is there.
    pub fn check(&self, path: &str) -> Result<()> {
        self.full(path).map(drop)
    }

    /// Where `path` is, which holds nothing but names.
    fn full(&self, path: &str) -> Result<PathBuf> {
        let names = path.split('/').filter(|_| !path.is_empty());
        let mut full = self.root.clone();
        for name in names {
            let mut parts = Path::new(name).components();
            let one = matches!(parts.next(), Some(Component::Normal(it)) if it == name);
            if !one || parts.next().is_some() || name.contains('\0') {
                return Err(BrowseError::Path(path.to_owned()));
            }
            full.push(name);
        }
        Ok(full)
    }

    fn folder(&self, path: &str) -> Result<Opened> {
        let full = self.full(path)?;
        let opened = self.open(&full)?;
        match kind_of(&opened.stat) {
            EntryKind::Folder => Ok(opened),
            _ => Err(BrowseError::Kind(full.display().to_string())),
        }
    }

    /// What is at `full`, a path without a link in it, unless it or a folder on the way is
    /// kept from being read.
    fn open(&self, full: &Path) -> Result<Opened> {
        let denied = self.identities();
        let mut is_denied = false;
        let opened = open_pinned(full, |found| {
            is_denied = denied.contains(&found);
            match is_denied {
                true => Err(io::ErrorKind::PermissionDenied.into()),
                false => Ok(()),
            }
        });
        let of = |error: io::Error| match error.raw_os_error() {
            Some(number) => BrowseError::of(full, Errno::from_raw(number)),
            None => BrowseError::Io(full.display().to_string(), error),
        };
        let file = match opened {
            Err(_) if is_denied => return Err(BrowseError::Denied(full.display().to_string())),
            opened => opened.map_err(of)?,
        };
        let stat = fstat(&file).map_err(|error| BrowseError::of(full, error))?;
        Ok(Opened { file, stat })
    }

    /// What is kept from being read, as it is on the disk now.
    fn identities(&self) -> HashSet<FileId> {
        let found = self
            .denied
            .iter()
            .filter_map(|path| fs::metadata(path).ok());
        found.map(|found| FileId::of(&found)).collect()
    }

    /// The text of the ignore file at `full`, unless there is none that can be read.
    fn ignore_file(&self, full: &Path) -> Option<String> {
        let opened = self.open(full).ok()?;
        if kind_of(&opened.stat) != EntryKind::File {
            return None;
        }
        let mut text = Vec::new();
        opened.file.take(IGNORE_MOST).read_to_end(&mut text).ok()?;
        Some(String::from_utf8_lossy(&text).into_owned())
    }
}

/// A new file in `folder` that is to become the one called `name`.
fn temporary(folder: &File, name: &str) -> io::Result<(String, File)> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let flags =
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    loop {
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        // A long name has no room for more.
        let start: String = name.chars().take(40).collect();
        let temp = format!(".{start}.servo-{}-{count}.tmp", std::process::id());
        match openat(
            folder,
            temp.as_str(),
            flags,
            Mode::from_bits_truncate(0o666),
        ) {
            Ok(fd) => return Ok((temp, File::from(fd))),
            Err(Errno::EEXIST) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// What an app can show of the file at `full`, which was opened.
fn content(opened: Opened, full: &Path) -> Result<FileContent> {
    let bytes = u64::try_from(opened.stat.st_size).unwrap_or_default();
    let mut file = opened.file;
    let mut read = Vec::new();
    let mut up_to = |most: u64, read: &mut Vec<u8>| -> Result<bool> {
        let room = (most + 1).saturating_sub(read.len() as u64);
        let more = (&mut file).take(room).read_to_end(read);
        more.map_err(|error| BrowseError::Io(full.display().to_string(), error))?;
        Ok(read.len() as u64 <= most)
    };
    let small = up_to(TEXT_MOST, &mut read)?;
    let picture = AttachmentKind::sniff(&read);
    let picture = picture.filter(|kind| kind.media_type().starts_with("image/"));
    let whole = match picture {
        Some(_) => up_to(PICTURE_MOST, &mut read)?,
        None => small,
    };
    if !whole {
        return Ok(FileContent::new(ContentKind::Large, bytes));
    }
    if let Some(picture) = picture {
        return Ok(carried(&read, picture));
    }
    let bytes = read.len() as u64;
    Ok(match String::from_utf8(read) {
        Ok(text) if !text.contains('\0') => text_of(text),
        _ => FileContent::new(ContentKind::Other, bytes),
    })
}

/// What is another one once the file changes.
fn version_of(stat: &FileStat) -> String {
    let FileStat {
        st_ino,
        st_size,
        st_mtime,
        st_mtime_nsec,
        ..
    } = stat;
    format!("{st_ino:x}-{st_size:x}-{st_mtime:x}-{st_mtime_nsec:x}")
}

fn text_of(text: String) -> FileContent {
    let lines = text.lines().count() as u64;
    let hash = sha256_hex(text.as_bytes()).as_str().to_owned();
    FileContent::new(ContentKind::Text, text.len() as u64)
        .with_text(Some(text))
        .with_lines(Some(lines))
        .with_sha256(Some(hash))
}

/// A file that a message carries whole.
fn carried(bytes: &[u8], kind: AttachmentKind) -> FileContent {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let is = match kind.media_type().starts_with("image/") {
        true => ContentKind::Picture,
        false => ContentKind::Other,
    };
    FileContent::new(is, bytes.len() as u64)
        .with_sha256(Some(sha256_hex(bytes).as_str().to_owned()))
        .with_media_type(Some(kind.media_type().to_owned()))
        .with_data(Some(data))
}

/// The names in `folder`, which was opened at `full`. One that is not UTF-8 is left out,
/// since an app could not ask for it.
fn names_in(folder: std::os::fd::BorrowedFd<'_>, full: &Path) -> Result<Vec<String>> {
    let failed = |error| BrowseError::of(full, error);
    // Opened again, so that reading it moves nothing that somebody else reads.
    let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC;
    let own = openat(folder, ".", flags, Mode::empty()).map_err(failed)?;
    let mut dir = Dir::from_fd(own).map_err(failed)?;
    let mut names = Vec::new();
    for entry in dir.iter().take(ENTRIES_MOST) {
        let entry = entry.map_err(failed)?;
        let name: &CStr = entry.file_name();
        if let Some(name) = OsStr::from_bytes(name.to_bytes()).to_str()
            && !matches!(name, "." | "..")
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// Whether `stat` is of the file or folder that `id` stands for.
#[allow(
    clippy::unnecessary_cast,
    clippy::cast_sign_loss,
    reason = "the number of a device is signed on macOS, and FileId holds it as this does"
)]
fn is_same(id: &FileId, stat: &FileStat) -> bool {
    id.device == stat.st_dev as u64 && id.inode == stat.st_ino
}

fn kind_of(stat: &FileStat) -> EntryKind {
    match SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT {
        SFlag::S_IFDIR => EntryKind::Folder,
        SFlag::S_IFREG => EntryKind::File,
        SFlag::S_IFLNK => EntryKind::Link,
        _ => EntryKind::Other,
    }
}

/// What git ignores in one folder.
#[derive(Clone, Default)]
struct Ignored {
    /// The folder is ignored itself, so everything in it is.
    all: bool,
    /// The rules, the ones that count most last.
    rules: Vec<Arc<Gitignore>>,
}

impl Ignored {
    /// The rules that hold in the folder at `path`.
    fn on_the_way(browse: &Browse, path: &str) -> Result<Self> {
        let mut ignored = Self::at_root(browse);
        let mut folder = browse.root.clone();
        for name in path.split('/').filter(|name| !name.is_empty()) {
            folder.push(name);
            ignored.all = ignored.covers(&folder, true);
            if ignored.all {
                break;
            }
            ignored.add(browse, &folder, &folder.join(".gitignore"));
        }
        Ok(ignored)
    }

    /// The rules that hold in the root: those of the repository it is in, from its top down.
    /// A root that the repository around it ignores has only its own, or everything in it
    /// would be ignored.
    fn at_root(browse: &Browse) -> Self {
        let mut above = browse.root.ancestors();
        let top = above.find(|folder| folder.join(".git").exists());
        top.and_then(|top| Self::from_top(browse, top))
            .or_else(|| Self::from_top(browse, &browse.root))
            .unwrap_or_default()
    }

    /// The owner's own rules, those of the repository at `top` that git does not share, and
    /// those of each folder from there to the root. `None` when they rule out one of these.
    fn from_top(browse: &Browse, top: &Path) -> Option<Self> {
        let mut ignored = Self::default();
        // The owner's own file, which can be a link to where they keep such files.
        let own = gitconfig_excludes_path().and_then(|file| fs::read_to_string(file).ok());
        if let Some(own) = own {
            ignored.add_text(top, &own);
        }
        ignored.add(browse, top, &git_dir(top).join("info/exclude"));
        ignored.add(browse, top, &top.join(".gitignore"));
        let mut folder = top.to_path_buf();
        for name in browse.root.strip_prefix(top).ok()?.components() {
            folder.push(name);
            if ignored.covers(&folder, true) {
                return None;
            }
            ignored.add(browse, &folder, &folder.join(".gitignore"));
        }
        Some(ignored)
    }

    fn add(&mut self, browse: &Browse, folder: &Path, file: &Path) {
        if let Some(text) = browse.ignore_file(file) {
            self.add_text(folder, &text);
        }
    }

    fn add_text(&mut self, folder: &Path, text: &str) {
        let mut rules = GitignoreBuilder::new(folder);
        for line in text.lines() {
            // One that git could not read either says nothing.
            let _ = rules.add_line(None, line);
        }
        self.rules.extend(rules.build().ok().map(Arc::new));
    }

    /// Whether what is at `full`, directly in the last folder on the way, is ignored.
    fn covers(&self, full: &Path, folder: bool) -> bool {
        if self.all || full.file_name() == Some(OsStr::new(".git")) {
            return true;
        }
        let mut said = self
            .rules
            .iter()
            .rev()
            .map(|rules| rules.matched(full, folder));
        let said = said.find(|said| !said.is_none());
        matches!(said, Some(Match::Ignore(_)))
    }
}

/// The folder that holds what the repository at `top` keeps for all its checkouts.
fn git_dir(top: &Path) -> PathBuf {
    let dot_git = top.join(".git");
    // A linked worktree and a submodule have a file that says where.
    let Some(pointer) = read_git_pointer(&dot_git) else {
        return dot_git;
    };
    let Some(own) = pointer.strip_prefix("gitdir:") else {
        return dot_git;
    };
    let own = top.join(own.trim());
    let common = match read_git_pointer(&own.join("commondir")) {
        Some(common) => own.join(common.trim()),
        None => own,
    };
    common.canonicalize().unwrap_or(common)
}

mod find;

#[cfg(test)]
mod tests;
