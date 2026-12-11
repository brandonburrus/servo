//! What the surface is showing, and what a keypress does to it.
//!
//! The state is the transcript as blocks, the line being typed, and one status.
//! Events from the session fold into it; keypresses ask it for an action. Drawing
//! is [`crate::view`]'s business and the terminal is [`crate::terminal`]'s, so
//! everything here can be tested without either.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use servo_plugin_api::{SessionHandle, StreamItem, TurnOutcome};
use servo_protocol::{CallId, ContentPart, Event, EventPayload, Message, TurnReason, Usage};

use crate::history::History;
use crate::input::Input;

/// How much of a running command's output is kept to draw.
///
/// A command can print megabytes and the terminal shows a screenful; what is kept
/// is the tail, and the file the rest went to is what expansion reads.
const TAIL: usize = 4096;

/// How much of the saved output expanding a block reads back.
///
/// The file can be megabytes; a block that is open shows the end of it, which is
/// the part a failure is in, and the read stops where a terminal stops being able
/// to make use of it. The path the summary carries is the rest.
const EXPAND: u64 = 64 * 1024;

/// How many queued turns the status line counts before it stops counting.
const QUEUE_LIMIT: usize = 9;

/// One piece of the transcript.
pub(crate) enum Block {
    /// What the person asked for.
    User(String),
    /// What the model said, and whether it is still being said.
    Reply { text: String, running: bool },
    /// A command, its tail, and how it ended.
    Tool(Tool),
    /// Something the session could not do, or wants read.
    Note(String),
}

pub(crate) struct Tool {
    pub(crate) call_id: CallId,
    pub(crate) description: String,
    pub(crate) command: String,
    pub(crate) output: String,
    pub(crate) state: ToolState,
    pub(crate) exit: Option<i32>,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) output_bytes: Option<u64>,
    pub(crate) output_path: Option<String>,
    pub(crate) binary: bool,
    pub(crate) expanded: bool,
}

/// How a command ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolState {
    Running,
    Ok,
    Failed,
    Stopped,
}

/// What the session is doing, in one phrase.
pub(crate) enum Status {
    Idle,
    Thinking,
    Writing,
    Running(String),
    Retrying(u32),
    Stopping,
}

impl Status {
    pub(crate) fn text(&self) -> String {
        match self {
            Status::Idle => "ready".to_owned(),
            Status::Thinking => "waiting for the model".to_owned(),
            Status::Writing => "writing".to_owned(),
            Status::Running(what) => format!("running {what}"),
            Status::Retrying(attempt) => format!("retrying, attempt {attempt}"),
            Status::Stopping => "stopping".to_owned(),
        }
    }

    pub(crate) fn busy(&self) -> bool {
        !matches!(self, Status::Idle)
    }
}

/// What a keypress asked the surface to do next.
#[derive(PartialEq, Eq)]
pub(crate) enum Action {
    /// Nothing beyond a redraw.
    None,
    /// Send this line.
    Send(String),
    /// Stop the turn that is running.
    Interrupt,
    /// Leave.
    Quit,
}

/// A surface's state for one session.
pub(crate) struct App {
    pub(crate) session: Arc<dyn SessionHandle>,
    pub(crate) blocks: Vec<Block>,
    pub(crate) input: Input,
    pub(crate) history: History,
    pub(crate) model: String,
    /// What the last reply said it cost, which the status line shows.
    pub(crate) usage: Option<Usage>,
    pub(crate) status: Status,
    /// How far up from the newest line the transcript is scrolled.
    pub(crate) scroll: usize,
    /// Turns sent that have not started yet.
    pub(crate) queued: usize,
    pub(crate) quit: bool,
    /// How the last turn ended, which is what the process exits with.
    pub(crate) last: Option<TurnReason>,
    reply: Option<usize>,
}

impl App {
    /// A surface over `session`, with whatever the session already said.
    pub(crate) fn new(session: Arc<dyn SessionHandle>, model: String, history: History) -> Self {
        Self {
            session,
            blocks: Vec::new(),
            input: Input::default(),
            history,
            model,
            usage: None,
            status: Status::Idle,
            scroll: 0,
            queued: 0,
            quit: false,
            last: None,
            reply: None,
        }
    }

