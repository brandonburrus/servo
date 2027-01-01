//! The files of a package: copied from a folder, checked, and hashed.
//!
//! Every file is written by Servo into a folder that only the owner can open, and each name
//! and link is checked before anything reads the copy. The rest of the module can therefore
//! open any path below the copy's root without asking where it leads.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::path::{Component, Path, PathBuf};

use icu_normalizer::ComposingNormalizerBorrowed;
use servo_agent_plugin_sdk::Sha256Hex;
use sha2::{Digest as _, Sha256};

use super::{PackageError, harness};
use crate::durable;

/// The most files and folders a package may have.
pub(super) const MAX_ENTRIES: usize = 50_000;
/// The most bytes its files may have together.
pub(super) const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// The most bytes a file that Servo reads itself may have.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;
/// How many folders deep a package may be.
const MAX_DEPTH: usize = 64;

/// The SDKs of a plugin for Servo itself, which are never copied.
const SUPPLIED: [&str; 2] = [
    "node_modules/servo-agent-plugin-sdk",
    "servo_agent_plugin_sdk",
];

/// Folders that programs fill while they run. One that the package did not come with is
/// not part of what was approved.
const FILLED_BY_PROGRAMS: [&str; 2] = ["node_modules", "__pycache__"];

/// The first line of a file that Git LFS keeps somewhere else.
pub(super) const LFS_POINTER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

/// What the files of a package say about it besides what they hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Findings {
    /// Folders that are other repositories, which are not fetched.
    pub submodules: Vec<String>,
    /// Files whose content Git LFS keeps somewhere else, which is not fetched.
    pub lfs_files: Vec<String>,
}

fn refused(problem: impl std::fmt::Display) -> PackageError {
    PackageError::new(
        format!("the package cannot be installed: {problem}"),
        "report it to whoever publishes the package",
    )
}

fn unwritable(path: &Path, error: &io::Error) -> PackageError {
    PackageError::new(
        format!("{} could not be written: {error}", path.display()),
        "check the free space and the permissions of the servo home",
    )
}

/// Writes one package into a folder of its own, refusing names and sizes that no package
/// needs.
pub(super) struct Writer {
    root: PathBuf,
    /// Each name as a file system that ignores case and Unicode forms would see it.
    seen: BTreeMap<String, String>,
    links: Vec<(String, String)>,
    entries: usize,
    bytes: u64,
    pub(super) findings: Findings,
}

impl Writer {
    /// A writer into `root`, which must not exist.
    pub(super) fn new(root: &Path) -> Result<Self, PackageError> {
        private_dir(root).map_err(|error| unwritable(root, &error))?;
        Ok(Self {
            root: root.to_path_buf(),
            seen: BTreeMap::new(),
            links: Vec::new(),
            entries: 0,
            bytes: 0,
            findings: Findings::default(),
        })
    }

    /// Take `path`, checking each of its names and that no other path is the same one
    /// on a file system that ignores case.
    fn take(&mut self, path: &str) -> Result<PathBuf, PackageError> {
        let names: Vec<&str> = path.split('/').collect();
        if names.len() > MAX_DEPTH {
            return Err(refused(format!(
                "{path} is more than {MAX_DEPTH} folders deep"
            )));
        }
        let mut so_far = String::new();
        for name in names {
            check_name(name).map_err(|problem| refused(format!("{path}: {problem}")))?;
            if !so_far.is_empty() {
                so_far.push('/');
            }
            so_far.push_str(name);
            match self.seen.get(&folded(&so_far)) {
                None => {
                    self.entries += 1;
                    if self.entries > MAX_ENTRIES {
                        return Err(refused(format!("it has more than {MAX_ENTRIES} files")));
                    }
                    self.seen.insert(folded(&so_far), so_far.clone());
                }
                Some(other) if *other == so_far => {}
                Some(other) => {
                    return Err(refused(format!(
                        "{other} and {so_far} are one name where case or the form of a letter \
                         does not count"
                    )));
                }
            }
        }
        Ok(self.root.join(path))
    }

    /// The folder `path` goes in, made when it is not there.
    fn parent(&self, path: &Path) -> Result<(), PackageError> {
        let parent = path.parent().unwrap_or(&self.root);
        private_dir_all(parent).map_err(|error| unwritable(parent, &error))
    }

    pub(super) fn folder(&mut self, path: &str) -> Result<(), PackageError> {
        let full = self.take(path)?;
        private_dir_all(&full).map_err(|error| unwritable(&full, &error))
    }

