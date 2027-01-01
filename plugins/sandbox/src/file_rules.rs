//! The owner's file rules, held by the kernel while a command runs.
//!
//! A rule names a path, so it says nothing about a file that got another name.
//! Each one therefore also pins what it names, and the folders and links leading
//! there, so that nothing can be moved, linked, or cloned out from under it.

mod expression;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_plugin_sdk::{
    Denial, Error, ExecutorContext, FileAccess, FileRule, PathGlob, PathMatcher, PathPlaces,
    PermissionAccess, PermissionVerdict, Result, SpawnSpec,
};

use crate::layout::{Layout, normalized};

use expression::{filter, itself, quoted};

/// The longest glob read, in bytes, which is as long as a path can be. What it
/// costs the sandbox to read one grows faster than its length.
const LONGEST_GLOB: usize = 1024;

/// The file rules of one executor.
#[derive(Debug, Default)]
pub(crate) struct FileRules {
    rules: Vec<FileRule>,
    /// The folders for a command run in the session's own checkout with no
    /// grant, which is nearly every one.
    usual: Places,
    /// Every reading made so far. One is slow to make and most spawns share it.
    readings: Mutex<HashMap<Places, Arc<Reading>>>,
}

/// The rules read against one set of folders.
#[derive(Debug)]
struct Reading {
    held: Vec<Held>,
    /// Apart by verdict, for a spawn that something was approved for.
    by_verdict: Vec<Denies>,
    /// Together, for any other: the fewer expressions, the sooner it starts.
    together: Vec<Denies>,
}

/// The folders a glob is read against.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Places {
    checkout: PathBuf,
    home: Option<PathBuf>,
    writable: Vec<PathBuf>,
    /// The ones among them that are only for temporary files.
    scratch: Vec<PathBuf>,
}

/// What one rule names.
#[derive(Debug)]
struct Held {
    access: PermissionAccess,
    /// Whether an approved path is let past it.
    ask: bool,
    files: PathMatcher,
    /// It names everything there is under a folder. Then it leaves the scratch
    /// folder to temporary files, and nothing it guards can be moved in there.
    everything: bool,
    /// What stays where it is, with every folder above it: the named start of the
    /// glob, unless nothing can be moved out from under it, and each link on the way
    /// there. One that led elsewhere when the rule is read again would leave what it
    /// leads to now without a rule.
    starts: Vec<PathBuf>,
    /// Expressions for those and the folders above them.
    above: Vec<String>,
    /// The folders between the named start of the glob and the files.
    below: Vec<PathMatcher>,
}

/// What several rules with one access deny, as profile filters.
#[derive(Debug)]
struct Denies {
    access: PermissionAccess,
    /// Whether an approved path is let past them.
    ask: bool,
    files: String,
    /// The starts of the globs and the folders above them, when any are pinned.
    starts: Option<String>,
    /// The folders below those, when there are any.
    below: Option<String>,
}

impl Places {
    fn resolve(&self, glob: &PathGlob) -> Result<PathMatcher> {
        glob.resolve(&PathPlaces::new(
            &self.checkout,
            self.home.as_deref(),
            &self.writable,
        ))
    }

    /// Expressions for `path` itself, without the anchors around them.
    fn spell(&self, path: &Path) -> Result<Vec<String>> {
        let matcher = self.resolve(&PathGlob::literal(path))?;
        let bare = |source: &String| {
            let path = itself(source);
            path.trim_start_matches('^')
                .trim_end_matches('$')
                .to_owned()
        };
        Ok(matcher.sources().iter().map(bare).collect())
    }

    /// The folders most of what is read against these begins with.
    fn roots(&self) -> Result<Vec<String>> {
        let places = [&self.checkout].into_iter().chain(&self.home);
        let roots = places.chain(&self.writable).map(|place| self.spell(place));
        Ok(roots.collect::<Result<Vec<_>>>()?.concat())
    }
}