    /// The transcript a resumed session already has.
    ///
    /// A tool call in the transcript is paired with the result the log kept for it,
    /// so an old turn redraws the way it ran: the same block, the same output, and
    /// the same reason the command ended the way it did.
    pub(crate) fn preload(&mut self, messages: &[Message], warnings: &[String]) {
        let mut calls: Vec<(CallId, usize)> = Vec::new();
        for message in messages {
            match message {
                Message::User { .. } => {
                    self.blocks.push(Block::User(message.text()));
                    self.reply = None;
                }
                Message::Assistant {
                    content,
                    tool_calls,
                } => {
                    if !content.trim().is_empty() {
                        self.blocks.push(Block::Reply {
                            text: content.clone(),
                            running: false,
                        });
                        self.reply = Some(self.blocks.len() - 1);
                    }
                    for call in tool_calls {
                        let command = field(&call.arguments_raw, "command");
                        let description = field(&call.arguments_raw, "description");
                        calls.push((call.call_id.clone(), self.blocks.len()));
                        self.blocks.push(Block::Tool(Tool {
                            call_id: call.call_id.clone(),
                            description: if description.is_empty() {
                                call.name.clone()
                            } else {
                                description
                            },
                            command,
                            output: String::new(),
                            state: ToolState::Ok,
                            exit: None,
                            duration_ms: None,
                            output_bytes: None,
                            output_path: None,
                            binary: false,
                            expanded: false,
                        }));
                        self.reply = None;
                    }
                }
                Message::Tool {
                    tool_call_id,
                    content,
                } => {
                    if let Some((_, at)) = calls.iter().find(|(id, _)| id == tool_call_id)
                        && let Some(Block::Tool(tool)) = self.blocks.get_mut(*at)
                    {
                        tool.output = tail(content);
                    }
                }
            }
        }
        for warning in warnings {
            self.blocks.push(Block::Note(warning.clone()));
        }
        self.status = Status::Idle;
    }

    /// Fold one stream item in.
    pub(crate) fn apply(&mut self, item: StreamItem) -> bool {
        match item {
            StreamItem::Lagged { dropped } => {
                self.blocks.push(Block::Note(format!(
                    "{dropped} events were dropped: this surface could not keep up"
                )));
                true
            }
            StreamItem::Event(event) => self.event(*event),
        }
    }

    fn event(&mut self, event: Event) -> bool {
        match event.payload {
            EventPayload::SessionResumed { .. } => false,
            EventPayload::ModelChanged { model, .. } => {
                self.model = model;
                true
            }
            EventPayload::SessionCreated { model, .. } => {
                self.model = model;
                false
            }
            EventPayload::UserMessage { content, .. } => {
                let text = content
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Text { text } => Some(text.as_str()),
                        ContentPart::Image { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if !text.trim().is_empty() {
                    self.blocks.push(Block::User(text));
                }
                self.reply = None;
                true
            }
            EventPayload::TurnStarted { .. } => {
                self.status = Status::Thinking;
                self.queued = self.queued.saturating_sub(1);
                true
            }
            EventPayload::ModelRetry { attempt, .. } => {
                self.status = Status::Retrying(attempt);
                true
            }
            EventPayload::ModelDelta { text, .. } => {
                let Some(text) = text.filter(|text| !text.is_empty()) else {
                    return false;
                };
                self.reply_text().push_str(&text);
                self.status = Status::Writing;
                self.scroll = 0;
                true
            }
            EventPayload::ModelResponse { text, usage, .. } => {
                self.usage = Some(usage);
                // The reply is authoritative: a delta lost to a lag is made good by
                // what the response says the message was.
                let at = self.reply_slot();
                if let Some(Block::Reply { text: said, .. }) = self.blocks.get_mut(at)
                    && !text.is_empty()
                {
                    *said = text;
                }
                true
            }
            EventPayload::ModelError { message, .. } => {
                self.blocks
                    .push(Block::Note(format!("the model failed: {message}")));
                true
            }
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                ..
            } => {
                self.status = Status::Running(description.clone());
                self.blocks.push(Block::Tool(Tool {
                    call_id,
                    description,
                    command,
                    output: String::new(),
                    state: ToolState::Running,
                    exit: None,
                    duration_ms: None,
                    output_bytes: None,
                    output_path: None,
                    binary: false,
                    expanded: false,
                }));
                self.reply = None;
                self.scroll = 0;
                true
            }
            EventPayload::ToolOutput { call_id, data } => {
                let Some(Block::Tool(tool)) = self.tool(&call_id) else {
                    return false;
                };
                tool.output.push_str(&data);
                tool.output_bytes = Some(tool.output.len() as u64);
                if tool.output.len() > TAIL {
                    let cut = tool.output.len() - TAIL;
                    let cut = tool.output[cut..]
                        .find(char::is_whitespace)
                        .map_or(cut, |at| cut + at);
                    tool.output.replace_range(..cut, "");
                }
                true
            }
            EventPayload::ToolFinished {
                call_id,
                exit_code,
                timed_out,
                interrupted,
                duration_ms,
                output_inline,
                output_path,
                output_bytes,
                binary,
                ..
            } => {
                let Some(Block::Tool(tool)) = self.tool(&call_id) else {
                    return false;
                };
                tool.exit = exit_code;
                tool.duration_ms = Some(duration_ms);
                tool.output_path = output_path;
                tool.output_bytes = Some(output_bytes);
                tool.binary = binary;
                tool.output = tail(&output_inline);
                tool.state = if interrupted {
                    ToolState::Stopped
                } else if timed_out || exit_code.is_some_and(|code| code != 0) {
                    ToolState::Failed
                } else {
                    ToolState::Ok
                };
                true
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
            } => {
                self.blocks
                    .push(Block::Note(format!("{plugin} refused a command: {reason}")));
                let _ = call_id;
                true
            }
            EventPayload::PluginError {
                plugin, message, ..
            } => {
                self.blocks
                    .push(Block::Note(format!("{plugin} failed: {message}")));
                true
            }
            EventPayload::ChildSpawned { child_id, .. } => {
                self.blocks
                    .push(Block::Note(format!("started session {child_id}")));
                true
            }
            EventPayload::TurnFinished {
                reason, stopped_by, ..
            } => {
                if let Some(Block::Reply { running, .. }) =
                    self.reply.and_then(|at| self.blocks.get_mut(at))
                {
                    *running = false;
                }
                self.status = Status::Idle;
                self.queued = self.queued.saturating_sub(1);
                self.last = Some(reason);
                if let Some(stopped) = stopped_by {
                    self.blocks
                        .push(Block::Note(format!("the turn was stopped by {stopped:?}")));
                }
                true
            }
            EventPayload::Warning { message, .. } => {
                self.blocks.push(Block::Note(message));
                true
            }
            _ => false,
        }
    }

