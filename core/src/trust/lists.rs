//! Where a start last found the trust files of each project, so that the next one can check
//! those before it searches the project for more ([ADR-0134]).
//!
//! A list decides nothing. The files on it are read again and the trust store is asked, and
//! only an answer that the project is trusted is taken from that. What a list can lack is a
//! file that was added since where a start opens nothing, so every use of one is followed by
//! a search of the whole project. Until that search has said that the project is still
//! trusted, the list carries the mark of whoever used it, and nobody else uses it.
//!
//! [ADR-0134]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0134-a-start-checks-the-files-it-knows-first.md

use std::path::Component;

use servo_agent_plugin_sdk::TRUST_FILES_FILE;

use super::*;
use crate::durable::{atomic_write, atomic_write_before_log};

/// How long a search of a whole project takes before its result is kept for the next start.
/// Keeping it costs two writes, which a start in a small project would only lose time by.
pub(crate) const SLOW_SEARCH: Duration = Duration::from_millis(50);

/// The longest a start waits for the lock. Without it, the whole project is searched.
const START_PATIENCE: Duration = Duration::from_millis(500);

/// The file with the lists. It is beside the trust store, where the sandbox lets nothing write.
#[derive(Clone, Debug)]
pub(crate) struct KnownFiles {
    path: PathBuf,
}

/// Every list, as it is on disk. One that another version wrote counts as none, because that
/// may look for other files.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Lists {
    servo: String,
    projects: BTreeMap<PathBuf, List>,
}

/// What is known of one project. One that nobody searched has none of these.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum List {
    /// A first search is under way, under this mark.
    Searching(String),
    /// What the last search found, for the next start to use.
    Known(Found),
    /// A start used it, and its search is still to be finished, under this mark.
    InUse(Found, String),
}

