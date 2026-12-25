use servo_agent_sdk::{Delivery, QueueId, QueuedInput, TurnId, UnsentInput};

use super::{Queue, Ticket};
use crate::held::Line;

fn line(text: &str) -> Line {
    Line::plain(text.to_owned())
}

fn turn(id: &str) -> TurnId {
    TurnId::new(id)
}

/// The message `id` that waits for `reads`, as the session lists it.
fn waits(id: &str, reads: &str, text: &str) -> QueuedInput {
    QueuedInput::new(QueueId::new(id), turn(reads), text)
}

fn steers(id: &str, reads: &str, text: &str) -> QueuedInput {
    waits(id, reads, text).with_steering(true)
}

fn given_back(here: &mut Queue, ticket: Ticket) -> Option<Line> {
    here.taken_back(ticket).map(|returned| returned.line)
}

/// A queue as the session lists it, with nothing sent from here.
fn listing(queue: Vec<QueuedInput>) -> Queue {
    let mut here = Queue::default();
    here.listed(queue);
    here
}

#[test]
fn what_the_session_lists_is_what_waits() {
    let mut here = listing(vec![
        steers("queue_3", "t1", "use tabs"),
        waits("queue_1", "t2", "one"),
        waits("queue_2", "t3", "two"),
    ]);
    assert_eq!(here.steering(), ["use tabs"]);
    assert_eq!(here.queued(), ["one", "two"]);
    assert!(here.owes());

    // Another terminal took the first one back, and the turn read the steered one.
    here.listed(vec![waits("queue_2", "t3", "two")]);
    assert!(here.steering().is_empty());
    assert_eq!(here.queued(), ["two"]);

    here.listed(Vec::new());
    assert!(here.queued().is_empty());
    assert!(!here.owes());
}

/// Between `Enter` and the session's own word, and after it, a line is there once.
#[test]
fn a_line_that_was_sent_is_shown_at_once_and_only_once() {
    let mut here = listing(vec![waits("queue_1", "t2", "theirs")]);
    let sent = here.sent(line("mine"), "mine", false);
    assert_eq!(here.queued(), ["theirs", "mine"]);

    let both = vec![
        waits("queue_1", "t2", "theirs"),
        waits("queue_2", "t3", "mine"),
    ];
    here.listed(both);
    assert_eq!(here.queued(), ["theirs", "mine"]);
    here.answered(sent, &Delivery::Queued(turn("t3")), false);
    assert_eq!(here.queued(), ["theirs", "mine"]);

    // What the session read is not brought back by anything that was known here.
    here.listed(Vec::new());
    assert!(here.queued().is_empty());
}

/// An answer can be heard before what the session said ahead of it.
#[test]
fn a_line_that_is_answered_before_it_is_listed_stays_where_it_is() {
    let mut here = Queue::default();
    let sent = here.sent(line("mine"), "mine", false);
    here.answered(sent, &Delivery::Queued(turn("t2")), false);
    assert_eq!(here.queued(), ["mine"]);
    here.listed(vec![waits("queue_1", "t2", "mine")]);
    assert_eq!(here.queued(), ["mine"]);
    here.listed(Vec::new());
    assert!(here.queued().is_empty());
}

/// The list says what the log does, which has no secret in it.
#[test]
fn a_line_with_a_secret_in_it_is_shown_once_as_well() {
    let mut here = Queue::default();
    let sent = here.sent(line("use sk-123 here"), "use sk-123 here", false);
    let listed = waits("queue_1", "t2", "use [redacted] here");
    here.listed(vec![listed]);
    assert_eq!(here.queued(), ["use [redacted] here"]);
    here.answered(sent, &Delivery::Queued(turn("t2")), false);
    assert_eq!(here.queued(), ["use [redacted] here"]);
}

/// What another terminal sends in the same moment is not taken for the line from here.
#[test]
fn a_message_of_another_terminal_does_not_stand_in_for_a_line_from_here() {
    let mut here = Queue::default();
    here.sent(line("mine"), "mine", false);
    here.listed(vec![waits("queue_1", "t2", "theirs")]);
    assert_eq!(here.queued(), ["theirs", "mine"]);

    // Not even when it says the same: the answer tells the two apart.
    let mut here = Queue::default();
    let same = here.sent(line("again"), "again", false);
    here.listed(vec![waits("queue_1", "t2", "again")]);
    assert_eq!(here.queued(), ["again"]);
    here.answered(same, &Delivery::Queued(turn("t3")), false);
    assert_eq!(here.queued(), ["again", "again"]);
    let both = vec![
        waits("queue_1", "t2", "again"),
        waits("queue_2", "t3", "again"),
    ];
    here.listed(both);
    assert_eq!(here.queued(), ["again", "again"]);
}

#[test]
fn a_line_whose_turn_began_does_not_wait_any_more() {
    // The answer came first.
    let mut here = Queue::default();
    let sent = here.sent(line("go"), "go", false);
    here.answered(sent, &Delivery::Queued(turn("t1")), false);
    assert!(here.owes());
    here.begun(&turn("t1"));
    assert!(here.queued().is_empty());
    assert!(!here.owes());

    // The turn began first.
    let sent = here.sent(line("go on"), "go on", false);
    here.begun(&turn("t2"));
    assert!(here.queued().is_empty());
    here.answered(sent, &Delivery::Queued(turn("t2")), true);
    assert!(here.queued().is_empty());
}

