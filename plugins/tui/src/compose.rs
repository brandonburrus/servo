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

use servo_protocol::{CallId, ToolCallDelta};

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
    /// The tool's own name is what the model asked for, and it is the only word the
    /// surface has for the call while it is being written: the session's
    /// description arrives with the call, not with its fragments.
    pub(crate) fn description(&self) -> &str {
        match self.call.name.is_empty() {
            true => "writing a call",
            false => &self.call.name,
        }
    }
}

/// One call as it is being written, by delta index.
#[derive(Clone, Debug, Default)]
pub(crate) struct Composing {
    pub(crate) name: String,
    arguments: String,
}

impl Composing {
    /// Fold one fragment in. The id and name arrive once, in the first fragment
    /// of the call; the arguments arrive spread over the ones after it.
    pub(crate) fn merge(&mut self, delta: &ToolCallDelta) {
        if let Some(name) = &delta.name {
            self.name = name.clone();
        }
        if let Some(arguments) = &delta.arguments {
            self.arguments.push_str(arguments);
        }
    }

    /// The `command` argument as far as it has been written.
    ///
    /// `None` until the key is there and is a string: a call for a tool this
    /// surface does not know, or one whose arguments are not the `bash` schema,
    /// has no command line to draw, and drawing the raw fragment would be noise.
    pub(crate) fn command(&self) -> Option<String> {
        let at = self.arguments.find("\"command\"")?;
        let rest = &self.arguments[at + "\"command\"".len()..];
        let rest = rest.trim_start().strip_prefix(':')?.trim_start();
        let rest = rest.strip_prefix('"')?;
        Some(unescape(rest))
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
                    if let Ok(code) = u32::from_str_radix(&hex, 16)
                        && let Some(decoded) = char::from_u32(code)
                    {
                        out.push(decoded);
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
mod tests {
    use servo_protocol::{CallId, ToolCallDelta};

    use super::Composing;

    fn feed(fragments: &[&str]) -> Composing {
        let mut composing = Composing::default();
        for fragment in fragments {
            composing.merge(&ToolCallDelta {
                index: 0,
                id: None,
                name: None,
                arguments: Some((*fragment).to_owned()),
            });
        }
        composing
    }

    #[test]
    fn the_name_and_arguments_arrive_in_their_own_fragments() {
        let mut composing = Composing::default();
        composing.merge(&ToolCallDelta {
            index: 0,
            id: Some(CallId::new("call_1")),
            name: Some("bash".to_owned()),
            arguments: Some(String::new()),
        });
        composing.merge(&ToolCallDelta {
            index: 0,
            id: None,
            name: None,
            arguments: Some(r#"{"command":"ls"}"#.to_owned()),
        });
        assert_eq!(composing.name, "bash");
        assert_eq!(composing.command().as_deref(), Some("ls"));
    }

    #[test]
    fn nothing_is_drawn_before_the_key_arrives() {
        assert_eq!(feed(&[""]).command(), None);
        assert_eq!(feed(&[r#"{"comm"#]).command(), None);
        assert_eq!(feed(&[r#"{"command""#]).command(), None);
        assert_eq!(feed(&[r#"{"command":"#]).command(), None);
        assert_eq!(feed(&[r#"{"command": "#]).command(), None);
    }

    /// The command is drawn the moment its opening quote lands, and it grows with
    /// each fragment after that, because that is the whole wait being shown.
    #[test]
    fn a_half_written_command_is_drawn_as_far_as_it_got() {
        assert_eq!(feed(&[r#"{"command":""#]).command().as_deref(), Some(""));
        assert_eq!(
            feed(&[r#"{"command":"ls -"#, "la /tmp"])
                .command()
                .as_deref(),
            Some("ls -la /tmp")
        );
        assert_eq!(
            feed(&[r#"{"command":"ls"}"#]).command().as_deref(),
            Some("ls")
        );
    }

    #[test]
    fn escapes_are_unwrapped_including_one_that_is_still_being_written() {
        assert_eq!(
            feed(&[r#"{"command":"printf \"a\\b\"\n"#])
                .command()
                .as_deref(),
            Some("printf \"a\\b\"\n")
        );
        assert_eq!(
            feed(&[r#"{"command":"a\tb"}"#]).command().as_deref(),
            Some("a\tb")
        );
        // A `\u` without its four digits is a character that has not arrived: it
        // is dropped rather than drawn as the letter `u`.
        assert_eq!(
            feed(&[r#"{"command":"a\u00"#]).command().as_deref(),
            Some("a")
        );
        assert_eq!(
            feed(&[r#"{"command":"a\u00e9b"}"#]).command().as_deref(),
            Some("aéb")
        );
        // A trailing backslash is likewise a byte still on its way.
        assert_eq!(feed(&[r#"{"command":"a\"#]).command().as_deref(), Some("a"));
    }

    #[test]
    fn arguments_that_are_not_a_bash_command_are_not_drawn() {
        assert_eq!(feed(&[r#"{"path":"/tmp"}"#]).command(), None);
        assert_eq!(feed(&[r#"{"command":7}"#]).command(), None);
        assert_eq!(feed(&[r#"{"description":"command"}"#]).command(), None);
    }

    /// A `description` that says `command` comes before the key being looked for,
    /// so the search cannot stop at the first match it finds anywhere.
    #[test]
    fn a_growing_command_keeps_up_with_its_own_escapes() {
        let whole = r#"{"command":"echo hi","description":"Says <hi>"}"#;
        assert_eq!(feed(&[whole]).command().as_deref(), Some("echo hi"));
    }
}
