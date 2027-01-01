//! What the events of a session say to a person, for whoever shows the conversation.
//!
//! The rules here are the same in every surface: how a call reads while the model writes it,
//! which skills a message loaded, what each agent answered, and what woke the session.

use crate::protocol::{
    ErrorKind, HookPoint, ReportedAgent, SessionEnd, ToolCallDelta, WakeTrigger, hook_words,
};

/// One call as it is being written, by delta index.
#[derive(Clone, Debug)]
pub struct Composing {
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
    pub fn merge(&mut self, delta: &ToolCallDelta) {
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

    /// Whether it is a call of the `bash` tool.
    #[must_use]
    pub fn is_bash(&self) -> bool {
        self.name == "bash"
    }

    /// The `command` argument as far as it has been written.
    ///
    /// `None` until the key is there and is a string: a call for a tool this
    /// surface does not know, or one whose arguments are not the `bash` schema,
    /// has no command line to draw, and drawing the raw fragment would be noise.
    #[must_use]
    pub fn command(&self) -> Option<&str> {
        self.command.value()
    }

    /// The `description` argument as far as it has been written, once it says
    /// something: a value that is open but empty is a sentence still on its way,
    /// and drawing it would blank the row's own head.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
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

/// The skills a user turn loads, when the turn is one or more skill turns sent
/// by slash commands.
///
/// Each turn is the whole of what the skills plugin sends and what a stored
/// session holds, so a resumed one reads the same way: a `<skill name="...">`
/// line, the skill, a closing `</skill>` line, and either the next skill turn or
/// the `ARGUMENTS:` the person typed. All of it has to be there. Words that only
/// begin the same way are the person's own, and are drawn as they wrote them.
///
/// A block's closing line is the first `</skill>` after its name. The loaded
/// text has its skill tags neutralised, so another close that does not belong to
/// a following block leaves the frame ambiguous, and the turn is not read as one.
///
/// This is the shape of the text and not a record that a command sent it, which
/// the log does not keep, so a person who types that whole shape hides their own
/// words from themselves and from no one else: the model is sent them as written.
#[must_use]
pub fn skill_turns(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    loop {
        let Some((name, body)) = rest
            .strip_prefix("<skill name=\"")
            .and_then(|after| after.split_once("\">\n"))
        else {
            return Vec::new();
        };
        if !is_skill_name(name) {
            return Vec::new();
        }
        let Some((_, after)) = body.split_once("\n</skill>") else {
            return Vec::new();
        };
        names.push(name);
        if after.is_empty()
            || (after.starts_with("\n\nARGUMENTS: ") && !after.contains("\n</skill>"))
        {
            return names;
        }
        let Some(next) = after.strip_prefix("\n\n") else {
            return Vec::new();
        };
        rest = next;
    }
}

/// Whether `name` is spelled the way a skill's name is: lowercase letters, digits,
/// and single hyphens between them, at most 64 characters.
#[must_use]
pub fn is_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The words of a conversation for why the harness went on by itself.
#[must_use]
pub fn wake_caption(trigger: &WakeTrigger) -> String {
    match trigger {
        WakeTrigger::BackgroundJobs { count } => {
            format!("Servo continued after {} finished", jobs(*count))
        }
        WakeTrigger::Agents { count } => {
            format!("Servo continued after {} finished", agents(*count))
        }
        WakeTrigger::Workflow { name } => {
            format!("Servo continued after news of the workflow {name}")
        }
        WakeTrigger::WakeTime { count } => {
            format!("Servo continued with {} still running", jobs(*count))
        }
        WakeTrigger::JobOutput { job } => {
            format!("Servo continued after background job {job} printed what it waited for")
        }
        WakeTrigger::Timer { seconds } => {
            format!("Servo continued after waiting {}", readable_time(*seconds))
        }
        WakeTrigger::Plugin { cause, .. } => match cause.as_str() {
            // What builds before 0.35.0 recorded.
            "the goal: it is still open" => {
                "Servo continued because the goal is still open".to_owned()
            }
            "To open a pull request" | "Auto-Merge, to open a pull request" => {
                "Servo continued because you asked for a pull request".to_owned()
            }
            cause if cause.starts_with("because ") => format!("Servo continued {cause}"),
            cause => format!("Servo continued after {cause}"),
        },
        WakeTrigger::Session { title, how, .. } => {
            let title = title.as_deref().unwrap_or("another session");
            match how {
                SessionEnd::Finished => format!("Servo continued after {title} finished"),
                SessionEnd::Stopped => format!("Servo continued after {title} was stopped"),
                SessionEnd::Failed => format!("Servo continued after {title} failed"),
                SessionEnd::Working => format!("Servo continued with {title} still at work"),
            }
        }
        _ => "Servo continued by itself".to_owned(),
    }
}

/// The same news when a turn was already running to read it, or `None` when what comes
/// next in the transcript says it better: each agent's answer has a block of its own.
#[must_use]
pub fn ended_caption(trigger: &WakeTrigger) -> Option<String> {
    match trigger {
        WakeTrigger::BackgroundJobs { count } => Some(format!("{} completed", jobs(*count))),
        WakeTrigger::Agents { .. } | WakeTrigger::Workflow { .. } => None,
        WakeTrigger::WakeTime { count } => Some(format!("{} still running", jobs(*count))),
        WakeTrigger::JobOutput { job } => {
            Some(format!("Background job {job} printed the text waited for"))
        }
        WakeTrigger::Timer { seconds } => Some(format!("{} is up", readable_time(*seconds))),
        _ => Some("Background work ended".to_owned()),
    }
}

/// What a session is called that a wake tells of, with how it ended, and its last reply when the
/// message `content` brought it. `None` for every other trigger.
#[must_use]
pub fn woken_by<'a>(trigger: &WakeTrigger, content: &'a str) -> Option<(String, &'a str)> {
    let WakeTrigger::Session { title, how, .. } = trigger else {
        return None;
    };
    let how = match how {
        SessionEnd::Finished => "finished",
        SessionEnd::Stopped => "was stopped",
        SessionEnd::Failed => "ended with an error",
        SessionEnd::Working => return None,
    };
    let title = title.as_deref().unwrap_or("Another session");
    // The reply is between two lines that carry one token, and so is never taken for them.
    let (_, rest) = content.split_once("\n[")?;
    let (begins, rest) = rest.split_once("]\n")?;
    let ends = format!("\n[{} ends]", begins.strip_suffix(" begins")?);
    let (reply, _) = rest.rsplit_once(&ends)?;
    Some((format!("{title} {how}"), reply))
}

/// A time as it would be typed: `90s`, `20m`, `1h`.
#[must_use]
pub fn readable_time(seconds: u64) -> String {
    match seconds {
        seconds if seconds > 0 && seconds % 3600 == 0 => format!("{}h", seconds / 3600),
        seconds if seconds > 0 && seconds % 60 == 0 => format!("{}m", seconds / 60),
        seconds => format!("{seconds}s"),
    }
}

fn jobs(count: usize) -> String {
    format!(
        "{count} background job{}",
        if count == 1 { "" } else { "s" }
    )
}

fn agents(count: usize) -> String {
    format!("{count} agent{}", if count == 1 { "" } else { "s" })
}

/// What each of `agents` said, out of the one message that carries their words.
///
/// Each answer stands between two lines that name its agent and carry a token made
/// after it was written, which the message's first line gives. Splitting on those
/// whole lines is what keeps an answer that copies the format inside its own block.
/// `None` when the message is not in that shape.
#[must_use]
pub fn agent_answers<'a>(
    content: &'a str,
    agents: &[ReportedAgent],
) -> Option<Vec<(String, &'a str)>> {
    let (token, _) = content.strip_prefix('[')?.split_once(' ')?;
    let mut rest = content;
    agents
        .iter()
        .map(|agent| {
            let (id, word) = (&agent.id, agent.word());
            let (words, after) = rest
                .trim_start()
                .strip_prefix(&format!("[{token} {word} {id} begins]\n"))?
                .split_once(&format!("\n[{token} {word} {id} ends]"))?;
            rest = after;
            Some((id.clone(), words))
        })
        .collect()
}

