//! The view of the files that one command gets, as arguments of bubblewrap.
//!
//! The place that names a path most closely decides about it, so what is opened inside of a
//! closed folder stays open, and the other way round.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::fs::FileTypeExt as _;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{SESSION_TMP_DIR, SSH_READABLE, SpawnSpec};

use super::places::names_in;
use crate::layout::{Layout, Only, normalized};

/// What every command has to itself.
const APART: [&str; 7] = [
    "--unshare-user",
    "--unshare-pid",
    "--unshare-ipc",
    "--unshare-uts",
    "--unshare-cgroup-try",
    "--cap-drop",
    "ALL",
];

/// All files, to be read and not written.
const EVERYTHING: [&str; 3] = ["--ro-bind", "/", "/"];

/// Devices and processes of its own, and nothing of what the system keeps in `/run`, where its
/// sockets are.
///
/// The kernel's settings in `/proc` belong to the user root, so a Servo that root runs could
/// change them there, for the whole system.
///
/// Bubblewrap can put a command in a session of its own, which keeps it from the terminal.
/// It would also keep a signal for the command's group from it, so the terminal is covered.
const SYSTEM: [&str; 21] = [
    "--dev",
    "/dev",
    "--ro-bind",
    "/dev/null",
    "/dev/tty",
    "--proc",
    "/proc",
    "--ro-bind-try",
    "/proc/sys",
    "/proc/sys",
    "--ro-bind-try",
    "/proc/sysrq-trigger",
    "/proc/sysrq-trigger",
    "--ro-bind-try",
    "/proc/fs",
    "/proc/fs",
    "--ro-bind-try",
    "/proc/acpi",
    "/proc/acpi",
    "--tmpfs",
    "/run",
];

/// What a program that can read only a list has besides, or it would not start or know the
/// time.
const NEEDED: [&str; 10] = [
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/nix/store",
    "/etc/ld.so.cache",
    "/etc/localtime",
    "/etc/alternatives",
];

/// What every view starts from.
pub(super) fn always() -> Vec<OsString> {
    let all = APART.iter().chain(&EVERYTHING).chain(&SYSTEM);
    all.map(OsString::from).collect()
}

/// What of `/run` commands need: how names are looked up, and the programs of a NixOS.
const OF_RUN: [&str; 7] = [
    "/run/systemd/resolve/resolv.conf",
    "/run/systemd/resolve/stub-resolv.conf",
    "/run/NetworkManager/resolv.conf",
    "/run/resolvconf/resolv.conf",
    "/run/current-system",
    "/run/booted-system",
    "/run/opengl-driver",
];

/// The folders that a view starts without what the system has in them.
const REPLACED: [&str; 2] = ["/run", "/tmp"];

fn has_only_sockets(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().all(|entry| {
            let kind = entry.file_type();
            kind.is_ok_and(|kind| std::os::unix::fs::FileTypeExt::is_socket(&kind))
        })
    })
}

/// The file in which git keeps many refs together.
const PACKED_REFS: &str = "packed-refs";

/// Whether `path` is below one of the folders replaced, so that the view has to name it.
fn is_replaced(path: &Path) -> bool {
    REPLACED
        .iter()
        .any(|folder| path.starts_with(folder) && path != Path::new(folder))
}

fn is_git_directory(folder: &Path) -> bool {
    folder.join("HEAD").is_file() && folder.join("objects").is_dir()
}

/// The git directory of the checkout that `folder` is in.
fn git_directory_around(folder: &Path) -> Option<PathBuf> {
    let checkout = folder
        .ancestors()
        .find(|folder| folder.join(".git").exists())?;
    let own = checkout.join(".git");
    if own.is_dir() {
        return Some(own);
    }
    let pointer = std::fs::read_to_string(&own).ok()?;
    let entry = normalized(&checkout.join(pointer.strip_prefix("gitdir:")?.trim()));
    // The file is only a claim, which the repository has to confirm.
    let points_back = std::fs::read_to_string(entry.join("gitdir")).ok()?;
    (normalized(Path::new(points_back.trim())) == own).then_some(entry)
}

/// The folders of the repository whose git directory `path` is in: that directory, and each
/// checkout below a folder replaced.
fn repository_of(path: &Path) -> Vec<PathBuf> {
    let mut above = path.ancestors();
    let Some(shared) = above.find(|folder| is_replaced(folder) && is_git_directory(folder)) else {
        return Vec::new();
    };
    let mut folders = vec![shared.to_path_buf()];
    if let (true, Some(main)) = (shared.ends_with(".git"), shared.parent()) {
        folders.push(main.to_path_buf());
    }
    for entry in names_in(&shared.join("worktrees")) {
        let entry = shared.join("worktrees").join(entry);
        let Ok(pointer) = std::fs::read_to_string(entry.join("gitdir")) else {
            continue;
        };
        let pointer = PathBuf::from(pointer.trim());
        // A command can write the entry, but not what the checkout says of itself.
        let points_back = std::fs::read_to_string(&pointer).is_ok_and(|text| {
            text.strip_prefix("gitdir:")
                .is_some_and(|own| normalized(Path::new(own.trim())) == entry)
        });
        if let (true, Some(checkout)) = (points_back, pointer.parent()) {
            folders.push(normalized(checkout));
        }
    }
    folders.retain(|folder| is_replaced(folder));
    folders
}

