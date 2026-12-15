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
        assert_eq!(composing.description(), "Writing bash command...");
        assert!(composing.placeholder());
        composing.merge(&fragment(None, r#"ls","description":"Lists the"#));
        assert_eq!(composing.said().as_deref(), Some("Lists the"));
        composing.merge(&fragment(None, r#" files"}"#));
        assert_eq!(composing.description(), "Lists the files");
        assert!(!composing.placeholder());
        assert_eq!(composing.call.command().as_deref(), Some("ls"));
    }

    /// Another tool has no `bash` placeholder: the surface only knows the name
    /// `bash`, so anything else keeps the generic stand-in.
    #[test]
    fn a_non_bash_call_keeps_the_generic_placeholder() {
        let mut composing = ComposingCall::new(0);
        composing.merge(&fragment(Some("read"), r#"{"command":""#));
        assert_eq!(composing.description(), "Writing a command");
        assert!(composing.placeholder());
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

    /// A key's spelling can arrive first inside another argument's value, and the
    /// second time it appears it is the key: a call whose description is the word
    /// `command` would otherwise draw its description as the command it runs.
    #[test]
    fn a_key_named_inside_another_arguments_value_is_not_that_key() {
        let mut composing = ComposingCall::new(0);
        composing.merge(&fragment(
            Some("bash"),
            r#"{"description":"command","command":"ls"}"#,
        ));
        assert_eq!(composing.call.command().as_deref(), Some("ls"));
        assert_eq!(composing.said().as_deref(), Some("command"));
    }

    /// A character past the basic plane is two escapes that only mean anything
    /// together, and the model writes them one after the other: a filename with an
    /// emoji in it would lose half the character and draw the broken half.
    #[test]
    fn a_character_outside_the_basic_plane_is_read_from_both_of_its_escapes() {
        assert_eq!(
            feed(&[r#"{"command":"ls \ud83d\ude80.txt"}"#])
                .command()
                .as_deref(),
            Some("ls \u{1f680}.txt")
        );
        // Half of the pair is not the character, and drawing the half the model has
        // said so far would put a box in the middle of a filename.
        assert_eq!(
            feed(&[r#"{"command":"ls \ud83d"#]).command().as_deref(),
            Some("ls ")
        );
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
