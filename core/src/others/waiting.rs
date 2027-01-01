//! Waiting until another session has nothing left to do, which `wake` does with its ID.
//!
//! The host of that session answers one call once it is done. Its host file says for whom a
//! session waits, which shows that to the owner and keeps two from waiting for each other.

use std::collections::{BTreeSet, VecDeque};
use std::time::Duration;

use servo_agent_plugin_sdk::protocol::connection::{SessionReply, SessionWaited, WaitForSession};
use servo_agent_plugin_sdk::{
    ContentPart, Error, Result, SENT_BY, SessionEnd, SessionId, SessionWait, WakeOnSession,
    WakeTrigger, readable_time,
};

use super::finding::Scope;
use super::sending::{exchanged, hold, too_many};
use super::{COMMAND, Others, Taking, Unasked};
use crate::actor::own_work::Waiting;
use crate::host::{HostFiles, HostRecord, HostState};
use crate::outside::fenced;
use crate::session::blocking;

// The owner approved it word for word, so a change goes to them.
const IN_A_RING: &str = "it is waiting for this session, so neither could finish";

/// How long this session's own host file has to say what it waits for, and then another
/// session that waits for this one has to give way.
const PATIENCE: Duration = Duration::from_secs(3);
const NEXT_LOOK: Duration = Duration::from_millis(50);
/// How long to wait before a host that runs and didn't answer is asked again, and how often.
const ASK_AGAIN: Duration = Duration::from_secs(1);
const MOST_FAILURES: usize = 5;

/// What became of a session that was waited for.
pub(crate) struct News {
    pub(crate) from: SessionId,
    /// The start of its ID that the model knows it by.
    short: String,
    title: Option<String>,
    came: Came,
}

enum Came {
    Ended(Box<SessionWaited>),
    /// The time was up, and whether it waits for the owner.
    TimeUp(Duration, bool),
    /// Nobody can say any more how it stands.
    Lost(String),
}

impl News {
    /// What the model reads, and what the turn says it was started by. The reply is left out
    /// where the limits that come with it can't hold, which `taking` finds out.
    pub(crate) fn into_turn(self, taking: Option<&Taking<'_>>) -> (String, WakeTrigger) {
        let short = &self.short;
        let (how, text) = match &self.came {
            Came::Ended(waited) => {
                let how = waited.how;
                let mut text = match how {
                    SessionEnd::Stopped => format!("Session {short} was stopped."),
                    SessionEnd::Failed => format!("Session {short} ended with an error."),
                    _ => format!("Session {short} finished."),
                };
                let reply = match (&waited.reply, &waited.left_out) {
                    (Some(reply), _) => Some(self.taken_in(reply, taking)),
                    (None, why) => why.clone().map(Err),
                };
                if let Some(reply) = reply {
                    let left_out = |why| format!("Its last reply is left out: {why}.");
                    text.push_str("\n\n");
                    text.push_str(&reply.unwrap_or_else(left_out));
                }
                (how, text)
            }
            Came::TimeUp(time, needs_user) => {
                let time = readable_time(time.as_secs());
                let stands = match needs_user {
                    true => "waits for the user",
                    false => "is still at work",
                };
                let text = format!(
                    "{time} is up. Session {short} {stands}.\nNothing was stopped. This wake is \
                     used up: run wake again to keep waiting."
                );
                (SessionEnd::Working, text)
            }
            Came::Lost(why) => {
                let text = format!("Session {short} can't be waited for any more: {why}");
                (SessionEnd::Working, text)
            }
        };
        let trigger = WakeTrigger::Session {
            id: self.from,
            title: self.title,
            how,
        };
        (text, trigger)
    }

    /// `reply` between its two lines, with this session held to the limits of its writer.
    fn taken_in(
        &self,
        reply: &SessionReply,
        taking: Option<&Taking<'_>>,
    ) -> std::result::Result<String, String> {
        let taking = taking.ok_or("messages between sessions are turned off")?;
        let limit = taking.limit.min(reply.message_limit);
        let said = exchanged(taking.committed, &self.from, reply.owner_wrote.as_deref());
        if said >= limit {
            return Err(too_many(limit));
        }
        hold(&self.from, self.title.clone(), reply.limits.clone(), taking)
            .map_err(|_| "its limits can't be held here".to_owned())?;
        let from = format!("{SENT_BY}{}", self.from);
        let parts = fenced(&from, Vec::new(), reply.text.clone());
        let texts = parts.into_iter().filter_map(|part| match part {
            ContentPart::Text { text } => Some(text),
            _ => None,
        });
        Ok(texts.collect())
    }
}

