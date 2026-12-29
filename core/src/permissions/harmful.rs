//! Commands that Servo refuses by itself, in every mode.
//!
//! These are mistakes nobody recovers from, such as deleting the home folder. They
//! are told by what they are aimed at and not by their name, so that `rm -rf build`
//! is never one. It is a guardrail: a script can do all of this unseen.

use std::path::Path;

use servo_agent_sdk::folded_name;

use super::line::{LineCommand, Redirect, Text, Word};
use super::links::plain;
use super::runs::program;

/// Why a command is refused. Each is allowed on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Harm {
    Administrator,
    Folder,
    Disk,
    Power,
    Processes,
    Copies,
}

impl Harm {
    /// What the model and the owner are told.
    pub(super) fn reason(self) -> String {
        let what = match self {
            Self::Administrator => "it asks for administrator rights",
            Self::Folder => {
                "it would delete, move, or change the rights of the home folder or a system folder"
            }
            Self::Disk => "it would erase a disk",
            Self::Power => "it would turn off or restart the computer",
            Self::Processes => "it would end every program the user has open",
            Self::Copies => return format!("{OWN}: it would start copies of itself without end"),
        };
        format!(
            "{OWN}: {what}. The user can run it in their own terminal, or allow it in their \
             user config"
        )
    }
}

const OWN: &str = "a rule of Servo's own";

