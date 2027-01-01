use std::io;

use servo_agent_plugin_sdk::{BlobRef, Event, EventPayload, EventSink, Input, TurnReason};

use super::*;

/// Keeps every list the board told, and every record it wrote.
#[derive(Default)]
struct Heard(Mutex<Vec<Vec<QueuedInput>>>, Mutex<Vec<Event>>);

impl EventSink for Heard {
    fn write(&self, event: Event) -> io::Result<()> {
        if let EventPayload::Transient(TransientPayload::QueueChanged { queue, .. }) =
            &event.payload
        {
            self.0.lock().unwrap().push(queue.clone());
        } else {
            self.1.lock().unwrap().push(event);
        }
        Ok(())
    }
}

fn one(name: Range<usize>) -> Vec<Range<usize>> {
    vec![name]
}

fn board() -> (Board, Arc<Heard>) {
    board_by(|text| text.replace("hunter2", "[redacted]"))
}

fn board_by(redact: fn(&str) -> String) -> (Board, Arc<Heard>) {
    let heard = Arc::new(Heard::default());
    let emitter = Emitter::new(Arc::clone(&heard) as Arc<dyn EventSink>);
    (Board::telling(emitter, redact, || {}), heard)
}

fn said(text: &str) -> Accepted {
    Accepted::plain(Input::new(text))
}

fn turn(n: u32) -> TurnId {
    TurnId::new(format!("turn_{n}"))
}

/// The last list told, as `text@turn`, with `>` on a steered message.
fn last(heard: &Heard) -> Vec<String> {
    heard
        .0
        .lock()
        .unwrap()
        .last()
        .expect("a list was told")
        .iter()
        .map(|waits| {
            let mark = if waits.steering { ">" } else { "" };
            format!("{mark}{}@{}", waits.text, waits.turn_id)
        })
        .collect()
}

#[test]
fn what_was_steered_is_listed_before_what_was_queued() {
    let (board, heard) = board();
    board.queued(board.describe(&said("later")), turn(2));
    board.steered(board.describe(&said("now")), turn(1));
    assert_eq!(last(&heard), [">now@turn_1", "later@turn_2"]);
}

#[test]
fn a_listed_message_is_redacted_and_names_its_files() {
    let (board, heard) = board();
    let file = ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new("sha256:ab"),
        name: Some("a.png".to_owned()),
    };
    let message = Accepted {
        files: vec![file],
        ..said("use hunter2")
    };
    board.queued(board.describe(&message), turn(2));
    let told = heard.0.lock().unwrap().last().unwrap()[0].clone();
    assert_eq!(told.text, "use [redacted]");
    assert_eq!(told.attachments, ["a.png"]);
}

#[test]
fn a_message_the_turn_never_read_goes_ahead_under_the_same_name() {
    let (board, heard) = board();
    board.queued(board.describe(&said("later")), turn(2));
    let (first, second) = (board.describe(&said("one")), board.describe(&said("two")));
    let names = [first.id.clone(), second.id.clone()];
    board.steered(first, turn(1));
    board.steered(second, turn(1));
    let [one, two] = names.clone();
    board.requeued(vec![(one, turn(3)), (two, turn(4))]);
    assert_eq!(last(&heard), ["one@turn_3", "two@turn_4", "later@turn_2"]);
    let told = heard.0.lock().unwrap().last().unwrap().clone();
    assert_eq!([told[0].id.clone(), told[1].id.clone()], names);
}

#[test]
fn a_settled_message_leaves_the_list() {
    let (board, heard) = board();
    let one = board.describe(&said("one"));
    let id = one.id.clone();
    board.queued(one, turn(2));
    board.queued(board.describe(&said("two")), turn(3));
    board.settled(&id);
    assert_eq!(last(&heard), ["two@turn_3"]);
}

#[test]
fn a_change_that_changes_nothing_is_not_told() {
    let (board, heard) = board();
    board.settled(&QueueId::new("queue_9"));
    board.requeued(Vec::new());
    board.clear();
    assert!(heard.0.lock().unwrap().is_empty());
}

#[test]
fn an_ending_empties_the_list_once() {
    let (board, heard) = board();
    board.queued(board.describe(&said("one")), turn(2));
    board.clear();
    board.clear();
    let told = heard.0.lock().unwrap();
    assert_eq!(told.len(), 2);
    assert!(told[1].is_empty());
}

