//! Reading a file that the person attaches while they write: from a pasted path, from an
//! `@path`, or from the clipboard ([`clipboard`]).
//!
//! Any file they can read may be sent, except one below a path the session names as denied.
//! What is checked is the file that was opened and not its name, so a link, another
//! spelling of a folder, or a file that is swapped while it is read does not get past. All of
//! it waits for the disk, so none of it runs on the thread that draws.

use std::fs::{File, Metadata};
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use servo_agent_sdk::{
    Attachment, AttachmentError, AttachmentKind, MAX_ATTACHMENT_BYTES, Warning, display_safe,
    resolve_links,
};

pub(crate) mod clipboard;
mod paste;

pub(crate) use paste::Paths;

/// The most the files of one line may be, in bytes. The host of a session holds no more for
/// one terminal.
pub(crate) const LINE_MOST: usize = 128 * 1024 * 1024;

/// As much of a file as says what kind it is.
const HEAD: u64 = 16;

/// What to do about a line that has too many files.
pub(crate) const SEND_FIRST: &str = "send what is attached first";

/// What a paste or the clipboard came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Files(Vec<Attachment>),
    /// There is no file in it, and nothing to say of that.
    Nothing,
    /// It has one that is not attached, for this reason.
    Refused(Warning),
}

/// Where a file may be read from, as the session on screen says it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    /// The folder the session works in, where a relative path begins.
    pub(crate) folder: Option<PathBuf>,
    /// What may never be read, a folder with all that is in it. When nobody can say, only
    /// what is in `folder` may be.
    pub(crate) denied: Option<Vec<PathBuf>>,
    pub(crate) home: Option<PathBuf>,
}

/// How far from the session's folder a name reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    Anywhere,
    /// Into the folder only: nobody is known to have typed the name for this line.
    Folder,
}

/// Why a file was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// There is no such file, or it cannot be read.
    Missing,
    /// It is not an image, a PDF, or a recording.
    NotOne,
    Denied,
    /// It is outside the folder, and the session does not say what is denied there.
    Unknown,
    /// It is outside the folder, and its name was not typed for this line.
    NotTyped,
    /// Another file took its place, or it was written to, while it was read.
    Changed,
    /// It is empty or too large.
    File(AttachmentError),
}

impl Refused {
    /// The reason, as it follows the name of the file.
    pub(crate) fn said(&self) -> String {
        match self {
            Self::Missing => "there is no such file".to_owned(),
            Self::NotOne => "it is not an image, a PDF, or a recording".to_owned(),
            Self::Denied => "a protected path is never attached".to_owned(),
            Self::Unknown => "this session cannot say which paths are protected".to_owned(),
            Self::NotTyped => {
                "it is outside this folder, and this line was not typed here".to_owned()
            }
            Self::Changed => "the file changed while it was read".to_owned(),
            Self::File(error) => display_safe(&error.to_string()).into_owned(),
        }
    }

    pub(crate) fn hint(&self) -> &'static str {
        match self {
            Self::Missing | Self::NotOne => "check the path, then name the file again",
            Self::Denied => "copy the file elsewhere if it is meant to be sent",
            Self::Unknown => "copy the file into this folder, then name it again",
            Self::NotTyped => "type the @ again, or paste the path",
            Self::Changed => "name the file again once nothing writes to it",
            Self::File(error) => error.hint(),
        }
    }
}

/// Say that `file` would put a line over what its files may be together.
pub(crate) fn over_the_line(file: &Attachment) -> Warning {
    Warning::new(
        format!(
            "{} would put this line over {} MiB of files",
            display_safe(file.name()),
            LINE_MOST / (1024 * 1024)
        ),
        SEND_FIRST,
    )
}

/// The reason, as it follows the name of a file that [`over_the_line`] is said of.
pub(crate) fn over_the_line_as_a_reason() -> String {
    format!(
        "it would put this line over {} MiB of files",
        LINE_MOST / (1024 * 1024)
    )
}

/// Which of `files` has no room on a line that has `held` on it, if one has none. The same
/// bytes are sent once, so they count once.
pub(crate) fn without_room<'a>(
    held: &[&Attachment],
    files: &'a [Attachment],
) -> Option<&'a Attachment> {
    let mut known: Vec<&[u8]> = held.iter().map(|file| file.bytes()).collect();
    let mut total: usize = known.iter().map(|bytes| bytes.len()).sum();
    files.iter().find(|file| {
        if !known.contains(&file.bytes()) {
            known.push(file.bytes());
            total += file.bytes().len();
        }
        total > LINE_MOST
    })
}

/// The path that `written` stands for: `~/` is the home folder, and what is relative begins
/// in the session's folder.
fn placed(written: &str, places: &Places) -> Option<PathBuf> {
    match written.strip_prefix("~/") {
        Some(rest) => Some(places.home.as_ref()?.join(rest.trim_start_matches('/'))),
        None => {
            let path = Path::new(written);
            match (path.is_absolute(), &places.folder) {
                (true, _) => Some(path.to_owned()),
                (false, folder) => Some(folder.as_ref()?.join(path)),
            }
        }
    }
}

/// Read the file that `written` names, as an `@` was typed before it.
pub(crate) fn named(written: &str, places: &Places, reach: Reach) -> Result<Attachment, Refused> {
    let path = placed(written, places).ok_or(Refused::Missing)?;
    read(&path, places, reach)
}

/// A file or a folder, whatever it is called.
type Id = (u64, u64);

fn id(meta: &Metadata) -> Id {
    (meta.dev(), meta.ino())
}