/// What a view does with a path and all below it. At the same path, the later one here wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// Shown where the view would have nothing.
    Shown,
    /// Can be written. It is a mount, so it cannot be moved or removed itself.
    Open,
    /// Can be read only.
    Fixed,
    /// Can be neither read nor written.
    Closed,
}

#[derive(Debug)]
pub(super) struct View {
    places: BTreeMap<PathBuf, Kind>,
    /// Those that are open although a folder above them is closed.
    through: BTreeMap<PathBuf, Kind>,
    /// What is at `/tmp`, when the session has a folder for temporary files.
    tmp: Option<PathBuf>,
    scratch: Vec<PathBuf>,
    /// The links to show, when a list says all that can be read.
    links: Option<Vec<PathBuf>>,
}

impl View {
    pub(super) fn new(
        layout: &Layout,
        spec: &SpawnSpec,
        own_state: Option<&Path>,
        online: bool,
        granted: &[PathBuf],
    ) -> Self {
        let of_session = layout
            .own_session
            .as_ref()
            .map(|session| session.join(SESSION_TMP_DIR));
        let tmp = layout
            .scratch
            .iter()
            .find(|folder| Some(*folder) == of_session.as_ref())
            .or_else(|| {
                let session = layout.own_session.as_ref();
                let mut others = layout.scratch.iter();
                others.find(|folder| !session.is_some_and(|session| folder.starts_with(session)))
            });
        let mut view = Self {
            places: BTreeMap::new(),
            through: BTreeMap::new(),
            tmp: tmp.filter(|folder| folder.is_dir()).cloned(),
            scratch: layout.scratch.clone(),
            links: None,
        };
        // Rarely in one of the folders replaced, but a checkout in `/tmp` is one to work in.
        let known = layout.own_session.iter().chain(&layout.readable);
        let known = known.chain(&layout.write_denied);
        for path in known.chain([&normalized(&spec.cwd)]) {
            if is_replaced(path) {
                view.set(path, Kind::Shown);
            }
        }
        let is_packed = |path: &&PathBuf| path.file_name().is_some_and(|name| name == PACKED_REFS);
        let cache = layout.caches.own.as_ref();
        for path in layout.writable.iter().filter(|path| !is_packed(path)) {
            if Some(path) != cache && !layout.scratch.contains(path) {
                view.set(path, Kind::Open);
            }
        }
        for path in granted.iter().filter(|path| !is_packed(path)) {
            view.set(path, Kind::Open);
        }
        for path in layout.writable.iter().chain(granted).filter(is_packed) {
            view.open_packed_refs(path);
        }
        // Git needs more of a repository than the folder of the command and what can be written.
        let around = git_directory_around(&normalized(&spec.cwd));
        for path in layout.writable.iter().chain(granted).chain(&around) {
            for folder in repository_of(path) {
                view.set(&folder, Kind::Shown);
            }
        }
        view.keep(layout);
        // The session's own worktree, inside of a home that is closed for writing.
        if let Some(path) = &layout.own_folder {
            view.set(path, Kind::Open);
        }
        for path in layout.protected.iter().chain(&layout.read_deny) {
            view.set(path, Kind::Closed);
        }
        if let Some(ssh) = &layout.ssh {
            for name in names_in(ssh) {
                if name.ends_with(".pub") || SSH_READABLE.contains(&name.as_str()) {
                    view.pass(&ssh.join(name), Kind::Fixed);
                }
            }
        }
        let cache = cache.filter(|_| online);
        for path in layout.scratch.iter().chain(cache) {
            view.pass(path, Kind::Open);
        }
        if let Some(own) = own_state {
            view.pass(own, Kind::Open);
        }
        view.pass_socket(spec);
        for socket in layout.passages.sockets().filter(|_| online) {
            view.pass(socket, Kind::Fixed);
        }
        view
    }

    /// Keep what no command writes as it is, inside of what was opened.
    fn keep(&mut self, layout: &Layout) {
        for path in &layout.write_denied {
            self.set(path, Kind::Fixed);
        }
        // A folder that holds one of these keeps its place, or another could be put there. A
        // file or a link that is named is what it is about.
        for path in &layout.write_denied_entries {
            let open = self.nearest(path).is_some_and(|kind| kind == Kind::Open);
            if open && path.is_dir() {
                self.set(path, Kind::Open);
            } else if open {
                self.set(path, Kind::Fixed);
            }
        }
    }

