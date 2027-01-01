//! What an editor shows of a conversation, made from its blocks.
//!
//! An editor only ever adds to a text, and replaces the parts of a tool call. So what was
//! said of each block that is still being written is kept, to say the rest of it.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::view::{
    Block, BlockId, BlockKind, BlockPart, BlockState, CommandBlock, CommandOutput, CommandState,
    ViewText,
};

use crate::acp::{Chunk, Content, SessionUpdate, ToolCall, ToolContent, ToolStatus};
use crate::text;

/// How much of the end of an output is shown while its command runs, in bytes.
const OUTPUT_MOST: usize = 32 * 1024;

/// How an editor is told of what a command prints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Output {
    /// As text, sent anew each time.
    #[default]
    Text,
    /// Into a terminal that only shows it, by this name of the message's `_meta`.
    Terminal(&'static str),
}

/// What the editor has of one conversation.
#[derive(Default)]
pub(crate) struct Drawing {
    output: Output,
    /// The blocks that are still being written.
    live: HashMap<BlockId, Live>,
    done: HashSet<BlockId>,
    /// What the last thing was, since some editors run two texts together.
    last: Option<Voice>,
    /// How many lines were said that are no block.
    lines: u64,
}

enum Live {
    /// What was said of it, and in which voice, whatever else was said meanwhile.
    Text(Voice, String),
    Command(Box<Shown>),
}

/// A command as the editor has it.
struct Shown {
    command: CommandBlock,
    /// The end of what its terminal was given.
    given: String,
    /// It printed something that the editor was not told of.
    behind: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Voice {
    Agent,
    Thought,
}

impl Drawing {
    pub(crate) fn new(output: Output) -> Self {
        Self {
            output,
            ..Self::default()
        }
    }

    /// What to say of `block`, which is new or not as it was.
    pub(crate) fn block(&mut self, block: &Block) -> Vec<SessionUpdate> {
        match &block.kind {
            BlockKind::Reply(reply) => self.text(block, Voice::Agent, &reply.markdown),
            BlockKind::Thought(thought) => self.text(block, Voice::Thought, &thought.markdown),
            BlockKind::Command(command) | BlockKind::Shell(command) => self.command(block, command),
            BlockKind::User(user) => {
                if !self.done.insert(block.id) {
                    return Vec::new();
                }
                self.last = None;
                let mut said = vec![user.message.clone()];
                let files = user.attachments.iter();
                said.extend(files.map(|file| text::code(file.name.as_deref().unwrap_or("a file"))));
                vec![SessionUpdate::UserMessageChunk(Chunk {
                    content: Content::text(said.join("\n\n")),
                    message_id: block.id.to_string(),
                })]
            }
            BlockKind::Outside(outside) => {
                let quoted: Vec<String> = text::spelled(&outside.message)
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect();
                let from = text::plain(&outside.from);
                self.once(block, &format!("From {from}:\n\n{}", quoted.join("\n")))
            }
            BlockKind::Warning(warning) => {
                self.once(block, &hinted(&block.text, warning.hint.as_deref()))
            }
            BlockKind::Failure(failure) => {
                self.once(block, &hinted(&block.text, failure.hint.as_deref()))
            }
            // Asked, and said where it was asked.
            BlockKind::Question(_)
            | BlockKind::Permission(_)
            | BlockKind::Sandbox(_)
            | BlockKind::Grant(_) => Vec::new(),
            BlockKind::TurnEnd(end) => match &end.stopped_by {
                Some(_) => self.once(block, &text::plain(&block.text)),
                None => Vec::new(),
            },
            _ if block.state == BlockState::Live => Vec::new(),
            _ => self.once(block, &text::plain(&block.text)),
        }
    }