/// Read the file at `path`, if it may be and is one that can be attached.
///
/// It is opened once, one folder at a time from the root and through no link, and the bytes
/// come from that open file. The file and each folder it was reached through are compared
/// with what is denied by what they are. Afterwards the path must still lead to it.
fn read(path: &Path, places: &Places, reach: Reach) -> Result<Attachment, Refused> {
    read_beside(path, places, reach, || {})
}

/// [`read`], with what another process does once the file is open.
fn read_beside(
    path: &Path,
    places: &Places,
    reach: Reach,
    meanwhile: impl FnOnce(),
) -> Result<Attachment, Refused> {
    let canonical = path.canonicalize().map_err(|_| Refused::Missing)?;
    let Pinned { mut file, above } = Pinned::open(&canonical).map_err(|_| Refused::Missing)?;
    meanwhile();
    let meta = file.metadata().map_err(|_| Refused::Missing)?;
    if is_denied(&canonical, &meta, &above, places.denied.as_deref()) {
        return Err(Refused::Denied);
    }
    let folder = places.folder.as_ref();
    let folder = folder.and_then(|folder| folder.metadata().ok());
    let is_inside = folder.is_some_and(|folder| above.contains(&id(&folder)));
    if !meta.is_file() {
        return Err(Refused::NotOne);
    }
    if !is_inside && places.denied.is_none() {
        return Err(Refused::Unknown);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if meta.len() == 0 {
        return Err(match has_the_name_of_one(path) {
            true => Refused::File(AttachmentError::Empty {
                name: name.into_owned(),
            }),
            // An empty text file is one that can be mentioned.
            false => Refused::NotOne,
        });
    }
    let mut bytes = Vec::new();
    let mut take = |bytes: &mut Vec<u8>, most: u64| {
        let read = (&mut file).take(most).read_to_end(bytes);
        read.map_err(|_| Refused::Missing)
    };
    take(&mut bytes, HEAD)?;
    if AttachmentKind::sniff(&bytes).is_none() {
        return Err(Refused::NotOne);
    }
    if !is_inside && reach == Reach::Folder {
        return Err(Refused::NotTyped);
    }
    let too_large = |bytes: u64| {
        Refused::File(AttachmentError::TooLarge {
            name: name.clone().into_owned(),
            bytes: usize::try_from(bytes).unwrap_or(usize::MAX),
        })
    };
    let most = MAX_ATTACHMENT_BYTES as u64;
    if meta.len() > most {
        return Err(too_large(meta.len()));
    }
    bytes.reserve_exact(usize::try_from(meta.len()).unwrap_or_default());
    // One that grew since is found out by the byte that is read past the limit.
    take(&mut bytes, most + 1 - HEAD)?;
    if bytes.len() as u64 > most {
        return Err(too_large(bytes.len() as u64));
    }
    let is_as_it_was = |now: &Metadata| {
        id(now) == id(&meta)
            && now.len() == meta.len()
            && (now.mtime(), now.mtime_nsec()) == (meta.mtime(), meta.mtime_nsec())
    };
    let leads_there = path.canonicalize().is_ok_and(|now| now == canonical)
        && canonical
            .symlink_metadata()
            .is_ok_and(|now| is_as_it_was(&now))
        && bytes.len() as u64 == meta.len();
    if !leads_there {
        return Err(Refused::Changed);
    }
    Ok(Attachment::new(&name, bytes))
}

/// Whether the name says that the file is one that can be attached. It never decides what a
/// file with something in it is.
fn has_the_name_of_one(path: &Path) -> bool {
    let known = ["png", "jpg", "jpeg", "gif", "webp", "pdf", "wav", "mp3"];
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|it| known.iter().any(|known| it.eq_ignore_ascii_case(known)))
}

/// Whether the file at `canonical`, which is `file` and was reached through the folders
/// `above`, is one of `denied` or in one of them.
fn is_denied(canonical: &Path, file: &Metadata, above: &[Id], denied: Option<&[PathBuf]>) -> bool {
    denied.unwrap_or_default().iter().any(|denied| {
        // One that cannot be looked at still has its name.
        let is_it = |denied: Metadata| {
            let denied = id(&denied);
            denied == id(file) || above.contains(&denied)
        };
        denied.metadata().is_ok_and(is_it) || canonical.starts_with(resolve_links(denied))
    })
}

/// A file that is open, and the folders that were gone through to it.
struct Pinned {
    file: File,
    above: Vec<Id>,
}

impl Pinned {
    /// Open `canonical` one folder at a time, each through the one before it.
    ///
    /// Every link in the path was followed a moment ago, so one that is there now was put
    /// there since, and is refused where it stands. A pipe is not waited on.
    fn open(canonical: &Path) -> std::io::Result<Self> {
        use nix::fcntl::{OFlag, open, openat};
        use nix::sys::stat::Mode;
        use std::path::Component;

        let refused = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
        // A folder that may be passed through may not always be listed.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let pass = OFlag::O_PATH;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let pass = OFlag::O_RDONLY;
        let folder = pass | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let mut names = canonical.components().peekable();
        if names.next() != Some(Component::RootDir) {
            return Err(refused());
        }
        let mut held = File::from(open("/", folder, Mode::empty())?);
        let mut above = vec![id(&held.metadata()?)];
        while let Some(component) = names.next() {
            let Component::Normal(name) = component else {
                return Err(refused());
            };
            if names.peek().is_none() {
                let flags = OFlag::O_RDONLY
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_NONBLOCK
                    | OFlag::O_NOCTTY
                    | OFlag::O_CLOEXEC;
                let file = File::from(openat(&held, name, flags, Mode::empty())?);
                return Ok(Self { file, above });
            }
            held = File::from(openat(&held, name, folder, Mode::empty())?);
            above.push(id(&held.metadata()?));
        }
        Err(refused())
    }
}

#[cfg(test)]
mod tests;
