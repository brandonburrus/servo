//! Recognising a line that does nothing but edit the project's own files.
//!
//! In `auto` such a line needs no review when it can be undone. It is held to a list
//! of commands and to the options named for each, because an option nobody looked at
//! can write elsewhere or start another program.

use std::path::{Component, Path, PathBuf};

use super::examine::Surroundings;
use super::line::{LineCommand, Reading, Word};
use super::links::{Links, plain};
use super::options::{Grammar, Scanned, all};
use super::read_only::{Standing, named_paths, standing};
use super::tools::Tools;

mod sed;
mod steering;

/// The commands that edit, and the options each may have.
const EDITS: [(&str, Grammar); 7] = [
    ("touch", with("acm", "dt", "", "no-create date= time=")),
    ("mkdir", with("pv", "", "", "parents verbose")),
    (
        "cp",
        with(
            "Rafnprv",
            "",
            "",
            "archive force no-clobber preserve? recursive verbose",
        ),
    ),
    ("mv", with("fnv", "", "", "force no-clobber verbose")),
    ("rm", with("Rdfrv", "", "", "dir force recursive verbose")),
    ("tee", with("ai", "", "", "append ignore-interrupts")),
    (
        "sed",
        with(
            "Enrsuz",
            "e",
            "i",
            "expression= in-place? null-data quiet regexp-extended separate silent unbuffered",
        ),
    ),
];

const fn with(
    flags: &'static str,
    valued: &'static str,
    attached: &'static str,
    long: &'static str,
) -> Grammar {
    Grammar {
        flags,
        valued,
        attached,
        long,
        digits: false,
    }
}

/// The paths a line names, as written and with their links followed, when all it does
/// is edit files inside the project. `None` for any other line, and for one that edits
/// nothing.
///
/// Every command of the line has to be an edit or one that only reads. What an edit
/// can be taken back from is how things stood before the line, and another command
/// could change that first.
pub(super) fn edits(
    reading: &Reading,
    around: &Surroundings,
    tools: &Tools<'_>,
    links: &Links,
) -> Option<Vec<PathBuf>> {
    if !around.confined
        || around.commands_altered()
        || reading.unreadable.is_some()
        || reading.assigns
        || !reading.functions.is_empty()
    {
        return None;
    }
    let mut paths = Paths {
        root: links.folder(project(around)),
        around,
        links,
        named: Vec::new(),
        moves_folder: false,
    };
    let mut edits = 0;
    for command in &reading.commands {
        if let Some((_, grammar)) = EDITS.iter().find(|(name, _)| *name == command.name()) {
            let tool = tools.real(command.name())?;
            paths.edit(command, grammar, &tool)?;
            edits += 1;
        } else {
            let mut silent = command.clone();
            silent.quiet = true;
            if standing(&silent, tools) != Standing::ReadOnly {
                return None;
            }
            edits += usize::from(!command.quiet);
            for word in named_paths(command)? {
                paths.word(&word, command)?;
            }
        }
    }
    for redirect in &reading.redirects {
        if redirect.bare {
            return None;
        }
        if redirect.target.known()? != "/dev/null" {
            for place in &redirect.places {
                paths.path(&place.as_ref()?.join(redirect.target.known()?))?;
            }
        }
    }
    // What has moved can be a link, or carry one, to where a later command reads or writes.
    (edits > 0 && !(paths.moves_folder && edits > 1)).then_some(paths.named)
}

fn project(around: &Surroundings) -> &Path {
    if around.workspace.as_os_str().is_empty() {
        &around.checkout
    } else {
        &around.workspace
    }
}

struct Paths<'a> {
    root: PathBuf,
    around: &'a Surroundings,
    links: &'a Links,
    named: Vec<PathBuf>,
    /// A whole folder is copied or moved, or a link, which leads elsewhere from its new
    /// place.
    moves_folder: bool,
}

