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
    /// stand-in until then. The tool's name is not that stand-in: `bash` is what
    /// the model asked for, not what the command does, and a row headlined with it
    /// reads as a call whose description went missing.
    pub(crate) fn description(&self) -> String {
        match self.said() {
            Some(said) => said,
            None => "Writing a command".to_owned(),
        }
    }

    /// The description the model wrote, once it has written one.
    pub(crate) fn said(&self) -> Option<String> {
        self.call.description()
    }
}

/// One call as it is being written, by delta index.
#[derive(Clone, Debug, Default)]
pub(crate) struct Composing {
    arguments: String,
}

impl Composing {
    /// Fold one fragment in. The id and name arrive once, in the first fragment
    /// of the call; the arguments arrive spread over the ones after it.
    pub(crate) fn merge(&mut self, delta: &ToolCallDelta) {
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
        let at = self.arguments.find(&quoted)?;
        let rest = &self.arguments[at + quoted.len()..];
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
    use servo_agent_sdk::{CallId, ToolCallDelta};

    use super::{Composing, ComposingCall};

    fn fragment(name: Option<&str>, arguments: &str) -> ToolCallDelta {
        ToolCallDelta {
            index: 0,
            id: name.map(CallId::new),
            name: name.map(str::to_owned),
            arguments: Some(arguments.to_owned()),
        }
    }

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
    fn the_arguments_arrive_in_fragments_of_their_own() {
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
        assert_eq!(composing.command().as_deref(), Some("ls"));
    }

    /// The head of the row is what the model says the command does, read the
    /// same way the command is, and never the tool's name: `bash` says which
    /// tool, not what the call does.
    #[test]
    fn the_description_is_read_as_it_arrives() {
        let mut composing = ComposingCall::new(0);
        composing.merge(&fragment(Some("bash"), r#"{"command":""#));
        assert_eq!(composing.said(), None);
        assert_eq!(composing.description(), "Writing a command");
        composing.merge(&fragment(None, r#"ls","description":"Lists the"#));
        assert_eq!(composing.said().as_deref(), Some("Lists the"));
        composing.merge(&fragment(None, r#" files"}"#));
        assert_eq!(composing.description(), "Lists the files");
        assert_eq!(composing.call.command().as_deref(), Some("ls"));
    }

    /// A description that has opened but says nothing yet is a sentence still on
    /// its way, not an empty head.
    #[test]
    fn an_empty_description_is_not_a_description() {
        let open = feed(&[r#"{"command":"ls","description":""#]);
        assert_eq!(open.description(), None);
        let blank = feed(&[r#"{"command":"ls","description":" "}"#]);
        assert_eq!(blank.description(), None);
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