impl Held {
    /// Whether `denial` is on a file this names, or a move of what leads there.
    fn refuses(&self, denial: &Denial) -> bool {
        let path = Path::new(&denial.target);
        let leads_there = || {
            self.starts.iter().any(|start| start.starts_with(path))
                || (path.is_dir() && self.below.iter().any(|folder| folder.is_match(path)))
        };
        self.files.is_match(path) || (denial.operation == "file-write-unlink" && leads_there())
    }
}

impl Denies {
    fn of(held: &[&Held], ask: bool, places: &Places, roots: &[String]) -> Result<Self> {
        let above: BTreeSet<&str> = held
            .iter()
            .flat_map(|held| &held.above)
            .map(String::as_str)
            .collect();
        let below: BTreeSet<String> = held
            .iter()
            .flat_map(|held| &held.below)
            .flat_map(PathMatcher::sources)
            .map(|source| itself(source))
            .collect();
        let below = below.iter().map(String::as_str);
        let of = |everything: bool| {
            let held = held
                .iter()
                .filter(move |held| held.everything == everything);
            held.flat_map(|held| held.files.sources())
                .map(String::as_str)
        };
        let mut files = Vec::new();
        if of(false).next().is_some() {
            files.push(filter(of(false), roots));
        }
        if of(true).next().is_some() {
            let scratch = places.scratch.iter().filter_map(|folder| folder.to_str());
            let scratch: String = scratch
                .map(|folder| format!(" (require-not (subpath {}))", quoted(folder)))
                .collect();
            files.push(format!(
                "(require-all {}{scratch})",
                filter(of(true), roots)
            ));
        }
        Ok(Self {
            access: held[0].access,
            ask,
            files: format!("(require-any {})", files.join(" ")),
            starts: (!above.is_empty()).then(|| filter(above, &[])),
            // Other files beside the ones a glob names stay free to go.
            below: (below.len() > 0)
                .then(|| format!("{} (vnode-type DIRECTORY)", filter(below, roots))),
        })
    }

    /// What leaves `approved` paths out of these. They are not allowed instead, so
    /// that approval gives nothing the sandbox did not already.
    fn except(&self, approved: &[FileRule], places: &Places) -> Result<String> {
        let mut allowed = Vec::new();
        for rule in approved {
            if self.ask && rule.access == self.access {
                allowed.extend(places.resolve(&rule.pattern)?.sources().to_vec());
            }
        }
        if allowed.is_empty() {
            return Ok(String::new());
        }
        let allowed = filter(allowed.iter().map(String::as_str), &[]);
        Ok(format!(" (require-not {allowed})"))
    }

    /// Add these to a profile, each logged with `tag`.
    fn render(&self, profile: &mut String, except: &str, tag: &str) {
        let (touching, moving) = self.operations();
        let mut deny = |operations: &str, filter: &str| {
            profile.push_str(&format!(
                "(deny {operations} (require-all {filter}{except}) (with message {}))\n",
                quoted(tag)
            ));
        };
        deny(touching, &self.files);
        for folders in self.starts.iter().chain(&self.below) {
            deny(moving, folders);
        }
        if let Some(starts) = &self.starts
            && self.access == PermissionAccess::Write
        {
            // What is written through a link goes by where it leads, so one in place
            // of a folder not made yet would be written unasked.
            deny(
                "file-write-create",
                &format!("{starts} (vnode-type SYMLINK)"),
            );
        }
    }

    /// The operations refused on the files, and those that would move a folder
    /// out from under its rule.
    fn operations(&self) -> (&'static str, &'static str) {
        match self.access {
            // Only what a file holds counts as reading it. Listing a folder looks
            // at every file in it, and `git status` at every file it tracks.
            PermissionAccess::Read => (
                "file-read-data file-read-xattr file-write-unlink file-link",
                // Cloning a folder copies what is in it in one step, and only the
                // folder is checked.
                "file-write-unlink file-clone",
            ),
            _ => ("file-write* file-link", "file-write-unlink"),
        }
    }
}

