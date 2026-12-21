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

use servo_agent_sdk::{CallId, ToolCallDelta};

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
    pub(crate) fn description(&self) -> String {
        match self.said() {
            Some(said) => said,
            None if self.call.is_bash() => "Writing bash command...".to_owned(),
            None => "Writing a command".to_owned(),
        }
    }

    /// Whether the description is the surface's stand-in rather than the model's
    /// own sentence. The view draws a placeholder in dim italics so it reads as
    /// something still being filled in rather than as what the call does.
    pub(crate) fn placeholder(&self) -> bool {
        self.said().is_none()
    }

    /// The description the model wrote, once it has written one.
    pub(crate) fn said(&self) -> Option<String> {
        self.call.description()
    }
}

/// One call as it is being written, by delta index.
#[derive(Clone, Debug, Default)]
pub(crate) struct Composing {
    name: String,
    arguments: String,
}

impl Composing {
    /// Fold one fragment in. A delta carrying the name carries all of it so far;
    /// the arguments arrive spread over the fragments after it.
    pub(crate) fn merge(&mut self, delta: &ToolCallDelta) {
        if let Some(name) = &delta.name {
            self.name.clone_from(name);
        }
        if let Some(arguments) = &delta.arguments {
            self.arguments.push_str(arguments);
        }
    }

    pub(crate) fn is_bash(&self) -> bool {
        self.name == "bash"
    }

    /// The `command` argument as far as it has been written.
    ///
    /// `None` until the key is there and is a string: a call for a tool this
    /// surface does not know, or one whose arguments are not the `bash` schema,
    /// has no command line to draw, and drawing the raw fragment would be noise.
    pub(crate) fn command(&self) -> Option<String> {
        self.arg("command")
    }

    /// The `description` argument as far as it has been written, once it says
    /// something: a value that is open but empty is a sentence still on its way,
    /// and drawing it would blank the row's own head.
    pub(crate) fn description(&self) -> Option<String> {
        self.arg("description")
            .filter(|said| !said.trim().is_empty())
    }

    /// One string argument of the call, read out of the buffer as it fills.
    ///
    /// The search is for the quoted key, then a colon, then an opening quote: a
    /// value that is not a string, or a key that has not arrived, has nothing to
    /// draw.
    fn arg(&self, key: &str) -> Option<String> {
        let quoted = format!("\"{key}\"");
        let mut from = 0;
        while let Some(offset) = self.arguments[from..].find(&quoted) {
            let at = from + offset;
            let rest = &self.arguments[at + quoted.len()..];
            let rest = rest.trim_start();
            // The key's own spelling can arrive first inside another argument's
            // value: `{"description":"command","command":"ls"}` names `command`
            // once as text and once as a key, and only the one followed by a colon
            // is the key.
            if let Some(after) = rest.strip_prefix(':') {
                let rest = after.trim_start().strip_prefix('"')?;
                return Some(unescape(rest));
            }
            from = at + quoted.len();
        }
        None
    }
}

/// Read a JSON string body that may still be arriving.
///
/// A quote ends the value, a backslash escapes the next character, and an escape
/// that has only half arrived ends the text it can no longer describe: drawing
/// `\u` as `u` would put a character on the screen that the call does not contain.
fn unescape(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('b') => out.push('\u{8}'),
                Some('f') => out.push('\u{c}'),
                // The four hex digits are not all here yet, so neither is the
                // character they spell.
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() < 4 {
                        break;
                    }
                    let Ok(code) = u32::from_str_radix(&hex, 16) else {
                        continue;
                    };
                    if let Some(decoded) = char::from_u32(code) {
                        out.push(decoded);
                        continue;
                    }
                    // A character past the basic plane is written as two escapes
                    // that only mean anything together, and half of one is not the
                    // character: an emoji in a filename would lose its first half
                    // and leave a lone half drawn in its place.
                    if !(0xd800..=0xdbff).contains(&code) {
                        continue;
                    }
                    let mut rest = chars.clone();
                    if rest.next() != Some('\\') || rest.next() != Some('u') {
                        continue;
                    }
                    let low_hex: String = rest.by_ref().take(4).collect();
                    if low_hex.len() < 4 {
                        continue;
                    }
                    let Ok(low) = u32::from_str_radix(&low_hex, 16) else {
                        continue;
                    };
                    if !(0xdc00..=0xdfff).contains(&low) {
                        continue;
                    }
                    let combined = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    if let Some(decoded) = char::from_u32(combined) {
                        out.push(decoded);
                        chars = rest;
                    }
                }
                // A trailing backslash is a byte that is still on its way.
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
