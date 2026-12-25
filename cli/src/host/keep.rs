//! Keeping a host's file right while its session changes.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use futures::{FutureExt as _, StreamExt as _};
use servo_agent_core::host::{HostFile, HostRecord, HostState};
use servo_agent_core::rfc3339_millis;
use servo_agent_sdk::{
    Event, EventPayload, EventStream, OwnerNeed, SessionHandle, StreamItem, WatchFrom,
};
use tokio::time::MissedTickBehavior;

use super::notify::{Notify, Telling};

/// How often the session is looked at. The file is written only when what it says is no
/// longer so, which the events of a turn mostly do not change.
const LOOK: Duration = Duration::from_millis(250);

/// A host's file, until it is removed. Nothing writes it again after that.
pub(super) type Kept = Arc<Mutex<Option<HostFile>>>;

/// The time as a host file has it.
pub(super) fn now() -> String {
    rfc3339_millis(SystemTime::now())
}

/// What a host knows of its session that the session does not.
pub(super) struct Beside {
    /// How many surfaces it is served to.
    pub(super) surfaces: Box<dyn Fn() -> usize + Send + Sync>,
    /// Whether it is being ended.
    pub(super) closing: Box<dyn Fn() -> bool + Send + Sync>,
    /// What a plugin waits for the owner with.
    pub(super) needs: Box<dyn Fn() -> Option<OwnerNeed> + Send + Sync>,
}

/// Keep `file`, which says `record`, right until `session` is over, with what the host knows
/// `beside` it. While there is no surface, the owner hears by `notify` of what wants their
/// attention.
pub(super) async fn keep(
    file: Kept,
    mut record: HostRecord,
    session: Arc<dyn SessionHandle>,
    beside: Beside,
    notify: Option<Arc<dyn Notify>>,
) {
    let Beside {
        surfaces,
        closing,
        needs,
    } = beside;
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut from = WatchFrom::Newest(1);
    let mut events: Option<EventStream> = None;
    let mut telling = Telling::new(notify);
    loop {
        tokio::select! {
            item = next_of(&mut events) => {
                match item {
                    Some(item) if surfaces() == 0 => hear(&mut telling, &*session, &item),
                    Some(_) => {}
                    None => events = None,
                }
                continue;
            }
            _ = look.tick() => {}
        }
        let waiting = match session.watch(from).await {
            Ok(watched) => {
                from = WatchFrom::After(watched.moment.position);
                events.get_or_insert(watched.events);
                watched.moment.waiting
            }
            Err(_) => Vec::new(),
        };
        let activity = session.activity();
        let (shown, need) = (surfaces(), needs());
        let mut next = HostRecord {
            title: session.title().map(|title| session.redact_text(&title)),
            agents: u32::try_from(session.agent_load().running).unwrap_or(u32::MAX),
            surfaces: u32::try_from(shown).unwrap_or(u32::MAX),
            line: match waiting.first() {
                Some(question) => asks(question).map(|line| session.redact_text(&line)),
                None => need.and_then(wants),
            },
            news: telling.news(&*session, shown > 0),
            state: if activity.ended || closing() {
                HostState::Ending
            } else if !waiting.is_empty() || need.is_some() {
                HostState::NeedsYou
            } else if activity.busy || !session.standing().empty {
                HostState::Working
            } else {
                HostState::Idle
            },
            ..record.clone()
        };
        if next.state != record.state {
            next.since = now();
        }
        // One that could not be written is tried again at the next look.
        if next != record && write(&file, &next).await {
            record = next;
        }
        if activity.ended {
            // What it ended with may have come after the last look.
            while let Some(Some(item)) = next_of(&mut events).now_or_never() {
                if shown == 0 {
                    hear(&mut telling, &*session, &item);
                }
            }
            telling.finish(&*session).await;
            return;
        }
    }
}

/// The next of `events`, which never comes while there are none.
async fn next_of(events: &mut Option<EventStream>) -> Option<StreamItem> {
    match events {
        Some(events) => events.next().await,
        None => std::future::pending().await,
    }
}

/// Take in `item` if it is something to tell the owner.
fn hear(telling: &mut Telling, session: &dyn SessionHandle, item: &StreamItem) {
    if let StreamItem::Event { event, .. } = item
        && let EventPayload::Transient(what) = &event.payload
    {
        telling.happened(session, what);
    }
}

/// What the owner is asked by `question`, which waits for them, in one line.
fn asks(question: &Event) -> Option<String> {
    match &question.payload {
        EventPayload::PermissionRequested { line, rerun, .. } => Some(match rerun {
            true => format!("Run `{line}` again?"),
            false => format!("Run `{line}`?"),
        }),
        EventPayload::ApprovalRequested { .. } => {
            Some("Run a command again with more access?".to_owned())
        }
        EventPayload::QuestionRequested { question, .. } => Some(question.clone()),
        _ => None,
    }
}

/// What a plugin that waits with `need` wants of the owner. A question is one of the
/// session's, and says so itself.
fn wants(need: OwnerNeed) -> Option<String> {
    (need == OwnerNeed::Keychain).then(|| "Unlock the OS keychain".to_owned())
}

/// Write `record`, unless the file was removed, and say whether it is written now.
async fn write(file: &Kept, record: &HostRecord) -> bool {
    let (file, record) = (Arc::clone(file), record.clone());
    let writing = tokio::task::spawn_blocking(move || {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        file.as_mut()
            .is_some_and(|file| file.update(&record).is_ok())
    });
    writing.await.unwrap_or(false)
}

#[cfg(test)]
mod tests;
