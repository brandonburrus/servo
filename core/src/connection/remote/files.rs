//! The files of messages that wait, kept on this side.
//!
//! The host hands a message back by naming its files, and what they hold was uploaded from
//! here. So a copy stays until the model has read the message, and taking it back gives the
//! files with it. One that another surface sent, or that waited when the session was last
//! open, has no copy here and cannot be taken back.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use servo_agent_plugin_sdk::protocol::QueuedFile;
use servo_agent_plugin_sdk::protocol::connection::{AttachmentId, ReleaseAttachment};
use servo_agent_plugin_sdk::{Attachment, QueueId};

use crate::connection::client::{Client, lane_of};
use crate::events::Fanout;

/// The files this surface sent and nobody has read, by the hash of their bytes.
#[derive(Default)]
pub(super) struct Kept(Mutex<HashMap<String, Attachment>>);

impl Kept {
    /// Keep those of `files` that belong to a message which `fanout` lists.
    pub(super) fn add(&self, files: Vec<(String, Attachment)>, fanout: &Fanout) {
        if files.is_empty() {
            return;
        }
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend(files);
        // Under the lock: the list may have changed since the host answered, and whoever
        // takes that change waits for the lock to let go of what it dropped.
        prune(&mut kept, fanout);
    }

    /// Let go of what `fanout` lists no more.
    pub(super) fn prune(&self, fanout: &Fanout) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !kept.is_empty() {
            prune(&mut kept, fanout);
        }
    }

    /// The files of the message `id`, or the names of all of them when one is not here.
    pub(super) fn of(&self, id: &QueueId, fanout: &Fanout) -> Result<Vec<Attachment>, Vec<String>> {
        let (queued, unsent) = fanout.queue();
        let queued = queued
            .into_iter()
            .map(|it| (it.id, it.attachments, it.files));
        let unsent = unsent
            .into_iter()
            .map(|it| (it.id, it.attachments, it.files));
        let Some((_, names, files)) = queued.chain(unsent).find(|(waits, ..)| waits == id) else {
            return Ok(Vec::new());
        };
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found: Vec<_> = files
            .iter()
            .filter_map(|file| {
                // Two messages can have the same file by different names.
                Some(kept.get(&file.sha256)?.renamed(&file.name))
            })
            .collect();
        match found.len() == names.len() {
            true => Ok(found),
            false => Err(names),
        }
    }
}

fn prune(kept: &mut HashMap<String, Attachment>, fanout: &Fanout) {
    let (queued, unsent) = fanout.queue();
    let files = queued.iter().map(|it| &it.files);
    let files = files.chain(unsent.iter().map(|it| &it.files)).flatten();
    let listed: HashSet<&str> = files
        .map(|file: &QueuedFile| file.sha256.as_str())
        .collect();
    kept.retain(|hash, _| listed.contains(hash.as_str()));
}

/// Files the host holds for a message that is not on its way yet. Dropping this has the
/// host let go of them, so a message that is refused halfway or given up leaves none there.
pub(super) struct Uploaded<'a> {
    client: &'a Client,
    ids: Vec<AttachmentId>,
}

impl<'a> Uploaded<'a> {
    pub(super) fn to(client: &'a Client) -> Self {
        Self {
            client,
            ids: Vec::new(),
        }
    }

    pub(super) fn add(&mut self, id: AttachmentId) {
        self.ids.push(id);
    }

    /// The files, which the caller names in a message now.
    pub(super) fn named(mut self) -> Vec<AttachmentId> {
        std::mem::take(&mut self.ids)
    }
}

impl Drop for Uploaded<'_> {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            // Nobody waits for the answer, and a connection that is gone took them with it.
            let lane = lane_of::<ReleaseAttachment>();
            drop(self.client.begin(ReleaseAttachment::new(id), lane));
        }
    }
}