/// A turn that something else began, such as the end of a job, is not the line's.
#[test]
fn a_line_still_waits_when_the_turn_that_began_was_not_its_own() {
    let mut here = Queue::default();
    let sent = here.sent(line("go"), "go", false);
    here.begun(&turn("t1"));
    here.answered(sent, &Delivery::Queued(turn("t2")), false);
    assert_eq!(here.queued(), ["go"]);

    // Nor is that of a message which had been listed.
    let mut here = listing(vec![waits("queue_1", "t2", "theirs")]);
    here.sent(line("mine"), "mine", false);
    here.listed(Vec::new());
    here.begun(&turn("t2"));
    assert_eq!(here.queued(), ["mine"]);
}

#[test]
fn a_line_the_session_did_not_take_is_given_back_as_it_was_typed() {
    let mut here = listing(vec![waits("queue_1", "t2", "theirs")]);
    let sent = here.sent(line("mine"), "mine", false);
    assert_eq!(given_back(&mut here, sent), Some(line("mine")));
    assert_eq!(here.queued(), ["theirs"]);
    assert_eq!(given_back(&mut here, sent), None, "it is given back once");
}

/// Steered lines are listed for the turn that runs, whichever terminal they are from.
#[test]
fn a_steered_line_is_shown_once_in_its_own_section() {
    let mut here = Queue::default();
    let sent = here.steered(line("use tabs"));
    assert_eq!(here.steering(), ["use tabs"]);
    assert!(here.queued().is_empty());
    let listed = vec![
        steers("queue_1", "t1", "theirs"),
        steers("queue_2", "t1", "use tabs"),
    ];
    here.listed(listed);
    assert_eq!(here.steering(), ["theirs", "use tabs"]);
    here.answered(sent, &Delivery::Steered(turn("t1")), false);
    assert_eq!(here.steering(), ["theirs", "use tabs"]);

    // One that came too late for the turn waits for its own.
    let late = here.steered(line("too late"));
    here.answered(late, &Delivery::Queued(turn("t2")), false);
    assert_eq!(here.steering(), ["theirs", "use tabs"]);
    assert_eq!(here.queued(), ["too late"]);
}

/// The session queues what a turn did not read once its last hooks have run, and the turn
/// is over on screen before that.
#[test]
fn what_a_turn_that_is_over_did_not_read_is_next() {
    let mut here = listing(vec![
        steers("queue_2", "t1", "unread"),
        waits("queue_1", "t2", "one"),
    ]);
    here.over(&turn("t1"));
    assert!(here.steering().is_empty());
    assert_eq!(here.queued(), ["unread", "one"]);
    let requeued = vec![
        waits("queue_2", "t3", "unread"),
        waits("queue_1", "t2", "one"),
    ];
    here.listed(requeued);
    assert_eq!(here.queued(), ["unread", "one"]);
}

/// What a command sends for the person can be far longer than the line that ran it.
#[test]
fn a_message_that_a_command_sent_is_shown_as_the_line_that_ran_it() {
    let skill = "<skill name=\"review\">\nRead the diff.\n</skill>\n\nARGUMENTS: the diff";
    let mut here = Queue::default();
    here.sent(line("/pick the diff"), skill, false);
    assert_eq!(here.queued(), ["/pick the diff"]);
    here.listed(vec![waits("queue_1", "t2", skill)]);
    assert_eq!(here.queued(), ["/pick the diff"]);

    // Another terminal does not know that line, and makes it out from the message.
    let there = listing(vec![waits("queue_1", "t2", skill)]);
    assert_eq!(there.queued(), ["/review the diff"]);
    let bare = "<skill name=\"review\">\nRead the diff.\n</skill>";
    let there = listing(vec![waits("queue_1", "t2", bare)]);
    assert_eq!(there.queued(), ["/review"]);
}

#[test]
fn a_message_is_shown_with_nothing_in_it_that_a_terminal_acts_on() {
    let there = listing(vec![waits("queue_1", "t2", "clear \u{1b}[2J this")]);
    let queued = there.queued();
    assert!(!queued[0].contains('\u{1b}'), "{queued:?}");
    let files = vec!["a.png".to_owned(), "b.png".to_owned()];
    let there = listing(vec![waits("queue_1", "t2", " ").with_attachments(files)]);
    assert_eq!(there.queued(), ["a.png, b.png"]);
}

#[test]
fn a_message_that_was_withdrawn_is_gone_before_the_list_says_so() {
    let mut here = listing(vec![waits("queue_1", "t2", "one")]);
    assert!(here.owes());
    here.withdrawn(&QueueId::new("queue_1"));
    assert!(here.queued().is_empty());
    assert!(!here.owes());
    here.withdrawn(&QueueId::new("queue_9"));
}

