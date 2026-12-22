//! How the transcript a model is sent is shaped from the session's record.

use std::collections::{BTreeMap, BTreeSet};

use crate::protocol::{
    AssistantBlock, CallId, ContextEdit, ContextOp, Message, MsgId, SessionSnapshot,
};
use crate::{Error, Result};

/// The id of the host's default context policy.
pub const IDENTITY_CONTEXT_POLICY_ID: &str = "identity";

/// The id of the policy that applies `context.edit` records.
pub const EDIT_CONTEXT_POLICY_ID: &str = "core.edits";

/// One message a context edit can name.
///
/// A tool result has no entry of its own: its size is counted into the assistant
/// message that made the call, which is also what an edit of that message
/// removes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextEntry {
    pub id: MsgId,
    /// `user` or `assistant`.
    pub role: &'static str,
    /// The text this message adds to the transcript, in bytes, with the results
    /// of its tool calls: what dropping it would take out.
    pub bytes: usize,
    /// A user message delivered into a turn that was already running. It sits
    /// inside that turn rather than opening one, so a caller that looks for where
    /// the last turn began must not stop at it.
    pub steered: bool,
}

/// What a session's context holds and how full it is, for a command that
/// reports it or edits it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextInfo {
    /// Every message an edit can name, in transcript order.
    pub entries: Vec<ContextEntry>,
    /// The input tokens the model last reported for a request, when one has.
    pub last_input_tokens: Option<u64>,
    /// The model's context window in tokens, when the config states it.
    pub limit: Option<u64>,
    /// The summarizer model's context window in tokens, when it is known, so
    /// what that model is given can be sized to it.
    pub summarizer_limit: Option<u64>,
    /// The edits made so far, in log order.
    pub edits: Vec<ContextEdit>,
    /// Whether the model's endpoint has a prompt cache this session speaks of:
    /// false when its `caching.mode` is `none`, and for a context no session
    /// built. An edit or a compaction says what it does to that cache only when
    /// this is set.
    pub prompt_cache: bool,
    /// Whether the endpoint's last answer was a refusal to take the request for
    /// being longer than the model's window. Set when such a failure ends a
    /// turn and cleared by the next reply, so a surface can say why the meter
    /// is full even though no reply reported a count.
    pub rejected_for_length: bool,
}

/// The host-selected view of a session's transcript.
///
/// Policies are registered by plugins and selected internally by the host; there
/// is no `context.policy` config key and the loop itself never changes. A policy
/// that wraps another names it from [`wraps`](Self::wraps), so composition is
/// explicit: the host never guesses which policy should win by plugin priority.
pub trait ContextPolicy: Send + Sync {
    /// The id this policy is known by.
    fn id(&self) -> &str;

    /// The id of the policy this one wraps, when it decorates another view.
    ///
    /// The host requires at most one outer policy and rejects a cycle or a wrapper
    /// of an unknown policy. The wrapped policy is always available when it is one
    /// of the SDK built-ins, even when the plugin that normally registers it is
    /// disabled.
    fn wraps(&self) -> Option<&str> {
        None
    }

    /// The messages to send for this snapshot.
    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message>;
}

/// The default policy: every recorded message, unchanged.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdentityContextPolicy;

impl ContextPolicy for IdentityContextPolicy {
    fn id(&self) -> &str {
        IDENTITY_CONTEXT_POLICY_ID
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message> {
        snapshot.messages.clone()
    }
}

/// The policy that applies the session's `context.edit` records to its view.
///
/// It lives here rather than in the plugin that registers it so that another
/// plugin's policy can wrap it: policies compose by delegation, and a plugin may
/// depend only on this crate. Edits apply in log order, which is what makes a
/// resumed session show the view the live one did.
///
/// - `drop` leaves a message out; `summarize` leaves several out and puts one
///   summary where the first of them stood.
/// - A pinned message ignores a later `drop` or `summarize`. A pin does not bring
///   back a message an earlier edit already removed.
/// - A tool result has no id: it follows the assistant message that made its
///   call, so a call and its result are kept or removed together.
/// - An id the snapshot does not hold is ignored, so an edit can never make a log
///   unreadable.
#[derive(Clone, Copy, Debug, Default)]
pub struct EditContextPolicy;

impl ContextPolicy for EditContextPolicy {
    fn id(&self) -> &str {
        EDIT_CONTEXT_POLICY_ID
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message> {
        let fates = fates(&snapshot.edits);
        if fates.is_empty() {
            return snapshot.messages.clone();
        }
        let id_of = |index: usize| snapshot.ids.get(index).and_then(Option::as_ref);
        let mut call_owner: BTreeMap<&CallId, usize> = BTreeMap::new();
        let mut summarized: BTreeSet<usize> = BTreeSet::new();
        let mut view = Vec::with_capacity(snapshot.messages.len());
        for (index, message) in snapshot.messages.iter().enumerate() {
            let governing = match message {
                Message::Assistant { blocks, .. } => {
                    for block in blocks {
                        if let AssistantBlock::ToolCall(call) = block {
                            call_owner.insert(&call.call_id, index);
                        }
                    }
                    id_of(index)
                }
                Message::Tool { tool_call_id, .. } => {
                    call_owner.get(tool_call_id).and_then(|owner| id_of(*owner))
                }
                Message::User { .. } | Message::Developer { .. } => id_of(index),
            };
            match governing.and_then(|id| fates.get(id)) {
                None => view.push(message.clone()),
                Some(Fate::Dropped) => {}
                Some(Fate::Summarized(edit)) => {
                    if summarized.insert(*edit)
                        && let Some(text) = &snapshot.edits[*edit].text
                    {
                        view.push(Message::user(format!(
                            "[summary of earlier context]\n{text}"
                        )));
                    }
                }
            }
        }
        view
    }
}

/// What the edits so far have done to one message.
enum Fate {
    Dropped,
    /// Replaced by the summary the edit at this index carries.
    Summarized(usize),
}

fn fates(edits: &[ContextEdit]) -> BTreeMap<&MsgId, Fate> {
    let mut fates = BTreeMap::new();
    let mut pinned: BTreeSet<&MsgId> = BTreeSet::new();
    for (index, edit) in edits.iter().enumerate() {
        match edit.op {
            ContextOp::Pin => pinned.extend(&edit.msg_ids),
            ContextOp::Unpin => {
                for id in &edit.msg_ids {
                    pinned.remove(id);
                }
            }
            ContextOp::Drop => {
                for id in edit.msg_ids.iter().filter(|id| !pinned.contains(id)) {
                    fates.insert(id, Fate::Dropped);
                }
            }
            ContextOp::Summarize if edit.text.is_some() => {
                for id in edit.msg_ids.iter().filter(|id| !pinned.contains(id)) {
                    fates.insert(id, Fate::Summarized(index));
                }
            }
            ContextOp::Summarize => {}
        }
    }
    fates
}

impl ContextEdit {
    /// Leave `ids` out of the model's view.
    #[must_use]
    pub fn drop_messages(ids: Vec<MsgId>) -> Self {
        Self {
            op: ContextOp::Drop,
            msg_ids: ids,
            text: None,
        }
    }