/// The line that says `about` the agent `name` in the note on a message that names agents.
///
/// The model reads it, and [`noted_agents`] reads the names back from it.
#[must_use]
pub fn agent_note_line(name: &str, about: &str) -> String {
    format!("- @{name}: {about}")
}

/// The agents that `note` has a line of [`agent_note_line`] for, in its order.
pub fn noted_agents(note: &str) -> impl Iterator<Item = &str> {
    let lines = note.lines().filter_map(|line| line.strip_prefix("- @"));
    lines.filter_map(|line| Some(line.split_once(": ")?.0))
}

/// The line that says which session `written` means, a name as it was typed after an `&`.
///
/// The model reads it, and [`noted_sessions`] reads the names back from it.
#[must_use]
pub fn session_note_line(written: &str, id: &str, state: &str) -> String {
    format!("- {written} is session {id}, which {state}.")
}

/// The names that `note` has a line of [`session_note_line`] for, as they were typed.
pub fn noted_sessions(note: &str) -> impl Iterator<Item = &str> {
    let lines = note.lines().filter_map(|line| line.strip_prefix("- "));
    let names = lines.filter(|line| line.starts_with('&'));
    names.filter_map(|line| Some(line.rsplit_once(" is session ")?.0))
}

/// The start of the ID that a line of [`session_note_line`] has.
#[must_use]
pub fn session_of_note(line: &str) -> Option<&str> {
    let named = line.strip_prefix("- &")?;
    // A title can hold these words too, and what Servo wrote comes last.
    let (_, id) = named.rsplit_once(" is session ")?;
    Some(id.split_once(", which ")?.0)
}

/// The next step for a request the model's endpoint failed, from what the log
/// says of it: the error itself does not cross the event.
#[must_use]
pub fn model_error_hint(kind: &ErrorKind, status: Option<u16>) -> &'static str {
    match (kind.as_str(), status) {
        (ErrorKind::QUOTA, _) => {
            "add API credit or raise the provider's quota, then retry the turn; /model switches providers"
        }
        (ErrorKind::RATE_LIMIT, _) | (_, Some(429)) => {
            "wait for the provider's limit to reset, or raise it, then retry the turn; /model switches providers"
        }
        (ErrorKind::OVERLOADED | ErrorKind::SERVER, _) => {
            "the provider is having trouble: wait a moment, then retry the turn; /model switches providers"
        }
        (ErrorKind::INVALID_KEY, _) => {
            "check the provider's API key, then retry the turn; /model switches providers"
        }
        _ => {
            "check the provider's credentials, model name, and connection, then retry the turn; /model switches providers"
        }
    }
}

/// What a hook gave the model to read, in one line.
#[must_use]
pub fn hook_caption(point: HookPoint, name: &str, content: &str) -> String {
    /// The most characters of its text.
    const MOST: usize = 120;
    let words = hook_words(content).map_or(content, |(_, words)| words);
    let mut said = words.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = said.next().unwrap_or_default();
    let mut line: String = first.chars().take(MOST).collect();
    if line.len() < first.len() || said.next().is_some() {
        line.push('…');
    }
    let did = match point {
        HookPoint::PreTurnEnd => "kept the turn going",
        _ => "told the model",
    };
    format!("Hook {name} {did}: {line}")
}

#[cfg(test)]
mod tests;
