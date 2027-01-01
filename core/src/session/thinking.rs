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

use servo_agent_plugin_sdk::{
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

/// What a model switch does to the thinking that went back before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    /// No earlier thinking went back, so there is nothing to tell.
    None,
    /// Some thinking that went back to the old model does not go to the new one.
    LeavesOut,
    /// The preview keeps all of it; the first request to the new model checks
    /// again, after hooks, by the blocks of each reply.
    Pending(BTreeSet<Sha256Hex>),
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
            Some(ThinkingRule::Conversation) => {
                let (marked, digest) = self.marked_by_digest(request, to)?;
                request.replay_thinking = marked;
                Ok(Some(digest))
            }
            Some(ThinkingRule::Model | ThinkingRule::Provider) => {
                request.replay_thinking = self.marked_by_producer(request, to)?;
                Ok(None)
            }
        }
    }

    /// The blocks hash of each assistant message with thinking that `to` is
    /// sent, without changing `request`.
    ///
    /// A model switch compares this for the model it left and the one it
    /// switched to, so the notice names only thinking that the switch stopped
    /// sending. An API with no rule of its own answers through Chat
    /// Completions' declared echo, which is the only other way an encoder sends
    /// earlier thinking back. The hash leaves a hook free to move a message
    /// without looking like a thought it left out.
    pub(crate) fn sent_thinking(
        &self,
        request: &ModelRequest,
        to: &Recipient<'_>,
    ) -> serde_json::Result<BTreeSet<Sha256Hex>> {
        let marked = match thinking_rule(to.api) {
            Some(ThinkingRule::Conversation) => self.marked_by_digest(request, to)?.0,
            Some(ThinkingRule::Model | ThinkingRule::Provider) => {
                self.marked_by_producer(request, to)?
            }
            None if to.api == crate::config::DEFAULT_API => chat_completions_thinking(request),
            None => return Ok(BTreeSet::new()),
        };
        let mut sent = BTreeSet::new();
        for index in marked {
            let message = &request.messages[index];
            if carries_thinking(message) {
                sent.insert(hash_of(message.blocks())?);
            }
        }
        Ok(sent)
    }

    /// What switching from `old_request` to `old_to` to `new_request` and
    /// `new_to` does to the thinking that was going back.
    ///
    /// `new_request` is built before hooks, so when it keeps
    /// everything the switch stopped nothing, the caller checks the first
    /// request to the new model again: a hook can still leave some
    /// out.
    pub(crate) fn switch(
        &self,
        old_request: &ModelRequest,
        old_to: &Recipient<'_>,
        new_request: &ModelRequest,
        new_to: &Recipient<'_>,
    ) -> serde_json::Result<Switch> {
        let old = self.sent_thinking(old_request, old_to)?;
        if old.is_empty() {
            return Ok(Switch::None);
        }
        let new = self.sent_thinking(new_request, new_to)?;
        if old.iter().any(|blocks| !new.contains(blocks)) {
            Ok(Switch::LeavesOut)
        } else {
            Ok(Switch::Pending(old))
        }
    }

    /// Whether every reply in `sent` still sends its thinking to `to`.
    pub(crate) fn keeps(
        &self,
        request: &ModelRequest,
        to: &Recipient<'_>,
        sent: &BTreeSet<Sha256Hex>,
    ) -> serde_json::Result<bool> {
        let now = self.sent_thinking(request, to)?;
        Ok(sent.iter().all(|index| now.contains(index)))
    }

    /// Whether a block's own data arrived is left to the encoder, because only it
    /// knows which blocks of its API carry any.
    fn marked_by_producer(
        &self,
        request: &ModelRequest,
        to: &Recipient<'_>,
    ) -> serde_json::Result<BTreeSet<usize>> {
        let Some(replies) = Origin::of(to.api, to.provider, to.model, None)
            .and_then(|origin| self.replies.get(&origin))
        else {
            return Ok(BTreeSet::new());
        };
        let mut marked = BTreeSet::new();
        for (index, message) in request.messages.iter().enumerate() {
            let blocks = message.blocks();
            if blocks.iter().any(|block| block.opaque().is_some())
                && replies.contains(&hash_of(blocks)?)
            {
                marked.insert(index);
            }
        }
        Ok(marked)
    }

    fn marked_by_digest(
        &self,
        request: &ModelRequest,
        to: &Recipient<'_>,
    ) -> serde_json::Result<(BTreeSet<usize>, Sha256Hex)> {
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
        Ok((marked, hex(&digest.finalize())))
    }
}

/// Whether `message` has a thought block or structured reasoning, whatever its
/// provider data.
fn carries_thinking(message: &Message) -> bool {
    matches!(
        message,
        Message::Assistant {
            blocks,
            reasoning_details,
            ..
        } if reasoning_details.is_some()
            || blocks
                .iter()
                .any(|block| matches!(block, AssistantBlock::Reasoning(_)))
    )
}

/// Which messages Chat Completions sends reasoning for under its dialect.
fn chat_completions_thinking(request: &ModelRequest) -> BTreeSet<usize> {
    let echo = request.dialect.reasoning_echo;
    request
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| sends_chat_reasoning(message, echo).then_some(index))
        .collect()
}

/// The encoder's own rule for what Chat Completions echoes back.
fn sends_chat_reasoning(message: &Message, echo: servo_agent_plugin_sdk::ReasoningEcho) -> bool {
    use servo_agent_plugin_sdk::ReasoningEcho;
    let Message::Assistant {
        blocks,
        reasoning_details,
        reasoning_field,
        ..
    } = message
    else {
        return false;
    };
    // A reply that recorded an empty thought still echoes it as one.
    let reasoning = message.reasoning().or_else(|| {
        blocks
            .iter()
            .any(|block| {
                matches!(
                    block,
                    AssistantBlock::Reasoning(servo_agent_plugin_sdk::ReasoningBlock {
                        opaque: None,
                        ..
                    })
                )
            })
            .then(String::new)
    });
    match echo {
        ReasoningEcho::ReasoningContent | ReasoningEcho::Reasoning => reasoning.is_some(),
        ReasoningEcho::ReasoningDetails => reasoning_details.is_some(),
        ReasoningEcho::None => false,
        // Nothing names a shape, so only what arrived as `reasoning_content`
        // goes back.
        _ => reasoning.is_some() && reasoning_field.is_none(),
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