    /// Write the file `path` with what `content` gives, which has to be `length` bytes when
    /// that is known.
    pub(super) fn file(
        &mut self,
        path: &str,
        executable: bool,
        content: &mut dyn Read,
        length: Option<u64>,
    ) -> Result<(), PackageError> {
        let full = self.take(path)?;
        self.parent(&full)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if executable { 0o700 } else { 0o600 })
            .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits())
            .open(&full)
            .map_err(|error| unwritable(&full, &error))?;
        let mut left = MAX_BYTES - self.bytes;
        let mut first = [0; LFS_POINTER.len()];
        let mut begun = 0;
        let mut buffer = [0; 64 * 1024];
        let mut written = 0;
        loop {
            let read = content
                .read(&mut buffer)
                .map_err(|error| refused(format!("{path} could not be read: {error}")))?;
            if read == 0 {
                break;
            }
            if read as u64 > left {
                let most = MAX_BYTES / 1024 / 1024;
                return Err(refused(format!("it is larger than {most} MiB")));
            }
            left -= read as u64;
            written += read as u64;
            let head = read.min(first.len() - begun);
            first[begun..begun + head].copy_from_slice(&buffer[..head]);
            begun += head;
            file.write_all(&buffer[..read])
                .map_err(|error| unwritable(&full, &error))?;
        }
        if length.is_some_and(|length| length != written) {
            return Err(refused(format!("{path} ended early")));
        }
        self.bytes += written;
        if first == LFS_POINTER {
            self.findings.lfs_files.push(path.to_owned());
        }
        Ok(())
    }

    /// Keep the link for [`finish`](Self::finish), so that no file is written through one.
    pub(super) fn link(&mut self, path: &str, target: &str) -> Result<(), PackageError> {
        self.take(path)?;
        self.links.push((path.to_owned(), target.to_owned()));
        Ok(())
    }

    /// Write the links, and check that each leads to something in the package.
    pub(super) fn finish(mut self) -> Result<Findings, PackageError> {
        for (path, target) in &self.links {
            let full = self.root.join(path);
            self.parent(&full)?;
            symlink(target, &full).map_err(|error| unwritable(&full, &error))?;
        }
        let root = fs::canonicalize(&self.root).map_err(|error| unwritable(&self.root, &error))?;
        for (path, target) in &self.links {
            // The absolute form is refused even when it leads here, because the copy moves.
            let within = !Path::new(target).is_absolute()
                && fs::canonicalize(self.root.join(path))
                    .is_ok_and(|resolved| resolved.starts_with(&root));
            if !within {
                return Err(refused(format!(
                    "the link {path} leads to {target}, which is not in the package"
                )));
            }
        }
        self.findings.submodules.sort();
        self.findings.lfs_files.sort();
        Ok(self.findings)
    }
}

/// Copy the folder `from` to `to`, which must not exist. A `.git` in it is left out.
pub(super) fn copy_folder(from: &Path, to: &Path) -> Result<Findings, PackageError> {
    let from = fs::canonicalize(from).map_err(|error| {
        PackageError::new(
            format!("the folder {} could not be read: {error}", from.display()),
            "name an existing folder",
        )
    })?;
    if !from.is_dir() {
        return Err(PackageError::new(
            format!("{} is not a folder", from.display()),
            "name the folder of the package",
        ));
    }
    let mut writer = Writer::new(to)?;
    let left = harness::builds_in(&from);
    copy_into(&mut writer, &from, "", left)?;
    writer.finish()
}

/// `left` is another path that is not copied.
fn copy_into(
    writer: &mut Writer,
    folder: &Path,
    below: &str,
    left: Option<&str>,
) -> Result<(), PackageError> {
    let unread = |path: &Path, error: io::Error| {
        PackageError::new(
            format!("{} could not be read: {error}", path.display()),
            "check the permissions of the folder",
        )
    };
    let mut entries = fs::read_dir(folder)
        .and_then(Iterator::collect::<io::Result<Vec<_>>>)
        .map_err(|error| unread(folder, error))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if name.eq_ignore_ascii_case(".git") {
            continue;
        }
        let full = entry.path();
        let name = text(&name, &full)?;
        let path = match below {
            "" => name.to_owned(),
            _ => format!("{below}/{name}"),
        };
        let kind = entry.file_type().map_err(|error| unread(&full, error))?;
        // Servo supplies it, and it has to be that of the Servo that runs.
        if SUPPLIED.contains(&&*path) || left == Some(&*path) {
            continue;
        }
        if kind.is_dir() {
            writer.folder(&path)?;
            copy_into(writer, &full, &path, left)?;
        } else if kind.is_symlink() {
            let target = fs::read_link(&full).map_err(|error| unread(&full, error))?;
            writer.link(&path, text(target.as_os_str(), &full)?)?;
        } else if kind.is_file() {
            // Opened without waiting, in case a pipe took the place of the file just now.
            let mut file = durable::open_private(&full, OpenOptions::new().read(true))
                .map_err(|error| unread(&full, error))?;
            let meta = file.metadata().map_err(|error| unread(&full, error))?;
            if !meta.is_file() {
                return Err(special(&path));
            }
            writer.file(&path, is_executable(&meta), &mut file, None)?;
        } else {
            return Err(special(&path));
        }
    }
    Ok(())
}

