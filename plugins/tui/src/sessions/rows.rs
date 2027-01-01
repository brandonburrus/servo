//! What the list shows: which sessions, in which group, in which order, and in what words.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use servo_agent_plugin_sdk::{
    AttentionKind, Ended, FoundKind, FoundLine, FoundSession, RunningState, SessionId, SessionMeta,
};

use super::{Saved, Screen};
use crate::app::plain;
use crate::commands::{millis_of, pick_label, when_at};

/// The parts of the list, from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    NeedsYou,
    Running,
    Finished,
    Saved,
    /// What a search finds by its title.
    Titles,
    /// What it finds by what was said.
    Said,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Asks,
    Works,
    Done,
    Failed,
    None,
}

/// One session of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) id: SessionId,
    pub(super) group: Group,
    pub(super) mark: Mark,
    pub(super) title: String,
    pub(super) line: String,
    pub(super) cwd: PathBuf,
    /// `cwd` as it is drawn.
    pub(super) place: String,
    /// Since when it is as it is, or when it last was used.
    since: String,
    /// Whether it has a process.
    pub(super) runs: bool,
    /// Whether it is of this project.
    here: bool,
    /// Whether nothing is removed from it by itself.
    pub(super) kept: bool,
    /// Whether it is archived. Only a search lists such a session.
    pub(super) archived: bool,
    /// The newest line that a search found in it, and how many more there are.
    pub(super) said: Option<Said>,
}

/// Something that was said, as it is listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Said {
    pub(super) session: SessionId,
    pub(super) seq: u64,
    pub(super) text: String,
    pub(super) more: usize,
}

/// What a session that nobody named is called.
const UNTITLED: &str = "Untitled session";

impl Row {
    /// Whether its mark turns.
    pub(super) fn turns(&self) -> bool {
        self.mark == Mark::Works
    }

    /// What is to be known of it ahead of its time.
    pub(super) fn tail(&self) -> &'static str {
        match () {
            () if self.archived => "Archived",
            // A search says what it found, and little else.
            () if self.kept && !matches!(self.group, Group::Titles | Group::Said) => "Kept",
            () => "",
        }
    }

    fn since(&self) -> i64 {
        millis_of(&self.since).unwrap_or_default()
    }

    /// How long ago that was, or the day once that says more.
    pub(super) fn time(&self, now_ms: u64) -> String {
        let today = (now_ms / 86_400_000) as i64;
        let Some(since) = millis_of(&self.since) else {
            return when_at(&self.since, today);
        };
        let minutes = (now_ms as i64).saturating_sub(since).max(0) / 60_000;
        match minutes {
            0 => "now".to_owned(),
            1..60 => format!("{minutes}m"),
            60..1_440 => format!("{}h", minutes / 60),
            _ if !self.runs && self.mark == Mark::None => when_at(&self.since, today),
            _ => format!("{}d", minutes / 1_440),
        }
    }
}

/// The rows of `screen`, in their order.
pub(super) fn of(screen: &Screen) -> Vec<Row> {
    let words = screen.words();
    let mut rows = every(screen, !words.is_empty());
    if words.is_empty() {
        // What waits or works longest is first, and of the rest the latest.
        rows.sort_by_cached_key(|row| {
            let since = row.since();
            let (rests, first) = match row.mark {
                Mark::Asks | Mark::Works => (false, since),
                Mark::Done | Mark::Failed | Mark::None => (true, -since),
            };
            (row.group, rests, first, Reverse(row.id.clone()))
        });
        return rows;
    }
    let found = &screen.found.sessions;
    for session in found {
        if !rows.iter().any(|row| row.id == session.meta.id) {
            let mut row = saved(screen, &session.meta, false, None);
            row.archived = session.archived;
            rows.push(row);
        }
    }
    rows.retain_mut(|row| {
        let found = found.iter().find(|session| session.meta.id == row.id);
        let title = |line: &FoundLine| line.kind == FoundKind::Title;
        // The host knows of letters that are alike what is not known here.
        let by_title =
            words.are_in(&row.title) || found.is_some_and(|found| found.matches.iter().any(title));
        row.said = found.filter(|_| !by_title).and_then(said);
        row.group = match by_title {
            true => Group::Titles,
            false => Group::Said,
        };
        if !screen.is_current(&row.id) {
            row.line = match row.here {
                true => String::new(),
                false => row.place.clone(),
            };
        }
        by_title || row.said.is_some()
    });
    // As the host finds them, so that a row that comes later does not come between.
    rows.sort_by_cached_key(|row| (row.group, !row.here, -row.since(), Reverse(row.id.clone())));
    rows
}

/// The newest line that was found in a session.
fn said(found: &FoundSession) -> Option<Said> {
    let line = found.matches.first()?;
    let mark = match line.kind {
        FoundKind::Command => "$ ",
        _ => "",
    };
    Some(Said {
        session: line.session.clone(),
        seq: line.seq,
        text: format!("{mark}{}", plain(&line.text)),
        more: found.matches.len() - 1 + found.more,
    })
}