    /// Replace `ids` in the model's view with `text`.
    #[must_use]
    pub fn summarize(ids: Vec<MsgId>, text: impl Into<String>) -> Self {
        Self {
            op: ContextOp::Summarize,
            msg_ids: ids,
            text: Some(text.into()),
        }
    }

    /// Protect `ids` from a later drop or summary.
    #[must_use]
    pub fn pin(ids: Vec<MsgId>) -> Self {
        Self {
            op: ContextOp::Pin,
            msg_ids: ids,
            text: None,
        }
    }

    /// Withdraw the pin on `ids`.
    #[must_use]
    pub fn unpin(ids: Vec<MsgId>) -> Self {
        Self {
            op: ContextOp::Unpin,
            msg_ids: ids,
            text: None,
        }
    }

    /// Refuse an edit that could not do what it says, against the messages the
    /// session holds.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] naming the first problem: no ids, an id the session
    /// does not hold, or a summary with no text.
    pub fn check(&self, known: &[MsgId]) -> Result<()> {
        if self.msg_ids.is_empty() {
            return Err(Error::Invalid("name at least one message id".to_owned()));
        }
        if let Some(unknown) = self.msg_ids.iter().find(|id| !known.contains(id)) {
            return Err(Error::Invalid(format!(
                "`{unknown}` is not a message in this session"
            )));
        }
        if self.op == ContextOp::Summarize
            && self
                .text
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        {
            return Err(Error::Invalid("a summary needs text".to_owned()));
        }
        Ok(())
    }
}

/// A summary the model is still shown, and the messages it stands in for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// The messages this summary replaces now: those no later edit has taken over.
    pub ids: Vec<MsgId>,
    /// What the summary says.
    pub text: String,
}

/// The summaries still in force, in the order they were committed.
///
/// A later summary over the same messages supersedes an earlier one, so a summary
/// whose every message has been taken over is gone, and one that kept only some of
/// its messages lists just those.
#[must_use]
pub fn summaries(edits: &[ContextEdit]) -> Vec<Summary> {
    let fates = fates(edits);
    edits
        .iter()
        .enumerate()
        .filter_map(|(index, edit)| {
            let text = edit
                .text
                .as_ref()
                .filter(|_| edit.op == ContextOp::Summarize)?;
            let mut ids: Vec<MsgId> = Vec::new();
            for id in &edit.msg_ids {
                let held = matches!(fates.get(id), Some(Fate::Summarized(by)) if *by == index);
                if held && !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            (!ids.is_empty()).then(|| Summary {
                ids,
                text: text.clone(),
            })
        })
        .collect()
}

/// The messages the edits take out of the model's view, by a drop or a summary.
#[must_use]
pub fn removed_ids(edits: &[ContextEdit]) -> BTreeSet<MsgId> {
    fates(edits).into_keys().cloned().collect()
}

/// The messages the edits leave pinned.
#[must_use]
pub fn pinned_ids(edits: &[ContextEdit]) -> BTreeSet<MsgId> {
    let mut pinned = BTreeSet::new();
    for edit in edits {
        match edit.op {
            ContextOp::Pin => pinned.extend(edit.msg_ids.iter().cloned()),
            ContextOp::Unpin => {
                for id in &edit.msg_ids {
                    pinned.remove(id);
                }
            }
            ContextOp::Drop | ContextOp::Summarize => {}
        }
    }
    pinned
}

#[cfg(test)]
mod tests;