/// A send that is on its way when the session is found to be at rest is not owed a turn,
/// unless the session says that it is.
#[test]
fn a_line_that_was_given_up_shows_again_only_when_the_session_still_has_it() {
    let mut here = Queue::default();
    let sent = here.sent(line("mine"), "mine", false);
    here.give_up();
    assert!(here.queued().is_empty());
    here.answered(sent, &Delivery::Queued(turn("t2")), false);
    assert_eq!(here.queued(), ["mine"]);
    here.give_up();
    here.begun(&turn("t2"));
    assert!(!here.owes());

    let sent = here.sent(line("mine"), "mine", false);
    here.give_up();
    assert_eq!(given_back(&mut here, sent), Some(line("mine")));

    // What the session lists is its own to give up.
    let mut there = listing(vec![waits("queue_1", "t2", "theirs")]);
    there.give_up();
    assert_eq!(there.queued(), ["theirs"]);
}

/// A session that lists nothing still says when a turn read a line, or a hook refused it.
#[test]
fn a_steered_line_that_is_not_listed_goes_as_the_turn_reads_it() {
    let mut here = Queue::default();
    let [first, second, other] = ["first", "second", "other"].map(|text| here.steered(line(text)));
    here.answered(first, &Delivery::Steered(turn("t1")), true);
    here.answered(second, &Delivery::Steered(turn("t1")), true);
    here.answered(other, &Delivery::Steered(turn("t2")), true);
    here.read(&turn("t1"), "second");
    assert_eq!(here.steering(), ["first", "other"]);
    here.read(&turn("t1"), "what a hook made of it");
    assert_eq!(here.steering(), ["other"]);
    here.read(&turn("t1"), "somebody else's");
    assert_eq!(here.steering(), ["other"]);
    here.refused(&turn("t2"));
    assert!(here.steering().is_empty());
}

/// It left the list before the session says what was wrong with it.
#[test]
fn what_a_refused_message_said_is_known_until_the_reason_is_told() {
    let mut here = listing(vec![waits("queue_1", "t2", "run /fix now")]);
    here.listed(Vec::new());
    here.withdrawn(&QueueId::new("queue_1"));
    assert_eq!(here.taken_off(None).as_deref(), Some("run /fix now"));
    assert_eq!(here.taken_off(None), None, "it is told once");

    // An idle session lists none, so it is the one that waits for it.
    here.sent(line("run /fix"), "run /fix", false);
    assert_eq!(here.taken_off(None).as_deref(), Some("run /fix"));
    let steered = here.steered(line("use /fix"));
    here.answered(steered, &Delivery::Steered(turn("t1")), true);
    assert_eq!(
        here.taken_off(Some(&turn("t1"))).as_deref(),
        Some("use /fix")
    );
}

/// Nothing sends one but a person, so no turn is owed for it.
#[test]
fn what_was_not_sent_is_listed_by_itself_and_is_not_owed_a_turn() {
    let left = |id: &str, text: &str| UnsentInput::new(QueueId::new(id), text);
    let mut here = Queue::default();
    here.left_unsent(vec![
        left("queue_1", "left over"),
        left("queue_2", "\u{1b}[2J").with_attachments(vec!["a.png".to_owned()]),
        left(
            "queue_3",
            "<skill name=\"fix\">\nbody\n</skill>\n\nARGUMENTS: 12",
        ),
    ]);
    let unsent = here.unsent(None);
    assert_eq!((unsent[0], unsent[2]), ("left over", "/fix 12"));
    assert!(!unsent[1].contains('\u{1b}'));
    assert!(here.queued().is_empty());
    assert!(!here.owes());

    // Somebody sent the first one and dropped the second.
    here.listed(vec![waits("queue_1", "t1", "left over")]);
    here.left_unsent(vec![left("queue_3", "later")]);
    assert_eq!(here.queued(), ["left over"]);
    assert_eq!(here.unsent(None), ["later"]);
    here.withdrawn(&QueueId::new("queue_3"));
    assert!(here.unsent(None).is_empty());
}

/// It is queued from the frame of the `Enter`, and is what it was when the session does not
/// take it.
#[test]
fn an_unsent_message_that_is_sent_is_shown_once() {
    let mut here = Queue::default();
    here.left_unsent(vec![UnsentInput::new(QueueId::new("queue_1"), "left over")]);
    let send = |here: &mut Queue| {
        here.sent_after_all(QueueId::new("queue_1"), line("left over"), "left over")
    };
    let ticket = send(&mut here);
    assert_eq!(
        (here.unsent(None), here.queued()),
        (vec![], vec!["left over"])
    );
    here.taken_back(ticket);
    assert_eq!(
        (here.unsent(None), here.queued()),
        (vec!["left over"], vec![])
    );

    // The list can still have it as unsent when the answer comes.
    let ticket = send(&mut here);
    here.answered(ticket, &Delivery::Queued(turn("t2")), false);
    assert_eq!(
        (here.unsent(None), here.queued()),
        (vec![], vec!["left over"])
    );
    here.listed(vec![waits("queue_1", "t2", "left over")]);
    here.left_unsent(Vec::new());
    assert_eq!(
        (here.unsent(None), here.queued()),
        (vec![], vec!["left over"])
    );
}
