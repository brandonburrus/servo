//! Moving the session of a host to a worktree of its own, right before its first message.
//!
//! The host opens the other session, serves it at a socket of its own, and publishes a file
//! for it, before anybody is told: a client that knows its ID can go there at once. For the
//! seconds that takes them the host has both sessions, and then it goes on with the new one.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use servo_agent_core::connection::{Asker, Goes, Placing};
use servo_agent_plugin_sdk::{Error, Result, SessionHandle};

use super::{Host, Published, Serving};
use crate::args::Fail;
use crate::manager::Move;

/// Moves the one session it is given to the server of.
pub(super) struct Mover {
    host: Arc<Host>,
    /// The session that took its place, for the host to go on with.
    next: Next,
}

/// What a host goes on with once the session it serves is over.
pub(super) type Next = Arc<Mutex<Option<Serving>>>;

impl Mover {
    pub(super) fn new(host: Arc<Host>, next: Next) -> Self {
        Self { host, next }
    }

    /// Have `session` ready to be found, unless `asker` does not wait for it any more.
    async fn publish(
        &self,
        session: Arc<dyn SessionHandle>,
        asker: &Asker,
    ) -> std::result::Result<Published, Fail> {
        // Looked at on both sides of what takes time. Nobody would come for the session, and
        // the message it was made for is still with whoever is gone.
        let wanted = || match asker.is_gone() {
            true => Err(Fail::new(
                "the session was not moved, because nobody waits for it any more",
                "send the message again",
            )),
            false => Ok(()),
        };
        wanted()?;
        let published = self.host.publish(&session).await?;
        wanted()?;
        Ok(published)
    }
}

#[async_trait]
impl Placing for Mover {
    async fn place(&self, session: &Arc<dyn SessionHandle>, asker: &Asker) -> Result<Goes> {
        let mut published = None;
        let publish = {
            let published = &mut published;
            move |there| async move {
                *published = Some(self.publish(there, asker).await?);
                Ok(())
            }
        };
        match self.host.manager.place_once(session, publish).await? {
            Move::Kept { note } => Ok(Goes::Nowhere(note)),
            Move::Moved { opened, note } => {
                let published = published
                    .ok_or_else(|| Error::Other("the moved session is not served".to_owned()))?;
                let server = published.server();
                server.started_with(opened.warnings.clone());
                let serving = self.host.serve(published);
                *self.next.lock().unwrap_or_else(PoisonError::into_inner) = Some(serving);
                Ok(Goes::To {
                    server,
                    note,
                    warnings: opened.warnings,
                })
            }
        }
    }
}
