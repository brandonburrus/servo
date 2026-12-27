//! Holding back what a session is sent while it is settled where the session goes on.
//!
//! A session can move to another folder right before its first message, which makes another
//! session there and takes as long as git does. Whatever is sent meanwhile must be read by
//! the session that is left, once, so it waits where a message waits for the provider's key:
//! in memory, in the order it was sent, with whoever sent it waiting too.

use std::collections::VecDeque;
use std::sync::Arc;

use servo_agent_sdk::{Error, SessionId};
use tokio::sync::oneshot;

use super::{Call, Closer, Idle, Queue, kept_files, refuse};
use crate::names;
use crate::session::Session;

/// What a session that has not begun was sent and is sent, held back until this is dropped.
/// The session goes on with it then, unless it was [handed on](Self::hand_on).
pub struct Held {
    session: SessionId,
    queue: Queue,
    idle: Arc<Idle>,
    names: names::Lookup,
    /// Another session goes on with it, so this one never does.
    handed_on: bool,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Closer {
    /// Hold back what the session is sent from here on, with the messages that wait for the
    /// provider's key already. `None` for a session that has begun, which is where it is for
    /// good, and for one that has ended.
    pub async fn hold(&self) -> Option<Held> {
        let (reply, held) = oneshot::channel();
        self.calls.upgrade()?.send(Call::Hold { reply }).ok()?;
        held.await.ok()?
    }
}

impl Held {
    /// Hold back what `session` is sent through `queue`.
    pub(super) fn back(session: &Session, queue: &Queue, idle: &Arc<Idle>) -> Self {
        queue.unrecorded().held = true;
        Self {
            session: session.id().clone(),
            queue: queue.clone(),
            idle: Arc::clone(idle),
            names: session.lookup(),
            handed_on: false,
        }
    }

    /// Have `other`, which takes the place of this session, read what is held back here,
    /// ahead of what it is sent itself. Who sent it hears from there.
    ///
    /// This session is not given any of it back, nor what it is sent from here on: that is
    /// told that the session is over once it is.
    pub async fn hand_on(mut self, other: &Self) {
        self.handed_on = true;
        let mut older = VecDeque::new();
        loop {
            // More can come while the files of these are stored.
            let calls = std::mem::take(&mut self.queue.unrecorded().calls);
            if calls.is_empty() {
                break;
            }
            for call in calls {
                match moved(call, other).await {
                    Ok(call) => {
                        if call.is_counted() {
                            other.idle.begin();
                            self.idle.finish(None);
                        }
                        older.push_back(call);
                    }
                    Err((call, why)) => refuse(call, why, &self.idle),
                }
            }
        }
        let mut there = other.queue.unrecorded();
        older.append(&mut there.calls);
        there.calls = older;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.handed_on {
            return;
        }
        let waker = {
            let mut unrecorded = self.queue.unrecorded();
            unrecorded.held = false;
            unrecorded.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// `call` as the session of `other` takes it: its files are stored there, and it names what
/// its sender saw where it was typed.
async fn moved(mut call: Call, other: &Held) -> Result<Call, (Call, Error)> {
    let (Call::Send { message, .. } | Call::Steer { message, .. }) = &mut call else {
        return Ok(call);
    };
    match kept_files(&other.queue.seed, &other.session, &message.input).await {
        Ok(files) => message.files = files,
        Err(why) => return Err((call, why)),
    }
    // The key is the one of the other session's provider.
    message.waited_for_key = false;
    message.elsewhere = message
        .elsewhere
        .take()
        .or_else(|| other.names.typed_before());
    Ok(call)
}
