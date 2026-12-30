//! The two lists of `/undo`: the restore points, and the files that going back to one
//! changes. Neither changes a file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use servo_agent_sdk::changes::AROUND;
use servo_agent_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    ChangeStatus, ChangedFile, FileDiff, LineCounts, Page, PageAction, PageKey, PagePart, Role,
    Sheet,
};

use super::age;
use crate::shadow::{Now, Row, Shadow};

/// What the page is called, which the path of the one on top of it starts with.
const TITLE: &str = "Undo";

/// What the actions of the lists are called.
pub(super) const SEE: &str = "see";
pub(super) const RESTORE: &str = "restore";

fn restore() -> PageAction {
    PageAction::new(RESTORE, Some(PageKey::Letter('r')), "Restore")
}

/// The files that a restore changes, or why there is no telling.
type Files = Result<Arc<Vec<ChangedFile>>, String>;

/// The restore points, with what going back to each would do to the files as they were when
/// the list was made.
#[derive(Clone)]
pub(super) struct Points(Arc<Kept>);

struct Kept {
    shadow: Arc<Shadow>,
    now: Now,
    /// Newest first.
    points: Vec<Row>,
    /// What each row of the list is of. A heading is of none.
    listed: Vec<Option<usize>>,
    /// Whether older ones were removed to free disk space.
    removed: bool,
    /// When the list was made, in seconds since the Unix epoch.
    at: i64,
    /// What was worked out already, by the place of the point.
    files: Mutex<HashMap<usize, Files>>,
    /// What each point changed by itself, for what is looked for.
    paths: OnceLock<Vec<Vec<String>>>,
}

/// `1 file`, `2 files`.
fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

/// What becomes of a file, and the sign and tone it has.
fn becomes(status: ChangeStatus) -> (&'static str, &'static str, Role) {
    match status {
        ChangeStatus::Added => ("Re-created", "+", Role::User),
        ChangeStatus::Deleted => ("Removed", "✗", Role::Alert),
        _ => ("Changed back", "~", Role::Steer),
    }
}

fn sum(files: &[ChangedFile]) -> LineCounts {
    let counts = files.iter().filter_map(|file| file.counts);
    counts.fold(LineCounts::default(), |sum, counts| {
        LineCounts::new(sum.added + counts.added, sum.removed + counts.removed)
    })
}

/// The line that the points under it were made after.
fn heading(prompt: Option<&str>) -> String {
    match prompt {
        Some(prompt) => format!("\u{201c}{prompt}\u{201d}"),
        None => "Between your messages".to_owned(),
    }
}

impl Points {
    pub(super) fn new(
        shadow: Arc<Shadow>,
        now: Now,
        points: Vec<Row>,
        removed: bool,
        at: i64,
    ) -> Self {
        let mut listed = Vec::new();
        let mut last: Option<&Option<String>> = None;
        for (place, point) in points.iter().enumerate() {
            if last != Some(&point.prompt) {
                listed.push(None);
                last = Some(&point.prompt);
            }
            listed.push(Some(place));
        }
        Self(Arc::new(Kept {
            shadow,
            now,
            points,
            listed,
            removed,
            at,
            files: Mutex::default(),
            paths: OnceLock::new(),
        }))
    }

    /// The point whose id is `id`.
    pub(super) fn named(&self, id: &str) -> Option<usize> {
        let seq: u64 = id.parse().ok()?;
        self.0.points.iter().position(|point| point.seq == seq)
    }

    pub(super) fn point(&self, point: usize) -> &Row {
        &self.0.points[point]
    }

    /// The files that going back to `point` changes. It runs git the first time.
    pub(super) fn files(&self, point: usize) -> Files {
        let kept = || self.0.files.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(files) = kept().get(&point) {
            return files.clone();
        }
        let files = self.0.shadow.restore(&self.0.now, &self.0.points[point]);
        let files = files.map(Arc::new).map_err(|refusal| refusal.to_string());
        kept().insert(point, files.clone());
        files
    }

    /// What is undone with `point`: how many changes were made after it.
    fn after(point: usize) -> String {
        match point {
            0 => "It is the latest change, so only this one is undone.".to_owned(),
            1 => "This undoes it and the change after it.".to_owned(),
            later => format!("This undoes it and the {later} changes after it."),
        }
    }

