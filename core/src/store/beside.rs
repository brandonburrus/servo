//! A log beside a session's own, for work that is not a session: the same records, one a
//! line, in a file that belongs to the session's folder.

use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_plugin_sdk::{Event, EventPayload, EventSink};

use super::codec::each_event;
use super::files::create_dir_private;
use crate::durable::{open_private, open_regular};

/// The log at one path, open to add to.
#[derive(Debug)]
pub(crate) struct BesideLog(Mutex<File>);

impl BesideLog {
    /// Open the log at `path`, or begin one, and give what it holds. A last line that a
    /// crash cut off is taken away.
    pub(crate) fn open(path: &Path) -> io::Result<(Arc<Self>, Vec<Event>)> {
        if let Some(folder) = path.parent() {
            create_dir_private(folder)?;
        }
        let (events, good) = read(path)?;
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        let file = open_private(path, &mut options)?;
        file.set_len(good)?;
        Ok((Arc::new(Self(Mutex::new(file))), events))
    }

    /// The events of the log at `path`, of which there are none when it does not exist.
    pub(crate) fn events(path: &Path) -> io::Result<Vec<Event>> {
        read(path).map(|(events, _)| events)
    }
}

/// What the log at `path` holds, and how many bytes of it are whole.
fn read(path: &Path) -> io::Result<(Vec<Event>, u64)> {
    let file = match open_regular(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        file => file?,
    };
    let mut events = Vec::new();
    let (good, _) = each_event(path, BufReader::new(file), |event, _| events.push(event))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    Ok((events, good))
}

impl EventSink for BesideLog {
    fn wants_transient(&self) -> bool {
        false
    }

    fn sync(&self) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sync_all()
    }

    fn write(&self, event: Event) -> io::Result<()> {
        if !event.is_committed() {
            return Ok(());
        }
        let mut line = serde_json::to_vec(&event).map_err(io::Error::other)?;
        line.push(b'\n');
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        file.write_all(&line)?;
        // The log of the session names the turn next, and what that was is here.
        if matches!(event.payload, EventPayload::TurnFinished { .. }) {
            file.sync_all()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::{CommittedPayload, TurnId};

    use super::*;
    use crate::events::Emitter;

    #[test]
    fn a_line_that_was_cut_off_is_taken_away_and_the_log_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agents/1.jsonl");
        assert_eq!(BesideLog::events(&path).unwrap(), Vec::new());

        let start = |log: Arc<BesideLog>, had: usize, turn: &str| {
            Emitter::resume_from(log, had as u64).commit(CommittedPayload::TurnStarted {
                turn_id: TurnId::from(turn),
            });
        };
        let (log, events) = BesideLog::open(&path).unwrap();
        assert!(events.is_empty());
        start(log, 0, "one");
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"type\":\"turn.st").unwrap();

        let (log, events) = BesideLog::open(&path).unwrap();
        assert_eq!(events.len(), 1);
        start(log, events.len(), "two");
        let seqs: Vec<_> = BesideLog::events(&path)
            .unwrap()
            .iter()
            .map(Event::seq)
            .collect();
        assert_eq!(seqs, [Some(1), Some(2)]);
    }
}
