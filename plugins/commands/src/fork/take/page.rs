//! The two pages of `/fork take`: the forks of a session, and what is new in one of them.

use std::sync::Arc;

use jiff::Timestamp;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserSource, BrowserView, ChangedFile,
    Error, ForkChanges, Page, PageAction, PageKey, PagePart, Result, Role, SessionId, SessionMeta,
    Sessions, Sheet,
};

use tokio::runtime::Handle;

use super::super::files::{became, counted, listed, say, sum};
use super::called;

/// What the actions of the pages are called.
pub(super) const SEE: &str = "see";
pub(super) const TAKE: &str = "take";

/// What there is to know of what is new in a fork.
#[derive(Clone)]
pub(super) enum Found {
    /// It is still being compared.
    Nothing,
    Changes(Box<ForkChanges>),
    /// It cannot be told, and why.
    Unknown(String),
}

/// The forks of a session, newest activity first.
#[derive(Clone)]
pub(super) struct Forks {
    forks: Arc<Vec<(SessionMeta, Found)>>,
    now: Timestamp,
}

impl Forks {
    pub(super) fn new(forks: Vec<SessionMeta>) -> Self {
        let forks = forks.into_iter().map(|meta| (meta, Found::Nothing));
        Self {
            forks: Arc::new(forks.collect()),
            now: Timestamp::now(),
        }
    }

    pub(super) fn ids(&self) -> Vec<SessionId> {
        self.forks.iter().map(|(meta, _)| meta.id.clone()).collect()
    }

    /// The same list, once `found` is known of the fork `id`.
    pub(super) fn with(&self, id: &SessionId, found: Result<ForkChanges>) -> Self {
        let mut forks = Vec::clone(&self.forks);
        if let Some((_, known)) = forks.iter_mut().find(|(meta, _)| meta.id == *id) {
            *known = match found {
                Ok(changes) => Found::Changes(Box::new(changes)),
                Err(error) => Found::Unknown(Error::message(&error).to_owned()),
            };
        }
        Self {
            forks: Arc::new(forks),
            now: self.now,
        }
    }

    /// What is known to be new in the fork `id`, and what it is called.
    pub(super) fn changes(&self, id: &str) -> Option<(String, &ForkChanges)> {
        let (meta, found) = self.forks.iter().find(|(meta, _)| meta.id.as_str() == id)?;
        match found {
            Found::Changes(changes) => Some((called(meta), changes)),
            _ => None,
        }
    }

    pub(super) fn page(&self) -> Page {
        let rows = self.forks.iter().map(|(meta, found)| {
            let see = PageAction::new(SEE, Some(PageKey::Enter), "See the changes");
            let (new, actions) = match found {
                Found::Nothing => ("...".to_owned(), Vec::new()),
                Found::Unknown(_) => ("Can't be told".to_owned(), Vec::new()),
                Found::Changes(changes) if changes.files.is_empty() => {
                    ("Nothing new".to_owned(), Vec::new())
                }
                Found::Changes(changes) => (counted(changes.files.len()), vec![see]),
            };
            BrowserRow::new(called(meta), BrowserCell::default(), vec![0])
                .with_id(meta.id.to_string())
                .with_actions(actions)
                .with_cells(vec![
                    BrowserCell::new(new, Role::Dim),
                    BrowserCell::new(self.age(meta).unwrap_or_default(), Role::Dim),
                ])
        });
        let browser = Browser::new(
            vec![BrowserView::new("Forks", vec![0, 1])],
            vec![BrowserColumn::new("New"), BrowserColumn::new("Forked")],
            rows.collect(),
        )
        .with_empty(vec![
            PagePart::text("This session has no forks."),
            PagePart::note("/fork makes one, with a worktree of its own."),
        ]);
        Page::browser("Take from a fork", browser, self.clone())
    }

