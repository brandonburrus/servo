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
        self.call.description_text()
    }
}

/// One call as it is being written, by delta index.
#[derive(Clone, Debug)]
pub(crate) struct Composing {
    name: String,
    arguments: String,
    command: ArgReader,
    description: ArgReader,
}

impl Default for Composing {
    fn default() -> Self {
        Self {
            name: String::new(),
            arguments: String::new(),
            command: ArgReader::new("\"command\""),
            description: ArgReader::new("\"description\""),
        }
    }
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
            let arguments = &self.arguments;
            self.command.feed(arguments);
            self.description.feed(arguments);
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
    #[cfg(test)]
    pub(crate) fn command(&self) -> Option<String> {
        self.command_text().map(str::to_owned)
    }

    /// The `command` argument without copying it.
    pub(crate) fn command_text(&self) -> Option<&str> {
        self.command.value()
    }

    /// The `description` argument as far as it has been written, once it says
    /// something: a value that is open but empty is a sentence still on its way,
    /// and drawing it would blank the row's own head.
    #[cfg(test)]
    pub(crate) fn description(&self) -> Option<String> {
        self.description_text().map(str::to_owned)
    }

    /// The `description` argument without copying it, once it says something.
    pub(crate) fn description_text(&self) -> Option<&str> {
        self.description
            .value()
            .filter(|said| !said.trim().is_empty())
    }
}

/// Reads one string argument out of the buffer as it grows.
///
/// A call streams as fragments, and the buffer is rescanned from the start on
/// every fragment only if nothing remembers how far it got. The reader keeps its
/// cursor and the partial escape it is in, so a fragment costs the bytes that
/// arrived rather than the whole call again: a long command written a few
/// characters at a time is linear to read instead of quadratic.
#[derive(Clone, Debug)]
struct ArgReader {
    /// The quoted key the value follows, such as `"command"`.
    key: &'static str,
    state: ArgState,
    /// Whether the key was followed by a colon and an opening quote. An open
    /// value may still be empty: the quote arrived and nothing after it yet.
    open: bool,
    value: String,
}

impl ArgReader {
    fn new(key: &'static str) -> Self {
        Self {
            key,
            state: ArgState::Search { from: 0 },
            open: false,
            value: String::new(),
        }
    }

    fn value(&self) -> Option<&str> {
        self.open.then_some(self.value.as_str())
    }

    /// Read as much of `arguments` as can be decided so far.
    ///
    /// The reader's state is a cursor into the end of `arguments`, so calling
    /// this after appending a fragment visits only the new characters. A prefix
    /// that ends in the middle of a key, a colon's whitespace, an escape or a
    /// surrogate pair waits in that state until the rest arrives, and produces
    /// exactly what reading the whole buffer from the start would.
    fn feed(&mut self, arguments: &str) {
        let mut state = std::mem::take(&mut self.state);
        loop {
            match state {
                ArgState::Done | ArgState::Dead => {
                    self.state = state;
                    return;
                }
                ArgState::Search { mut from } => {
                    let Some(offset) = arguments[from..].find(self.key) else {
                        self.state = ArgState::Search { from };
                        return;
                    };
                    let at = from + offset;
                    let after = at + self.key.len();
                    let mut pos = after;
                    loop {
                        match arguments[pos..].chars().next() {
                            None => {
                                // The key is here but what follows it has not
                                // arrived: stay on it, not past it.
                                self.state = ArgState::Search { from: at };
                                return;
                            }
                            Some(c) if c.is_whitespace() => pos += c.len_utf8(),
                            Some(_) => break,
                        }
                    }
                    if arguments[pos..].starts_with(':') {
                        state = ArgState::AfterColon { pos: pos + 1 };
                    } else {
                        // The key's own spelling can arrive first inside another
                        // argument's value: `{"description":"command","command":"ls"}`
                        // names `command` once as text and once as a key, and only
                        // the one followed by a colon is the key.
                        from = after;
                        state = ArgState::Search { from };
                    }
                }
                ArgState::AfterColon { mut pos } => loop {
                    match arguments[pos..].chars().next() {
                        None => {
                            self.state = ArgState::AfterColon { pos };
                            return;
                        }
                        Some(c) if c.is_whitespace() => pos += c.len_utf8(),
                        Some('"') => {
                            self.open = true;
                            state = ArgState::Value {
                                pos: pos + 1,
                                escape: Escape::None,
                            };
                            break;
                        }
                        // The key is not a string value, and nothing appended
                        // after this character can turn it into one.
                        Some(_) => {
                            self.state = ArgState::Dead;
                            return;
                        }
                    }
                },
                ArgState::Value {
                    mut pos,
                    mut escape,
                } => loop {
                    match escape {
                        Escape::None => {
                            let Some(c) = arguments[pos..].chars().next() else {
                                self.state = ArgState::Value {
                                    pos,
                                    escape: Escape::None,
                                };
                                return;
                            };
                            pos += c.len_utf8();
                            match c {
                                '"' => {
                                    self.state = ArgState::Done;
                                    return;
                                }
                                '\\' => escape = Escape::Backslash,
                                c => self.value.push(c),
                            }
                        }
                        Escape::Backslash => {
                            let Some(c) = arguments[pos..].chars().next() else {
                                self.state = ArgState::Value {
                                    pos,
                                    escape: Escape::Backslash,
                                };
                                return;
                            };
                            pos += c.len_utf8();
                            match c {
                                '"' => {
                                    self.value.push('"');
                                    escape = Escape::None;
                                }
                                '\\' => {
                                    self.value.push('\\');
                                    escape = Escape::None;
                                }
                                '/' => {
                                    self.value.push('/');
                                    escape = Escape::None;
                                }
                                'n' => {
                                    self.value.push('\n');
                                    escape = Escape::None;
                                }
                                't' => {
                                    self.value.push('\t');
                                    escape = Escape::None;
                                }
                                'r' => {
                                    self.value.push('\r');
                                    escape = Escape::None;
                                }
                                'b' => {
                                    self.value.push('\u{8}');
                                    escape = Escape::None;
                                }
                                'f' => {
                                    self.value.push('\u{c}');
                                    escape = Escape::None;
                                }
                                // The four hex digits are read once all four are
                                // here; a `\u` without them is a character that has
                                // not arrived.
                                'u' => escape = Escape::Unicode,
                                // A trailing backslash is a byte that is still on
                                // its way, and any other escaped character is
                                // itself with its backslash kept.
                                other => {
                                    self.value.push('\\');
                                    self.value.push(other);
                                    escape = Escape::None;
                                }
                            }
                        }
                        Escape::Unicode => match hex4(arguments, pos) {
                            Hex4::Pending => {
                                self.state = ArgState::Value {
                                    pos,
                                    escape: Escape::Unicode,
                                };
                                return;
                            }
                            Hex4::Invalid { len } => {
                                pos += len;
                                escape = Escape::None;
                            }
                            Hex4::Code { code, len } => {
                                pos += len;
                                escape = Escape::None;
                                let Some(decoded) = char::from_u32(code) else {
                                    // A character past the basic plane is written
                                    // as two escapes that only mean anything
                                    // together. A high half waits for its low
                                    // half; anything else is not a character, and
                                    // the next escape is read as itself.
                                    if (0xd800..=0xdbff).contains(&code) {
                                        escape = Escape::Surrogate { code };
                                    }
                                    continue;
                                };
                                self.value.push(decoded);
                            }
                        },
                        Escape::Surrogate { code } => {
                            match low_half(arguments, pos, code) {
                                LowHalf::Pending => {
                                    self.state = ArgState::Value {
                                        pos,
                                        escape: Escape::Surrogate { code },
                                    };
                                    return;
                                }
                                LowHalf::Valid { decoded, len } => {
                                    self.value.push(decoded);
                                    pos += len;
                                    escape = Escape::None;
                                }
                                // Half of a pair is not the character: the
                                // second escape is read on its own, and the
                                // first produced nothing.
                                LowHalf::Invalid => escape = Escape::None,
                            }
                        }
                    }
                },
            }
        }
    }
}

