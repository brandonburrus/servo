use std::io;
use std::sync::{Arc, Mutex};

use servo_agent_core::EventSink;
use servo_agent_sdk::{CommittedPayload, Event, HookPoint};

use super::RelaySink;

#[derive(Default)]
struct Drawn(Mutex<Vec<u64>>);

impl Drawn {
    fn seqs(&self) -> Vec<u64> {
        self.0.lock().expect("the record").clone()
    }
}

impl EventSink for Drawn {
    fn write(&self, event: Event) -> io::Result<()> {
        self.0
            .lock()
            .expect("the record")
            .push(event.seq.expect("committed"));
        Ok(())
    }
}

struct Refusing;

impl EventSink for Refusing {
    fn write(&self, _event: Event) -> io::Result<()> {
        Err(io::Error::other("the pipe is gone"))
    }
}

fn warning(seq: u64) -> Event {
    Event::committed(
        seq,
        "2026-01-01T00:00:00Z",
        CommittedPayload::Warning {
            code: "test".to_owned(),
            message: "held".to_owned(),
        },
    )
}

fn fault(seq: u64) -> Event {
    Event::committed(
        seq,
        "2026-01-01T00:00:00Z",
        CommittedPayload::PluginError {
            plugin: "hooks".to_owned(),
            point: HookPoint::WorktreeCreate,
            message: "it fell over".to_owned(),
        },
    )
}

#[test]
fn what_was_held_is_drawn_first_and_what_follows_goes_straight_through() {
    let relay = RelaySink::default();
    let drawn = Arc::new(Drawn::default());
    relay.write(warning(1)).expect("held");
    relay.write(warning(2)).expect("held");
    assert_eq!(drawn.seqs(), Vec::<u64>::new());

    relay.install(drawn.clone());
    relay.write(warning(3)).expect("drawn");

    assert_eq!(drawn.seqs(), [1, 2, 3]);
}

#[test]
fn a_writer_that_refuses_is_reported_as_it_is() {
    let relay = RelaySink::default();
    relay.install(Arc::new(Refusing));

    let error = relay.write(warning(1)).expect_err("the writer's answer");

    assert!(error.to_string().contains("the pipe is gone"), "{error}");
}

#[test]
fn only_the_faults_of_a_replaced_session_are_inherited_ahead_of_its_own_events() {
    let replaced = RelaySink::default();
    replaced.write(warning(1)).expect("held");
    replaced.write(fault(2)).expect("held");
    let relay = RelaySink::default();
    relay.write(warning(3)).expect("held");
    let drawn = Arc::new(Drawn::default());

    relay.inherit_faults(&replaced);
    relay.install(drawn.clone());

    assert_eq!(drawn.seqs(), [2, 3]);
}

#[test]
fn a_replaced_session_with_nothing_held_leaves_nothing_behind() {
    let relay = RelaySink::default();
    let drawn = Arc::new(Drawn::default());

    relay.inherit_faults(&RelaySink::default());
    relay.install(drawn.clone());

    assert_eq!(drawn.seqs(), Vec::<u64>::new());
}
