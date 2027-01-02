use super::*;
use crate::protocol::{CallId, ToolCall};

fn id(n: u32) -> MsgId {
    MsgId::from(format!("msg_{n}"))
}

fn call(call_id: &str) -> ToolCall {
    ToolCall::new(CallId::from(call_id), "bash".to_owned(), "{}".to_owned())
}

fn tool(call_id: &str, text: &str) -> Message {
    Message::tool_text(CallId::from(call_id), text.to_owned())
}

fn assistant(text: &str, calls: Vec<ToolCall>) -> Message {
    Message::assistant_blocks(
        std::iter::once(crate::AssistantBlock::text(text))
            .chain(calls.into_iter().map(crate::AssistantBlock::tool_call))
            .collect(),
    )
}

/// q1, a1 (calls c1) with its result, q2, a2. A result has no id.
fn snapshot(edits: Vec<ContextEdit>) -> SessionSnapshot {
    let mut snapshot = SessionSnapshot::default();
    snapshot.messages = vec![
        Message::user("q1"),
        assistant("a1", vec![call("c1")]),
        tool("c1", "r1"),
        Message::user("q2"),
        assistant("a2", Vec::new()),
    ];
    snapshot.ids = vec![Some(id(1)), Some(id(2)), None, Some(id(3)), Some(id(4))];
    snapshot.edits = edits;
    snapshot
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
    let mut edit = ContextEdit::summarize(vec![id(1)], "");
    edit.text = None;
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
    let mut rejected = ContextInfo::default();
    rejected.rejected_for_length = true;
    assert!(rejected.rejected_for_length);
    assert_ne!(rejected, ContextInfo::default());
}

#[test]
fn only_the_plugin_withdraws_its_pin() {
    let says = "has the plan";
    let pin = ContextEdit::pin_for("plan", vec![id(1)], says);
    let by_the_model = vec![
        pin.clone(),
        ContextEdit::pin(vec![id(1)]),
        ContextEdit::unpin(vec![id(1)]),
    ];
    assert_eq!(
        plugin_pins(&by_the_model),
        [(id(1), "plan".to_owned(), says.to_owned())]
    );
    assert_eq!(pinned_ids(&by_the_model), [id(1)].into_iter().collect());

    let release = ContextEdit::release_for("plan");
    release.check(&[]).unwrap();
    let withdrawn = [pin, ContextEdit::pin(vec![id(2)]), release];
    assert!(plugin_pins(&withdrawn).is_empty());
    assert_eq!(pinned_ids(&withdrawn), [id(2)].into_iter().collect());
}

#[test]
fn what_commands_printed_is_counted_while_it_is_held() {
    let printed = |id: &str, bytes| {
        crate::protocol::ContextEntry::new(id, "assistant", 900).with_output_bytes(bytes)
    };
    let info = ContextInfo::default().with_entries(vec![printed("m1", 400), printed("m2", 80)]);
    assert_eq!(output_tokens(&info), (0, 120));
    let dropped = ContextEdit::new(ContextOp::Drop, vec![MsgId::new("m1")], None);
    assert_eq!(output_tokens(&info.with_edits(vec![dropped])), (0, 20));
    let of_mcp = ContextInfo::default().with_entries(vec![printed("m1", 400).with_mcp_bytes(300)]);
    assert_eq!(output_tokens(&of_mcp), (75, 25));
}
