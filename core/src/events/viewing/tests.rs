use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write as _};

use futures::FutureExt as _;
use serde_json::json;
use servo_agent_plugin_sdk::ViewStream;
use servo_agent_plugin_sdk::view::{Block, BlockId};

use super::*;
use crate::events::{DiscardEvents, EventSink};
use crate::view::tests::{Script, a_session, grow};

fn fanout(capacity: usize) -> Arc<Fanout> {
    let nowhere = Arc::new(DiscardEvents);
    Fanout::new(nowhere.clone(), nowhere, capacity, Vec::new())
}

fn write(fanout: &Fanout, events: &[Event]) {
    for event in events {
        fanout.write(event.clone()).expect("written");
    }
}

/// What a surface shows that keeps to what it is told.
struct Surface {
    blocks: BTreeMap<u64, Block>,
    queue: ViewQueue,
    changes: ViewStream,
    pages: Arc<dyn ViewPages>,
}

impl Surface {
    fn new(fanout: &Arc<Fanout>) -> Self {
        let viewed = fanout.view(1_000);
        let blocks = viewed.moment.page.blocks.into_iter();
        Self {
            blocks: blocks.map(|block| (block.order, block)).collect(),
            queue: viewed.moment.queue,
            changes: viewed.changes,
            pages: viewed.pages,
        }
    }

    /// Take what there is to be told, and say whether more can come.
    fn hears(&mut self) -> bool {
        while let Some(item) = self.changes.next().now_or_never() {
            let Some(item) = item else {
                return false;
            };
            match item.change {
                ViewChange::Block(block) => drop(self.blocks.insert(block.order, *block)),
                ViewChange::Text(text) => {
                    let block = self.blocks.get_mut(&text.id.order());
                    grow(block.expect("it was told of"), text.part, &text.add);
                }
                ViewChange::Removed(it) => drop(self.blocks.remove(&it.id.order())),
                ViewChange::Queue(queue) => self.queue = queue,
                other => panic!("{other:?}"),
            }
        }
        true
    }

    fn shows(&self) -> Vec<Block> {
        self.blocks.values().cloned().collect()
    }
}

#[test]
fn whenever_a_surface_joins_it_shows_the_same() {
    let events = a_session().events;
    let whole = fanout(1_024);
    let mut first = Surface::new(&whole);
    for joins in 0..=events.len() {
        let fanout = fanout(1_024);
        write(&fanout, &events[..joins]);
        let mut late = Surface::new(&fanout);
        // How much a command printed is told with the block, and not with each piece of it.
        let expected = first.pages.page(BlocksFrom::Newest, 1_000);
        assert_eq!(late.shows(), expected.blocks, "after {joins} events");
        write(&fanout, &events[joins..]);
        assert!(late.hears());
        write(&whole, events.get(joins..=joins).unwrap_or_default());
        assert!(first.hears());
        let page = late.pages.page(BlocksFrom::Newest, 1_000);
        assert_eq!(late.shows(), page.blocks, "after {joins} events");
        assert_eq!(late.shows().len(), 11, "{:#?}", late.shows());
    }
}

#[test]
fn a_surface_that_falls_behind_still_ends_with_the_same() {
    let events = a_session().events;
    let whole = fanout(1_024);
    write(&whole, &events);
    let expected = Surface::new(&whole).shows();
    for joins in 0..events.len() {
        for reads in joins..events.len() {
            let fanout = fanout(2);
            write(&fanout, &events[..joins]);
            let mut surface = Surface::new(&fanout);
            write(&fanout, &events[joins..reads]);
            assert!(surface.hears());
            write(&fanout, &events[reads..]);
            assert!(surface.hears());
            assert_eq!(surface.shows(), expected, "joins {joins}, reads {reads}");
        }
    }
}

#[test]
fn what_waits_is_told_and_the_end_comes_after_the_last_change() {
    let mut script = Script::new();
    script.pass(json!({
        "type": "queue.changed", "queue": [{"id": "q1", "turn_id": "t", "text": "first"}],
    }));
    let fanout = fanout(1_024);
    write(&fanout, &script.events);
    let mut surface = Surface::new(&fanout);
    assert_eq!(surface.queue.queue[0].text, "first");
    script.events.clear();
    script.pass(json!({"type": "queue.changed", "queue": []}));
    script.says("first");
    write(&fanout, &script.events);
    fanout.release();
    assert!(!surface.hears(), "it is over");
    assert!(surface.queue.queue.is_empty());
    assert_eq!(surface.shows().len(), 1);
}

/// Without it, whoever sent the message would wait for a turn that never comes.
#[test]
fn a_message_that_was_taken_back_is_named_once() {
    for capacity in [1_024, 2] {
        let mut script = Script::new();
        let fanout = fanout(capacity);
        let mut surface = Surface::new(&fanout);
        for (id, why) in [("q1", "taken"), ("q2", "refused"), ("q3", "dropped")] {
            script.log(json!({"type": "message.withdrawn", "queue_id": id, "why": why}));
        }
        script.pass(json!({"type": "queue.changed", "queue": []}));
        write(&fanout, &script.events);
        assert!(surface.hears());
        let named: Vec<String> = surface
            .queue
            .withdrawn
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(named, ["q1", "q3"], "room for {capacity}");
        script.events.clear();
        script.pass(json!({"type": "queue.changed", "queue": []}));
        write(&fanout, &script.events);
        assert!(surface.hears());
        assert!(surface.queue.withdrawn.is_empty());
    }
}

/// Writes what is committed to a log, as a session does.
struct Log(Mutex<File>);

impl EventSink for Log {
    fn write(&self, event: Event) -> io::Result<()> {
        if event.seq().is_none() {
            return Ok(());
        }
        let line = serde_json::to_string(&event)?;
        writeln!(self.0.lock().expect("no test poisons it"), "{line}")
    }
}

#[test]
fn old_blocks_are_read_from_the_log() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("events.jsonl");
    let log = Arc::new(Log(Mutex::new(File::create(&path).expect("created"))));
    let fanout = Fanout::new(log, Arc::new(DiscardEvents), 1_024, Vec::new());
    fanout.set_log(path.clone());
    let mut script = Script::new();
    let long = "word ".repeat(2_000);
    let mut said = Vec::new();
    for turn in 0..400 {
        said.push(script.says(&format!("{turn} {long}")));
        let id = format!("t{turn}");
        script.turn(&id);
        script.over(&id);
    }
    write(&fanout, &script.events);
    let position = fanout.record().committed.position();
    let held = fanout.record().committed.held().count() as u64;
    assert!(held < position / 2, "{held} of {position} are in memory");

    let surface = Surface::new(&fanout);
    assert_eq!(surface.blocks.len(), 800);
    let around = BlocksFrom::Around(BlockId::new(said[100], 0));
    let page = surface.pages.page(around, 10);
    assert_eq!(
        (page.blocks.len(), page.older, page.newer),
        (10, true, true)
    );
    assert!(
        page.blocks
            .iter()
            .any(|block| block.text.starts_with("100 "))
    );
    for block in page.blocks {
        assert_eq!(block, surface.blocks[&block.order]);
    }
    // Without its log there is nothing to read, and what is in memory is still given.
    std::fs::remove_file(path).expect("removed");
    assert_eq!(surface.pages.page(around, 10).blocks, []);
    assert_eq!(surface.pages.page(BlocksFrom::Newest, 10).blocks.len(), 10);
}