/// Where an argument reader is in the growing buffer.
#[derive(Clone, Debug)]
enum ArgState {
    /// Looking for the quoted key, from this byte offset.
    Search { from: usize },
    /// The key and its colon are behind us, skipping whitespace to the quote.
    AfterColon { pos: usize },
    /// Inside the string value.
    Value { pos: usize, escape: Escape },
    /// The closing quote has been seen: nothing appended can change the value.
    Done,
    /// The key is not a string value: nothing appended can change that.
    Dead,
}

impl Default for ArgState {
    fn default() -> Self {
        Self::Search { from: 0 }
    }
}

/// An escape that has begun but may not have all its characters yet.
#[derive(Clone, Debug, Default)]
enum Escape {
    #[default]
    None,
    /// A backslash is waiting for its escaped character.
    Backslash,
    /// `\u` is waiting for four hex digits.
    Unicode,
    /// A high surrogate is waiting for the low half of its pair.
    Surrogate { code: u32 },
}

/// What four characters after `\u` spell.
enum Hex4 {
    /// Fewer than four characters are there yet: the escape is still arriving.
    Pending,
    /// Four characters that are not hex; they are consumed and produce nothing.
    Invalid { len: usize },
    /// Four hex characters spelling `code`.
    Code { code: u32, len: usize },
}

/// Read four characters from `pos` as one hex code unit, with their byte length.
fn hex4(arguments: &str, pos: usize) -> Hex4 {
    let rest = &arguments[pos..];
    let mut chars = rest.char_indices();
    let mut end = 0;
    for _ in 0..4 {
        let Some((at, c)) = chars.next() else {
            return Hex4::Pending;
        };
        end = at + c.len_utf8();
    }
    match u32::from_str_radix(&rest[..end], 16) {
        Ok(code) => Hex4::Code { code, len: end },
        Err(_) => Hex4::Invalid { len: end },
    }
}

/// The low half of a surrogate pair, read from just after the high half.
enum LowHalf {
    Valid { decoded: char, len: usize },
    Invalid,
    Pending,
}

fn low_half(arguments: &str, pos: usize, high: u32) -> LowHalf {
    let rest = &arguments[pos..];
    let mut chars = rest.chars();
    match chars.next() {
        None => return LowHalf::Pending,
        Some('\\') => {}
        Some(_) => return LowHalf::Invalid,
    }
    match chars.next() {
        None => return LowHalf::Pending,
        Some('u') => {}
        Some(_) => return LowHalf::Invalid,
    }
    let prefix = 2;
    match hex4(rest, prefix) {
        Hex4::Pending => LowHalf::Pending,
        Hex4::Invalid { .. } => LowHalf::Invalid,
        Hex4::Code { code: low, len } => {
            if !(0xdc00..=0xdfff).contains(&low) {
                return LowHalf::Invalid;
            }
            let combined = 0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00);
            match char::from_u32(combined) {
                Some(decoded) => LowHalf::Valid {
                    decoded,
                    len: prefix + len,
                },
                None => LowHalf::Invalid,
            }
        }
    }
}

#[cfg(test)]
mod tests;