    /// The question that comes before a restore, under its title.
    pub(super) fn asks(&self, point: usize) -> Result<Vec<PagePart>, String> {
        let files = self.files(point)?;
        let after = match point {
            0 => String::new(),
            1 => ", and the change after it".to_owned(),
            later => format!(", and the {later} changes after it"),
        };
        let change = match files.len() {
            0 => "No file changes".to_owned(),
            count => counted(count, "file changes", "files change"),
        };
        Ok(vec![PagePart::note(format!(
            "{}{after}. {change}. You can undo this too.",
            self.point(point).label
        ))])
    }

    /// The page of the points.
    pub(super) fn page(&self) -> Page {
        Page::browser(TITLE, self.browser(), self.clone())
    }

    fn browser(&self) -> Browser {
        let mut under = None;
        let rows = self.0.listed.iter().enumerate().map(|(at, listed)| {
            let Some(point) = listed else {
                under = Some(at);
                let next = self.0.listed[at + 1].map(|point| self.point(point));
                let prompt = next.and_then(|point| point.prompt.as_deref());
                return BrowserRow::new(heading(prompt), BrowserCell::default(), vec![0])
                    .with_kind(BrowserRowKind::Label);
            };
            let point = self.point(*point);
            let when = age(self.0.at, point.at);
            let when = when.strip_suffix(" ago").unwrap_or(&when);
            BrowserRow::new(point.label.clone(), BrowserCell::default(), vec![0])
                .with_id(point.seq.to_string())
                .with_title(Some("Go back to before this change".to_owned()))
                .with_cells(vec![BrowserCell::new(when, Role::Dim)])
                .with_under(under)
        });
        let rows = rows.collect();
        Browser::new(
            vec![BrowserView::new("Changes", vec![0])],
            vec![BrowserColumn::new("When")],
            rows,
        )
        .with_actions(vec![
            PageAction::new(SEE, Some(PageKey::Enter), "See the changes"),
            restore(),
        ])
    }

    fn details(&self, point: usize) -> Vec<PagePart> {
        let row = self.point(point);
        let mut parts = vec![
            PagePart::text(Self::after(point)),
            PagePart::text(""),
            PagePart::field("Made", age(self.0.at, row.at)),
        ];
        if let Some(prompt) = &row.prompt {
            parts.push(PagePart::field("Your line", prompt.clone()));
        }
        let files = match self.files(point) {
            Ok(files) => files,
            Err(why) => {
                parts.push(PagePart::heading("It can't be restored"));
                parts.push(PagePart::text(why));
                return parts;
            }
        };
        if files.is_empty() {
            parts.push(PagePart::heading("No file changes"));
            parts.push(PagePart::text(
                "The files are already as they were before this change.",
            ));
        } else {
            parts.push(PagePart::heading_of(
                counted(files.len(), "file changes", "files change"),
                sum(&files),
            ));
        }
        parts.extend(files.iter().map(|file| PagePart::File {
            path: file.path.clone(),
            status: file.status,
            note: becomes(file.status).0.to_owned(),
            counts: file.counts,
        }));
        if self.0.now.unkept > 0 {
            parts.push(PagePart::text(""));
            parts.push(PagePart::note(format!(
                "{} changed since the last command. That is saved first, so you can bring it back.",
                counted(self.0.now.unkept, "file", "files")
            )));
        }
        if self.0.removed && point + 1 == self.0.points.len() {
            parts.push(PagePart::text(""));
            parts.push(PagePart::note(
                "Older points were removed to free disk space.",
            ));
        }
        parts
    }

    /// Whether going back to the point at `point` still is what `other` says of it: the
    /// same points, and the same becoming of the same files.
    pub(super) fn agrees(&self, other: &Self, point: usize) -> bool {
        let seqs = |points: &Self| -> Vec<u64> {
            let points = points.0.points.iter();
            points.map(|point| point.seq).collect()
        };
        let becomes = |points: &Self| -> Option<Vec<(String, ChangeStatus)>> {
            let files = points.files(point).ok()?;
            let files = files.iter();
            Some(files.map(|file| (file.path.clone(), file.status)).collect())
        };
        seqs(self) == seqs(other) && becomes(self) == becomes(other)
    }
}

/// The page of a session that has nothing to go back to.
pub(super) fn nothing(removed: bool) -> Page {
    let text = match removed {
        true => {
            "This session's older restore points were removed to free disk space, and no command \
             has changed a file since."
        }
        false => "There is nothing to undo yet.",
    };
    let empty = vec![
        PagePart::text(text),
        PagePart::note("Servo records your files each time a command changes them."),
    ];
    let browser = Browser::new(vec![BrowserView::new("Changes", vec![])], vec![], vec![]);
    Page::browser(TITLE, browser.with_empty(empty), Nothing)
}