    /// How long ago `meta` was made, in the largest unit that is at least one.
    fn age(&self, meta: &SessionMeta) -> Option<String> {
        let made: Timestamp = meta.created_at.parse().ok()?;
        let seconds = (self.now.as_second() - made.as_second()).max(0);
        Some(match seconds {
            0..60 => format!("{seconds}s"),
            60..3600 => format!("{}m", seconds / 60),
            3600..86_400 => format!("{}h", seconds / 3600),
            _ => format!("{}d", seconds / 86_400),
        })
    }
}

impl BrowserSource for Forks {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        let Some((meta, found)) = self.forks.get(row) else {
            return Vec::new();
        };
        let from = meta.forked_from.as_ref();
        let mut parts = Vec::new();
        if let Some(place) = from.and_then(|from| from.workspace.as_ref()) {
            for (name, value) in [("Branch", &place.branch), ("Folder", &place.worktree)] {
                parts.extend(value.as_ref().map(|value| PagePart::field(name, value)));
            }
        }
        let turn = from.map(|from| format!("at turn {}", from.turn));
        let made = self.age(meta).map(|age| format!("{age} ago"));
        let forked: Vec<String> = [made, turn].into_iter().flatten().collect();
        parts.push(PagePart::field("Forked", forked.join(", ")));
        match found {
            Found::Nothing => parts.push(PagePart::note("Comparing its files...")),
            Found::Unknown(why) => {
                parts.push(PagePart::heading("What is new can't be told"));
                parts.push(PagePart::text(why.clone()));
            }
            Found::Changes(changes) => {
                parts.extend(
                    changes
                        .busy
                        .clone()
                        .map(|busy| PagePart::field("Now", busy)),
                );
                if changes.files.is_empty() {
                    parts.push(PagePart::text(""));
                    parts.push(PagePart::note("It has no changes that you do not have."));
                } else {
                    let title = format!("{} to take", counted(changes.files.len()));
                    parts.push(PagePart::heading_of(title, sum(&changes.files)));
                    parts.extend(listed(&changes.files, &changes.misfits));
                }
                parts.extend(left_out(changes).map(PagePart::note));
            }
        }
        parts
    }

    /// The forks whose name, branch, or changed files say `text`.
    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |(meta, found): &(SessionMeta, Found)| {
            let from = meta.forked_from.as_ref();
            let place = from.and_then(|from| from.workspace.as_ref());
            let branch = place.and_then(|place| place.branch.as_deref());
            called(meta).to_lowercase().contains(&text)
                || branch.is_some_and(|branch| branch.to_lowercase().contains(&text))
                || matches!(found, Found::Changes(changes) if say(&changes.files, &text))
        };
        let forks = self.forks.iter().enumerate();
        forks
            .filter(|(_, fork)| says(fork))
            .map(|(row, _)| row)
            .collect()
    }
}

/// Name what is new and stays in the fork.
pub(super) fn left_out(changes: &ForkChanges) -> Option<String> {
    (!changes.left_out.is_empty()).then(|| {
        format!(
            "Not taken, because submodules and files that configure Servo are yours to change: {}.",
            changes.left_out.join(", ")
        )
    })
}

/// The page of what is new in one fork: all of it, and then a row for each file.
pub(super) fn one(title: &str, changes: &ForkChanges, manager: &Arc<dyn Sessions>) -> Page {
    let all = BrowserRow::new("All changes", BrowserCell::default(), vec![0])
        .with_title(Some(
            match changes.misfits.is_empty() {
                true => "Bring these changes back",
                false => "These changes do not all fit",
            }
            .to_owned(),
        ))
        .with_id("/".to_owned())
        .with_cells(vec![BrowserCell::new(
            counted(changes.files.len()),
            Role::Dim,
        )]);
    let files = changes.files.iter().map(|file| {
        let (mark, tone, what) = shown(changes, file);
        BrowserRow::new(file.path.clone(), BrowserCell::new(mark, tone), vec![0])
            .with_id(file.path.clone())
            .with_cells(vec![BrowserCell::new(what, Role::Dim)])
    });
    let rows = std::iter::once(all).chain(files).collect();
    let mut browser = Browser::new(
        vec![BrowserView::new("Changes", vec![0])],
        vec![BrowserColumn::new("What became of it")],
        rows,
    );
    if changes.misfits.is_empty() {
        let take = format!("Take {}", counted(changes.files.len()));
        browser = browser.with_actions(vec![PageAction::new(
            TAKE,
            Some(PageKey::Letter('t')),
            take,
        )]);
    }
    let new = New {
        changes: changes.clone(),
        manager: Arc::clone(manager),
        runtime: Handle::current(),
    };
    Page::browser(title, browser, new)
}