fn special(path: &str) -> PackageError {
    refused(format!("{path} is a device, a pipe, or a socket"))
}

fn text<'a>(name: &'a OsStr, path: &Path) -> Result<&'a str, PackageError> {
    name.to_str()
        .ok_or_else(|| refused(format!("the name {} is not valid UTF-8", path.display())))
}

/// Refuse a name that means something else to a file system or a terminal.
fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name == "." || name == ".." {
        return Err("a path cannot have an empty name, . or .. in it");
    }
    if name.eq_ignore_ascii_case(".git") {
        return Err("a package cannot have a .git in it");
    }
    if name.len() > 255 {
        return Err("a name is longer than 255 bytes");
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err("a name has a control character or a backslash in it");
    }
    Ok(())
}

/// `path` as a file system that ignores case and Unicode forms sees it.
fn folded(path: &str) -> String {
    if path.is_ascii() {
        return path.to_ascii_lowercase();
    }
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let lower: String = nfc
        .normalize(path)
        .to_lowercase()
        .chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect();
    nfc.normalize(&lower).into_owned()
}

/// Make the folder `path`, which must not exist, for the owner alone.
pub(super) fn private_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        private_dir_all(parent)?;
    }
    fs::DirBuilder::new().mode(0o700).create(path)
}

/// Make the folder `path` and those above it that are missing, for the owner alone.
pub(super) fn private_dir_all(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

pub(super) fn is_executable(meta: &fs::Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

/// What identifies one version of a package's files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    pub(crate) sha256: Sha256Hex,
    /// The folders named like those that programs fill, which the package came with.
    pub(crate) brought: BTreeSet<String>,
}

/// Hash the files at `root`: the path and the kind of each, the executable bit and the
/// content of a file, and the target of a link.
///
/// With `brought`, a folder named like those that programs fill is counted only when it is in
/// there. Without, all are, and the answer names them.
pub(crate) fn fingerprint(
    root: &Path,
    brought: Option<&BTreeSet<String>>,
) -> io::Result<Fingerprint> {
    let mut walk = Hashing {
        root,
        given: brought,
        brought: BTreeSet::new(),
        hasher: Sha256::new(),
        entries: 0,
        files: None,
    };
    walk.hasher.update(b"servo-package-v1\0");
    walk.folder("", 0)?;
    Ok(Fingerprint {
        sha256: crate::hash::hex(&walk.hasher.finalize()),
        brought: walk.brought,
    })
}

struct Hashing<'a> {
    root: &'a Path,
    given: Option<&'a BTreeSet<String>>,
    brought: BTreeSet<String>,
    hasher: Sha256,
    entries: usize,
    /// What each file and link is, when that is asked for.
    files: Option<BTreeMap<String, Vec<u8>>>,
}

impl Hashing<'_> {
    /// One field with its length, so that no two lists of fields hash alike.
    fn field(&mut self, bytes: &[u8]) {
        self.hasher.update((bytes.len() as u64).to_le_bytes());
        self.hasher.update(bytes);
    }

    fn list(&mut self, path: String, kind: &[u8], content: &[u8]) {
        if let Some(files) = &mut self.files {
            files.insert(path, [kind, b"\0", content].concat());
        }
    }

    fn folder(&mut self, below: &str, depth: usize) -> io::Result<()> {
        let mut entries = fs::read_dir(self.root.join(below))?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            self.entries += 1;
            // More than a package can have when it is installed, so it is not that one.
            if self.entries > MAX_ENTRIES || depth > MAX_DEPTH {
                return Err(io::Error::other("it has more files than any package"));
            }
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| io::Error::other("it has a name that is not UTF-8"))?;
            let path = match below {
                "" => name.to_owned(),
                _ => format!("{below}/{name}"),
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if FILLED_BY_PROGRAMS.contains(&name) {
                    if self.given.is_some_and(|given| !given.contains(&path)) {
                        continue;
                    }
                    self.brought.insert(path.clone());
                }
                self.field(b"folder");
                self.field(path.as_bytes());
                self.folder(&path, depth + 1)?;
            } else if kind.is_symlink() {
                let target = fs::read_link(entry.path())?;
                self.field(b"link");
                self.field(path.as_bytes());
                self.field(target.as_os_str().as_encoded_bytes());
                self.list(path, b"link", target.as_os_str().as_encoded_bytes());
            } else {
                let mut options = OpenOptions::new();
                let mut file = durable::open_private(&entry.path(), options.read(true))?;
                let meta = file.metadata()?;
                if !meta.is_file() {
                    return Err(io::Error::other(format!("{path} is not a file")));
                }
                let kind: &[u8] = match is_executable(&meta) {
                    true => b"program",
                    false => b"file",
                };
                let content = content_hash(&mut file)?;
                self.field(kind);
                self.field(path.as_bytes());
                self.field(&content);
                self.list(path, kind, &content);
            }
        }
        Ok(())
    }
}

