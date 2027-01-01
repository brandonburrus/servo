use servo_agent_plugin_sdk::ContextEdit;

use super::*;
use crate::compact::tests::ids;
use crate::fake::{conversation, entry};

#[test]
fn the_last_turn_begins_at_the_message_that_opened_it() {
    let mut info = conversation();
    assert_eq!(last_turn(&info), Some(4));
    info.entries[4].steered = true;
    assert_eq!(last_turn(&info), Some(2), "a steered message opens nothing");
    info.entries[4] = entry("msg_5", "developer", 10);
    assert_eq!(last_turn(&info), Some(4), "a wake does");
    info.entries[4] = entry("msg_5", "outside", 10);
    assert_eq!(last_turn(&info), Some(4), "text from elsewhere does");
    assert_eq!(last_turn(&ContextInfo::default()), None);
}

#[test]
fn what_is_shown_counts_summaries_and_not_what_they_replaced() {
    let mut info = conversation();
    assert_eq!(View::of(&info).unwrap().shown_bytes(), 2_010);
    info.edits = vec![
        ContextEdit::summarize(ids(&["msg_1", "msg_2"]), "0123456789"),
        ContextEdit::drop_messages(ids(&["msg_6"])),
    ];
    assert_eq!(
        View::of(&info).unwrap().shown_bytes(),
        2_010 - 1_000 - 60 + 10
    );
}

#[test]
fn a_count_holds_until_an_edit_it_did_not_see() {
    let mut info = conversation();
    assert_eq!(View::of(&info).unwrap().tokens(), (7_000, true));
    info.edits = vec![ContextEdit::pin(ids(&["msg_1"]))];
    assert_eq!(View::of(&info).unwrap().measured_tokens(), None);
    info.measured_edits = 1;
    assert_eq!(View::of(&info).unwrap().measured_tokens(), Some(7_000));
}

/// The prompt around the messages stays, so only the text that goes is taken off,
/// at the usual estimate or at the count's own density when that is lower.
#[test]
fn what_goes_is_taken_off_the_count_and_the_rest_of_it_stays() {
    let info = conversation();
    let view = View::of(&info).unwrap();
    assert_eq!(view.shown_bytes(), 2010);

    assert_eq!(view.without(7000, 1000), 6750, "four bytes a token");
    assert_eq!(view.without(201, 1000), 101, "ten bytes a token");
    assert_eq!(view.without(7000, 0), 7000, "nothing went");
    assert_eq!(view.without(201, 9000), 0, "never less than nothing");
}
