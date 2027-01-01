//! The sink contract a session forwards its events to.
//!
//! The core owns the emitter that stamps events; the SDK owns the trait a
//! surface or test implements to receive them, so a frontend can pass a sink
//! through an open option without depending on the core.

use std::io;

use crate::Event;

/// The one exit for every event a session emits.
///
/// A running process broadcasts each event to the frontend and appends the
/// committed ones to `events.jsonl`; a test records them. Both see the same
/// stream in the same order, which is what lets the live path and the fold agree.
pub trait EventSink: Send + Sync {
    /// Take ownership of one stamped event. Must not block: it runs on the loop.
    ///
    /// An error means this event is not recorded and neither will be the next
    /// one: a sink that promised durability has failed. The emitter latches the
    /// first such error, which is what stops the turn.
    fn write(&self, event: Event) -> io::Result<()>;

    /// Whether this sink needs transient (uncommitted) events.
    ///
    /// A sink that only persists committed events can say so, and a fanout will
    /// not clone a streamed delta for it on the way to the frontend.
    fn wants_transient(&self) -> bool {
        true
    }

    /// Flush anything the sink still holds. Called when a session ends, before
    /// the sink is released.
    fn sync(&self) -> io::Result<()> {
        Ok(())
    }
}

/// A sink that throws events away, for a caller that only wants the result.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiscardEvents;

impl EventSink for DiscardEvents {
    fn write(&self, _event: Event) -> io::Result<()> {
        Ok(())
    }
}