#[test]
fn a_recorded_message_holds_no_secret() {
    let (board, heard) = board();
    let message = board.describe(&said("use hunter2"));
    board
        .record(&message, false, &turn(1))
        .expect("it is written");
    let log = serde_json::to_string(&*heard.1.lock().unwrap()).unwrap();
    assert!(log.contains("use [redacted]"), "{log}");
    assert!(!log.contains("hunter2"), "{log}");
}

/// Its name is one line wherever it is shown, so nothing in it says that a secret was
/// taken out.
#[test]
fn a_name_that_held_a_secret_stays_one_line() {
    let (board, heard) = board_by(|text| {
        let hidden = text.replace("hunter2", "[redacted]");
        match hidden == text {
            true => hidden,
            false => format!("{hidden}\n[redacted 1 secret(s)]"),
        }
    });
    let input = Input::new("it crashes").with_from(Some("hunter2/app#7".to_owned()));
    let message = board.describe(&Accepted::plain(input));
    assert_eq!(message.from.as_deref(), Some("[redacted]/app#7"));
    board
        .record(&message, false, &turn(1))
        .expect("it is written");
    let log = serde_json::to_string(&*heard.1.lock().unwrap()).unwrap();
    assert!(log.contains("\"from\":\"[redacted]/app#7\""), "{log}");
    assert!(!log.contains("hunter2"), "{log}");
}

/// What a skill's command sends is not what the person typed, also once a restart finds it
/// and sends it: its words would otherwise count as theirs.
#[tokio::test]
async fn a_message_that_waits_keeps_what_its_owner_typed() {
    let (board, heard) = board_by(|text| text.replace("hunter2", "[redacted]"));
    let input = Input::new("Run the release steps.").typed_as("/ship with hunter2");
    let message = board.describe(&Accepted::plain(input));
    board
        .record(&message, false, &turn(1))
        .expect("it is written");
    let log = heard.1.lock().unwrap().clone();
    let left = Left::by(&log).messages.remove(0);
    let again = left.reread(None).await.expect("it can be sent");
    assert_eq!(again.text, "Run the release steps.");
    assert_eq!(again.typed.as_deref(), Some("/ship with [redacted]"));
}

/// The list and the log say where the names are in what they show, which the redaction
/// may have moved.
#[test]
fn a_message_that_waits_says_where_its_names_are() {
    let (board, heard) = board();
    let sent = |text: &str| {
        let at = text.find("@a.rs").expect("a name");
        let input = Input::new(text).with_expand(one(at..at + 5));
        board.describe(&Accepted::plain(input))
    };
    let (plain, secret) = (sent("see @a.rs"), sent("hunter2 @a.rs"));
    board
        .record(&plain, false, &turn(1))
        .expect("it is written");
    board
        .record(&secret, false, &turn(2))
        .expect("it is written");
    board.queued(plain, turn(2));
    board.queued(secret, turn(3));
    let told = heard.0.lock().unwrap().last().unwrap().clone();
    let listed: Vec<_> = told.into_iter().map(|waits| waits.expand).collect();
    assert_eq!(listed, [one(4..9), one(11..16)]);
    let log = heard.1.lock().unwrap().clone();
    let left = Left::by(&log).messages;
    let unsent: Vec<_> = left.iter().map(|left| left.unsent().expand).collect();
    assert_eq!(unsent, listed, "a restart finds them there");
}

/// What was typed by hand goes with the message, moved as the redaction moved it.
#[tokio::test]
async fn a_message_that_waits_says_what_of_it_was_typed_by_hand() {
    let (board, heard) = board();
    let input = Input::new("hunter2 is pasted, use pnpm").with_keyed(one(19..27));
    let described = board.describe(&Accepted::plain(input));
    board
        .record(&described, false, &turn(1))
        .expect("it is written");
    let mut log = heard.1.lock().unwrap().clone();
    let EventPayload::MessageQueued { text, keyed, .. } = &mut log[0].payload else {
        panic!("a message was queued");
    };
    assert_eq!(&text[keyed[0].clone()], "use pnpm");
    let kept = keyed.clone();
    keyed.push(0..900);
    let left = Left::by(&log).messages.remove(0);
    let again = left.reread(None).await.expect("it can be sent");
    assert_eq!(again.keyed, kept, "and one that does not fit is dropped");
}

#[tokio::test]
async fn a_message_that_was_not_sent_still_has_what_is_beside_it() {
    let mut log = log(&["queue_1: make it blue"]);
    let EventPayload::MessageQueued { beside, .. } = &mut log[0].payload else {
        panic!("a message was queued");
    };
    beside.push(OutsideText::new("page", "a button"));
    let left = Left::by(&log).messages.remove(0);
    let input = left.reread(None).await.expect("it has no files");
    assert_eq!(input.beside, [OutsideText::new("page", "a button")]);
}

