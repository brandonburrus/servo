//! The call the model is writing, read as far as it has arrived.
//!
//! A `bash` call streams as fragments of JSON, so the command is not available
//! as a value until the last fragment lands: every prefix is a document that does
//! not parse. Reading the `command` string out of the buffer as it fills is what
//! lets the transcript show the call while the model is still composing it, which
//! is most of the wait a person sits through.
//!
//! Nothing here validates the call: the session runs what it ends up with, and
//! this only draws it.

use servo_agent_plugin_sdk::{CallId, Composing, ToolCallDelta};

/// One call of the round in flight, and the row it is being drawn on.
#[derive(Clone, Debug)]
pub(crate) struct ComposingCall {
    pub(crate) index: u32,
    /// The id the call will be started with, once the fragment carrying one lands.
    pub(crate) call_id: Option<CallId>,
    /// The transcript row the call is drawn on, once it has said enough to draw.
    pub(crate) block: Option<usize>,
    pub(crate) call: Composing,
}

impl ComposingCall {
    pub(crate) fn new(index: u32) -> Self {
        Self {
            index,
            call_id: None,
            block: None,
            call: Composing::default(),
        }
    }

    pub(crate) fn merge(&mut self, delta: &ToolCallDelta) {
        self.call.merge(delta);
    }

    /// What the block above the command calls itself.
    ///
    /// The model's own sentence as soon as the fragment carrying it lands, and a
    /// stand-in until then. A `bash` call names what is being written so the
    /// placeholder says more than that some call is on its way; another tool keeps
    /// the generic stand-in, because the surface does not know what it is writing.
    #[cfg(test)]
    pub(crate) fn description(&self) -> String {
        match self.said_text() {
            Some(said) => said.to_owned(),
            None if self.call.is_bash() => "Writing bash command...".to_owned(),
            None => "Writing a command".to_owned(),
        }
    }

    /// Whether the description is the surface's stand-in rather than the model's
    /// own sentence. The view draws a placeholder in dim italics so it reads as
    /// something still being filled in rather than as what the call does.
    #[cfg(test)]
    pub(crate) fn placeholder(&self) -> bool {
        self.said_text().is_none()
    }

    /// The description the model wrote, once it has written one.
    #[cfg(test)]
    pub(crate) fn said(&self) -> Option<String> {
        self.said_text().map(str::to_owned)
    }

    /// The description the model wrote without copying it.
    pub(crate) fn said_text(&self) -> Option<&str> {
        self.call.description()
    }
}

#[cfg(test)]
mod tests;