/// The list, as the owner is shown it.
pub(crate) fn listed() -> Vec<String> {
    [
        "Asking for administrator rights: sudo, doas, su, pkexec, run0",
        "Deleting, moving, or changing the rights of /, your home folder, or a system folder \
         such as /etc, or of everything in one",
        "Erasing a disk, such as /dev/sda or /dev/disk2",
        "Turning off or restarting the computer",
        "Ending every program at once: kill -9 -1",
        "A function that starts copies of itself without end",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Folders that hold the system or everybody's files. What is inside one is not
/// guarded by itself, so `/usr/local/go` can be deleted.
const SYSTEM: [&str; 35] = [
    "/Applications",
    "/Library",
    "/System",
    "/Users",
    "/Volumes",
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/home",
    "/lib",
    "/lib32",
    "/lib64",
    "/media",
    "/mnt",
    "/opt",
    "/opt/homebrew",
    "/private",
    "/private/etc",
    "/private/var",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/sys",
    "/usr",
    "/usr/bin",
    "/usr/include",
    "/usr/lib",
    "/usr/local",
    "/usr/sbin",
    "/usr/share",
    "/var",
    "/var/lib",
    "/var/log",
];

/// Last parts of a path that stand for everything in a folder.
const EVERYTHING: [&str; 8] = ["*", "**", "*.*", ".*", ".??*", "..?*", ".[!.]*", ".[^.]*"];

/// How a disk's name starts in `/dev`, after an `r` that macOS puts before some.
const DISKS: [&str; 10] = [
    "disk", "dm-", "hd", "mapper/", "md", "mmcblk", "nvme", "sd", "vd", "xvd",
];

/// What is harmful about `command`, if anything.
pub(super) fn harm(command: &LineCommand, home: Option<&Path>) -> Option<Harm> {
    let aim = Aim { command, home };
    let name = program(command.name());
    match name.as_str() {
        "sudo" | "doas" | "su" | "pkexec" | "run0" => Some(Harm::Administrator),
        "rm" => (aim.has('r', "--recursive") || aim.has('R', "--recursive"))
            .then(|| aim.folder(&aim.operands()))?,
        "chmod" | "chown" | "chgrp" => aim
            .has('R', "--recursive")
            .then(|| aim.folder(&aim.operands()))?,
        "mv" => aim.folder(&aim.moved()),
        "find" => aim.found(),
        "dd" => aim.disk(
            aim.words()
                .filter_map(|word| word.lead().strip_prefix("of=")),
        ),
        "tee" | "shred" | "blkdiscard" | "mke2fs" | "mkswap" => aim.disk(aim.leads()),
        "cp" => aim.disk(aim.leads().last().into_iter()),
        "wipefs" => {
            (aim.has('a', "--all") || aim.has('o', "--offset")).then(|| aim.disk(aim.leads()))?
        }
        "diskutil" => aim.diskutil(),
        "shutdown" => (!aim.has('c', "--help")).then_some(Harm::Power),
        "reboot" | "halt" | "poweroff" => (!aim.has('\0', "--help")).then_some(Harm::Power),
        "systemctl" => aim
            .leads()
            .next()
            .is_some_and(|verb| matches!(verb, "reboot" | "halt" | "poweroff" | "kexec"))
            .then_some(Harm::Power),
        "init" | "telinit" => aim
            .leads()
            .next()
            .is_some_and(|level| matches!(level, "0" | "6"))
            .then_some(Harm::Power),
        // First it is a signal, and after that every process there is.
        "kill" => aim
            .words()
            .skip(1)
            .any(|word| word.known() == Some("-1"))
            .then_some(Harm::Processes),
        name if name.starts_with("mkfs") || name.starts_with("newfs") => aim.disk(aim.leads()),
        _ => None,
    }
}

/// Whether the line itself sends output onto a disk.
pub(super) fn overwrites(redirect: &Redirect) -> bool {
    is_disk(redirect.target.lead())
}

/// What a command is aimed at.
struct Aim<'a> {
    command: &'a LineCommand,
    home: Option<&'a Path>,
}

impl<'a> Aim<'a> {
    fn words(&self) -> impl Iterator<Item = &'a Word> + use<'a> {
        self.command.words[1..].iter()
    }

    /// Whether an option is given, by its letter or its long name, which may be cut
    /// short.
    fn has(&self, letter: char, long: &str) -> bool {
        self.words()
            .filter_map(Word::known)
            .take_while(|word| *word != "--")
            .any(|word| {
                if word.starts_with("--") {
                    word.len() > 3 && long.starts_with(word)
                } else {
                    word.starts_with('-') && word.contains(letter)
                }
            })
    }

    /// The words that are not options.
    fn operands(&self) -> Vec<&'a Word> {
        let mut ended = false;
        self.words()
            .filter(|word| {
                if !ended && word.known() == Some("--") {
                    ended = true;
                    return false;
                }
                ended || !word.lead().starts_with('-')
            })
            .collect()
    }

    fn leads(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.operands().into_iter().map(Word::lead)
    }

    /// What `mv` takes away, which is all but the last operand unless an option says
    /// where things go.
    fn moved(&self) -> Vec<&'a Word> {
        let words: Vec<&Word> = self.words().collect();
        let target = |word: &Word| {
            word.known()
                .is_some_and(|text| text.starts_with("--t") || text.starts_with("-t"))
        };
        let Some(at) = words.iter().position(|word| target(word)) else {
            let mut operands = self.operands();
            operands.pop();
            return operands;
        };
        // Its value is the next word, unless it is attached.
        let attached = words[at]
            .known()
            .is_some_and(|text| text.contains('=') || !text.starts_with("--") && text != "-t");
        let into = (!attached).then(|| words.get(at + 1)).flatten();
        self.operands()
            .into_iter()
            .filter(|word| into.is_none_or(|into| !std::ptr::eq(*word, *into)))
            .collect()
    }

    /// `find` deleting all it comes across. With any test that picks files by name,
    /// age, or size it is a cleanup.
    fn found(&self) -> Option<Harm> {
        let mut roots = Vec::new();
        let mut deletes = false;
        let mut words = self.words().peekable();
        while let Some(word) = words.next_if(|word| {
            word.is_operand() && !matches!(word.known(), Some("!" | "("))
                || matches!(word.known(), Some("-H" | "-L" | "-P"))
        }) {
            if word.is_operand() {
                roots.push(word);
            }
        }
        while let Some(word) = words.next() {
            match word.known()? {
                "-delete" => deletes = true,
                "-print" | "-print0" | "-depth" | "-d" | "-xdev" | "-mount" | "-x" => {}
                "-type" | "-mindepth" | "-maxdepth" => {
                    words.next();
                }
                "-exec" | "-execdir" => {
                    let name = words.next().and_then(Word::known).unwrap_or_default();
                    deletes |= matches!(program(name).as_str(), "rm" | "shred");
                    words
                        .by_ref()
                        .find(|word| matches!(word.known(), Some(";" | "+")));
                }
                _ => return None,
            }
        }
        if !deletes {
            return None;
        }
        let here = Word::new(Text::Known(".".to_owned()), None);
        if roots.is_empty() {
            roots.push(&here);
        }
        self.folder(&roots)
    }

    fn diskutil(&self) -> Option<Harm> {
        let mut verbs = self.leads().map(str::to_ascii_lowercase);
        let verb = verbs.next()?;
        let erases = match verb.as_str() {
            "apfs" => matches!(
                verbs.next()?.as_str(),
                "deletecontainer" | "deletevolume" | "deletevolumegroup" | "erasevolume"
            ),
            verb => matches!(
                verb,
                "erasedisk"
                    | "erasevolume"
                    | "partitiondisk"
                    | "randomdisk"
                    | "reformat"
                    | "secureerase"
                    | "zerodisk"
            ),
        };
        erases.then_some(Harm::Disk)
    }

    fn disk<'b>(&self, mut paths: impl Iterator<Item = &'b str>) -> Option<Harm> {
        paths.any(is_disk).then_some(Harm::Disk)
    }

    fn folder(&self, words: &[&Word]) -> Option<Harm> {
        words
            .iter()
            .any(|word| self.is_guarded(word))
            .then_some(Harm::Folder)
    }

    /// Whether a word names a guarded folder, or everything in one.
    fn is_guarded(&self, word: &Word) -> bool {
        let (Text::Known(text) | Text::Pattern(text)) = &word.text else {
            return false;
        };
        let everything_in = EVERYTHING.iter().find_map(|all| {
            text.strip_suffix(all)
                .filter(|folder| folder.is_empty() || folder.ends_with('/'))
        });
        let text = match everything_in {
            Some("") => ".",
            Some(folder) => folder,
            None => text,
        };
        if text.is_empty() || text.contains(['*', '?', '[', '\\']) {
            return false;
        }
        let path = Path::new(text);
        if path.is_absolute() {
            return self.guards(&plain(path));
        }
        self.command
            .places
            .iter()
            .flatten()
            .any(|place| self.guards(&plain(&place.join(path))))
    }

    fn guards(&self, path: &Path) -> bool {
        // It is the root, the home folder, or a folder that one is in.
        path.parent().is_none()
            || self.home.is_some_and(|home| home.starts_with(path))
            || path.to_str().is_some_and(|path| {
                let path = folded_name(path);
                SYSTEM.iter().any(|folder| folded_name(folder) == path)
            })
    }
}

fn is_disk(path: &str) -> bool {
    let Some(name) = path.strip_prefix("/dev/") else {
        return false;
    };
    let starts = |name: &str| {
        DISKS.iter().any(|disk| {
            name.strip_prefix(disk)
                .is_some_and(|rest| rest.starts_with(|next: char| next.is_ascii_alphanumeric()))
        })
    };
    name.starts_with("disk/") || starts(name) || name.strip_prefix('r').is_some_and(starts)
}
