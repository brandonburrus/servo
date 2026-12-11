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
                    // One result per call occurrence: a provider may reuse an id,
                    // and the second call's result belongs to the second block.
                    let paired = calls
                        .iter()
                        .position(|(id, _)| id == tool_call_id)
                        .map(|at| calls.remove(at).1);
                    if let Some(Block::Tool(tool)) = paired.and_then(|at| self.blocks.get_mut(at)) {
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
                if !text.is_empty() {
                    let at = self.reply_slot();
                    if let Some(Block::Reply { text: said, .. }) = self.blocks.get_mut(at) {
                        *said = text;
                    }
                }
                self.finish_reply();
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
                self.finish_reply();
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
                    let cut = boundary(&tool.output, tool.output.len() - TAIL);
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
                // A call that never started can still finish: malformed arguments
                // take that path, and what the executor said about them is the only
                // record of why the command did not run.
                if self.tool(&call_id).is_none() {
                    let said = output_inline.trim();
                    if !said.is_empty() {
                        self.blocks.push(Block::Note(said.to_owned()));
                    }
                    self.status = Status::Thinking;
                    return true;
                }
                let Some(Block::Tool(tool)) = self.tool(&call_id) else {
                    return false;
                };
                tool.exit = exit_code;
                tool.duration_ms = Some(duration_ms);
                tool.output_path = output_path;
                tool.output_bytes = Some(output_bytes);
                tool.binary = binary;
                tool.output = tail(&output_inline);
                // An exit code has to say zero to be a success: a command killed by
                // a signal and one the executor could not launch have none.
                tool.state = if interrupted {
                    ToolState::Stopped
                } else if timed_out || exit_code != Some(0) {
                    ToolState::Failed
                } else {
                    ToolState::Ok
                };
                // The command is done, so the session is waiting on the model again
                // even if the next response is slow to arrive.
                self.status = Status::Thinking;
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
                self.finish_reply();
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
                // Queued turns are counted by their own `TurnStarted`, so finishing
                // one must not decrement another turn's place in the queue.
                self.finish_reply();
                self.status = Status::Idle;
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

    /// The reply is over: it keeps its text, and the next one gets its own block.
    fn finish_reply(&mut self) {
        if let Some(Block::Reply { running, .. }) =
            self.reply.and_then(|at| self.blocks.get_mut(at))
        {
            *running = false;
        }
        self.reply = None;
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

    /// The block `call_id` names, preferring the newest one still running.
    ///
    /// An id can be used more than once in a session, so a finish that arrives
    /// after a second call took the same id belongs to the second block.
    fn tool(&mut self, call_id: &CallId) -> Option<&mut Block> {
        let running = self.blocks.iter().rposition(|block| {
            matches!(block, Block::Tool(tool)
                if &tool.call_id == call_id && tool.state == ToolState::Running)
        });
        let at = running.or_else(|| {
            self.blocks
                .iter()
                .rposition(|block| matches!(block, Block::Tool(tool) if &tool.call_id == call_id))
        })?;
        self.blocks.get_mut(at)
    }

    /// Send what is in the line, if anything is.
    ///
    /// A line typed while a reply is still arriving joins the queue: the reply it
    /// was typed over stays where it is, and the next turn's events establish the
    /// state of the next one.
    pub(crate) fn sent(&mut self, line: String) {
        self.history.push(&line).ok();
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
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::SHIFT) => {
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
    // A read that starts mid-file starts mid-line; the rest of the buffer is what
    // expansion is for and must not be cut back to a preview.
    Some(if from == 0 {
        text
    } else {
        whole_lines(&text, max as usize)
    })
}

/// `text` from its first whole line, keeping at most `max` bytes.
///
/// The read this finishes started mid-file, so its first line is a partial one:
/// it is dropped, unless dropping it would leave nothing, which is what a read of
/// one long line looks like.
fn whole_lines(text: &str, max: usize) -> String {
    let body = match text.split_once('\n') {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => text,
    };
    let cut = boundary(body, body.len().saturating_sub(max));
    body[cut..].to_owned()
}

/// The last `TAIL` bytes of `text`, cut at a line break where there is one.
fn tail(text: &str) -> String {
    if text.len() <= TAIL {
        return text.to_owned();
    }
    let cut = boundary(text, text.len() - TAIL);
    let cut = text[cut..].find('\n').map_or(cut, |at| cut + at + 1);
    text[cut..].to_owned()
}

/// `at`, moved forward to a character boundary.
///
/// A cut counted in bytes can land inside a character: 1,500 of them are 4,500
/// bytes, and there is no such thing as the 404th byte of one.
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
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
    use servo_plugin_api::{ChildSpec, EventStream, ModelInfo, Result as ApiResult, Spawned};
    use servo_protocol::{Message, ReqId, SessionId, SessionSnapshot, ToolCall, TurnId};

    /// A handle nothing is asked of: the surface shapes events, and the frontend
    /// is what talks to the session.
    struct NoSession;

    fn unasked() -> servo_plugin_api::Error {
        servo_plugin_api::Error::Other("the surface does not talk to the session".to_owned())
    }

    #[async_trait::async_trait]
    impl SessionHandle for NoSession {
        fn id(&self) -> SessionId {
            "11111111-1111-1111-1111-111111111111".into()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> ApiResult<Spawned> {
            Err(unasked())
        }

        async fn ask(&self, _task: &str) -> ApiResult<String> {
            Err(unasked())
        }

        async fn send(&self, _input: &str) -> ApiResult<servo_protocol::TurnId> {
            Err(unasked())
        }

        async fn subscribe(&self, _since: Option<u64>) -> ApiResult<EventStream> {
            Err(unasked())
        }

        async fn snapshot(&self) -> ApiResult<SessionSnapshot> {
            Err(unasked())
        }

        async fn interrupt(&self) -> ApiResult<()> {
            Err(unasked())
        }

        async fn wait_idle(&self) -> ApiResult<TurnOutcome> {
            Err(unasked())
        }

        async fn set_model(&self, _spec: &str) -> ApiResult<ModelInfo> {
            Err(unasked())
        }
    }

    fn app() -> App {
        App::new(Arc::new(NoSession), "a/model".to_owned(), History::at(None))
    }

    fn event(payload: EventPayload) -> StreamItem {
        StreamItem::Event(Box::new(Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            payload,
        )))
    }

    fn call(id: &str) -> CallId {
        CallId::from(id.to_owned())
    }

    fn started(id: &str) -> StreamItem {
        event(EventPayload::ToolStarted {
            call_id: call(id),
            description: "listing".to_owned(),
            command: "ls".to_owned(),
            timeout_s: 60,
            shell: None,
        })
    }

    fn finished(id: &str, exit_code: Option<i32>, output: &str) -> StreamItem {
        event(EventPayload::ToolFinished {
            call_id: call(id),
            exit_code,
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: output.to_owned(),
            output_path: None,
            output_bytes: output.len() as u64,
            output_lines: 1,
            binary: false,
        })
    }

    fn delta(text: &str) -> StreamItem {
        event(EventPayload::ModelDelta {
            req_id: ReqId::from("r1".to_owned()),
            text: Some(text.to_owned()),
            tool_call_delta: None,
        })
    }

    /// What the log keeps for a call: the user's message, the call, its result.
    fn exchange(command: &str, output: &str) -> Vec<Message> {
        vec![
            Message::Assistant {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    call_id: call("c1"),
                    name: "bash".to_owned(),
                    arguments_raw: format!("{{\"command\":\"{command}\"}}"),
                }],
            },
            Message::Tool {
                tool_call_id: call("c1"),
                content: output.to_owned(),
            },
        ]
    }

    fn replies(app: &App) -> Vec<&str> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Reply { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn tools(app: &App) -> Vec<&Tool> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Tool(tool) => Some(tool),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_long_tail_is_cut_at_a_line_break() {
        let text = format!("{}\nlast line\n", "x".repeat(TAIL * 2));
        let kept = tail(&text);
        assert!(kept.len() <= TAIL);
        assert!(kept.ends_with("last line\n"));
    }

    /// 1,500 of these are 4,500 bytes, so the tail cut lands inside one unless it
    /// is moved to a character boundary.
    #[test]
    fn a_tail_is_cut_between_characters_rather_than_inside_one() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolOutput {
            call_id: call("c1"),
            data: "日".repeat(1_500),
        }));
        let output = tools(&app)[0].output.clone();
        let kept = tools(&app)[0].output_bytes;
        assert!(!output.is_empty(), "the tail is kept");
        assert!(
            "日".repeat(1_500).contains(&output),
            "the tail is a run of whole characters: {} bytes kept, {kept:?} said",
            output.len()
        );
    }

    /// A provider may use one id twice; the second result belongs to the second
    /// block, and the first keeps the one it was given.
    #[test]
    fn a_result_is_paired_once_so_a_reused_id_pairs_in_order() {
        let mut app = app();
        let messages: Vec<Message> = exchange("ls", "first")
            .into_iter()
            .chain(exchange("pwd", "second"))
            .collect();
        app.preload(&messages, &[]);
        let output: Vec<&str> = tools(&app)
            .iter()
            .map(|tool| tool.output.as_str())
            .collect();
        assert_eq!(output, vec!["first", "second"]);
    }

    #[test]
    fn a_command_finalizes_the_reply_that_named_it() {
        let mut app = app();
        app.apply(delta("running it"));
        app.apply(started("c1"));
        app.apply(delta("the next one"));
        let said = replies(&app);
        assert_eq!(said.len(), 2, "each response gets its own block: {said:?}");
        assert_eq!(said[0], "running it");
        assert_eq!(said[1], "the next one");
    }

    #[test]
    fn a_finish_that_never_started_says_what_the_executor_said() {
        let mut app = app();
        app.apply(finished("c1", None, "the arguments were not valid JSON"));
        assert!(tools(&app).is_empty(), "there is no block to update");
        assert!(
            app.blocks.iter().any(|block| matches!(
                block,
                Block::Note(note) if note.contains("not valid JSON")
            )),
            "the executor's complaint is on screen"
        );
    }

    #[test]
    fn a_command_with_no_exit_code_is_not_a_success() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", None, ""));
        assert!(tools(&app)[0].state == ToolState::Failed);
    }

    #[test]
    fn the_status_waits_for_the_model_again_once_a_command_ends() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), ""));
        assert_eq!(app.status.text(), "waiting for the model");
    }

    #[test]
    fn finishing_a_turn_leaves_the_turns_still_queued() {
        let mut app = app();
        app.sent("second".to_owned());
        app.sent("third".to_owned());
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        assert_eq!(app.queue_text().as_deref(), Some("1 queued"));
        app.apply(event(EventPayload::TurnFinished {
            turn_id: TurnId::from("t1".to_owned()),
            reason: TurnReason::Completed,
            stopped_by: None,
        }));
        assert_eq!(
            app.queue_text().as_deref(),
            Some("1 queued"),
            "the turn that has not started is still queued"
        );
    }

    #[test]
    fn output_belongs_to_the_newest_running_call_with_that_id() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "first"));
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolOutput {
            call_id: call("c1"),
            data: "second".to_owned(),
        }));
        let tools = tools(&app);
        assert_eq!(tools[0].output, "first", "the finished block is untouched");
        assert_eq!(tools[1].output, "second");
    }

    #[test]
    fn a_line_sent_mid_reply_does_not_split_it() {
        let mut app = app();
        app.apply(delta("half an answer"));
        app.sent("queued".to_owned());
        app.apply(delta(", and the rest"));
        assert_eq!(replies(&app), vec!["half an answer, and the rest"]);
    }

    #[test]
    fn shift_enter_inserts_a_newline_instead_of_sending() {
        let mut app = app();
        app.input.insert("first");
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert!(action == Action::None, "the line is not sent");
        assert_eq!(app.input.text(), "first\n");
    }

    #[test]
    fn expanding_keeps_the_whole_file_that_was_read() {
        let path = std::env::temp_dir().join(format!("servo-tui-expand-{}", std::process::id()));
        let body = "x".repeat((EXPAND as usize) * 2);
        std::fs::write(&path, format!("{body}\n")).expect("the output file is written");
        let more = read_tail(path.to_str().unwrap(), EXPAND).expect("the file is read");
        std::fs::remove_file(&path).ok();
        assert_eq!(more.len(), EXPAND as usize, "nothing past the read is kept");
        assert!(
            more.len() > TAIL,
            "the read is shown in full, not cut back to a preview"
        );
    }
}