/// Which files of a package another version has otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileChanges {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

/// What differs between the files at `old`, which came with the folders `brought`, and those
/// at `new`. Nothing at `old` is a package without files.
pub(super) fn changes(
    old: &Path,
    brought: &BTreeSet<String>,
    new: &Path,
) -> io::Result<FileChanges> {
    let list = |root: &Path, given| {
        let mut walk = Hashing {
            root,
            given,
            brought: BTreeSet::new(),
            hasher: Sha256::new(),
            entries: 0,
            files: Some(BTreeMap::new()),
        };
        walk.folder("", 0)?;
        io::Result::Ok(walk.files.unwrap_or_default())
    };
    let mut before = match old.exists() {
        true => list(old, Some(brought))?,
        false => BTreeMap::new(),
    };
    let mut changes = FileChanges::default();
    for (path, content) in list(new, None)? {
        match before.remove(&path) {
            None => changes.added.push(path),
            Some(old) if old != content => changes.changed.push(path),
            Some(_) => {}
        }
    }
    changes.removed = before.into_keys().collect();
    Ok(changes)
}

/// Copy the folder `from` to `to`, which must not exist, with each link as it is.
pub(super) fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    private_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else if kind.is_symlink() {
            symlink(fs::read_link(entry.path())?, to)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

fn content_hash(file: &mut File) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hasher.finalize().into()),
            read => hasher.update(&buffer[..read]),
        }
    }
}

/// The text of the file `path` below `root`, or `None` when there is none.
///
/// The problem completes "`path` was skipped: ...".
pub(super) fn read_text(root: &Path, path: &str) -> Result<Option<String>, String> {
    let full = root.join(path);
    match fs::metadata(&full) {
        Ok(meta) if !meta.is_file() => return Err("it is not a file".to_owned()),
        Ok(_) => {}
        // The second is a file where the path has a folder.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(format!("it could not be read: {error}")),
    }
    let mut bytes = Vec::new();
    File::open(&full)
        .and_then(|file| file.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("it could not be read: {error}"))?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err("it is larger than 1 MiB".to_owned());
    }
    let text = String::from_utf8(bytes).map_err(|_| "it is not valid UTF-8".to_owned())?;
    Ok(Some(text))
}

/// The names in the folder `path` below `root`, sorted, without hidden ones. None when it is
/// not a folder.
pub(super) fn names_in(root: &Path, path: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join(path)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// The path `written` in a manifest, below the root of the package and without its `./`.
/// The root itself is the empty path.
pub(super) fn path_within(written: &str) -> Result<String, String> {
    if written != "." && !written.starts_with("./") {
        return Err(format!("the path {written} does not start with ./"));
    }
    let mut names = Vec::new();
    for component in Path::new(written).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => {
                let name = name.to_str().unwrap_or_default();
                check_name(name).map_err(|problem| format!("{written}: {problem}"))?;
                names.push(name);
            }
            _ => return Err(format!("the path {written} leads out of the package")),
        }
    }
    Ok(names.join("/"))
}

/// [`path_within`] for a manifest or a list that may leave out the `./`.
pub(super) fn path_named(written: &str) -> Result<String, String> {
    if written == "." || written.starts_with("./") || written.starts_with('/') {
        return path_within(written);
    }
    path_within(&format!("./{written}"))
}

/// `name` in the folder `path`.
pub(super) fn join(path: &str, name: &str) -> String {
    match path {
        "" => name.to_owned(),
        _ => format!("{path}/{name}"),
    }
}

#[cfg(test)]
mod tests;