/// A log is a file, so what it says of a text is not taken for granted.
#[test]
fn a_range_in_a_log_that_holds_no_name_is_dropped() {
    let mut log = log(&["queue_1: see @a.rs"]);
    let EventPayload::MessageQueued { expand, .. } = &mut log[0].payload else {
        panic!("a message was queued");
    };
    expand.extend([0..3, 4..9, 90..99]);
    assert_eq!(Left::by(&log).messages[0].unsent().expand, one(4..9));
}

/// The queue's records in order: `id: text` for one that waits, `>` before one that was
/// steered and `^` before one sent to the front, `id` for one that was read or taken back,
/// and nothing for the end of a turn.
fn log(records: &[&str]) -> Vec<Event> {
    let of = |record: &&str| {
        if record.is_empty() {
            return CommittedPayload::TurnFinished {
                turn_id: turn(1),
                reason: TurnReason::Completed,
                stopped_by: None,
            };
        }
        let Some((id, text)) = record.split_once(": ") else {
            return CommittedPayload::MessageWithdrawn {
                queue_id: QueueId::new(*record),
                why: Withdrawal::Taken,
            };
        };
        CommittedPayload::MessageQueued {
            keyed: Vec::new(),
            reader: None,
            typed: None,
            queue_id: QueueId::new(id),
            text: text.trim_start_matches(['>', '^']).to_owned(),
            attachments: Vec::new(),
            expand: Vec::new(),
            excerpts: Vec::new(),
            beside: Vec::new(),
            steering: text.starts_with('>'),
            front: text.starts_with('^'),
            from: None,
        }
    };
    let records = records.iter().map(of).enumerate();
    records
        .map(|(at, payload)| Event::committed(at as u64 + 1, "", payload))
        .collect()
}

fn left(records: &[&str]) -> (u64, Vec<String>) {
    let left = Left::by(&log(records));
    let messages = left.messages.into_iter().map(|message| message.text);
    (left.named, messages.collect())
}

#[test]
fn what_a_log_leaves_is_in_the_order_it_would_have_been_read() {
    let (named, waiting) = left(&[
        "queue_1: third",
        "queue_2: >first",
        "queue_3: ^second",
        "queue_4: fourth",
    ]);
    assert_eq!(waiting, ["first", "second", "third", "fourth"]);
    assert_eq!(named, 4);
}

/// Two turns that each left a steered message unread: the later turn's goes ahead.
#[test]
fn what_a_turn_left_unread_waits_behind_what_the_next_one_was_told() {
    let (_, waiting) = left(&["queue_1: >old", "", "queue_2: >new", "queue_3: last"]);
    assert_eq!(waiting, ["new", "old", "last"]);
}

#[test]
fn a_message_queued_again_waits_once_at_its_new_place() {
    let (named, waiting) = left(&["queue_1: one", "queue_2: two", "queue_1: one"]);
    assert_eq!(waiting, ["two", "one"]);
    assert_eq!(named, 2);
}

#[test]
fn a_name_that_left_the_queue_is_not_given_again() {
    let (named, waiting) = left(&["queue_1: one", "queue_7: seven", "queue_7", "queue_1"]);
    assert_eq!(waiting, Vec::<String>::new());
    assert_eq!(named, 7);
}

/// A log is a file, so a record in it may name a message as nothing here would.
#[test]
fn a_name_without_a_number_waits_as_any_other() {
    let (named, waiting) = left(&["queue_1: one", "mine: other", "nobody"]);
    assert_eq!(waiting, ["one", "other"]);
    assert_eq!(named, 1);
}

/// Its limits hold for as long as it can still be sent, whatever the owner writes meanwhile.
#[test]
fn a_message_of_a_session_that_was_not_sent_still_counts_as_one_to_read() {
    let waits = |from: &str| {
        let mut events = log(&["queue_1: push it"]);
        if let EventPayload::MessageQueued { from: sender, .. } = &mut events[0].payload {
            *sender = Some(from.to_owned());
        }
        let (board, _) = board();
        board.restore(Left::by(&events));
        let waited = board.has_one_of_a_session();
        board.withdraw_unsent(&QueueId::new("queue_1"), Withdrawal::Dropped);
        assert!(!board.has_one_of_a_session());
        waited
    };
    assert!(waits("session:01K3TA"));
    assert!(!waits("script"));
}
