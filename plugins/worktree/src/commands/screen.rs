//! What `/worktree` lists: every worktree, who is in it, and what it holds.
//!
//! Which worktrees there are is known when the list is made. What one holds is read when
//! the person gets to it, because git looks at every file of a checkout for that.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, BrowserView, Page, PageAction,
    PageKey, PagePart, Role, Sheet,
};

use servo_agent_plugin_sdk::shown_path;

use super::{Holder, LISTED, ignored_note};
use crate::git::{self, Refusal};

/// What the page is called.
const TITLE: &str = "Worktrees";

pub(super) const GO: &str = "go";
pub(super) const START: &str = "start";
pub(super) const REMOVE: &str = "remove";
pub(super) const NEW: &str = "new";
pub(super) const AUTO: &str = "auto";

/// One worktree, and who is in it.
#[derive(Clone, Debug)]
pub(super) struct Tree {
    pub(super) entry: git::Entry,
    /// Whether Servo made it, so that it may remove it.
    pub(super) made: bool,
    /// Whether the session that asks is in it.
    pub(super) here: bool,
    /// The sessions open in it, the one that asks first.
    pub(super) held: Vec<Holder>,
}

impl Tree {
    /// The session to go to from another worktree. One that a person started comes before
    /// the agents that work for one, and one that is not saved cannot be gone to.
    pub(super) fn to(&self) -> Option<&Holder> {
        let mut open = self.held.iter().filter(|held| held.saved);
        open.clone().find(|held| !held.agent).or(open.next())
    }

    /// The branch in full, or what stands for one.
    fn name(&self) -> String {
        match (&self.entry.branch, &self.entry.head) {
            (Some(branch), _) => branch.clone(),
            (None, Some(head)) => format!("no branch, at {}", head.get(..7).unwrap_or(head)),
            (None, None) => "no branch".to_owned(),
        }
    }

    fn removable(&self) -> bool {
        self.made && !self.entry.main && !self.here && self.held.is_empty()
    }
}

/// The page of the worktrees.
#[derive(Clone)]
pub(super) struct Trees {
    trees: Arc<Vec<Tree>>,
    /// What each row of the list is of. A heading is of none.
    listed: Arc<Vec<Option<usize>>>,
    main: Option<git::Entry>,
    home: Option<PathBuf>,
}