impl Reading {
    fn new(rules: &[FileRule], places: &Places) -> Result<Self> {
        let held = rules
            .iter()
            .map(|rule| hold(rule, places).map_err(|error| cannot_hold(rule, error.message())));
        let held: Vec<Held> = held.collect::<Result<_>>()?;
        let roots = places.roots()?;
        let denies = |apart: bool| {
            let mut alike: BTreeMap<_, Vec<&Held>> = BTreeMap::new();
            for rule in &held {
                let kind = (rule.access, apart && rule.ask);
                alike.entry(kind).or_default().push(rule);
            }
            let denies = alike.into_iter();
            denies
                .map(|((_, ask), held)| Denies::of(&held, ask, places, &roots))
                .collect::<Result<Vec<_>>>()
        };
        Ok(Self {
            by_verdict: denies(true)?,
            together: denies(false)?,
            held,
        })
    }
}

impl FileRules {
    pub(crate) fn new(context: &ExecutorContext, layout: &Layout) -> Result<Self> {
        let workspace = normalized(&context.workspace);
        let usual = Places {
            checkout: checkout_of(&workspace).unwrap_or(workspace),
            home: context.home.clone(),
            writable: layout.writable.clone(),
            scratch: layout.scratch.clone(),
        };
        let mut rules = context.file_rules.clone();
        rules.retain(|rule| rule.verdict != PermissionVerdict::Allow);
        let files = Self {
            rules,
            usual,
            readings: Mutex::default(),
        };
        // Here rather than at the first command, so that a rule nothing can hold
        // stops the session.
        files.reading(&files.usual)?;
        Ok(files)
    }

    /// Refuse rules that `problem` finds the sandbox cannot take: it is given a
    /// profile, and says what is wrong with it.
    ///
    /// Only the sandbox knows its own limits. Found at the first command instead,
    /// they would stop every command without saying which rule to change.
    pub(crate) fn check(&self, problem: impl Fn(&str) -> Option<String>) -> Result<()> {
        if self.rules.is_empty() {
            return Ok(());
        }
        let anything = "(version 1)(allow default)\n";
        let profile = |reading: &Reading| {
            let mut profile = anything.to_owned();
            for denies in &reading.together {
                denies.render(&mut profile, "", "");
            }
            profile
        };
        let Some(mut why) = problem(&profile(&*self.reading(&self.usual)?)) else {
            return Ok(());
        };
        // Inside another sandbox no command starts, and no rule is to blame.
        if problem(anything).is_some() {
            return Ok(());
        }
        // By halves, since each try starts a process.
        let mut suspects = self.rules.as_slice();
        while suspects.len() > 1 {
            let (first, second) = suspects.split_at(suspects.len() / 2);
            let mut found = None;
            for half in [first, second] {
                if found.is_none() {
                    let reading = Reading::new(half, &self.usual)?;
                    found = problem(&profile(&reading)).map(|why| (half, why));
                }
            }
            let Some(half) = found else {
                return Err(Error::Invalid(format!(
                    "the macos sandbox cannot hold {} file rules at once: {why}",
                    self.rules.len()
                )));
            };
            (suspects, why) = half;
        }
        Err(cannot_hold(&suspects[0], &why))
    }

    fn reading(&self, places: &Places) -> Result<Arc<Reading>> {
        let mut readings = self.readings.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(reading) = readings.get(places) {
            return Ok(Arc::clone(reading));
        }
        let reading = Arc::new(Reading::new(&self.rules, places)?);
        readings.insert(places.clone(), Arc::clone(&reading));
        Ok(reading)
    }