    /// Let the commands of the session be reached.
    fn pass_socket(&mut self, spec: &SpawnSpec) {
        let socket = spec.env.iter().find(|(name, _)| name == "SERVO_SOCKET");
        if let Some((_, socket)) = socket {
            self.pass(&normalized(Path::new(socket)), Kind::Fixed);
        }
    }

    /// Keep the writable folders above `path` where they are. A rule goes by the path, so a
    /// file would be free once a command had moved a folder that it is in.
    pub(super) fn keep_above(&mut self, path: &Path) {
        for folder in path.ancestors().skip(1) {
            if self.places.contains_key(folder) || self.nearest(folder) != Some(Kind::Open) {
                return;
            }
            self.set(folder, Kind::Open);
        }
    }

    /// Let git replace `file`, the packed refs of a repository. It does that with files of other
    /// names beside it, so the folder is open, and closed again is all else in it.
    fn open_packed_refs(&mut self, file: &Path) {
        let Some(shared) = file.parent().filter(|folder| is_git_directory(folder)) else {
            return;
        };
        self.set(shared, Kind::Open);
        for name in names_in(shared) {
            let beside = shared.join(&name);
            if !name.starts_with(PACKED_REFS) && !self.places.contains_key(&beside) {
                self.set(&beside, Kind::Fixed);
            }
        }
    }

    /// The view of a command that can read `only` that, and write its temporary files and, when
    /// that is where it works, the workspace. Nothing is granted to one.
    pub(super) fn closed(layout: &Layout, only: &Only, spec: &SpawnSpec) -> Self {
        let tmp = layout.scratch.first().filter(|_| only.in_workspace);
        let mut view = Self {
            places: BTreeMap::new(),
            through: BTreeMap::new(),
            tmp: tmp.filter(|folder| folder.is_dir()).cloned(),
            scratch: layout.scratch.clone(),
            links: Some(only.links.clone()),
        };
        let kept: Vec<_> = layout
            .protected
            .iter()
            .chain(&layout.readable)
            .chain(&layout.read_deny)
            .collect();
        for path in &only.paths {
            if !kept.iter().any(|kept| path.starts_with(kept)) {
                view.set(path, Kind::Shown);
            }
        }
        if only.in_workspace {
            for path in &layout.writable {
                view.set(path, Kind::Open);
            }
            view.keep(layout);
        }
        for path in kept {
            view.set(path, Kind::Closed);
        }
        for path in &only.of_session {
            view.pass(path, Kind::Fixed);
        }
        if only.in_workspace {
            if let Some(path) = &layout.own_folder {
                view.pass(path, Kind::Open);
            }
            view.pass_socket(spec);
        }
        for path in &layout.scratch {
            view.pass(path, Kind::Open);
        }
        view
    }

    /// Whether the view has something at `path` that nothing in it names.
    fn has(&self, path: &Path) -> bool {
        self.links.is_none()
            || self.nearest(path).is_some()
            || NEEDED.iter().any(|folder| path.starts_with(folder))
    }

    /// Do this with `path`, unless something stronger is done with it already.
    pub(super) fn set(&mut self, path: &Path, kind: Kind) {
        // A mount would go where a link leads.
        if path.parent().is_none() || !is_there(path) || path.is_symlink() {
            return;
        }
        // One of what the view does not have would bring it in.
        if kind > Kind::Open && !self.has(path) {
            return;
        }
        let place = self.places.entry(path.to_path_buf()).or_insert(kind);
        *place = (*place).max(kind);
    }

    /// The same, whatever is closed above it.
    fn pass(&mut self, path: &Path, kind: Kind) {
        if is_there(path) && !path.is_symlink() {
            self.through.insert(path.to_path_buf(), kind);
        }
    }

    /// What the view does with `path`, when that is not what it does with every file.
    pub(super) fn nearest(&self, path: &Path) -> Option<Kind> {
        path.ancestors()
            .find_map(|folder| self.through.get(folder).or(self.places.get(folder)))
            .copied()
    }

    /// Whether a write to `path` fails because of the view, and not of the system.
    pub(super) fn keeps_from_writing(&self, path: &Path) -> bool {
        // These are the command's own.
        let own = ["/tmp", "/run", "/dev", "/proc"];
        match self.nearest(path) {
            Some(kind) => kind != Kind::Open,
            None => !own.iter().any(|folder| path.starts_with(folder)),
        }
    }