impl List {
    /// Whose search is still to be finished.
    fn mark(&self) -> Option<&String> {
        match self {
            Self::Searching(mark) | Self::InUse(_, mark) => Some(mark),
            Self::Known(_) => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Found {
    /// The paths of the trust files below the root, sorted.
    files: Vec<String>,
    /// The main checkout that was looked at too.
    checkout: Option<PathBuf>,
}

/// The right to say what is known of `roots`, for as long as nobody else claimed them.
#[derive(Clone, Debug)]
pub(crate) struct Claim {
    mark: String,
    roots: Vec<ProjectRoot>,
}

impl KnownFiles {
    pub(crate) fn beside(store: &TrustStore) -> Self {
        Self {
            path: store.path.with_file_name(TRUST_FILES_FILE),
        }
    }

    /// Take what is known of the project at `root`, and of the main checkout it was looked at
    /// with, for one start. `None` when nothing is, when another start has not finished its
    /// search, or when the claim cannot be written.
    pub(crate) fn claim(&self, root: &ProjectRoot) -> Option<(ProjectWalk, Claim)> {
        // Most projects have no list, and this is all it costs them.
        let List::Known(_) = self.read().projects.get(root.as_path())? else {
            return None;
        };
        let mark = new_mark()?;
        let mut taken = None;
        // A start waits for this. A power cut can lose the mark, and then the next start uses the
        // list once more and searches after that.
        self.change(START_PATIENCE, atomic_write_before_log, |lists| {
            let List::Known(Found { checkout, .. }) = lists.projects.get(root.as_path())? else {
                return None;
            };
            let checkout = checkout.clone();
            let roots: Vec<ProjectRoot> = std::iter::once(root.clone())
                .chain(checkout.map(ProjectRoot))
                .collect();
            let mut found = BTreeMap::new();
            for root in &roots {
                let list = lists.projects.get_mut(root.as_path())?;
                let List::Known(known) = list else {
                    return None;
                };
                if !are_below(&known.files) {
                    return None;
                }
                found.insert(root.0.clone(), Ok(known.files.clone()));
                *list = List::InUse(known.clone(), mark.clone());
            }
            let walk = ProjectWalk {
                found,
                is_kept: true,
            };
            taken = Some((walk, Claim { mark, roots }));
            Some(())
        })?;
        taken
    }

    /// Claim `roots` for a search that has not read any of their folders yet, in place of
    /// whoever has them.
    fn claim_anew(&self, roots: Vec<ProjectRoot>) -> Option<Claim> {
        let mark = new_mark()?;
        self.change(LOCK_PATIENCE, atomic_write, |lists| {
            for root in &roots {
                let list = List::Searching(mark.clone());
                lists.projects.insert(root.0.clone(), list);
            }
            Some(())
        })?;
        Some(Claim { mark, roots })
    }

    /// Drop what is known of the project at `root`, which a start has just found untrusted. A
    /// search that has it claimed then leaves no list either: it may have read a folder before
    /// the file was there that this start asks about.
    pub(crate) fn forget(&self, root: &ProjectRoot) {
        if self.read().projects.contains_key(root.as_path()) {
            let _ = self.change(LOCK_PATIENCE, atomic_write, |lists| {
                lists.projects.remove(root.as_path()).map(drop)
            });
        }
    }

    /// End `claim` without a search, which leaves no list.
    pub(crate) fn let_go(&self, claim: &Claim) {
        self.settle(claim, None);
    }

    /// End `claim` with what its search found, or with `None` for one that did not find the
    /// project trusted, which leaves no list. What was claimed anew since is left alone.
    fn settle(&self, claim: &Claim, review: Option<&TrustReview>) {
        let mut found = review.map_or_else(BTreeMap::new, |review| {
            // One that nobody claimed may not be written, nor a list that needs it.
            match review.roots().iter().all(|root| claim.roots.contains(root)) {
                true => ProjectWalk::from(review).found,
                false => BTreeMap::new(),
            }
        });
        let checkout = review
            .and_then(|review| review.checkout.as_ref())
            .map(|checkout| checkout.root.0.clone());
        // What cannot be written keeps its mark, so the next start searches the project.
        let _ = self.change(LOCK_PATIENCE, atomic_write, |lists| {
            let is_ours = |list: &List| list.mark() == Some(&claim.mark);
            if !claim.roots.iter().all(|root| {
                let list = lists.projects.get(root.as_path());
                list.is_some_and(is_ours)
            }) {
                found.clear();
            }
            let mut changed = false;
            for root in &claim.roots {
                let root = root.as_path();
                if !lists.projects.get(root).is_some_and(is_ours) {
                    continue;
                }
                changed = true;
                match found.remove(root) {
                    Some(Ok(files)) => {
                        let checkout = checkout.clone().filter(|checkout| checkout != root);
                        let list = List::Known(Found { files, checkout });
                        lists.projects.insert(root.to_path_buf(), list);
                    }
                    _ => drop(lists.projects.remove(root)),
                }
            }
            lists.projects.retain(|root, _| root.is_dir());
            // With nothing of its own here, the file can be one that another version wrote.
            changed.then_some(())
        });
    }

    /// Have `change` change the lists while nobody else does, and `write` them if it says so.
    fn change(
        &self,
        patience: Duration,
        write: impl FnOnce(&Path, &[u8]) -> std::io::Result<()>,
        change: impl FnOnce(&mut Lists) -> Option<()>,
    ) -> Option<()> {
        create_private_dir(self.path.parent()?).ok()?;
        let lock = open_private(
            &lock_beside(&self.path),
            OpenOptions::new().read(true).write(true).create(true),
        );
        let _lock = lock_exclusive(lock.ok()?, patience).ok()?;
        let mut lists = self.read();
        change(&mut lists)?;
        let bytes = serde_json::to_vec(&lists).ok()?;
        write(&self.path, &bytes).ok()
    }

    fn read(&self) -> Lists {
        let version = env!("CARGO_PKG_VERSION");
        let lists = files::read_json(&self.path, MOST_STORED).ok().flatten();
        let lists = lists.filter(|lists: &Lists| lists.servo == version);
        lists.unwrap_or_else(|| Lists {
            servo: version.to_owned(),
            ..Lists::default()
        })
    }
}

/// Whether each of `files` is a path that a search could have found: sorted, and below the
/// root by its spelling.
fn are_below(files: &[String]) -> bool {
    let mut components = files.iter().flat_map(|file| Path::new(file).components());
    components.all(|component| matches!(component, Component::Normal(_))) && files.is_sorted()
}

fn new_mark() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(hex(&bytes))
}

/// A search of a whole project that is to be made once the session of a start is ready.
///
/// A start that took its files from a list has claimed that, and the list stays unused until
/// this ends. After a start that searched the project itself, this makes the list for the next
/// one. Dropping it is safe: the next start then searches the project itself.
#[derive(Clone, Debug)]
pub struct PendingSearch {
    store: TrustStore,
    root: ProjectRoot,
    claimed: Claimed,
}

#[derive(Clone, Debug)]
enum Claimed {
    Already(Claim),
    Not(Vec<ProjectRoot>),
}

impl PendingSearch {
    /// The search that `claim` is held for.
    pub(crate) fn of(store: TrustStore, root: ProjectRoot, claim: Claim) -> Self {
        Self {
            store,
            root,
            claimed: Claimed::Already(claim),
        }
    }

    /// A search of the project at `root` that looks at `roots`, which it has yet to claim.
    pub(crate) fn anew(store: TrustStore, root: ProjectRoot, roots: Vec<ProjectRoot>) -> Self {
        Self {
            store,
            root,
            claimed: Claimed::Not(roots),
        }
    }

    /// The search that a slow start in `cwd` leaves, for the tests that need its list.
    #[cfg(any(test, feature = "testing"))]
    pub fn after_a_slow_start(store: TrustStore, cwd: &Path) -> Result<Self, TrustError> {
        let content = ProjectContent::resolve(cwd)?;
        let root = content.root.clone();
        let roots = store.review(content)?.roots();
        Ok(Self::anew(store, root, roots))
    }

    /// Search the project, which can take seconds, and keep where its files are if it is
    /// trusted as it is now.
    pub fn finish(self) {
        let known = KnownFiles::beside(&self.store);
        let claim = match self.claimed {
            Claimed::Already(claim) => Some(claim),
            Claimed::Not(roots) => known.claim_anew(roots),
        };
        let Some(claim) = claim else {
            return;
        };
        let review = ProjectContent::of(self.root)
            .and_then(|content| self.store.review(content))
            .ok()
            .filter(TrustReview::is_settled);
        known.settle(&claim, review.as_ref());
    }
}

#[cfg(test)]
mod tests;