/// The waits that lead from `this` back to it, when there are any.
fn ring(this: &SessionId, hosts: &[HostRecord]) -> Option<Vec<(SessionId, SessionWait)>> {
    let waits_of = |id: &SessionId| {
        let host = hosts.iter().find(|host| host.session == *id);
        host.map(|host| host.waits_for.as_slice())
            .unwrap_or_default()
    };
    let mut seen = BTreeSet::new();
    let mut ways = VecDeque::from([(this.clone(), Vec::new())]);
    while let Some((at, way)) = ways.pop_front() {
        for wait in waits_of(&at) {
            let mut way: Vec<(SessionId, SessionWait)> = way.clone();
            way.push((at.clone(), wait.clone()));
            if wait.session == *this {
                return Some(way);
            }
            if seen.insert(wait.session.clone()) {
                ways.push_back((wait.session.clone(), way));
            }
        }
    }
    None
}

/// Whether the wait of `this` in `ring` is the one that began last. Two that began in the
/// same millisecond go by their IDs.
fn is_last(this: &SessionId, ring: &[(SessionId, SessionWait)]) -> bool {
    let last = ring.iter().max_by_key(|(who, wait)| (&wait.since, who));
    last.is_some_and(|(who, _)| who == this)
}

impl Others {
    fn host_files(&self) -> Result<HostFiles> {
        Ok(HostFiles::new(&self.home()?))
    }

    pub(super) async fn wake_when_done(
        &self,
        id: &str,
        within: Option<Duration>,
        all: bool,
    ) -> Result<WakeOnSession> {
        // The owner can write in every session that has the command, and watch it.
        if !self.hosting.commands().iter().any(|name| name == COMMAND) {
            return Err(Error::Invalid(
                "only a session that the user can write in can wait for another one".to_owned(),
            ));
        }
        let (finder, start) = (self.finder()?, id.to_owned());
        let found = blocking(move || finder.find(&start, Scope::of(all))).await?;
        let to = found.session;
        let short = to.short.clone();
        let nothing = |why: &str| {
            Ok(WakeOnSession::Nothing(format!(
                "session {short} {why}; no wake armed"
            )))
        };
        let Some(host) = found.host else {
            return nothing("is saved, not open, so it does nothing");
        };
        match self.ask_how(&host, true).await {
            Ok(SessionWaited {
                how: SessionEnd::Working,
                ..
            }) => {}
            Ok(SessionWaited { how, .. }) => {
                return nothing(match how {
                    SessionEnd::Stopped => "was stopped already",
                    SessionEnd::Failed => "ended with an error already",
                    _ => "has finished already",
                });
            }
            Err(Unasked::ReadLog) => {
                return Err(Error::Invalid("its process doesn't answer".to_owned()));
            }
            Err(Unasked::Failed(error)) => return Err(error),
        }
        let own = self.hosting.place().own.clone();
        let waiting = own.wait_for(to.id.clone());
        self.check_ring(&waiting.on).await?;
        let news = News {
            from: to.id,
            short: short.clone(),
            title: to.title,
            came: Came::Lost(String::new()),
        };
        let others = Self {
            hosting: self.hosting.clone(),
            emitter: self.emitter.clone(),
            own: self.own.clone(),
        };
        tokio::spawn(others.wait(waiting, news, within));
        Ok(WakeOnSession::Armed(short))
    }