impl Paths<'_> {
    fn edit(&mut self, command: &LineCommand, grammar: &Grammar, tool: &Path) -> Option<()> {
        let words = &command.words[1..];
        match command.name() {
            "sed" => return self.sed(command, grammar, is_bsd_sed(tool)),
            "cp" | "mv" => return self.put(command, &all(words, grammar)?),
            _ => {}
        }
        let given = all(words, grammar)?;
        if given.operands.is_empty() {
            return None;
        }
        for word in given.operands {
            if command.name() != "tee" || word.known()? != "/dev/null" {
                self.word(word, command)?;
            }
        }
        Some(())
    }

    /// Files that go to another name or into a folder.
    fn put(&mut self, command: &LineCommand, given: &Scanned<'_>) -> Option<()> {
        let (to, from) = given.operands.split_last()?;
        if from.is_empty() {
            return None;
        }
        for place in &command.places {
            let place = place.as_ref()?;
            let to = place.join(to.known()?);
            let into = to.is_dir();
            if !into || from.len() > 1 {
                self.inside(&to)?;
            }
            if !into {
                self.path(&to)?;
            }
            for word in from {
                let source = place.join(word.known()?);
                self.path(&source)?;
                let folder = source.is_dir();
                self.moves_folder |= folder || source.is_symlink();
                // `a/.` and `..` land under names that are not in the line.
                let lands = if into {
                    let written = word.known()?.trim_end_matches('/');
                    let name = written.rsplit('/').next()?;
                    if matches!(name, "" | "." | "..") {
                        return None;
                    }
                    to.join(name)
                } else {
                    to.clone()
                };
                // What is already in the folder can be a link to somewhere else.
                if folder && lands.symlink_metadata().is_ok() {
                    return None;
                }
                self.path(&lands)?;
            }
        }
        Some(())
    }

    fn sed(&mut self, command: &LineCommand, grammar: &Grammar, bsd: bool) -> Option<()> {
        let mut words = command.words[1..].to_vec();
        if bsd {
            // The suffix is always the next word there, and only an empty one is
            // written in a way that both kinds read alike.
            let at = words.iter().position(|word| word.known() == Some("-i"))?;
            if !words.get(at + 1)?.known()?.is_empty() {
                return None;
            }
            words.remove(at + 1);
        }
        let given = all(&words, grammar)?;
        let suffix = given
            .options
            .iter()
            .rfind(|option| matches!(option.name.as_str(), "i" | "in-place"))?;
        let suffix = match &suffix.value {
            Some(suffix) => suffix.known()?,
            None => "",
        };
        if bsd && !suffix.is_empty()
            || !suffix
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || "._-~".contains(letter))
        {
            return None;
        }
        let mut scripts: Vec<&Word> = given
            .options
            .iter()
            .filter(|option| matches!(option.name.as_str(), "e" | "expression"))
            .filter_map(|option| option.value.as_ref())
            .collect();
        let mut files = given.operands.as_slice();
        if scripts.is_empty() {
            let (script, rest) = files.split_first()?;
            scripts.push(script);
            files = rest;
        }
        // Scripts given apart are read as one, a line each.
        let script = scripts
            .iter()
            .map(|script| script.known())
            .collect::<Option<Vec<_>>>()?
            .join("\n");
        if files.is_empty() || !sed::only_edits(&script) {
            return None;
        }
        for file in files {
            self.word(file, command)?;
            if !suffix.is_empty() {
                let backup = format!("{}{suffix}", file.known()?);
                for place in &command.places {
                    self.path(&place.as_ref()?.join(&backup))?;
                }
            }
        }
        Some(())
    }

    /// Take `word` for a path, from every folder the command may be in.
    fn word(&mut self, word: &Word, command: &LineCommand) -> Option<()> {
        for place in &command.places {
            self.path(&place.as_ref()?.join(word.known()?))?;
        }
        Some(())
    }

    fn path(&mut self, path: &Path) -> Option<()> {
        let real = self.inside(path)?;
        for path in [plain(path), real] {
            if !self.named.contains(&path) {
                self.named.push(path);
            }
        }
        Some(())
    }

    /// Where `path` leads, when that is inside the project and none of Git's own
    /// files.
    fn inside(&self, path: &Path) -> Option<PathBuf> {
        let real = self.links.follow(path);
        let within = |path: &Path, root: &Path| {
            path.strip_prefix(root).is_ok_and(|rest| {
                !rest.components().any(
                    |part| matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case(".git")),
                )
            })
        };
        let written = plain(path);
        // By what the project calls it: the project may itself lie under such a folder.
        let inside = |path: &Path| {
            let rest = path.strip_prefix(&self.root);
            let rest = rest.or_else(|_| path.strip_prefix(project(self.around)));
            steering::steers(rest.unwrap_or(path))
        };
        if inside(&written) || inside(&real) {
            return None;
        }
        (within(&real, &self.root)
            && (within(&written, project(self.around)) || within(&written, &self.root)))
        .then_some(real)
    }
}

/// Whether this is the `sed` that comes with macOS, where `-i` always takes the next
/// word.
fn is_bsd_sed(tool: &Path) -> bool {
    cfg!(target_os = "macos") && tool == Path::new("/usr/bin/sed")
}