/// The sign of `file`, its tone, and what became of it.
fn shown(changes: &ForkChanges, file: &ChangedFile) -> (&'static str, Role, &'static str) {
    if changes.misfits.contains(&file.path) {
        return ("!", Role::Alert, "Does not fit");
    }
    let (what, mark, tone) = became(file.status);
    (mark, tone, what)
}

/// What is new in one fork.
struct New {
    changes: ForkChanges,
    manager: Arc<dyn Sessions>,
    /// Where the lines of a file are asked for. A page is read on a thread that can wait.
    runtime: Handle,
}

impl New {
    fn all(&self) -> Vec<PagePart> {
        let changes = &self.changes;
        let mut parts = match changes.misfits.as_slice() {
            [] => vec![PagePart::text(format!(
                "They go into {}, uncommitted. Your own changes stay.",
                changes.to
            ))],
            misfits => vec![
                PagePart::text(format!(
                    "You changed the same lines in {}. Servo takes all of the changes or none, so nothing is taken.",
                    misfits.join(", ")
                )),
                PagePart::text(""),
                PagePart::text("To combine them yourself, commit in the fork, then run:"),
                PagePart::Command {
                    text: format!("git merge {}", changes.branch),
                },
            ],
        };
        parts.extend([
            PagePart::text(""),
            PagePart::field("From", changes.branch.clone()),
            PagePart::field("To", changes.to.clone()),
        ]);
        parts.extend(
            changes
                .busy
                .clone()
                .map(|busy| PagePart::field("Now", busy)),
        );
        parts.push(PagePart::heading_of(
            counted(changes.files.len()),
            sum(&changes.files),
        ));
        parts.extend(listed(&changes.files, &changes.misfits));
        if let Some(left_out) = left_out(changes) {
            parts.extend([PagePart::text(""), PagePart::note(left_out)]);
        }
        parts
    }

    fn file(&self, row: usize, file: &ChangedFile) -> Vec<PagePart> {
        let (_, _, what) = shown(&self.changes, file);
        let mut parts = vec![match file.counts {
            Some(counts) => PagePart::heading_of(what, counts),
            None => PagePart::heading(what),
        }];
        if let Some(from) = &file.renamed_from {
            parts.push(PagePart::field("From", from.clone()));
        }
        if self.changes.misfits.contains(&file.path) {
            parts.push(PagePart::note(format!(
                "You changed the same lines in {}.",
                self.changes.to
            )));
        }
        let diff = self.manager.fork_file(&self.changes, row);
        parts.push(match self.runtime.block_on(diff) {
            Ok(diff) => PagePart::Diff {
                path: file.path.clone(),
                diff,
                file: None,
            },
            Err(error) => PagePart::note(Error::message(&error)),
        });
        parts
    }
}

impl BrowserSource for New {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        match row.checked_sub(1) {
            None => self.all(),
            Some(row) => {
                let file = self.changes.files.get(row);
                file.map_or_else(Vec::new, |file| self.file(row, file))
            }
        }
    }

    /// The files whose name says `text`.
    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let files = self.changes.files.iter().enumerate();
        files
            .filter(|(_, file)| file.path.to_lowercase().contains(&text))
            .map(|(row, _)| row + 1)
            .collect()
    }
}
