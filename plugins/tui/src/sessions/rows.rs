//! What the list shows: which sessions, in which group, in which order, and in what words.

use std::cmp::Reverse;
use std::path::PathBuf;

use servo_agent_sdk::{AttentionKind, Ended, RunningState, SessionId};

use super::{Saved, Screen};
use crate::app::{plain, shorten};
use crate::commands::{millis_of, pick_label, when};

/// The parts of the list, from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    NeedsYou,
    Running,
    Finished,
    Saved,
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
}

/// What a session that nobody named is called.
const UNTITLED: &str = "Untitled session";

impl Row {
    /// Whether its mark turns.
    pub(super) fn turns(&self) -> bool {
        self.mark == Mark::Works
    }

    fn since(&self) -> i64 {
        millis_of(&self.since).unwrap_or_default()
    }

    /// How long ago that was, or the day once that says more.
    pub(super) fn time(&self, now_ms: u64) -> String {
        let Some(since) = millis_of(&self.since) else {
            return when(&self.since);
        };
        let minutes = (now_ms as i64).saturating_sub(since).max(0) / 60_000;
        match minutes {
            0 => "now".to_owned(),
            1..60 => format!("{minutes}m"),
            60..1_440 => format!("{}h", minutes / 60),
            _ if self.group == Group::Saved => when(&self.since),
            _ => format!("{}d", minutes / 1_440),
        }
    }

    /// Whether each of `words` is in its title or its folder.
    fn has(&self, words: &[String]) -> bool {
        let text = format!("{} {}", self.title, self.place).to_lowercase();
        words.iter().all(|word| text.contains(word))
    }
}

/// The rows of `screen`, in their order.
pub(super) fn of(screen: &Screen) -> Vec<Row> {
    let running = screen.running.as_deref().unwrap_or_default();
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
        rows.push(Row {
            id: session.id.clone(),
            group,
            mark,
            title,
            line,
            place: shorten(&session.cwd),
            cwd: session.cwd.clone(),
            since: match ended {
                Some(ended) if group == Group::Finished => ended.at.clone(),
                _ => session.since.clone(),
            },
            runs: true,
        });
    }
    if let Some(stored) = &screen.stored {
        let runs = |id: &SessionId| running.iter().any(|session| session.id == *id);
        for Saved { meta, here } in &stored.sessions {
            if runs(&meta.id) || screen.is_current(&meta.id) {
                continue;
            }
            let ended = stored.ended.iter().find(|(id, _)| *id == meta.id);
            let ended = ended.map(|(_, ended)| ended);
            if ended.is_none() && !here && !screen.everywhere {
                continue;
            }
            let cwd = PathBuf::from(&meta.cwd);
            let place = shorten(&cwd);
            rows.push(Row {
                id: meta.id.clone(),
                group: match ended {
                    Some(_) => Group::Finished,
                    None => Group::Saved,
                },
                mark: ended.map_or(Mark::None, came_to),
                title: plain(&pick_label(meta)),
                line: match ended {
                    Some(ended) => plain(&ended.line),
                    None if screen.everywhere => place.clone(),
                    None => String::new(),
                },
                place,
                cwd,
                since: ended.map_or_else(|| meta.updated_at.clone(), |ended| ended.at.clone()),
                runs: false,
            });
        }
    }
    let words: Vec<String> = screen
        .search
        .text()
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    rows.retain(|row| row.has(&words));
    // What waits or works longest is first, and of the rest the latest.
    rows.sort_by_cached_key(|row| {
        let since = row.since();
        let (rests, first) = match row.mark {
            Mark::Asks | Mark::Works => (false, since),
            Mark::Done | Mark::Failed | Mark::None => (true, -since),
        };
        (row.group, rests, first, Reverse(row.id.clone()))
    });
    rows
}

fn came_to(ended: &Ended) -> Mark {
    match ended.kind {
        AttentionKind::Error => Mark::Failed,
        _ => Mark::Done,
    }
}
