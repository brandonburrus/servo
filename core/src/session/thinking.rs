//! Which of the model's earlier thoughts a request sends back.
//!
//! The Messages API signs a thinking block for the conversation it was made in,
//! and refuses the request that sends it after any other. An edited context, a
//! compaction, a hook, or a new system prompt all change that conversation, and so
//! does leaving out an earlier thought. So a reply's thinking goes back only when
//! everything before the reply is what the reply was made from, which a digest
//! rolled over the request decides. Another provider's reply never qualifies,
//! because the provider is part of the digest.

use std::collections::{BTreeMap, BTreeSet};

use servo_agent_sdk::{
    AssistantBlock, Event, EventPayload, Message, ModelRequest, MsgId, ReqId, Sha256Hex,
};
use sha2::{Digest, Sha256};

use crate::hash::{hex, sha256_hex};

/// Who a request goes to, as far as its thinking is tied to it.
pub(crate) struct Recipient<'a> {
    pub(crate) api: &'a str,
    /// The name of the provider entry, which stands for the account.
    pub(crate) provider: &'a str,
    pub(crate) encoder_version: u32,
}

/// The replies whose thinking can go back, by what each was made from.
///
/// It is a function of the log: replaying the events that led to a request gives
/// the marks that request was sent with.
#[derive(Clone, Debug, Default)]
pub(crate) struct ThinkingMemory {
    /// The digest of each request that has no reply yet.
    sent: BTreeMap<ReqId, Sha256Hex>,
    /// The hash of each reply's blocks, under the digest of its request. One
    /// request can have several replies: the turn was run again.
    replies: BTreeMap<Sha256Hex, BTreeSet<Sha256Hex>>,
    newest: Option<MsgId>,
}

impl ThinkingMemory {
    pub(crate) fn from_events(events: &[Event]) -> Self {
        let mut memory = Self::default();
        for event in events {
            memory.apply(&event.payload);
        }
        memory
    }

    pub(crate) fn apply(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::ModelRequest {
                req_id,
                thinking_digest: Some(digest),
                ..
            } => {
                self.sent.insert(req_id.clone(), digest.clone());
            }
            EventPayload::ModelResponse {
                req_id,
                msg_id,
                blocks,
                ..
            } => {
                if let (Some(digest), Ok(blocks)) = (self.sent.remove(req_id), hash_of(blocks)) {
                    self.replies.entry(digest).or_default().insert(blocks);
                    self.newest = Some(msg_id.clone());
                }
            }
            // It covers every reply before it, which is all there are.
            EventPayload::ThinkingDropped { .. } => *self = Self::default(),
            _ => {}
        }
    }

    /// The newest reply whose thinking could go back.
    pub(crate) fn newest(&self) -> Option<&MsgId> {
        self.newest.as_ref()
    }

    /// Mark the messages of `request` whose thinking goes back, and answer the
    /// digest to record with it.
    ///
    /// It has to run on the request as it is sent, after every hook.
    pub(crate) fn mark(
        &self,
        request: &mut ModelRequest,
        to: &Recipient<'_>,
    ) -> serde_json::Result<Sha256Hex> {
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&(
            to.api,
            to.provider,
            to.encoder_version,
            &request.system_prompt,
            &request.tools,
            request.dialect.strict_tools,
        ))?);
        let mut marked = BTreeSet::new();
        for (index, message) in request.messages.iter().enumerate() {
            let goes_back = if let Message::Assistant { blocks, .. } = message
                && is_signed(blocks)
                && let Some(replies) = self.replies.get(&hex(&digest.clone().finalize()))
            {
                replies.contains(&hash_of(blocks)?)
            } else {
                false
            };
            digest.update(serde_json::to_vec(message)?);
            // JSON values end where they end, so this byte cannot be taken for
            // part of one.
            digest.update([u8::from(goes_back)]);
            if goes_back {
                marked.insert(index);
            }
        }
        request.replay_thinking = marked;
        Ok(hex(&digest.finalize()))
    }
}

/// Whether the reply has thinking and all of it is signed. A reply that was cut
/// off mid-thought has a block without a signature, and a run of thinking with a
/// block missing is refused.
fn is_signed(blocks: &[AssistantBlock]) -> bool {
    let mut thoughts = blocks
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::Reasoning(thought) => Some(thought.opaque.is_some()),
            _ => None,
        })
        .peekable();
    thoughts.peek().is_some() && thoughts.all(|signed| signed)
}

fn hash_of(blocks: &[AssistantBlock]) -> serde_json::Result<Sha256Hex> {
    Ok(sha256_hex(&serde_json::to_vec(blocks)?))
}

#[cfg(test)]
mod tests;
