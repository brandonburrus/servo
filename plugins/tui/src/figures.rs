//! What the session and its agents spent, and the lines the session changed, as numbers.
//!
//! [`Figures`] is on the [`App`], and [`Watch`] keeps it fresh from the surface's loop: what
//! was spent after each reply, and the lines after each command. Counting them compares
//! files, so that is done only while the title line or the status line shows them, and never
//! while a frame is drawn or a request waits.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use servo_agent_sdk::protocol::MsgId;
use servo_agent_sdk::{
    ChangeSet, ChangeView, RowValue, SessionHandle, SessionId, SpendingCost, SpendingLimitKind,
    SpendingReport,
};

use crate::app::App;
use crate::readout::wants;

/// How long after an answer it is asked again what was spent while agents work, whose
/// replies are not told here.
const AGAIN: Duration = Duration::from_secs(2);

/// The numbers. What is not known is absent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Figures {
    /// What the session and everything below it cost, in the units of
    /// [`COST_UNITS_PER_USD`](servo_agent_sdk::COST_UNITS_PER_USD). Absent before the first
    /// reply, and with a model that has no known price.
    pub(crate) cost: Option<u64>,
    /// The cost limit of the session, in the same units.
    pub(crate) cost_limit: Option<u64>,
    /// Absent when nothing changed, or when it cannot be told.
    pub(crate) lines: Option<Lines>,
}

/// What changed in the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Lines {
    pub(crate) added: u64,
    pub(crate) removed: u64,
    pub(crate) files: usize,
}

impl Lines {
    /// How much `set` changes, or nothing when that is no file.
    pub(crate) fn of(set: &ChangeSet) -> Option<Self> {
        let mut lines = Self {
            files: set.files.len(),
            ..Self::default()
        };
        // A binary file has no lines, and is a file that changed all the same.
        for counts in set.files.iter().filter_map(|file| file.counts) {
            lines.added = lines.added.saturating_add(counts.added);
            lines.removed = lines.removed.saturating_add(counts.removed);
        }
        (lines.files > 0).then_some(lines)
    }
}

/// How often something happened that the figures may have changed with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Beats {
    /// Replies of the model, and ends of turns, which also cover a review or a compaction.
    pub(crate) spent: u64,
    /// Commands that ended, and ends of turns.
    pub(crate) worked: u64,
}

/// What the loop waits on for the figures.
#[derive(Default)]
pub(crate) struct Watch {
    session: Option<SessionId>,
    cost: Asked<Spent>,
    lines: Asked<Option<Lines>>,
}

/// One figure that is asked for.
struct Asked<T> {
    /// The beat it was last asked at.
    at: Option<u64>,
    out: Option<BoxFuture<'static, T>>,
    /// Whether what is out only asks later, so that a new beat need not wait for it.
    later: bool,
}

impl<T> Default for Asked<T> {
    fn default() -> Self {
        Self {
            at: None,
            out: None,
            later: false,
        }
    }
}

impl<T> Asked<T> {
    /// Whether to ask now: something happened since the last time, and nothing is on its
    /// way. Several things that happen while an answer is awaited are asked about once.
    fn due(&mut self, beat: u64) -> bool {
        let due = self.at != Some(beat) && (self.out.is_none() || self.later);
        if due {
            self.at = Some(beat);
            self.later = false;
        }
        due
    }

    /// The answer, which with nothing asked is never.
    async fn next(&mut self) -> T {
        let Some(out) = &mut self.out else {
            return std::future::pending().await;
        };
        let answer = out.await;
        self.out = None;
        self.later = false;
        answer
    }
}

/// What a report says of costs.
#[derive(Debug, Default)]
pub(crate) struct Spent {
    total: Option<u64>,
    limit: Option<u64>,
    /// By the message that the work was for, those with a known price alone.
    messages: HashMap<MsgId, u64>,
}

impl Spent {
    fn of(report: &SpendingReport) -> Self {
        Self {
            total: spent(report),
            limit: limit(report),
            messages: by_message(report),
        }
    }
}

/// A figure that arrived.
pub(crate) enum News {
    Cost(Spent),
    Lines(Option<Lines>),
}

impl Watch {
    /// Ask for what may have changed. What was known of another session is dropped.
    pub(crate) fn follow(&mut self, app: &mut App, session: &Arc<dyn SessionHandle>) {
        let id = session.id();
        if self.session.as_ref() != Some(&id) {
            *self = Self {
                session: Some(id),
                ..Self::default()
            };
            app.figures = Figures::default();
        }
        let due = self.cost.due(app.beats.spent);
        let working = app.live_agents > 0 && self.cost.out.is_none();
        if due || working {
            let session = Arc::clone(session);
            self.cost.later = !due;
            self.cost.out = Some(Box::pin(async move {
                if !due {
                    tokio::time::sleep(AGAIN).await;
                }
                // With no answer there is nothing to show, and the next reply asks again.
                match session.spending_report().await {
                    Ok(Some(report)) => Spent::of(&report),
                    _ => Spent::default(),
                }
            }));
        }
        let shown = [
            RowValue::DiffAdded,
            RowValue::DiffRemoved,
            RowValue::DiffFiles,
        ];
        if wants(&app.look.rows, &shown) && self.lines.due(app.beats.worked) {
            let session = Arc::clone(session);
            self.lines.out = Some(Box::pin(async move { changed(&*session).await }));
        }
    }

    /// The next answer. What is waited for is held here, so a `select` that drops this call
    /// loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        tokio::select! {
            spent = self.cost.next() => News::Cost(spent),
            lines = self.lines.next() => News::Lines(lines),
        }
    }
}

/// Take in a figure. Says whether it is another than before.
pub(crate) fn heard(app: &mut App, news: News) -> bool {
    let mut figures = app.figures;
    let mut turns = false;
    match news {
        News::Cost(spent) => {
            (figures.cost, figures.cost_limit) = (spent.total, spent.limit);
            turns = app.turns_cost(spent.messages);
        }
        News::Lines(lines) => figures.lines = lines,
    }
    std::mem::replace(&mut app.figures, figures) != figures || turns
}

fn spent(report: &SpendingReport) -> Option<u64> {
    if report.entries.is_empty() || !report.unreadable.is_empty() {
        return None;
    }
    let mut total = SpendingCost::default();
    for entry in &report.entries {
        total.add(entry.cost.as_ref()?);
    }
    Some(total.total())
}

/// What each message cost, with everything the agents did for it. One that a model without a
/// known price worked on is left out, and so are all when a log could not be read.
fn by_message(report: &SpendingReport) -> HashMap<MsgId, u64> {
    let mut costs: HashMap<&MsgId, Option<u64>> = HashMap::new();
    if report.unreadable.is_empty() {
        for entry in &report.entries {
            let Some(message) = &entry.message else {
                continue;
            };
            let cost = costs.entry(message).or_insert(Some(0));
            let more = entry.cost.as_ref().map(SpendingCost::total);
            *cost = cost.zip(more).map(|(cost, more)| cost.saturating_add(more));
        }
    }
    costs
        .into_iter()
        .filter_map(|(message, cost)| Some((message.clone(), cost?)))
        .collect()
}

fn limit(report: &SpendingReport) -> Option<u64> {
    let top = report.sessions.first()?;
    let mut limits = report.limits.iter();
    limits
        .find(|limit| limit.session == top.id && limit.kind == SpendingLimitKind::Cost)
        .map(|limit| limit.limit)
}

async fn changed(session: &dyn SessionHandle) -> Option<Lines> {
    Lines::of(&session.changes(&ChangeView::Session).await.ok()?)
}

#[cfg(test)]
mod tests;