    /// What to say of more text of a block.
    pub(crate) fn more(&mut self, more: &ViewText) -> Vec<SessionUpdate> {
        match self.live.get_mut(&more.id) {
            Some(Live::Text(voice, said)) if more.part == BlockPart::Markdown => {
                said.push_str(&more.add);
                vec![spoken(*voice, more.id.to_string(), more.add.clone())]
            }
            Some(Live::Command(shown)) if more.part == BlockPart::Output => {
                let output = shown.command.output.get_or_insert_default();
                output.end.push_str(&more.add);
                if output.end.len() > 2 * OUTPUT_MOST {
                    let from = output
                        .end
                        .ceil_char_boundary(output.end.len() - OUTPUT_MOST);
                    output.end.drain(..from);
                    output.more = true;
                }
                match self.output {
                    Output::Text => {
                        shown.behind = true;
                        Vec::new()
                    }
                    Output::Terminal(key) => {
                        shown.gave(&more.add);
                        vec![printed(more.id, key, &more.add)]
                    }
                }
            }
            _ => Vec::new(),
        }
    }

    /// Whether a command printed something that the editor was not told of.
    pub(crate) fn is_behind(&self) -> bool {
        let mut live = self.live.values();
        live.any(|live| matches!(live, Live::Command(shown) if shown.behind))
    }

    /// Say what commands printed meanwhile. Each time all of it goes out again, so this is for
    /// now and then.
    pub(crate) fn catch_up(&mut self) -> Vec<SessionUpdate> {
        let live = self.live.iter_mut();
        live.filter_map(|(id, live)| match live {
            Live::Command(shown) if shown.behind => {
                shown.behind = false;
                Some(SessionUpdate::ToolCallUpdate(ToolCall {
                    tool_call_id: id.to_string(),
                    content: Some(written(&shown.command)),
                    ..ToolCall::default()
                }))
            }
            _ => None,
        })
        .collect()
    }

    /// The block is not part of the conversation after all. What was said cannot be taken back.
    pub(crate) fn removed(&mut self, id: BlockId) -> Vec<SessionUpdate> {
        match self.live.remove(&id) {
            Some(Live::Command(_)) => vec![SessionUpdate::ToolCallUpdate(ToolCall {
                tool_call_id: id.to_string(),
                status: Some(ToolStatus::Failed),
                content: Some(vec![ToolContent::text("It did not run.")]),
                ..ToolCall::default()
            })],
            Some(Live::Text(Voice::Agent, said)) if !said.is_empty() => {
                self.line("_This reply broke off. What it says from here on takes its place._")
            }
            _ => Vec::new(),
        }
    }

    /// A line of Markdown that is no block.
    pub(crate) fn line(&mut self, markdown: &str) -> Vec<SessionUpdate> {
        self.lines += 1;
        let id = format!("line-{}", self.lines);
        vec![self.speak(Voice::Agent, id, markdown)]
    }

    /// Something else than text was shown.
    pub(crate) fn interrupted(&mut self) {
        self.last = None;
    }

    /// Take `block` for one that the editor has already.
    pub(crate) fn pass_over(&mut self, block: &Block) {
        self.done.insert(block.id);
    }

    fn once(&mut self, block: &Block, markdown: &str) -> Vec<SessionUpdate> {
        match self.done.insert(block.id) {
            true => vec![self.speak(Voice::Agent, block.id.to_string(), markdown)],
            false => Vec::new(),
        }
    }

    fn text(&mut self, block: &Block, voice: Voice, markdown: &str) -> Vec<SessionUpdate> {
        if self.done.contains(&block.id) {
            return Vec::new();
        }
        let id = block.id.to_string();
        let mut said = match self.live.remove(&block.id) {
            Some(Live::Text(_, said)) => said,
            _ => String::new(),
        };
        let mut updates = Vec::new();
        match markdown.strip_prefix(said.as_str()) {
            Some("") => {}
            Some(rest) if said.is_empty() => updates.push(self.speak(voice, id, rest)),
            Some(rest) => updates.push(spoken(voice, id, rest.to_owned())),
            // It is another text than the one that was said, so that is said whole.
            None => updates.push(self.speak(voice, format!("{id}-again"), markdown)),
        }
        markdown.clone_into(&mut said);
        match block.state {
            BlockState::Done => {
                self.done.insert(block.id);
            }
            _ => {
                self.live.insert(block.id, Live::Text(voice, said));
            }
        }
        updates
    }

