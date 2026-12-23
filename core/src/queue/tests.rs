use std::io;

use servo_agent_sdk::{Attachment, Event, EventPayload, EventSink};

use super::*;

/// Keeps every list the board told.
#[derive(Default)]
struct Heard(Mutex<Vec<Vec<QueuedInput>>>);

impl EventSink for Heard {
    fn write(&self, event: Event) -> io::Result<()> {
        if let EventPayload::Transient(TransientPayload::QueueChanged { queue }) = event.payload {
            self.0.lock().unwrap().push(queue);
        }
        Ok(())
    }
}

fn board() -> (Board, Arc<Heard>) {
    let heard = Arc::new(Heard::default());
    let emitter = Emitter::new(Arc::clone(&heard) as Arc<dyn EventSink>);
    let board = Board::telling(emitter, |text| text.replace("hunter2", "[redacted]"));
    (board, heard)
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
    board.queued(board.describe(&"later".into()), turn(2));
    board.steered(board.describe(&"now".into()), turn(1));
    assert_eq!(last(&heard), [">now@turn_1", "later@turn_2"]);
}

#[test]
fn a_listed_message_is_redacted_and_names_its_files() {
    let (board, heard) = board();
    let input = Input::new("use hunter2").with_attachments(vec![Attachment::new("a.png", vec![1])]);
    board.queued(board.describe(&input), turn(2));
    let told = heard.0.lock().unwrap().last().unwrap()[0].clone();
    assert_eq!(told.text, "use [redacted]");
    assert_eq!(told.attachments, ["a.png"]);
}

#[test]
fn a_message_the_turn_never_read_goes_ahead_under_the_same_name() {
    let (board, heard) = board();
    board.queued(board.describe(&"later".into()), turn(2));
    let (first, second) = (board.describe(&"one".into()), board.describe(&"two".into()));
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
    let one = board.describe(&"one".into());
    let id = one.id.clone();
    board.queued(one, turn(2));
    board.queued(board.describe(&"two".into()), turn(3));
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
    board.queued(board.describe(&"one".into()), turn(2));
    board.clear();
    board.clear();
    let told = heard.0.lock().unwrap();
    assert_eq!(told.len(), 2);
    assert!(told[1].is_empty());
}
