//! Which of the model's earlier thoughts a request sends back.
//!
//! Each API has its own [`ThinkingRule`]. Most ask only who made a reply, which
//! the record of its request says. A reply counts as recorded only while its
//! blocks are the ones in the log, so one that a hook or a redaction rewrote sends
//! none.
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
use crate::provider::{ThinkingRule, thinking_rule};

/// Who a request goes to, as far as its thinking is tied to it.
pub(crate) struct Recipient<'a> {
    pub(crate) api: &'a str,
    /// The name of the provider entry, which stands for the account.
    pub(crate) provider: &'a str,
    pub(crate) model: &'a str,
    pub(crate) encoder_version: u32,
}

/// What ties a reply's thinking to the requests that may send it back.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    /// The digest of the request it answered.
    Conversation(Sha256Hex),
    /// Who wrote it. No model where any of the provider's can read it.
    Producer {
        api: String,
        provider: String,
        model: Option<String>,
    },
}

impl Origin {
    /// `None` for an API without a rule, or a request that recorded no digest where
    /// the rule needs one.
    fn of(api: &str, provider: &str, model: &str, digest: Option<&Sha256Hex>) -> Option<Self> {
        let model = match thinking_rule(api)? {
            ThinkingRule::Conversation => return digest.cloned().map(Self::Conversation),
            ThinkingRule::Model => Some(model.to_owned()),
            ThinkingRule::Provider => None,
        };
        Some(Self::Producer {
            api: api.to_owned(),
            provider: provider.to_owned(),
            model,
        })
    }
}

/// The replies whose thinking can go back, by where each came from.
///
/// It is a function of the log: replaying the events that led to a request gives
/// the marks that request was sent with.
#[derive(Clone, Debug, Default)]
pub(crate) struct ThinkingMemory {
    /// The origin a reply will have, for each request that has none yet.
    sent: BTreeMap<ReqId, Origin>,
    /// The hash of each reply's blocks, under its origin. One request can have
    /// several replies: the turn was run again.
    replies: BTreeMap<Origin, BTreeSet<Sha256Hex>>,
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
                api,
                provider,
                model,
                thinking_digest,
                ..
            } => {
                if let Some(origin) = Origin::of(api, provider, model, thinking_digest.as_ref()) {
                    self.sent.insert(req_id.clone(), origin);
                }
            }
            EventPayload::ModelResponse {
                req_id,
                msg_id,
                blocks,
                ..
            } => {
                if let Some(origin) = self.sent.remove(req_id)
                    && let Ok(blocks) = hash_of(blocks)
                {
                    self.replies.entry(origin).or_default().insert(blocks);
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
    /// digest to record with it, for an API whose rule needs one.
    ///
    /// It has to run on the request as it is sent, after every hook.
    pub(crate) fn mark(
        &self,
        request: &mut ModelRequest,
        to: &Recipient<'_>,
    ) -> serde_json::Result<Option<Sha256Hex>> {
        request.replay_thinking.clear();
        match thinking_rule(to.api) {
            None => Ok(None),
            Some(ThinkingRule::Conversation) => self.mark_by_digest(request, to).map(Some),
            Some(ThinkingRule::Model | ThinkingRule::Provider) => {
                self.mark_by_producer(request, to)?;
                Ok(None)
            }
        }
    }

    /// Whether a block's own data arrived is left to the encoder, because only it
    /// knows which blocks of its API carry any.
    fn mark_by_producer(
        &self,
        request: &mut ModelRequest,
        to: &Recipient<'_>,
    ) -> serde_json::Result<()> {
        let Some(replies) = Origin::of(to.api, to.provider, to.model, None)
            .and_then(|origin| self.replies.get(&origin))
        else {
            return Ok(());
        };
        for (index, message) in request.messages.iter().enumerate() {
            let blocks = message.blocks();
            if blocks.iter().any(|block| block.opaque().is_some())
                && replies.contains(&hash_of(blocks)?)
            {
                request.replay_thinking.insert(index);
            }
        }
        Ok(())
    }

    fn mark_by_digest(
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
                && let Some(replies) = self
                    .replies
                    .get(&Origin::Conversation(hex(&digest.clone().finalize())))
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
