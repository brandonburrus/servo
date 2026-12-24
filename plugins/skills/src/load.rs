//! What `skill <name>` prints: the skill's instructions, and where its other files are.

use std::fs;
use std::path::{Path, PathBuf};

use crate::catalog::{SKILL_FILE, Skill, read_skill_file};
use crate::skill;

/// How many lines of the body a load prints. The rest is one `cat` away, at the
/// path the output names.
pub(crate) const BODY_LINES: usize = 200;

/// How many other files a load lists.
const FILES_MAX: usize = 100;

/// How many directory entries the walk looks at before it stops, files and
/// directories alike. A load reads the disk on the thread that is waiting for it,
/// so what a skill directory holds cannot be allowed to decide how long that is: a
/// tree of empty directories costs what a tree of files does.
const VISIT_MAX: usize = 2000;

/// The text a load prints for `skill`, read from disk now.
///
/// The catalog is fixed when the session starts but the files are not, so an edit
/// to a skill is what the next load shows. The problem is a phrase that completes
/// "the skill could not be loaded: ...".
pub(crate) fn render(skill: &Skill) -> Result<String, String> {
    let text = read_skill_file(&skill.dir)?;
    let dir_name = skill
        .dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parsed = skill::parse(&text, &dir_name)?;

    let body = parsed.body.trim_end();
    let lines: Vec<&str> = body.lines().collect();
    let mut out = lines[..lines.len().min(BODY_LINES)].join("\n");
    if lines.len() > BODY_LINES {
        out.push_str(&format!(
            "\n[truncated: {BODY_LINES} of {} lines shown; the full file is {}]",
            lines.len(),
            skill.file().display()
        ));
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!("Full skill path: {}\n", skill.dir.display()));

    let listing = reference_files(&skill.dir);
    if !listing.files.is_empty() || listing.stopped {
        out.push_str("\nOther skill files:\n");
        for file in &listing.files {
            out.push_str(&format!("- ./{file}\n"));
        }
        // A walk that stopped early has not counted everything, so what it says
        // is a floor and not a total.
        match (listing.more, listing.stopped) {
            (0, false) => {}
            (0, true) => out.push_str("- ... and more, not counted\n"),
            (more, false) => out.push_str(&format!("- ... and {more} more\n")),
            (more, true) => out.push_str(&format!("- ... and at least {more} more\n")),
        }
    }
    Ok(out)
}

/// The other files of a skill, as far as the walk went.
pub(crate) struct Listing {
    pub(crate) files: Vec<String>,
    /// How many files there were past the ones listed, among those the walk saw.
    pub(crate) more: usize,
    /// Whether the walk ran out of its budget before it had seen everything.
    pub(crate) stopped: bool,
}

/// The reference files a skill carries besides its `SKILL.md`, as far as the
/// bounded walk reaches them.
pub(crate) fn reference_files(dir: &Path) -> Listing {
    other_files(dir, VISIT_MAX)
}

/// The files a skill carries besides its `SKILL.md`, relative to its directory.
///
/// Depth first with each directory's entries sorted by name, so the listing is the
/// same every time. Hidden entries and `node_modules` are not listed, and a linked
/// directory is not entered: a link could lead anywhere, and the walk must end.
/// The walk looks at no more than `budget` entries. It stops when they are used,
/// and a tree it did not finish lists whichever files it reached first.
fn other_files(dir: &Path, budget: usize) -> Listing {
    let mut walk = Walk {
        found: Vec::new(),
        left: budget,
        stopped: false,
    };
    walk.visit(dir, &PathBuf::new());
    let more = walk.found.len().saturating_sub(FILES_MAX);
    walk.found.truncate(FILES_MAX);
    Listing {
        files: walk.found,
        more,
        stopped: walk.stopped,
    }
}

struct Walk {
    found: Vec<String>,
    /// How many more entries the walk may look at.
    left: usize,
    stopped: bool,
}

impl Walk {
    fn visit(&mut self, root: &Path, relative: &Path) {
        let Ok(entries) = fs::read_dir(root.join(relative)) else {
            return;
        };
        // No more are read from a directory than there is budget left for, so a
        // directory of a million entries costs what the budget does.
        let mut entries: Vec<_> = entries.filter_map(Result::ok).take(self.left + 1).collect();
        if entries.len() > self.left {
            entries.truncate(self.left);
            self.stopped = true;
        }
        self.left -= entries.len();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            self.entry(root, relative, &entry);
        }
    }

    fn entry(&mut self, root: &Path, relative: &Path, entry: &fs::DirEntry) {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with('.') || text == "node_modules" {
            return;
        }
        let path = relative.join(&name);
        let Ok(kind) = entry.file_type() else {
            return;
        };
        if kind.is_dir() {
            self.visit(root, &path);
        } else if relative.as_os_str().is_empty() && text == SKILL_FILE {
        } else if kind.is_file() || (kind.is_symlink() && root.join(&path).is_file()) {
            self.found.push(path.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[cfg(test)]
mod tests;
