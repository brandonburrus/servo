//! Keeping a host's file right while its session changes.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use servo_agent_core::host::{HostFile, HostRecord, HostState};
use servo_agent_core::rfc3339_millis;
use servo_agent_sdk::{SessionHandle, WatchFrom};
use tokio::time::MissedTickBehavior;

/// How often the session is looked at. The file is written only when what it says is no
/// longer so, which the events of a turn mostly do not change.
const LOOK: Duration = Duration::from_millis(250);

/// A host's file, until it is removed. Nothing writes it again after that.
pub(super) type Kept = Arc<Mutex<Option<HostFile>>>;

/// The time as a host file has it.
pub(super) fn now() -> String {
    rfc3339_millis(SystemTime::now())
}

/// Keep `file`, which says `record`, right until `session` is over. `surfaces` says how many
/// of them the host serves, and `closing` whether the session is being ended.
pub(super) async fn keep(
    file: Kept,
    mut record: HostRecord,
    session: Arc<dyn SessionHandle>,
    surfaces: impl Fn() -> usize,
    closing: impl Fn() -> bool,
) {
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut from = WatchFrom::Newest(1);
    loop {
        look.tick().await;
        let waits = match session.watch(from).await {
            Ok(watched) => {
                from = WatchFrom::After(watched.moment.position);
                !watched.moment.waiting.is_empty()
            }
            Err(_) => false,
        };
        let activity = session.activity();
        let mut next = HostRecord {
            title: session.title().map(|title| session.redact_text(&title)),
            agents: u32::try_from(session.agent_load().running).unwrap_or(u32::MAX),
            surfaces: u32::try_from(surfaces()).unwrap_or(u32::MAX),
            state: if activity.ended || closing() {
                HostState::Ending
            } else if waits {
                HostState::NeedsYou
            } else if activity.busy {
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
            return;
        }
    }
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
