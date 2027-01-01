//! Telling a file the owner's entries guard from everything else a sandbox
//! refuses.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{
    Denial, FileAccess, FileRule, PathMatcher, PathPlaces, PermissionAccess, PermissionCause,
    PermissionItem, PermissionVerdict, Result,
};

use super::examine::Surroundings;
use super::policy::Policy;
use crate::config::GuardedFile;

/// The operation a sandbox reports in place of refusals it did not keep.
const REFUSALS_DROPPED: &str = "refusals-dropped";

/// What a sandbox refused a command, by who has a say in it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Refused {
    /// Files an `ask` entry guards, which the owner can allow.
    pub(crate) asks: Vec<PermissionItem>,
    /// Whether a `deny` entry guards one of them. Nobody can allow it.
    pub(crate) denied: bool,
    /// Everything that is not about an entry.
    pub(crate) others: Vec<Denial>,
}

/// Sort `denials`. A sandbox says only that it refused a path, not which rule
/// did, so the entries are matched again, against every checkout the sandbox holds
/// them in.
///
/// `files` is what the command ran with. An `ask` entry on a file it was let past
/// is not what stopped it, so asking about that again would settle nothing.
pub(crate) fn sort(
    denials: &[Denial],
    policy: &Policy,
    around: &Surroundings,
    files: &FileAccess,
) -> Refused {
    let held: Vec<Held<'_>> = around
        .checkouts()
        .into_iter()
        .flat_map(|checkout| {
            let places = PathPlaces::new(checkout, around.home.as_deref(), &around.writable);
            policy
                .files
                .iter()
                .filter(|file| file.rule.verdict != PermissionVerdict::Allow)
                // An entry that cannot be read here would have stopped the
                // sandbox from starting.
                .filter_map(move |file| Held::read(file, &places).ok())
        })
        .collect();
    let places = PathPlaces::new(&around.checkout, around.home.as_deref(), &around.writable);
    let approved: Vec<(PermissionAccess, PathMatcher)> = match files {
        FileAccess::Enforced { approved, .. } => approved
            .iter()
            .filter_map(|rule| Some((rule.access, rule.pattern.resolve(&places).ok()?)))
            .collect(),
        _ => Vec::new(),
    };
    let let_past = |rule: &FileRule, path: &str| {
        rule.verdict == PermissionVerdict::Ask
            && approved
                .iter()
                .any(|(access, files)| *access == rule.access && files.is_match(Path::new(path)))
    };
    let mut refused = Refused {
        // Some refusals were not kept, so nobody can say that a guarded file is
        // not among them, and a run without the sandbox is not offered.
        denied: !held.is_empty()
            && !matches!(files, FileAccess::Unrestricted)
            && denials
                .iter()
                .any(|denial| denial.operation == REFUSALS_DROPPED),
        ..Refused::default()
    };
    for denial in denials {
        let by: Vec<&Held<'_>> = held
            .iter()
            .filter(|held| held.refuses(denial) && !let_past(&held.file.rule, &denial.target))
            .collect();
        if by.is_empty() {
            refused.others.push(denial.clone());
        } else if by
            .iter()
            .any(|held| held.file.rule.verdict == PermissionVerdict::Deny)
        {
            refused.denied = true;
        } else {
            // A file that is guarded both ways needs both allowed, even to be
            // removed.
            for held in by {
                let rule = &held.file.rule;
                let item = PermissionItem::file(
                    denial.target.clone(),
                    rule.access,
                    PermissionVerdict::Ask,
                    PermissionCause::entry(rule.pattern.as_str(), held.file.source.clone()),
                )
                .suggesting(denial.target.clone());
                let asked =
                    |other: &PermissionItem| other.path == item.path && other.access == item.access;
                if !refused.asks.iter().any(asked) {
                    refused.asks.push(item);
                }
            }
        }
    }
    refused
}

/// Whether commands may not read the file at the real path `file`, or not without a question:
/// it is one of the sandbox's `protected` paths or below one, or an entry guards it.
pub(crate) fn is_closed(
    file: &Path,
    protected: &[PathBuf],
    policy: &Policy,
    around: &Surroundings,
) -> bool {
    let holds = |path: &PathBuf| {
        file.starts_with(path) || path.canonicalize().is_ok_and(|real| file.starts_with(real))
    };
    let read = Denial::new("file-read-data", file.display().to_string());
    let refused = sort(&[read], policy, around, &FileAccess::Unrestricted);
    protected.iter().any(holds) || refused.denied || !refused.asks.is_empty()
}

/// One entry, read against one checkout.
struct Held<'a> {
    file: &'a GuardedFile,
    files: PathMatcher,
    /// The folders on the way to the files. Moving one takes them out from under
    /// the entry.
    folders: Vec<PathMatcher>,
}

impl<'a> Held<'a> {
    fn read(file: &'a GuardedFile, places: &PathPlaces<'_>) -> Result<Self> {
        let pattern = &file.rule.pattern;
        Ok(Self {
            file,
            files: pattern.resolve(places)?,
            folders: pattern
                .folders_below(true)
                .iter()
                .map(|folder| folder.resolve(places))
                .collect::<Result<_>>()?,
        })
    }

    fn refuses(&self, denial: &Denial) -> bool {
        let path = Path::new(&denial.target);
        let reads = denial.operation.starts_with("file-read");
        if !denial.operation.starts_with("file-") || (reads && !self.guards_reading()) {
            return false;
        }
        // An entry about reading also keeps its files from being moved to a name
        // it does not cover, so a refused move can come from either kind.
        let moves = matches!(
            denial.operation.as_str(),
            "file-write-unlink" | "file-link" | "file-clone"
        );
        if self.files.is_match(path) {
            return reads || moves || !self.guards_reading();
        }
        let below = |start: &PathBuf| path != start && path.starts_with(start);
        moves
            && (self
                .files
                .starts()
                .iter()
                .chain(self.files.links())
                .any(|start| start.starts_with(path))
                || self.folders.iter().any(|folder| folder.is_match(path))
                || (self.has_folders_below() && self.files.starts().iter().any(below)))
    }

    fn guards_reading(&self) -> bool {
        self.file.rule.access == PermissionAccess::Read
    }

    /// Whether the entry goes through folders it does not name, below the one it
    /// starts from. A leading `**` starts from every folder there is, and says
    /// nothing about them.
    fn has_folders_below(&self) -> bool {
        let pattern = &self.file.rule.pattern;
        !pattern.as_str().starts_with("**") && !pattern.folders_below(false).is_empty()
    }
}
