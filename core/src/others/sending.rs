//! A message from one session to another: what goes out, and what the one that gets it does
//! before its model reads it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_plugin_sdk::protocol::connection::{DeliveryKind, TellSession};
use servo_agent_plugin_sdk::{
    CommittedPayload, Error, Event, EventPayload, Input, Logged, Result, SENT_BY, SandboxPosture,
    SessionId, SessionLimits, session_of_note, visit_committed,
};

use super::finding::Scope;
use super::naming::NOTE_BEGINS;
use super::{Others, Unasked};
use crate::config::SessionMessageMode;
use crate::permissions::{Permissions, holdable};
use crate::session::blocking;
use crate::store::EVENTS_FILE;

/// The most characters that a message has.
const LONGEST: usize = 8_000;

// The owner approved these word for word, so a change goes to them.
const TOO_LONG: &str =
    "the message has more than 8,000 characters: put it in a file and name the file";
const SAVED: &str = "it is saved, not open, so it can't get a message: use `session ask`";
const NOT_NAMED: &str = "the user has to name a session with & before you can send to it";
const NOT_HELD: &str = "its limits can't be held here, so the message was not sent";

pub(super) fn too_many(limit: u64) -> String {
    format!(
        "{limit} messages went between these two sessions since the user last wrote, which is the \
         limit: tell the user what you still need from it"
    )
}

/// What the model reads after a message that the session `id` sent.
pub(crate) fn arrived(id: &str) -> String {
    format!(
        "Session {id} sent this message. If it needs an answer, use: session send {id} \
         \"<message>\". Until the user writes here, the limits of that session hold here too, so \
         a command may be refused that was allowed before."
    )
}

/// As much of `text` as a message has.
pub(crate) fn cut(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}\n[The rest is left out.]", &text[..end]),
        None => text.to_owned(),
    }
}

/// When the owner last wrote in the session that `committed` is of.
pub(crate) fn owner_wrote(committed: &[Event]) -> Option<String> {
    let mut owners = Owners::default();
    let wrote = committed
        .iter()
        .filter(|event| owners.wrote(&event.payload));
    wrote.last()?.ts().map(str::to_owned)
}

/// What a session knows of what it is held to.
pub(crate) struct Held<'a> {
    pub(crate) permissions: &'a Permissions,
    pub(crate) posture: Option<SandboxPosture>,
    pub(crate) denied: Option<Vec<PathBuf>>,
    pub(crate) folder: &'a Path,
    pub(crate) is_offline: bool,
}

impl Held<'_> {
    /// The same as another session gets it with a message.
    pub(crate) fn limits(self) -> Result<SessionLimits> {
        let unknown = |what: &str| Error::Invalid(format!("{what} is not known"));
        let posture = self.posture;
        let posture = posture.ok_or_else(|| unknown("what confines this session"))?;
        let closed = match posture.sandboxed {
            true => self
                .denied
                .ok_or_else(|| unknown("which files are closed to this session"))?,
            false => Vec::new(),
        };
        let checkout = crate::session::checkout_of(self.folder, self.folder);
        let limits = self.permissions.limits(&checkout);
        Ok(limits
            .with_sandboxed(posture.sandboxed)
            .with_closed(closed)
            .with_network(posture.sandboxed.then_some(posture.network))
            .with_offline(self.is_offline))
    }
}

/// What the session that gets a message knows of itself.
pub(crate) struct Taking<'a> {
    pub(crate) permissions: &'a Permissions,
    pub(crate) posture: Option<SandboxPosture>,
    pub(crate) denied: Option<Vec<PathBuf>>,
    pub(crate) committed: &'a [Event],
    pub(crate) limit: u64,
    pub(crate) offline: &'a AtomicBool,
}

/// Hold the session to the limits of the one that wrote `told`, and give the message as its
/// model gets it.
pub(crate) fn take_in(told: &TellSession, taking: &Taking<'_>) -> Result<Input> {
    let refused = |why: &str| Err(Error::Invalid(why.to_owned()));
    if told.text.trim().is_empty() {
        return refused("the message is empty");
    }
    if told.text.chars().count() > LONGEST {
        return refused(TOO_LONG);
    }
    let limit = taking.limit.min(told.message_limit);
    if exchanged(taking.committed, &told.from, told.owner_wrote.as_deref()) >= limit {
        return Err(Error::Invalid(too_many(limit)));
    }
    hold(&told.from, told.title.clone(), told.limits.clone(), taking)?;
    Ok(Input::new(told.text.clone()).with_from(Some(format!("{SENT_BY}{}", told.from))))
}

/// Hold the session to `limits` of the session `from`, or refuse where it cannot be.
pub(super) fn hold(
    from: &SessionId,
    title: Option<String>,
    limits: SessionLimits,
    taking: &Taking<'_>,
) -> Result<()> {
    let refused = || Error::Invalid(NOT_HELD.to_owned());
    let limits = holdable(limits, taking.posture.as_ref(), taking.denied.as_deref());
    let limits = limits.ok_or_else(refused)?;
    taking
        .permissions
        .check_limits(&limits)
        .map_err(|_| refused())?;
    taking
        .permissions
        .hold_to_sender(from.clone(), title, limits)?;
    if taking.permissions.is_held_offline() {
        taking.offline.store(true, Ordering::SeqCst);
    }
    Ok(())
}