    /// Wait to the end, and have a turn read what came of it.
    async fn wait(self, waiting: Waiting, mut news: News, within: Option<Duration>) {
        let time = async {
            match within {
                Some(time) => {
                    tokio::time::sleep(time).await;
                    time
                }
                None => std::future::pending().await,
            }
        };
        let own = self.hosting.place().own.clone();
        news.came = tokio::select! {
            () = own.ended() => return,
            () = waiting.over.cancelled() => return,
            came = self.until_done(&waiting.on.session) => came,
            time = time => {
                let host = self.host_of(&waiting.on.session).await.ok().flatten();
                Came::TimeUp(time, host.is_some_and(|host| host.state == HostState::NeedsYou))
            }
        };
        // Another wait for the same session has it told once.
        if waiting.over.is_cancelled() {
            return;
        }
        if let Ok(driven) = own.driven() {
            // A session that has ended since reads nothing.
            let _ = driven.hear_of(news).await;
        }
        // The turn is counted by now, so the session was never without anything to do.
        drop(waiting);
    }

    async fn host_of(&self, id: &SessionId) -> Result<Option<HostRecord>> {
        let (files, id) = (self.host_files()?, id.clone());
        let found = blocking(move || {
            files
                .find(&id)
                .map_err(|error| Error::Other(error.to_string()))
        });
        found.await
    }

    async fn until_done(&self, id: &SessionId) -> Came {
        let mut failures = 0;
        loop {
            let why = match self.host_of(id).await {
                Ok(None) => {
                    let how = self.how_it_went(id).await;
                    return Came::Ended(Box::new(SessionWaited::new(how, None)));
                }
                Ok(Some(host)) => match self.ask_how(&host, false).await {
                    Ok(waited) => return Came::Ended(Box::new(waited)),
                    Err(Unasked::ReadLog) => "its process doesn't answer".to_owned(),
                    Err(Unasked::Failed(error)) => error.to_string(),
                },
                Err(error) => error.to_string(),
            };
            // The process may have ended, or have handed the session to another one.
            failures += 1;
            if failures >= MOST_FAILURES {
                return Came::Lost(why);
            }
            tokio::time::sleep(ASK_AGAIN).await;
        }
    }

    /// How a session went that no process has open any more. One that was killed left its file.
    async fn how_it_went(&self, id: &SessionId) -> SessionEnd {
        let id = id.clone();
        let Ok(files) = self.host_files() else {
            return SessionEnd::Stopped;
        };
        let crashed = blocking(move || Ok(files.crashed().unwrap_or_default())).await;
        let crashed = crashed.unwrap_or_default();
        match crashed.iter().any(|(host, _)| host.session == id) {
            true => SessionEnd::Failed,
            false => SessionEnd::Stopped,
        }
    }

    async fn ask_how(
        &self,
        host: &HostRecord,
        at_once: bool,
    ) -> std::result::Result<SessionWaited, Unasked> {
        // What the host tells meanwhile is nothing without `open`.
        let (client, _from_host) = self.dial(host).await?;
        let closed = self.closed().map_err(Unasked::Failed)?;
        let call = WaitForSession::new(self.hosting.id().clone(), closed, at_once);
        client.call(call).await.map_err(|error| {
            Unasked::Failed(match error.to_string() {
                // It is an older Servo.
                said if said.contains("there is no method") => {
                    Error::Invalid("it runs an older Servo, which can't be waited for".to_owned())
                }
                _ => error,
            })
        })
    }

    /// Refuse a wait that closes a ring, in which nobody could finish. Each session says what
    /// it waits for before it looks, so of several that begin at once one sees them all. The
    /// one that began last gives way.
    async fn check_ring(&self, own: &SessionWait) -> Result<()> {
        let this = self.hosting.id().clone();
        let until = tokio::time::Instant::now() + PATIENCE;
        let mut is_said = false;
        loop {
            let files = self.host_files()?;
            let found = blocking(move || {
                files
                    .list()
                    .map_err(|error| Error::Other(error.to_string()))
            });
            let hosts = found.await?.hosts;
            let is_up = tokio::time::Instant::now() >= until;
            match hosts.iter().find(|host| host.session == this) {
                // Nobody finds this one, so nobody waits for it.
                None => return Ok(()),
                Some(host) => is_said |= host.waits_for.contains(own),
            }
            if is_said || is_up {
                match ring(&this, &hosts) {
                    None => return Ok(()),
                    Some(ring) if is_up || is_last(&this, &ring) => {
                        return Err(Error::Invalid(IN_A_RING.to_owned()));
                    }
                    Some(_) => {}
                }
            }
            tokio::time::sleep(NEXT_LOOK).await;
        }
    }
}

#[cfg(test)]
mod tests;