    /// The reply being written, started if the model has begun one.
    fn reply_text(&mut self) -> &mut String {
        let at = self.reply_slot();
        match &mut self.blocks[at] {
            Block::Reply { text, running } => {
                *running = true;
                text
            }
            _ => unreachable!("the slot is a reply"),
        }
    }

    /// Where the reply being written goes, appending one when it is not open.
    fn reply_slot(&mut self) -> usize {
        if let Some(at) = self.reply
            && matches!(self.blocks.get(at), Some(Block::Reply { .. }))
        {
            return at;
        }
        self.blocks.push(Block::Reply {
            text: String::new(),
            running: true,
        });
        self.reply = Some(self.blocks.len() - 1);
        self.blocks.len() - 1
    }

    /// The block for `call_id`, when there is one.
    fn tool(&mut self, call_id: &CallId) -> Option<&mut Block> {
        self.blocks.iter_mut().find(|block| match block {
            Block::Tool(tool) => &tool.call_id == call_id,
            _ => false,
        })
    }

    /// Send what is in the line, if anything is.
    pub(crate) fn sent(&mut self, line: String) {
        self.history.push(&line).ok();
        self.reply = None;
        self.status = Status::Thinking;
        self.queued += 1;
        self.scroll = 0;
    }

    /// The turn that is over, once it is.
    pub(crate) fn finished(&mut self, outcome: &TurnOutcome) {
        self.last = Some(outcome.reason);
        self.status = Status::Idle;
    }