    /// Cover each of these sockets that a command could reach. That a file can only be read
    /// keeps nobody from connecting to it.
    ///
    /// A folder with nothing but sockets is closed whole: one that goes away before bubblewrap
    /// covers it would keep the command from starting.
    pub(super) fn cover_sockets(&mut self, sockets: &[PathBuf]) {
        for socket in sockets {
            let named = normalized(socket);
            let own = self.scratch.iter().any(|folder| named.starts_with(folder));
            let gone = is_replaced(&named) && self.nearest(&named).is_none();
            if !own && !gone && self.has(&named) && !self.through.contains_key(&named) {
                let folder = named.parent().filter(|folder| {
                    self.nearest(folder) != Some(Kind::Open) && has_only_sockets(folder)
                });
                self.set(folder.unwrap_or(&named), Kind::Closed);
            }
        }
    }

    /// The arguments for bubblewrap, up to the ones about the program.
    pub(super) fn args(&self, online: bool) -> Vec<OsString> {
        let mut args = match &self.links {
            None => always(),
            Some(links) => {
                let mut args: Vec<OsString> = APART.map(OsString::from).to_vec();
                args.extend(["--tmpfs", "/"].map(OsString::from));
                for path in NEEDED {
                    args.extend(["--ro-bind-try", path, path].map(OsString::from));
                }
                args.extend(SYSTEM.map(OsString::from));
                for link in links {
                    if let (false, Ok(target)) = (self.has(link), link.read_link()) {
                        args.extend(["--symlink".into(), target.into(), link.into()]);
                    }
                }
                args
            }
        };
        if !online {
            args.push("--unshare-net".into());
        }
        for path in OF_RUN {
            args.extend(["--ro-bind-try", path, path].map(OsString::from));
        }
        match &self.tmp {
            Some(folder) => args.extend(["--bind".into(), folder.into(), "/tmp".into()]),
            None => args.extend(["--perms", "1777", "--tmpfs", "/tmp"].map(OsString::from)),
        }
        let mut places: Vec<(&PathBuf, Kind)> = self
            .places
            .iter()
            .filter(|(path, _)| !self.is_below_closed(path))
            .chain(&self.through)
            .map(|(path, kind)| (path, *kind))
            .collect();
        places.sort_by_key(|(path, _)| (path.components().count(), *path));
        let mut closed = Vec::new();
        for (path, kind) in places {
            match kind {
                Kind::Open => args.extend(["--bind".into(), path.into(), path.into()]),
                Kind::Shown | Kind::Fixed => {
                    args.extend(["--ro-bind".into(), path.into(), path.into()]);
                }
                Kind::Closed if path.is_dir() => {
                    // It can be passed through and not listed.
                    args.extend(["--perms", "0111", "--tmpfs"].map(OsString::from));
                    args.push(path.into());
                    closed.push(path);
                }
                // Bubblewrap lets no device be opened that it binds this way, so this one
                // refuses, which an empty file would not.
                Kind::Closed => args.extend(["--ro-bind".into(), "/dev/null".into(), path.into()]),
            }
        }
        // Last, because the places inside of one are made in it.
        for folder in closed {
            args.extend(["--remount-ro".into(), folder.into()]);
        }
        if self.links.is_some() {
            args.extend(["--remount-ro", "/"].map(OsString::from));
        }
        args
    }

    fn is_below_closed(&self, path: &Path) -> bool {
        path.ancestors()
            .skip(1)
            .any(|folder| self.places.get(folder) == Some(&Kind::Closed))
    }
}

fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// The files that the system's configuration of `ssh` includes, on Debian and on Fedora.
///
/// `ssh` takes these only from root or from the user it runs as. In a user namespace, what
/// root owns belongs to nobody, so a command is shown copies of its own.
pub(super) fn included_by_ssh() -> Vec<PathBuf> {
    let folder = Path::new("/etc/ssh/ssh_config.d");
    let policy = PathBuf::from("/etc/crypto-policies/back-ends/openssh.config");
    let mut files: Vec<PathBuf> = names_in(folder)
        .into_iter()
        .filter(|name| name.ends_with(".conf"))
        .map(|name| folder.join(name))
        .chain([policy])
        // A mount goes where a link leads.
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    files.sort();
    files.dedup();
    files
}

/// The sockets with a name in the file system that a program has open.
pub(super) fn named_sockets() -> Vec<PathBuf> {
    let listed = std::fs::read("/proc/net/unix").unwrap_or_default();
    sockets_in(&String::from_utf8_lossy(&listed))
        .into_iter()
        .filter(|path| {
            path.symlink_metadata()
                .is_ok_and(|found| found.file_type().is_socket())
        })
        .collect()
}

fn sockets_in(listed: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = listed
        .lines()
        .skip(1)
        // Seven columns come before the name, which can hold spaces.
        .filter_map(|line| line.find(" /").map(|at| PathBuf::from(&line[at + 1..])))
        .collect();
    found.sort();
    found.dedup();
    found
}

#[cfg(test)]
mod tests;