struct Nothing;

impl BrowserSource for Nothing {
    fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
        Vec::new()
    }

    fn find(&self, _text: &str) -> Vec<usize> {
        Vec::new()
    }
}

impl BrowserSource for Points {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        match self.0.listed.get(row) {
            Some(Some(point)) => self.details(*point),
            _ => Vec::new(),
        }
    }

    /// The points whose label, message, or changed files say `text`.
    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        // One that git cannot tell the files of is still found by its label.
        let paths = self
            .0
            .paths
            .get_or_init(|| self.0.shadow.paths(&self.0.points).unwrap_or_default());
        let says = |point: usize| {
            let row = self.point(point);
            let paths = paths.get(point).into_iter().flatten();
            let mut said = [&row.label]
                .into_iter()
                .chain(&row.prompt)
                .chain(paths)
                .map(|said| said.to_lowercase());
            said.any(|said| said.contains(&text))
        };
        let listed = self.0.listed.iter().enumerate();
        listed
            .filter(|(_, point)| point.is_some_and(says))
            .map(|(row, _)| row)
            .collect()
    }
}

/// The files that one restore changes, with the lines of each.
#[derive(Clone)]
pub(super) struct Restored {
    shadow: Arc<Shadow>,
    files: Arc<Vec<ChangedFile>>,
}

impl Restored {
    /// The page of the files that going back to `point` changes.
    pub(super) fn page(points: &Points, point: usize, files: Arc<Vec<ChangedFile>>) -> Page {
        let restored = Self::new(points, files);
        let title = points.point(point).label.clone();
        Page::browser(title, restored.browser(), restored)
    }

    fn new(points: &Points, files: Arc<Vec<ChangedFile>>) -> Self {
        Self {
            shadow: points.0.shadow.clone(),
            files,
        }
    }

    fn browser(&self) -> Browser {
        let rows = self.files.iter().map(|file| {
            let (_, sign, tone) = becomes(file.status);
            let count = |sign: char, count: u64, tone| match count {
                0 => BrowserCell::default(),
                count => BrowserCell::new(format!("{sign}{count}"), tone),
            };
            let LineCounts { added, removed, .. } = file.counts.unwrap_or_default();
            BrowserRow::new(file.path.clone(), BrowserCell::new(sign, tone), vec![0]).with_cells(
                vec![
                    count('+', added, Role::User),
                    count('-', removed, Role::Alert),
                ],
            )
        });
        Browser::new(
            vec![BrowserView::new("Files", vec![0, 1])],
            vec![BrowserColumn::new("Back"), BrowserColumn::new("Gone")],
            rows.collect(),
        )
        .with_actions(vec![restore()])
    }

    fn diff(&self, file: &ChangedFile) -> Vec<PagePart> {
        match self.shadow.hunks(file, AROUND) {
            Ok(FileDiff::Hunks { hunks }) if hunks.is_empty() => {
                let why = match file.status {
                    ChangeStatus::Added => "The file that comes back is empty.",
                    ChangeStatus::Deleted => "The file is empty.",
                    _ => "Only its permissions change.",
                };
                vec![PagePart::text(why)]
            }
            Ok(diff @ FileDiff::Hunks { .. }) => vec![
                PagePart::Diff {
                    path: file.path.clone(),
                    diff,
                    file: Some(Box::new(file.clone())),
                },
                PagePart::text(""),
                PagePart::note("- goes away, + comes back"),
            ],
            Ok(diff) => vec![PagePart::Diff {
                path: file.path.clone(),
                diff,
                file: None,
            }],
            Err(refusal) => vec![PagePart::text(refusal.to_string())],
        }
    }
}

impl BrowserSource for Restored {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        let Some(file) = self.files.get(row) else {
            return Vec::new();
        };
        let (note, _, tone) = becomes(file.status);
        let mut parts = vec![PagePart::Heading {
            text: note.to_owned(),
            note: None,
            tone,
            counts: file.counts,
        }];
        parts.extend(self.diff(file));
        parts
    }

    /// The files whose name or changed lines say `text`.
    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let lines = |file| match self.shadow.hunks(file, AROUND) {
            Ok(FileDiff::Hunks { hunks }) => hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .any(|line| line.text.to_lowercase().contains(&text)),
            _ => false,
        };
        let files = self.files.iter().enumerate();
        files
            .filter(|(_, file)| file.path.to_lowercase().contains(&text) || lines(file))
            .map(|(row, _)| row)
            .collect()
    }
}

#[cfg(test)]
mod tests;