/// The row of a session that does not run.
fn saved(screen: &Screen, meta: &SessionMeta, here: bool, ended: Option<&Ended>) -> Row {
    let cwd = PathBuf::from(&meta.cwd);
    Row {
        id: meta.id.clone(),
        group: match ended {
            Some(_) => Group::Finished,
            None => Group::Saved,
        },
        mark: ended.map_or(Mark::None, came_to),
        title: plain(&pick_label(meta)),
        line: ended.map_or_else(String::new, |ended| plain(&ended.line)),
        place: screen.shorten(&cwd),
        cwd,
        since: ended.map_or_else(|| meta.updated_at.clone(), |ended| ended.at.clone()),
        runs: false,
        here,
        kept: false,
        archived: false,
        said: None,
    }
}

/// Every session that is listed without a search, or that one looks through.
fn every(screen: &Screen, seeks: bool) -> Vec<Row> {
    let running = screen.running.as_deref().unwrap_or_default();
    // Built once, so that nothing below goes through every session for each one.
    let index = Index::of(screen);
    let runs: HashSet<&SessionId> = running.iter().map(|session| &session.id).collect();
    let mut rows: Vec<Row> = Vec::new();
    for session in running {
        let current = screen.is_current(&session.id);
        // The person is looking at the one that is open here.
        let ended = session.ended.as_ref().filter(|_| !current);
        let (group, mark) = match (session.state, ended) {
            (RunningState::NeedsYou, _) => (Group::NeedsYou, Mark::Asks),
            (RunningState::Working, _) => (Group::Running, Mark::Works),
            (_, Some(ended)) => (Group::Finished, came_to(ended)),
            (_, None) => (Group::Running, Mark::None),
        };
        let line = match (current, ended) {
            (true, _) => "Open in this terminal".to_owned(),
            (false, Some(ended)) if group == Group::Finished => plain(&ended.line),
            (false, _) => plain(session.line.as_deref().unwrap_or_default()),
        };
        let title = plain(session.title.as_deref().unwrap_or(UNTITLED));
        let saved = index.saved.get(&session.id).copied();
        let of_project = saved.is_some_and(|saved| saved.here);
        if seeks && screen.only && !of_project {
            continue;
        }
        rows.push(Row {
            id: session.id.clone(),
            group,
            mark,
            title,
            line,
            place: screen.shorten(&session.cwd),
            cwd: session.cwd.clone(),
            since: match ended {
                Some(ended) if group == Group::Finished => ended.at.clone(),
                _ => session.since.clone(),
            },
            runs: true,
            here: of_project,
            kept: saved.is_some_and(|saved| saved.kept),
            archived: false,
            said: None,
        });
    }
    if let Some(stored) = &screen.stored {
        let ended: HashMap<&SessionId, &Ended> =
            stored.ended.iter().map(|(id, ended)| (id, ended)).collect();
        for session in &stored.sessions {
            let Saved { meta, here, .. } = session;
            if runs.contains(&meta.id) || screen.is_current(&meta.id) {
                continue;
            }
            let ended = ended.get(&meta.id).copied();
            let shown = match seeks {
                true => *here || !screen.only,
                false if session.archived => false,
                false => *here || screen.everywhere || ended.is_some(),
            };
            if !shown {
                continue;
            }
            let mut row = saved(screen, meta, *here, ended);
            (row.kept, row.archived) = (session.kept, session.archived);
            if ended.is_none() && screen.everywhere {
                row.line.clone_from(&row.place);
            }
            rows.push(row);
        }
    }
    for row in &mut rows {
        names_the_other(screen, &index, row);
    }
    rows
}

/// Say in `row` whom the session was handed off to, or whom it has its first message from.
/// What it is doing, or came to, says more, and so does its place among those of every folder.
fn names_the_other(screen: &Screen, index: &Index<'_>, row: &mut Row) {
    let current = screen.is_current(&row.id);
    let rests = row.mark == Mark::None && !screen.everywhere;
    if !current && !rests && !row.line.is_empty() {
        return;
    }
    let Some(link) = index.handed_off(&row.id) else {
        return;
    };
    row.line = format!("Handed off {link}");
}

/// What is stored, found by id.
struct Index<'a> {
    /// What is stored of each session, which can be running.
    saved: HashMap<&'a SessionId, &'a Saved>,
    /// The last session that the work of each one was handed off to.
    went: HashMap<&'a SessionId, &'a Saved>,
}

impl<'a> Index<'a> {
    fn of(screen: &'a Screen) -> Self {
        let all = || screen.stored.iter().flat_map(|stored| &stored.sessions);
        let saved = all().map(|saved| (&saved.meta.id, saved)).collect();
        let mut went: HashMap<&SessionId, &Saved> = HashMap::new();
        for saved in all() {
            let Some(from) = saved.meta.handed_off_from.as_ref() else {
                continue;
            };
            let last = went.entry(from).or_insert(saved);
            if saved.meta.created_at >= last.meta.created_at {
                *last = saved;
            }
        }
        Self { saved, went }
    }

    /// The session that the work of `id` went on in, or else the one it came from:
    /// `to "Refunds"`.
    fn handed_off(&self, id: &SessionId) -> Option<String> {
        let from = || {
            let from = self.saved.get(id)?.meta.handed_off_from.as_ref()?;
            self.saved.get(from)
        };
        let (word, other) = match self.went.get(id) {
            Some(to) => ("to", *to),
            None => ("from", *from()?),
        };
        Some(format!("{word} \"{}\"", plain(&pick_label(&other.meta))))
    }
}

fn came_to(ended: &Ended) -> Mark {
    match ended.kind {
        AttentionKind::Error => Mark::Failed,
        _ => Mark::Done,
    }
}