/// Which messages of a log the owner wrote after all that another session did, going through
/// it from its start.
#[derive(Debug, Default)]
struct Owners {
    /// The next one is the task of an automation.
    task: bool,
    /// Limits of another session hold, which a message of the owner's ends first.
    held: bool,
}

impl Owners {
    /// Whether the event is such a message.
    fn wrote(&mut self, payload: &EventPayload) -> bool {
        match payload {
            EventPayload::RunStarted { terms } => self.task = terms.automation.is_some(),
            EventPayload::RunEnded { .. } => self.task = false,
            EventPayload::SessionHeld { .. } => self.held = true,
            EventPayload::SessionReleased { .. } => self.held = false,
            EventPayload::UserMessage { .. } => {
                return !std::mem::take(&mut self.task) && !self.held;
            }
            _ => {}
        }
        false
    }
}

/// How many messages went between the session that `committed` is of and `other` since the
/// owner wrote in either, which was at `since` in the other one.
pub(super) fn exchanged(committed: &[Event], other: &SessionId, since: Option<&str>) -> u64 {
    let mut count = 0;
    let mut owners = Owners::default();
    for event in committed {
        // The log writes every time in one form, so they compare as text.
        let is_new = since.is_none_or(|since| event.ts().is_some_and(|at| at > since));
        if owners.wrote(&event.payload) {
            count = 0;
        }
        match &event.payload {
            EventPayload::SessionHeld { from: with, .. }
            | EventPayload::SessionSent { to: with }
                if with == other && is_new =>
            {
                count += 1;
            }
            _ => {}
        }
    }
    count
}

/// What the log of the session that sends says of its owner.
#[derive(Debug, Default, PartialEq, Eq)]
struct OwnerSaid {
    /// When they last wrote.
    at: Option<String>,
    /// The starts of the IDs of the sessions that this message named.
    named: Vec<String>,
}

fn owner_said(log: &Path) -> Result<OwnerSaid> {
    let mut said = OwnerSaid::default();
    let mut owners = Owners::default();
    let visited = visit_committed(log, |_, line| {
        if let Logged::Known(event) = Logged::parse_line(line)? {
            if owners.wrote(&event.payload) {
                said.at = event.ts().map(str::to_owned);
            }
            match &event.payload {
                EventPayload::UserMessage { .. } => said.named.clear(),
                EventPayload::DeveloperMessage {
                    content,
                    quiet: true,
                    ..
                } => {
                    let lines = content.strip_prefix(NOTE_BEGINS).unwrap_or_default();
                    let named = lines.lines().filter_map(session_of_note);
                    said.named.extend(named.map(str::to_owned));
                }
                _ => {}
            }
        }
        Ok::<_, serde_json::Error>(())
    });
    visited
        .map_err(|_| Error::Other("the log of this session could not be read".to_owned()))
        .map(|_| said)
}

impl Others {
    /// What this session is held to, as another one gets it with a message.
    fn held_to(&self) -> Result<SessionLimits> {
        let held = Held {
            permissions: self.hosting.permissions(),
            posture: self.hosting.posture(),
            denied: self.hosting.read_denied(),
            folder: self.hosting.folder(),
            is_offline: self.hosting.is_offline(),
        };
        held.limits()
    }

    async fn owner_said(&self) -> Result<OwnerSaid> {
        match self.hosting.session_dir() {
            Some(dir) => {
                let log = dir.join(EVENTS_FILE);
                blocking(move || owner_said(&log)).await
            }
            None => Ok(OwnerSaid::default()),
        }
    }