    /// What a keypress does.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c') if ctrl => self.interrupt(),
            KeyCode::Char('o') if ctrl => {
                self.expand();
                Action::None
            }
            KeyCode::Char('j') if ctrl => {
                self.input.insert("\n");
                Action::None
            }
            KeyCode::Char('a') if ctrl => {
                self.input.line_start();
                Action::None
            }
            KeyCode::Char('e') if ctrl => {
                self.input.line_end();
                Action::None
            }
            KeyCode::Char('u') if ctrl => {
                self.input.clear();
                Action::None
            }
            KeyCode::Char('w') if ctrl => {
                self.input.delete_word();
                Action::None
            }
            KeyCode::Char(ch) if !ctrl => {
                self.input.insert(&ch.to_string());
                Action::None
            }
            KeyCode::Enter if alt => {
                self.input.insert("\n");
                Action::None
            }
            KeyCode::Enter => {
                if self.input.is_empty() {
                    return Action::None;
                }
                Action::Send(self.input.take())
            }
            KeyCode::Backspace => {
                self.input.backspace();
                Action::None
            }
            KeyCode::Delete => {
                self.input.delete();
                Action::None
            }
            KeyCode::Left => {
                self.input.left();
                Action::None
            }
            KeyCode::Right => {
                self.input.right();
                Action::None
            }
            KeyCode::Home if ctrl => {
                self.scroll = usize::MAX;
                Action::None
            }
            KeyCode::End if ctrl => {
                self.scroll = 0;
                Action::None
            }
            KeyCode::Home => {
                self.input.line_start();
                Action::None
            }
            KeyCode::End => {
                self.input.line_end();
                Action::None
            }
            KeyCode::Up if self.input.on_first_line() => {
                if let Some(previous) = self.history.previous(self.input.text()) {
                    self.input.replace(previous);
                }
                Action::None
            }
            KeyCode::Down if self.input.on_last_line() => {
                if let Some(next) = self.history.next() {
                    self.input.replace(next);
                }
                Action::None
            }
            KeyCode::Up => {
                self.input.up_line();
                Action::None
            }
            KeyCode::Down => {
                self.input.down_line();
                Action::None
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_add(10);
                Action::None
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                Action::None
            }
            KeyCode::Esc if self.status.busy() => self.interrupt(),
            KeyCode::Esc => {
                self.collapse();
                Action::None
            }
            _ => Action::None,
        }
    }

    /// What ctrl-c does, which depends on what is happening.
    ///
    /// A busy session is interrupted, a line with text in it is thrown away, and
    /// otherwise the surface leaves. Leaving is safe because the session is closed
    /// the way a turn that completed is, and the id to resume it by is printed.
    pub(crate) fn interrupt(&mut self) -> Action {
        if self.status.busy() {
            self.status = Status::Stopping;
            return Action::Interrupt;
        }
        if self.input.is_empty() {
            return Action::Quit;
        }
        self.input.clear();
        Action::None
    }

    /// Open every command block.
    fn expand(&mut self) {
        for block in &mut self.blocks {
            let Block::Tool(tool) = block else { continue };
            tool.expanded = true;
            if tool
                .output_bytes
                .is_some_and(|bytes| bytes > tool.output.len() as u64)
                && let Some(path) = &tool.output_path
                && let Some(more) = read_tail(path, EXPAND)
            {
                tool.output = more;
            }
        }
    }

    /// Close every command block.
    fn collapse(&mut self) {
        for block in &mut self.blocks {
            if let Block::Tool(tool) = block {
                tool.expanded = false;
            }
        }
    }

    /// The queue count as the status line says it.
    pub(crate) fn queue_text(&self) -> Option<String> {
        match self.queued {
            0 => None,
            queued if queued > QUEUE_LIMIT => Some(format!("{QUEUE_LIMIT}+ queued")),
            queued => Some(format!("{queued} queued")),
        }
    }
}

/// The end of a file, at most `max` bytes, cut at a line break.
///
/// Reading it is best effort: the file belongs to the executor, and a block that
/// cannot read one keeps the tail it already had.
fn read_tail(path: &str, max: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let from = len.saturating_sub(max);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(if from == 0 { text } else { tail(&text) })
}

/// The last `TAIL` bytes of `text`, cut at a line break where there is one.
fn tail(text: &str) -> String {
    if text.len() <= TAIL {
        return text.to_owned();
    }
    let cut = text.len() - TAIL;
    let cut = text[cut..].find('\n').map_or(cut, |at| cut + at + 1);
    text[cut..].to_owned()
}

/// One field of a tool call's arguments, as a string.
///
/// The arguments are kept as the model sent them, so a block reads them the way the
/// model wrote them rather than failing to render because one field is missing.
fn field(arguments: &str, name: &str) -> String {
    serde_json::from_str::<serde_json::Value>(arguments)
        .ok()
        .and_then(|value| {
            value
                .get(name)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_tail_is_cut_at_a_line_break() {
        let text = format!("{}\nlast line\n", "x".repeat(TAIL * 2));
        let kept = tail(&text);
        assert!(kept.len() <= TAIL);
        assert!(kept.ends_with("last line\n"));
    }
}