    /// The folders the rules hold in for a command that touches `path` and was
    /// granted `folders`: with the session's checkout, and with the one that
    /// holds `path`.
    fn places(&self, path: &Path, folders: &[String]) -> Vec<Places> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        let mut places = self.usual.clone();
        places.writable.extend(folders.iter().map(PathBuf::from));
        let other = checkout_of(&normalized(path)).filter(|root| *root != places.checkout);
        let other = other.map(|checkout| Places {
            checkout,
            ..places.clone()
        });
        [places].into_iter().chain(other).collect()
    }

    /// Whether a rule would still refuse one of `denials` after a grant of
    /// `folders`.
    pub(crate) fn refuse(&self, denials: &[Denial], folders: &[String]) -> bool {
        let refuses = |denial: &Denial, places: &Places| {
            // Rules that cannot be read there refuse everything.
            self.reading(places).map_or(true, |reading| {
                reading.held.iter().any(|held| held.refuses(denial))
            })
        };
        denials.iter().any(|denial| {
            let places = self.places(Path::new(&denial.target), folders);
            places.iter().any(|places| refuses(denial, places))
        })
    }

    /// The denies that hold these rules around one spawn, each logged with `tag`.
    /// `folders` are what the spawn was granted.
    pub(crate) fn render(&self, spec: &SpawnSpec, folders: &[String], tag: &str) -> Result<String> {
        let approved = match &spec.files {
            FileAccess::Unrestricted => return Ok(String::new()),
            FileAccess::Enforced { approved, .. } => approved.as_slice(),
            _ => &[],
        };
        let mut profile = String::new();
        for places in self.places(&spec.cwd, folders) {
            let reading = self.reading(&places)?;
            let denies = if approved.is_empty() {
                &reading.together
            } else {
                &reading.by_verdict
            };
            for denies in denies {
                let except = denies.except(approved, &places)?;
                denies.render(&mut profile, &except, tag);
            }
        }
        Ok(profile)
    }
}

/// The root of the checkout that holds `dir`, by the rule core reads a command's
/// own paths with.
pub(crate) fn checkout_of(dir: &Path) -> Option<PathBuf> {
    let root = dir.ancestors().find(|folder| folder.join(".git").exists());
    root.map(Path::to_path_buf)
}

fn cannot_hold(rule: &FileRule, problem: &str) -> Error {
    Error::Invalid(format!(
        "the macos sandbox cannot hold the file rule {:.100}: {problem}",
        rule.pattern.as_str()
    ))
}

fn hold(rule: &FileRule, places: &Places) -> Result<Held> {
    if rule.pattern.as_str().len() > LONGEST_GLOB {
        return Err(Error::Invalid("it is longer than any path".to_owned()));
    }
    let matcher = places.resolve(&rule.pattern)?;
    // Where every place a command can write is under a start, nothing can be moved
    // out from under a `**` there. Those places are then starts themselves, and
    // git has to be free to replace the ones that are its own files.
    let contained = places.writable.iter().all(|place| {
        let mut starts = matcher.starts().iter();
        starts.any(|start| place.starts_with(start))
    });
    let glob = rule.pattern.as_str();
    let (parts, first) = parts(glob);
    let everything = parts[first..]
        .iter()
        .all(|part| matches!(*part, "*" | "**"))
        && (glob.starts_with("**")
            || places.scratch.iter().any(|scratch| {
                let mut starts = matcher.starts().iter();
                starts.any(|start| scratch != start && scratch.starts_with(start))
            }));
    let mut starts = if contained && !everything {
        Vec::new()
    } else {
        matcher.starts().to_vec()
    };
    starts.extend(matcher.links().iter().cloned());
    let mut above = Vec::new();
    for start in &starts {
        for path in places.spell(start)? {
            let ends = path.match_indices('/').map(|(at, _)| at).skip(1);
            let folders = ends.chain([path.len()]).map(|end| path[..end].to_owned());
            above.extend(folders.filter(|folder| !folder.is_empty()));
        }
    }
    let mut below = Vec::new();
    for folder in rule.pattern.folders_below(contained) {
        below.push(places.resolve(&folder)?);
    }
    Ok(Held {
        access: rule.access,
        ask: rule.verdict == PermissionVerdict::Ask,
        starts,
        above,
        files: matcher,
        everything,
        below,
    })
}

/// The parts of `glob` and how many come before the first wildcard, as
/// [`PathGlob::parse`] reads them.
fn parts(glob: &str) -> (Vec<&str>, usize) {
    let rest = ["~/", "/"]
        .into_iter()
        .find_map(|base| glob.strip_prefix(base))
        .unwrap_or(glob);
    let parts: Vec<&str> = rest
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    let first = parts.iter().take_while(|part| !part.contains('*')).count();
    (parts, first)
}

#[cfg(all(test, target_os = "macos"))]
mod native_tests;
#[cfg(test)]
mod tests;