    /// Start to say something, apart from what was said before it.
    fn speak(&mut self, voice: Voice, id: String, markdown: &str) -> SessionUpdate {
        let apart = match self.last.replace(voice) == Some(voice) {
            true => "\n\n",
            false => "",
        };
        spoken(voice, id, format!("{apart}{markdown}"))
    }

    fn command(&mut self, block: &Block, command: &CommandBlock) -> Vec<SessionUpdate> {
        // What the model has not finished writing can still be taken away.
        if command.ran == CommandState::Writing {
            return Vec::new();
        }
        let id = block.id.to_string();
        let mut updates = Vec::new();
        let given = match self.live.remove(&block.id) {
            Some(Live::Command(shown)) => Some(shown.given),
            // One that ended can still change, such as when it went on as a job.
            _ => self.done.contains(&block.id).then(String::new),
        };
        let is_new = given.is_none();
        let again = self.done.contains(&block.id);
        let mut shown = Shown {
            command: command.clone(),
            given: given.unwrap_or_default(),
            behind: false,
        };
        let mut call = ToolCall {
            tool_call_id: id.clone(),
            title: Some(title(command)),
            status: Some(status(command)),
            ..ToolCall::default()
        };
        match self.output {
            Output::Text => call.content = Some(written(command)),
            Output::Terminal(_) if is_new => {
                call.content = Some(vec![
                    ToolContent::text(line_of(command)),
                    ToolContent::Terminal {
                        terminal_id: id.clone(),
                    },
                ]);
                let mut info = json!({"terminal_id": id});
                if let Some(dir) = &command.dir {
                    info["cwd"] = json!(dir);
                }
                call.meta = Some(json!({"terminal_info": info}));
            }
            Output::Terminal(_) => {}
        }
        if is_new {
            self.last = None;
            call.kind = Some("execute");
            updates.push(SessionUpdate::ToolCall(call));
        } else {
            updates.push(SessionUpdate::ToolCallUpdate(call));
        }
        if let Output::Terminal(key) = self.output
            && !again
        {
            let missing = shown.missing();
            if !missing.is_empty() {
                updates.push(printed(block.id, key, &missing));
                shown.gave(&missing);
            }
            if block.state == BlockState::Done {
                let mut said = Vec::new();
                said.extend(footer(command));
                if !said.is_empty() {
                    let said = format!("\n{}\n", said.join("\n"));
                    updates.push(printed(block.id, key, &said));
                }
                updates.push(SessionUpdate::ToolCallUpdate(ToolCall {
                    tool_call_id: id.clone(),
                    meta: Some(json!({"terminal_exit": {
                        "terminal_id": id,
                        "exit_code": command.exit_code,
                        "signal": command.signal.map(|signal| signal.to_string()),
                    }})),
                    ..ToolCall::default()
                }));
            }
        }
        match block.state {
            BlockState::Done => {
                self.done.insert(block.id);
            }
            _ => {
                self.live.insert(block.id, Live::Command(Box::new(shown)));
            }
        }
        updates
    }
}

impl Shown {
    /// How much of the end is kept to find the place again.
    const KNOWN: usize = 256;

    fn gave(&mut self, text: &str) {
        self.given.push_str(text);
        if self.given.len() > 4 * Self::KNOWN {
            let from = self.given.len() - Self::KNOWN;
            let from = self.given.ceil_char_boundary(from);
            self.given.drain(..from);
        }
    }