    pub(super) async fn send_to(&self, id: &str, text: &str, all: bool) -> Result<String> {
        let (finder, id) = (self.finder()?, id.to_owned());
        let found = blocking(move || finder.find(&id, Scope::of(all))).await?;
        let to = found.session;
        // The shell may have put a secret in it that the model never read.
        let text = self.hosting.redaction().redact_text(text);
        if text.chars().count() > LONGEST {
            return Err(Error::Invalid(TOO_LONG.to_owned()));
        }
        let saved = || Error::Invalid(SAVED.to_owned());
        let host = found.host.ok_or_else(saved)?;
        let said = self.owner_said().await?;
        let messages = self.messages();
        let is_named = said
            .named
            .iter()
            .any(|name| to.id.as_str().starts_with(name));
        if messages.mode == SessionMessageMode::Named && !is_named {
            return Err(Error::Invalid(NOT_NAMED.to_owned()));
        }
        let from = self.hosting.id().clone();
        let call = TellSession::new(from, text, self.held_to()?, messages.limit)
            .with_title(self.title().await)
            .with_owner_wrote(said.at);
        let (client, from_host) = self.dial(&host).await.map_err(|error| match error {
            Unasked::Failed(error) => error,
            Unasked::ReadLog => saved(),
        })?;
        let (emitter, sent_to) = (self.emitter.clone(), to.id.clone());
        // It may be there already when this is given up, and then it counts.
        let sent = tokio::spawn(async move {
            let _from_host = from_host;
            let sent = client.call(call).await?;
            emitter.commit(CommittedPayload::SessionSent { to: sent_to });
            Ok::<_, Error>(sent)
        });
        let sent = sent
            .await
            .map_err(|_| Error::Other("sending it broke down".to_owned()))?;
        let sent = sent.map_err(|error| match error.to_string() {
            // It is an older Servo.
            said if said.contains("there is no method") => {
                Error::Invalid("it runs an older Servo, which takes no messages".to_owned())
            }
            _ => error,
        })?;
        Ok(match sent.delivery {
            DeliveryKind::Steered => {
                format!("Sent to {}, which reads it before its next step.", to.short)
            }
            _ => format!("Sent to {}, which starts a turn on it.", to.short),
        })
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::{AutomationRun, PermissionMode, RunTerms};

    use super::*;

    fn event(seq: u64, payload: CommittedPayload) -> Event {
        Event::committed(seq, format!("2026-12-31T10:00:{seq:02}.000Z"), payload)
    }

    fn held(seq: u64, from: &str) -> Event {
        event(
            seq,
            CommittedPayload::SessionHeld {
                from: SessionId::new(from),
                title: None,
                instead_of: None,
                limits: SessionLimits::new(PermissionMode::All, "/w"),
            },
        )
    }

    fn sent(seq: u64, to: &str) -> Event {
        let to = SessionId::new(to);
        event(seq, CommittedPayload::SessionSent { to })
    }

    fn released(seq: u64) -> Event {
        let mode = PermissionMode::All;
        event(seq, CommittedPayload::SessionReleased { mode })
    }

    fn wrote(seq: u64) -> Event {
        let written = r#"{"type":"user.message","msg_id":"m","content":[]}"#;
        event(seq, serde_json::from_str(written).expect("a message"))
    }

    #[test]
    fn messages_of_a_pair_count_in_both_directions_until_the_owner_writes_in_either() {
        let a = SessionId::new("01A");
        let mut log = vec![
            held(1, "01A"),
            sent(2, "01A"),
            held(3, "01B"),
            held(4, "01A"),
        ];
        assert_eq!(exchanged(&log, &a, None), 3);
        // They wrote in the other one meanwhile.
        assert_eq!(exchanged(&log, &a, Some("2026-12-31T10:00:02.000Z")), 1);
        // That message waited since before the other session wrote.
        log.push(wrote(5));
        assert_eq!(exchanged(&log, &a, None), 3);
        assert_eq!(owner_wrote(&log), None);
        log.extend([released(6), wrote(7)]);
        assert_eq!(exchanged(&log, &a, None), 0);
        assert_eq!(
            owner_wrote(&log).as_deref(),
            Some("2026-12-31T10:00:07.000Z")
        );
        log.push(sent(8, "01A"));
        assert_eq!(exchanged(&log, &a, None), 1);
    }

    #[test]
    fn the_task_of_an_automation_is_not_a_word_of_the_owners() {
        let a = SessionId::new("01A");
        let terms = RunTerms::default().with_automation(Some(AutomationRun::new("nightly")));
        let started = event(2, CommittedPayload::RunStarted { terms });
        let mut log = vec![sent(1, "01A"), started, wrote(3)];
        assert_eq!(exchanged(&log, &a, None), 1);
        assert_eq!(owner_wrote(&log), None);
        log.push(wrote(4));
        assert_eq!(exchanged(&log, &a, None), 0);
    }

    #[test]
    fn only_what_the_latest_message_named_counts_as_named() {
        let dir = tempfile::tempdir().expect("a folder");
        let log = dir.path().join("events.jsonl");
        let note = |seq, text: &str| {
            let note = serde_json::json!({"type": "developer.message", "msg_id": "d",
                "content": text, "quiet": true});
            event(seq, serde_json::from_value(note).expect("a note"))
        };
        let named = |id: &str| format!("{NOTE_BEGINS}- &\"Docs\" is session {id}, which is idle.");
        let mut events = vec![wrote(1), note(2, &named("01K3TA"))];
        let said = |events: &[Event]| {
            let lines = events.iter().map(|it| serde_json::to_string(it).unwrap());
            let lines: String = lines.map(|line| line + "\n").collect();
            std::fs::write(&log, lines).unwrap();
            owner_said(&log).expect("it is read")
        };
        assert_eq!(said(&events).named, ["01K3TA"]);
        // Only Servo's own note about names is one.
        events.push(note(3, "- &x is session 01ZZZZ, which is idle."));
        assert_eq!(said(&events).named, ["01K3TA"]);
        events.push(wrote(4));
        let last = said(&events);
        assert!(last.named.is_empty());
        assert_eq!(last.at.as_deref(), Some("2026-12-31T10:00:04.000Z"));
    }
}
