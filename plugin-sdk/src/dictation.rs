//! A source of spoken text that a frontend puts in its prompt field.
//!
//! The source listens and recognizes; the frontend owns the key, the field, and the
//! drawing. A source never sends anything: what it says is a draft the person edits.

use std::fmt;

use futures::StreamExt;
use futures::stream::BoxStream;

use crate::Result;
use crate::protocol::Warning;

/// What the frontend's key does to a recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecordMode {
    /// One press starts it, the next stops it.
    #[default]
    Toggle,
    /// It lasts for as long as the key is down.
    Hold,
}

/// What a recording has to say, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DictationEvent {
    /// The words still being recognized, all of them: each one replaces the last.
    Partial(String),
    /// Text that will not change, which follows what was settled before it and takes
    /// the place of the partial text. It carries its own spacing.
    Settled(String),
    /// How loud it is, from 0 for silence to 100, in even steps for the ear. Only a source
    /// that was asked for it says so.
    Level(u8),
    /// Something the person should know. The recording goes on.
    Warning(Warning),
    /// Why the recording cannot go on. What was settled stays.
    Failed(Warning),
}

/// Something that turns speech into text.
///
/// A host takes at most one from the enabled plugins.
pub trait Dictation: Send + Sync {
    /// The source's name inside its plugin, e.g. `voice`.
    fn id(&self) -> &str;

    /// What the key does.
    fn record_mode(&self) -> RecordMode {
        RecordMode::Toggle
    }

    /// The slash command line that asks the person for what the first recording still
    /// needs, such as a download, or `None` when one can start.
    ///
    /// The frontend asks on a keypress and runs the line in place of recording, so this
    /// must be fast and must not block.
    fn setup(&self) -> Option<String> {
        None
    }

    /// Start listening.
    ///
    /// Called on a keypress inside a Tokio runtime, so it must return at once: a source
    /// that has to load something keeps what is said meanwhile and recognizes it after.
    fn start(&self) -> Result<Recording>;
}

crate::service::services!(dyn Dictation => "a source of spoken text");

/// One recording, from the key that started it until its last word is settled.
///
/// Dropping it ends it at once, and drops what was not recognized yet.
pub struct Recording {
    events: BoxStream<'static, DictationEvent>,
    stop: Option<Box<dyn FnOnce() + Send>>,
}

impl fmt::Debug for Recording {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recording")
            .field("stopped", &self.stop.is_none())
            .finish_non_exhaustive()
    }
}

impl Recording {
    /// A recording that says `events` until they end. `stop` stops listening: the words
    /// heard by then are settled, and the events end after them.
    #[must_use]
    pub fn new(
        events: BoxStream<'static, DictationEvent>,
        stop: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self {
            events,
            stop: Some(Box::new(stop)),
        }
    }

    /// Stop listening, and let the words already heard settle. Only the first call counts.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }

    /// What it says next, or `None` once it is over. A wait that is dropped loses nothing.
    pub async fn next(&mut self) -> Option<DictationEvent> {
        self.events.next().await
    }
}

#[cfg(test)]
mod tests;