    /// What the terminal was not given of the output as it is now.
    fn missing(&self) -> String {
        let Some(output) = &self.command.output else {
            return String::new();
        };
        if self.given.is_empty() {
            return whole(output);
        }
        let from = self.given.len().saturating_sub(Self::KNOWN);
        let known = &self.given[self.given.ceil_char_boundary(from)..];
        match output.end.rfind(known) {
            Some(at) => output.end[at + known.len()..].to_owned(),
            None if known.ends_with(&output.end) => String::new(),
            // Pieces were left out for an editor that is slow.
            None => format!("\n[...]\n{}", output.end),
        }
    }
}

fn hinted(text: &str, hint: Option<&str>) -> String {
    text::plain(&text::with_hint(text, hint))
}

fn spoken(voice: Voice, id: String, markdown: String) -> SessionUpdate {
    let chunk = Chunk {
        content: Content::text(markdown),
        message_id: id,
    };
    match voice {
        Voice::Agent => SessionUpdate::AgentMessageChunk(chunk),
        Voice::Thought => SessionUpdate::AgentThoughtChunk(chunk),
    }
}

fn printed(id: BlockId, key: &'static str, data: &str) -> SessionUpdate {
    let id = id.to_string();
    let mut meta = serde_json::Map::new();
    meta.insert(key.to_owned(), json!({"terminal_id": id, "data": data}));
    SessionUpdate::ToolCallUpdate(ToolCall {
        tool_call_id: id,
        meta: Some(Value::Object(meta)),
        ..ToolCall::default()
    })
}

fn title(command: &CommandBlock) -> String {
    let said = command.description.as_deref().map(str::trim);
    let said = said.filter(|said| !said.is_empty());
    let first = || command.command.trim().lines().next().unwrap_or("bash");
    text::spelled(said.unwrap_or_else(first)).replace('\n', " ")
}

fn status(command: &CommandBlock) -> ToolStatus {
    match command.ran {
        CommandState::Writing | CommandState::Waiting => ToolStatus::Pending,
        CommandState::Running => ToolStatus::InProgress,
        CommandState::Ok | CommandState::Job => ToolStatus::Completed,
        _ => ToolStatus::Failed,
    }
}

fn line_of(command: &CommandBlock) -> String {
    text::block(&text::spelled(&command.command), "sh")
}

/// All that there is to show of a command, for an editor without a terminal.
fn written(command: &CommandBlock) -> Vec<ToolContent> {
    let mut parts = vec![ToolContent::text(line_of(command))];
    let output = command.output.as_ref().map(whole);
    if let Some(output) = output.filter(|output| !output.trim().is_empty()) {
        parts.push(ToolContent::text(text::block(&output, "")));
    }
    let footer = footer(command);
    if !footer.is_empty() {
        let footer: Vec<String> = footer.iter().map(|line| text::plain(line)).collect();
        parts.push(ToolContent::text(footer.join("\n\n")));
    }
    parts
}

fn whole(output: &CommandOutput) -> String {
    if output.binary {
        return format!("[{} bytes that are not text]", output.bytes);
    }
    match &output.start {
        Some(start) => format!("{start}\n[...]\n{}", output.end),
        None if output.more => format!("[...]\n{}", output.end),
        None => output.end.clone(),
    }
}

/// How a command ended, when that is not simply well.
fn footer(command: &CommandBlock) -> Vec<String> {
    let mut said = Vec::new();
    if let Some(job) = &command.job {
        said.push(format!("It goes on as job {job}."));
    }
    if command.timed_out {
        said.push("It ran out of time.".to_owned());
    }
    match (command.exit_code, command.signal) {
        (_, Some(signal)) => said.push(format!("Ended by signal {signal}.")),
        (Some(code), None) if code != 0 => said.push(format!("Exit code {code}.")),
        _ => {}
    }
    if command.ran == CommandState::Stopped {
        said.push("Interrupted.".to_owned());
    }
    if let Some(problem) = &command.problem {
        said.push(text::with_hint(&problem.message, problem.hint.as_deref()));
    }
    said
}

#[cfg(test)]
mod tests;
