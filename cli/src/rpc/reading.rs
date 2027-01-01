//! The conversation of a session as its log has it, for an app that only looks.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_core::connection::blob_part;
use servo_agent_core::{SessionStore, StoredConversation};
use servo_agent_plugin_sdk::protocol::connection::BlobPart;
use servo_agent_plugin_sdk::protocol::rpc::{ReadSession, ReadSessionBlob};
use servo_agent_plugin_sdk::view::{BlockPage, VIEW_LIMIT};
use servo_agent_plugin_sdk::{Result, SessionId};

use super::listing::beside;
use crate::manager::failed;
use crate::sessions;

/// How many sessions are kept as they were gone through, for a person who scrolls in one or
/// goes back and forth between a few.
const KEPT: usize = 4;

/// The sessions that were read last.
pub(super) struct Reading {
    store: SessionStore,
    /// The newest is the last.
    kept: Arc<Mutex<VecDeque<Kept>>>,
}

struct Kept {
    id: SessionId,
    /// Whether a process had it open.
    held: bool,
    conversation: Arc<StoredConversation>,
}

impl Reading {
    pub(super) fn new(home: &Path) -> Self {
        Self {
            store: SessionStore::new(home),
            kept: Arc::default(),
        }
    }

    /// The blocks that `asked` is for.
    pub(super) async fn page(&self, asked: ReadSession) -> Result<BlockPage> {
        let from = asked.blocks.from()?;
        let limit = asked.blocks.limit.unwrap_or(VIEW_LIMIT);
        let (store, kept) = (self.store.clone(), Arc::clone(&self.kept));
        beside(move || Ok(conversation(&store, &kept, asked.id)?.page(from, limit))).await
    }

    /// The part that `asked` is for of a file sent in a session.
    pub(super) async fn blob(&self, asked: ReadSessionBlob) -> Result<BlobPart> {
        let store = self.store.clone();
        beside(move || {
            let bytes = store.sent_file(&asked.id, &asked.part.blob);
            let bytes = bytes.map_err(|error| failed(sessions::fail(error)))?;
            Ok(blob_part(&bytes, asked.part.offset))
        })
        .await
    }
}

/// The conversation of session `id`, which is gone through again only if it went on since.
fn conversation(
    store: &SessionStore,
    kept: &Mutex<VecDeque<Kept>>,
    id: SessionId,
) -> Result<Arc<StoredConversation>> {
    let unread = |error| failed(sessions::fail(error));
    let held = store.holder(&id).map_err(unread)?.is_some();
    let bytes = store.log_bytes(&id).map_err(unread)?;
    let lock = || kept.lock().unwrap_or_else(PoisonError::into_inner);
    let found = {
        let mut kept = lock();
        let at = kept.iter().position(|it| it.id == id);
        at.and_then(|at| kept.remove(at))
    };
    let found = found.filter(|it| it.held == held && it.conversation.bytes() == bytes);
    let conversation = match found {
        Some(found) => found.conversation,
        None => Arc::new(store.conversation(&id).map_err(unread)?),
    };
    let mut kept = lock();
    kept.push_back(Kept {
        id,
        held,
        conversation: Arc::clone(&conversation),
    });
    if kept.len() > KEPT {
        kept.pop_front();
    }
    Ok(conversation)
}

#[cfg(test)]
mod tests;
