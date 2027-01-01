//! A session that was moved to a worktree for its first message: that message was typed in
//! the checkout it came from, and every later one in the worktree.

use std::sync::Arc;

use servo_agent_core::FirstNames;
use servo_agent_plugin_sdk::Event;
use tokio::sync::Notify;

use super::names::{Workspace, block, warnings};
use super::skills::{Does, naming, with};
use super::{Disk, Key, messages, says};

/// The checkout a message was typed in, and a session in a worktree made for it.
struct Moved {
    checkout: Workspace,
    worktree: Workspace,
}

impl Moved {
    fn new() -> Self {
        let (checkout, worktree) = (Workspace::new(), Workspace::new());
        checkout.write("a.txt", "alpha, not committed");
        checkout.write("new.txt", "untracked");
        Self { checkout, worktree }
    }

    fn disk(&self) -> Disk {
        let (typed_in, _) = with(Disk::default(), &[("local", Does::Loads)]);
        let first = FirstNames {
            session: "sess_checkout".into(),
            folder: self.checkout.0.clone(),
            protected: vec![self.checkout.0.join("b.txt")],
            commands: typed_in.commands,
        };
        let (disk, _) = with(self.worktree.disk(), &[("review", Does::Loads)]);
        Disk {
            first: Some(first),
            ..disk
        }
    }
}

/// The messages the model read, by `log`.
fn read(log: &[Event]) -> Vec<String> {
    let read = |line: &String| Some(line.split_once(" read: ")?.1.to_owned());
    messages(log).iter().filter_map(read).collect()
}

#[tokio::test]
async fn the_first_message_is_read_where_it_was_typed() {
    let moved = Moved::new();
    let open = moved.disk().open(Vec::new(), [says("one"), says("two")]);
    open.send(naming("a /local look at @a.txt and @new.txt"))
        .await;
    open.idle().await;
    open.send(naming("a /review of @a.txt and @new.txt")).await;
    open.idle().await;
    let log = open.stop().await;
    let first = format!(
        "<local>\n\nARGUMENTS: a /local look at @a.txt and @new.txt{}{}",
        block("a.txt", "alpha, not committed"),
        block("new.txt", "untracked")
    );
    let second = format!(
        "<review>\n\nARGUMENTS: a /review of @a.txt and @new.txt{}",
        block("a.txt", "alpha")
    );
    assert_eq!(read(&log), [first, second]);
    let [(_, said)] = &warnings(&log)[..] else {
        panic!("one name is not in the worktree");
    };
    assert!(said.starts_with("@new.txt was sent as typed"), "{said}");
}

/// The sandbox of the checkout kept other files than the one of the worktree does.
#[tokio::test]
async fn the_first_message_reads_nothing_its_own_sandbox_protects() {
    let moved = Moved::new();
    let open = moved.disk().open(Vec::new(), [says("one"), says("two")]);
    open.send(naming("see @b.txt")).await;
    open.idle().await;
    open.send(naming("see @b.txt")).await;
    open.idle().await;
    let log = open.stop().await;
    let second = format!("see @b.txt{}", block("b.txt", "beta"));
    assert_eq!(read(&log), ["see @b.txt".to_owned(), second]);
    assert_eq!(warnings(&log).len(), 1);
}

/// What was sent while the first message waits was typed in the worktree.
#[tokio::test]
async fn a_first_message_that_waits_is_read_where_it_was_typed() {
    let moved = Moved::new();
    let open = moved.disk().open(Vec::new(), [says("one"), says("two")]);
    let given = Arc::new(Notify::new());
    open.model.next_key(Key::Arrives(Arc::clone(&given)));
    let goes_on = async {
        open.model.asked_for_key.notified().await;
        open.send(naming("then @a.txt")).await;
        given.notify_one();
    };
    tokio::join!(open.send(naming("see @a.txt")), goes_on);
    open.idle().await;
    let first = format!("see @a.txt{}", block("a.txt", "alpha, not committed"));
    let second = format!("then @a.txt{}", block("a.txt", "alpha"));
    assert_eq!(read(&open.stop().await), [first, second]);
}

/// Its sender has it still, and sends it again as the first.
#[tokio::test]
async fn a_first_message_that_was_refused_is_still_the_first() {
    let moved = Moved::new();
    let open = moved.disk().open(Vec::new(), [says("one")]);
    let refused = open.session.send(naming("a /review of @a.txt")).await;
    let refused = refused.expect_err("the checkout has no such skill");
    assert_eq!(refused.message(), "there is no /review skill");
    open.send(naming("see @a.txt")).await;
    open.idle().await;
    let read_there = format!("see @a.txt{}", block("a.txt", "alpha, not committed"));
    assert_eq!(read(&open.stop().await), [read_there]);
}

/// The session was moved for the command, so every message was typed in the worktree.
#[tokio::test]
async fn a_message_after_a_command_of_the_person_is_read_in_the_worktree() {
    let moved = Moved::new();
    let open = moved.disk().open(Vec::new(), [says("one")]);
    let ran = open.session.run_shell("true").await;
    ran.expect("it runs");
    open.send(naming("see @a.txt")).await;
    open.idle().await;
    let here = format!("see @a.txt{}", block("a.txt", "alpha"));
    assert_eq!(read(&open.stop().await), [here]);
}
