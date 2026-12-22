//! How the transcript a model is sent is shaped from the session's record.

use std::collections::{BTreeMap, BTreeSet};

use crate::protocol::{CallId, ContextEdit, ContextOp, Message, MsgId, SessionSnapshot};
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
/// is no `context.policy` config key and the loop itself never changes.
pub trait ContextPolicy: Send + Sync {
    /// The id this policy is known by.
    fn id(&self) -> &str;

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
                Message::Assistant { tool_calls, .. } => {
                    for call in tool_calls {
                        call_owner.insert(&call.call_id, index);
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
mod tests {
    use super::*;
    use crate::protocol::{CallId, ToolCall};

    fn id(n: u32) -> MsgId {
        MsgId::from(format!("msg_{n}"))
    }

    fn call(call_id: &str) -> ToolCall {
        ToolCall {
            call_id: CallId::from(call_id),
            name: "bash".to_owned(),
            arguments_raw: "{}".to_owned(),
        }
    }

    fn tool(call_id: &str, text: &str) -> Message {
        Message::Tool {
            tool_call_id: CallId::from(call_id),
            content: text.to_owned(),
        }
    }

    fn assistant(text: &str, calls: Vec<ToolCall>) -> Message {
        Message::Assistant {
            content: text.to_owned(),
            tool_calls: calls,
            reasoning: None,
            name: None,
            reasoning_details: None,
            reasoning_field: None,
        }
    }

    /// q1, a1 (calls c1) with its result, q2, a2. A result has no id.
    fn snapshot(edits: Vec<ContextEdit>) -> SessionSnapshot {
        SessionSnapshot {
            messages: vec![
                Message::user("q1"),
                assistant("a1", vec![call("c1")]),
                tool("c1", "r1"),
                Message::user("q2"),
                assistant("a2", Vec::new()),
            ],
            ids: vec![Some(id(1)), Some(id(2)), None, Some(id(3)), Some(id(4))],
            edits,
            ..SessionSnapshot::default()
        }
    }

    fn texts(messages: &[Message]) -> Vec<String> {
        messages.iter().map(Message::text).collect()
    }

    fn view(edits: Vec<ContextEdit>) -> Vec<String> {
        texts(&EditContextPolicy.view(&snapshot(edits)))
    }

    #[test]
    fn the_edit_policy_is_known_as_core_edits() {
        assert_eq!(EditContextPolicy.id(), "core.edits");
    }

    #[test]
    fn with_no_edits_the_view_is_the_whole_transcript() {
        assert_eq!(view(vec![]), ["q1", "a1", "r1", "q2", "a2"]);
    }

    #[test]
    fn a_drop_leaves_the_message_and_its_tool_result_out_together() {
        let dropped = view(vec![ContextEdit::drop_messages(vec![id(2)])]);
        assert_eq!(dropped, ["q1", "q2", "a2"]);
    }

    #[test]
    fn a_summary_replaces_the_messages_where_the_first_stood() {
        let summarized = view(vec![ContextEdit::summarize(
            vec![id(1), id(2)],
            "the user asked and the model answered",
        )]);
        assert_eq!(
            summarized,
            [
                "[summary of earlier context]\nthe user asked and the model answered",
                "q2",
                "a2"
            ]
        );
    }

    /// What a provider's prompt cache keeps is the longest prefix two requests
    /// share, so an edit may only change the view from the first message it
    /// touches: everything before that must be the messages it was.
    #[test]
    fn an_edit_leaves_every_message_before_the_first_it_touches_exactly_as_it_was() {
        let before = EditContextPolicy.view(&snapshot(vec![]));
        for (edit, untouched) in [
            // q1 and a1 with its result come before q2.
            (ContextEdit::drop_messages(vec![id(3)]), 3),
            (ContextEdit::summarize(vec![id(3), id(4)], "gist"), 3),
            // A tool result goes with the message that made its call.
            (ContextEdit::drop_messages(vec![id(2)]), 1),
            (ContextEdit::summarize(vec![id(1), id(2)], "gist"), 0),
        ] {
            let after = EditContextPolicy.view(&snapshot(vec![edit.clone()]));
            assert_eq!(
                before[..untouched],
                after[..untouched],
                "{edit:?} moved a message it did not name"
            );
        }
        // A pin changes nothing sent, so the whole view is the prefix.
        let pinned = EditContextPolicy.view(&snapshot(vec![ContextEdit::pin(vec![id(2)])]));
        assert_eq!(before, pinned);
    }

    #[test]
    fn a_pinned_message_ignores_a_later_drop_and_keeps_its_tool_result() {
        let kept = view(vec![
            ContextEdit::pin(vec![id(2)]),
            ContextEdit::drop_messages(vec![id(1), id(2)]),
        ]);
        assert_eq!(kept, ["a1", "r1", "q2", "a2"]);
    }

    #[test]
    fn a_pinned_message_stays_in_place_when_its_neighbours_are_summarized() {
        let kept = view(vec![
            ContextEdit::pin(vec![id(1)]),
            ContextEdit::summarize(vec![id(1), id(3)], "the rest"),
        ]);
        assert_eq!(
            kept,
            [
                "q1",
                "a1",
                "r1",
                "[summary of earlier context]\nthe rest",
                "a2"
            ]
        );
    }

    #[test]
    fn unpinning_lets_a_later_drop_take_effect() {
        let dropped = view(vec![
            ContextEdit::pin(vec![id(1)]),
            ContextEdit::unpin(vec![id(1)]),
            ContextEdit::drop_messages(vec![id(1)]),
        ]);
        assert_eq!(dropped, ["a1", "r1", "q2", "a2"]);
    }

    #[test]
    fn a_pin_does_not_bring_back_what_an_earlier_drop_removed() {
        let dropped = view(vec![
            ContextEdit::drop_messages(vec![id(1)]),
            ContextEdit::pin(vec![id(1)]),
        ]);
        assert_eq!(dropped, ["a1", "r1", "q2", "a2"]);
    }

    #[test]
    fn a_later_summary_supersedes_an_earlier_one_over_the_same_message() {
        let view = view(vec![
            ContextEdit::summarize(vec![id(1)], "first"),
            ContextEdit::summarize(vec![id(1), id(2)], "second"),
        ]);
        assert_eq!(view, ["[summary of earlier context]\nsecond", "q2", "a2"]);
    }

    #[test]
    fn an_id_the_snapshot_does_not_hold_is_ignored() {
        let unchanged = view(vec![ContextEdit::drop_messages(vec![id(99)])]);
        assert_eq!(unchanged, ["q1", "a1", "r1", "q2", "a2"]);
    }

    #[test]
    fn a_summary_with_no_text_changes_nothing() {
        let edit = ContextEdit {
            op: ContextOp::Summarize,
            msg_ids: vec![id(1)],
            text: None,
        };
        assert_eq!(view(vec![edit]), ["q1", "a1", "r1", "q2", "a2"]);
    }

    #[test]
    fn a_snapshot_with_no_ids_cannot_be_edited() {
        let mut bare = snapshot(vec![ContextEdit::drop_messages(vec![id(1)])]);
        bare.ids.clear();
        assert_eq!(EditContextPolicy.view(&bare), bare.messages);
    }

    #[test]
    fn a_tool_result_whose_call_no_message_made_is_kept() {
        let mut orphaned = snapshot(vec![ContextEdit::drop_messages(vec![id(2)])]);
        orphaned.messages.push(tool("stray", "orphan"));
        orphaned.ids.push(None);
        let shown = texts(&EditContextPolicy.view(&orphaned));
        assert_eq!(shown, ["q1", "q2", "a2", "orphan"]);
    }

    #[test]
    fn a_dropped_developer_message_is_removed_by_id() {
        let mut dropped = snapshot(vec![ContextEdit::drop_messages(vec![id(5)])]);
        dropped
            .messages
            .push(Message::developer("a background job settled"));
        dropped.ids.push(Some(id(5)));
        assert_eq!(
            texts(&EditContextPolicy.view(&dropped)),
            ["q1", "a1", "r1", "q2", "a2"]
        );
        let mut kept = snapshot(vec![]);
        kept.messages
            .push(Message::developer("a background job settled"));
        kept.ids.push(Some(id(5)));
        assert_eq!(
            texts(&EditContextPolicy.view(&kept)),
            ["q1", "a1", "r1", "q2", "a2", "a background job settled"]
        );
    }

    #[test]
    fn the_removed_messages_are_the_dropped_and_the_summarized_not_the_pinned() {
        let edits = vec![
            ContextEdit::pin(vec![id(3)]),
            ContextEdit::drop_messages(vec![id(1), id(3)]),
            ContextEdit::summarize(vec![id(2)], "so far"),
        ];
        assert_eq!(removed_ids(&edits), [id(1), id(2)].into_iter().collect());
        assert!(removed_ids(&[]).is_empty());
    }

    #[test]
    fn the_summaries_in_force_are_those_no_later_edit_has_taken_over() {
        let edits = vec![
            ContextEdit::summarize(vec![id(1), id(2)], "first"),
            ContextEdit::summarize(vec![id(3)], "second"),
            // Takes over the first summary's messages and one more.
            ContextEdit::summarize(vec![id(1), id(2), id(4)], "third"),
            ContextEdit::drop_messages(vec![id(3)]),
        ];

        assert_eq!(
            summaries(&edits),
            [Summary {
                ids: vec![id(1), id(2), id(4)],
                text: "third".to_owned()
            }],
            "the first was superseded and the second's message was dropped"
        );

        let partial = vec![
            ContextEdit::summarize(vec![id(1), id(2)], "first"),
            ContextEdit::summarize(vec![id(2)], "second"),
        ];
        assert_eq!(
            summaries(&partial),
            [
                Summary {
                    ids: vec![id(1)],
                    text: "first".to_owned()
                },
                Summary {
                    ids: vec![id(2)],
                    text: "second".to_owned()
                },
            ]
        );
        assert!(summaries(&[]).is_empty());
    }

    /// The compaction design rests on this: one summarize edit over the old
    /// messages and the new ones leaves a single summary in the view.
    #[test]
    fn a_summary_over_the_old_and_the_new_messages_is_the_only_one_shown() {
        let merged = view(vec![
            ContextEdit::summarize(vec![id(1), id(2)], "first"),
            ContextEdit::summarize(vec![id(1), id(2), id(3)], "merged"),
        ]);
        assert_eq!(merged, ["[summary of earlier context]\nmerged", "a2"]);
    }

    /// A message pinned after it was summarized keeps the summary it was already
    /// under: the merge leaves a pinned message out of its ids, so the old summary
    /// is still shown for it beside the new one.
    #[test]
    fn a_message_pinned_under_an_old_summary_stays_under_it_when_the_rest_is_merged() {
        let merged = view(vec![
            ContextEdit::summarize(vec![id(1), id(2)], "first"),
            ContextEdit::pin(vec![id(2)]),
            ContextEdit::summarize(vec![id(1), id(2), id(3)], "merged"),
        ]);
        assert_eq!(
            merged,
            [
                "[summary of earlier context]\nmerged",
                "[summary of earlier context]\nfirst",
                "a2"
            ]
        );
    }

    #[test]
    fn pins_are_read_in_log_order() {
        let edits = vec![
            ContextEdit::pin(vec![id(1), id(2)]),
            ContextEdit::unpin(vec![id(1)]),
        ];
        assert_eq!(pinned_ids(&edits), [id(2)].into_iter().collect());
    }

    #[test]
    fn an_edit_naming_a_held_message_passes_the_check() {
        let known = [id(1), id(2)];
        assert!(
            ContextEdit::drop_messages(vec![id(1)])
                .check(&known)
                .is_ok()
        );
        assert!(
            ContextEdit::summarize(vec![id(1), id(2)], "so far")
                .check(&known)
                .is_ok()
        );
    }

    #[test]
    fn an_edit_naming_an_unknown_message_is_refused_by_name() {
        let error = ContextEdit::pin(vec![id(1), id(7)])
            .check(&[id(1)])
            .unwrap_err();
        assert!(error.to_string().contains("msg_7"), "{error}");
    }

    #[test]
    fn an_edit_naming_nothing_is_refused() {
        assert!(ContextEdit::drop_messages(vec![]).check(&[id(1)]).is_err());
    }

    #[test]
    fn a_blank_summary_is_refused() {
        let error = ContextEdit::summarize(vec![id(1)], "  \n")
            .check(&[id(1)])
            .unwrap_err();
        assert!(error.to_string().contains("text"), "{error}");
    }

    /// A context nothing rejected reads as it always did.
    #[test]
    fn a_context_is_not_rejected_for_length_until_a_reply_says_so() {
        assert!(!ContextInfo::default().rejected_for_length);
        let rejected = ContextInfo {
            rejected_for_length: true,
            ..ContextInfo::default()
        };
        assert!(rejected.rejected_for_length);
        assert_ne!(rejected, ContextInfo::default());
    }
}