/// What a group is called, and which worktrees are in it.
type Group = (&'static str, fn(&Tree) -> bool);

/// The groups in order.
const GROUPS: [Group; 3] = [
    ("You are here", |tree| tree.here),
    ("In use", |tree| !tree.here && !tree.held.is_empty()),
    ("Free", |tree| !tree.here && tree.held.is_empty()),
];

impl Trees {
    pub(super) fn new(trees: Vec<Tree>, main: Option<git::Entry>, home: Option<PathBuf>) -> Self {
        let mut listed = Vec::new();
        for (_, holds) in GROUPS {
            let within = (0..trees.len()).filter(|tree| holds(&trees[*tree]));
            let from = listed.len();
            listed.extend(within.map(Some));
            if listed.len() > from {
                listed.insert(from, None);
            }
        }
        Self {
            trees: Arc::new(trees),
            listed: Arc::new(listed),
            main,
            home,
        }
    }

    /// The worktree whose row has the id `id`.
    pub(super) fn named(&self, id: &str) -> Option<&Tree> {
        let mut trees = self.trees.iter();
        trees.find(|tree| tree.entry.path.display().to_string() == id)
    }

    /// Where the main checkout is.
    pub(super) fn main_path(&self) -> Option<PathBuf> {
        self.main.as_ref().map(|main| main.path.clone())
    }

    /// Whether a worktree is on `branch` already.
    pub(super) fn has(&self, branch: &str) -> bool {
        let mut trees = self.trees.iter();
        trees.any(|tree| tree.entry.branch.as_deref() == Some(branch))
    }

    /// The page. `prefix` is what the branches that Servo makes start with, and `auto` is
    /// whether each new session gets a worktree, when that can be said and changed.
    pub(super) fn page(&self, prefix: &str, auto: Option<bool>) -> Page {
        let mut under = None;
        let mut rows = Vec::with_capacity(self.listed.len());
        for (at, listed) in self.listed.iter().enumerate() {
            rows.push(match listed {
                Some(tree) => row(&self.trees[*tree], prefix).with_under(under),
                None => {
                    under = Some(at);
                    let tree = self.listed.get(at + 1).copied().flatten();
                    let holds = |tree: usize| {
                        let mut groups = GROUPS.iter();
                        groups.find(|(_, holds)| holds(&self.trees[tree]))
                    };
                    let name = tree.and_then(holds).map_or("", |(name, _)| name);
                    BrowserRow::new(name, BrowserCell::default(), vec![0])
                        .with_kind(BrowserRowKind::Label)
                }
            });
        }
        let mut actions = vec![PageAction::new(NEW, Some(PageKey::Letter('n')), "New")];
        if let Some(on) = auto {
            let label = if on {
                "Automatic: on"
            } else {
                "Automatic: off"
            };
            actions.push(PageAction::new(AUTO, Some(PageKey::Letter('a')), label));
        }
        let browser =
            Browser::new(vec![BrowserView::new(TITLE, vec![])], vec![], rows).with_actions(actions);
        Page::browser(TITLE, browser, self.clone())
    }

    /// What `tree` has that its base does not.
    fn commits(&self, tree: &Tree) -> String {
        if tree.entry.main {
            return "this is the main checkout".to_owned();
        }
        match self.ahead(tree) {
            Some((0, base)) => format!("none that {base} does not have"),
            Some((count, base)) => format!("{count} that {base} does not have"),
            None => "git could not count them".to_owned(),
        }
    }

    /// How many commits of `tree` its base does not have, and what the base is called.
    fn ahead(&self, tree: &Tree) -> Option<(usize, String)> {
        let main = self.main.as_ref()?;
        let named = || {
            let branch = main.branch.clone();
            branch.unwrap_or_else(|| "the main checkout".to_owned())
        };
        match (&tree.entry.branch, &tree.entry.head) {
            (Some(branch), _) => {
                let upstream = git::upstream_of(&main.path, branch).ok()?;
                let commits = git::unmerged(&main.path, branch).ok()?;
                Some((commits.len(), upstream.unwrap_or_else(named)))
            }
            (None, Some(head)) => {
                let commits = git::unreachable_from_main(&main.path, head).ok()?;
                Some((commits.len(), named()))
            }
            (None, None) => None,
        }
    }

    fn details(&self, tree: &Tree) -> Vec<PagePart> {
        let entry = &tree.entry;
        let mut parts = vec![
            PagePart::note(shown_path(&entry.path, self.home.as_deref())),
            PagePart::text(""),
        ];
        // A session that has said nothing yet is in no list of the open ones.
        let unsaid = match (tree.here, tree.held.is_empty()) {
            (true, _) if !tree.held.iter().any(|held| held.me) => Some("this one"),
            (false, true) => Some("none is using it"),
            _ => None,
        };
        if let Some(unsaid) = unsaid {
            parts.push(PagePart::Field {
                name: "Session".to_owned(),
                value: unsaid.to_owned(),
                tone: Role::Dim,
            });
        }
        for held in &tree.held {
            let mut said = held.called();
            if held.me {
                said.push_str(" (this one)");
            }
            parts.push(PagePart::field("Session", said));
        }
        parts.push(PagePart::field("Commits", self.commits(tree)));
        let by = if tree.made { "by Servo" } else { "by you" };
        parts.push(PagePart::field("Created", by));
        if let Some(reason) = &entry.locked {
            let locked = if reason.is_empty() { "yes" } else { reason };
            parts.push(PagePart::field("Locked", locked));
        }
        parts.push(PagePart::heading("Not committed"));
        match git::changes(&entry.path) {
            Ok(changes) if changes.dirty_count == 0 && !changes.truncated => {
                parts.push(PagePart::note("Nothing."));
            }
            Ok(changes) => parts.extend(files(&changes)),
            Err(refusal) => parts.push(PagePart::text(refusal.problem)),
        }
        parts
    }
}

fn row(tree: &Tree, prefix: &str) -> BrowserRow {
    let name = tree.name();
    let short = name
        .strip_prefix(prefix)
        .and_then(|name| name.strip_prefix('/'))
        .unwrap_or(&name);
    let mark = match (tree.here, tree.held.is_empty()) {
        (true, _) => BrowserCell::new("●", Role::User),
        (false, false) => BrowserCell::new("◜", Role::Steer),
        (false, true) => BrowserCell::default(),
    };
    let mut actions = Vec::new();
    if !tree.here {
        let enter = |id, label| PageAction::new(id, Some(PageKey::Enter), label);
        match (tree.held.is_empty(), tree.to()) {
            (true, _) => actions.push(enter(START, "Start a session here")),
            (false, Some(_)) => actions.push(enter(GO, "Go to its session")),
            (false, None) => {}
        }
    }
    if tree.removable() {
        actions.push(PageAction::new(
            REMOVE,
            Some(PageKey::Letter('x')),
            "Remove",
        ));
    }
    BrowserRow::new(short, mark, vec![0])
        .with_id(tree.entry.path.display().to_string())
        .with_name(Some(name.clone()))
        .with_title(Some(name.clone()))
        .with_actions(actions)
}

/// The files of `changes`, and how many more there are.
fn files(changes: &git::Changes) -> Vec<PagePart> {
    // git puts what became of a file before its name.
    let name = |file: &str| {
        let file = file.trim();
        let name = file.split_once(' ').map_or(file, |(_, name)| name);
        PagePart::text(name.trim_start())
    };
    let shown = changes.dirty.iter().take(LISTED);
    let mut parts: Vec<PagePart> = shown.map(|file| name(file)).collect();
    let more = changes.dirty_count.saturating_sub(parts.len());
    if more > 0 {
        parts.push(PagePart::note(format!("and {more} more")));
    }
    if changes.truncated {
        parts.push(PagePart::note("There may be more: git listed too many."));
    }
    parts
}

fn commits(count: usize) -> String {
    match count {
        1 => "1 commit".to_owned(),
        count => format!("{count} commits"),
    }
}

/// What removing `tree` takes, as it is asked: what is gone for good first.
///
/// # Errors
///
/// git refused.
pub(super) fn takes(trees: &Trees, tree: &Tree) -> Result<Vec<PagePart>, Refusal> {
    let gone = |text: String| PagePart::Heading {
        text,
        note: None,
        tone: Role::Alert,
        counts: None,
    };
    let changes = git::changes(&tree.entry.path)?;
    let mut parts = Vec::new();
    if changes.dirty_count == 0 && !changes.truncated {
        parts.push(PagePart::note("Everything in it is committed."));
    } else {
        parts.push(gone(
            "These were never committed, and are deleted".to_owned(),
        ));
        parts.extend(files(&changes));
        parts.push(PagePart::text(""));
    }
    let unknown = || Refusal::new("git could not say which commits only this worktree has");
    let (count, base) = trees.ahead(tree).ok_or_else(unknown)?;
    match &tree.entry.branch {
        None if count > 0 => {
            let lost = if count == 1 { "is lost" } else { "are lost" };
            parts.push(gone(format!(
                "It is on no branch, so {} that {base} does not have {lost}",
                commits(count)
            )));
            parts.push(PagePart::note(
                "To keep them, keep the worktree and run /branch <name> from a session in it.",
            ));
        }
        None => {}
        Some(_) if count > 0 => parts.push(PagePart::note(format!(
            "Its branch has {} that {base} does not have, so the branch is kept.",
            commits(count)
        ))),
        Some(branch) => {
            let main = trees.main.as_ref().ok_or_else(unknown)?;
            let deleted = git::is_servo_branch(&main.path, branch)?;
            parts.push(PagePart::note(match deleted {
                true => "Its branch is deleted with it.",
                false => "Its branch is kept, because Servo did not create it.",
            }));
        }
    }
    let ignored = ignored_note(&changes);
    if !ignored.is_empty() {
        parts.push(PagePart::note(ignored));
    }
    Ok(parts)
}

impl BrowserSource for Trees {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        match self.listed.get(row) {
            Some(Some(tree)) => self.details(&self.trees[*tree]),
            _ => Vec::new(),
        }
    }

    /// The worktrees whose branch, path, or session says `text`.
    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |tree: usize| {
            let tree = &self.trees[tree];
            let path: &Path = &tree.entry.path;
            let mut said = vec![tree.name(), shown_path(path, self.home.as_deref())];
            said.extend(tree.held.iter().map(Holder::called));
            said.iter().any(|said| said.to_lowercase().contains(&text))
        };
        let listed = self.listed.iter().enumerate();
        listed
            .filter(|(_, tree)| tree.is_some_and(says))
            .map(|(row, _)| row)
            .collect()
    }
}

#[cfg(test)]
mod tests;
