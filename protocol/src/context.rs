//! What a session's context holds, as a command that reports or edits it reads it.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::{ContextEdit, MsgId};

/// One message a context edit can name.
///
/// A tool result has no entry of its own: its size is counted into the assistant
/// message that made the call, which is also what an edit of that message
/// removes.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContextEntry {
    pub id: MsgId,
    /// `user`, `assistant`, or `outside` for text that came from somewhere else.
    pub role: Cow<'static, str>,
    /// The text this message adds to what the model is sent, in bytes: its own, the
    /// reasoning that goes back with it on an endpoint that takes it, and the
    /// results of its tool calls. It is what dropping it would take out.
    pub bytes: usize,
    /// How many of [`bytes`](Self::bytes) are the results of its tool calls.
    #[serde(default)]
    pub output_bytes: usize,
    /// How many of [`output_bytes`](Self::output_bytes) came from commands that use an MCP
    /// server: its instructions, its tools, and what they answered.
    #[serde(default)]
    pub mcp_bytes: usize,
    /// A user message delivered into a turn that was already running. It sits
    /// inside that turn rather than opening one, so a caller that looks for where
    /// the last turn began must not stop at it.
    pub steered: bool,
    /// An assistant message that called tools. The last one of a turn that did not
    /// is the turn's answer, so a caller can tell the work from what was said.
    #[serde(default)]
    pub tool_calls: bool,
}

impl ContextEntry {
    /// An entry that did not arrive as a steer.
    #[must_use]
    pub fn new(id: impl Into<MsgId>, role: impl Into<Cow<'static, str>>, bytes: usize) -> Self {
        Self {
            id: id.into(),
            role: role.into(),
            bytes,
            output_bytes: 0,
            mcp_bytes: 0,
            steered: false,
            tool_calls: false,
        }
    }

    with_fields!(
        with_output_bytes => output_bytes: usize,
        with_mcp_bytes => mcp_bytes: usize,
        with_steered => steered: bool,
        with_tool_calls => tool_calls: bool,
    );
}

/// What a session's context holds and how full it is, for a command that
/// reports it or edits it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContextInfo {
    /// Every message an edit can name, in transcript order.
    pub entries: Vec<ContextEntry>,
    /// The input tokens the model last reported for a request, when one has.
    pub last_input_tokens: Option<u64>,
    /// The model's context window in tokens, when anything states it.
    pub limit: Option<u64>,
    /// Who stated [`limit`](Self::limit), in words such as `your config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_source: Option<String>,
    /// The summarizer model's context window in tokens, when it is known, so
    /// what that model is given can be sized to it.
    pub summarizer_limit: Option<u64>,
    /// The edits made so far, in log order.
    pub edits: Vec<ContextEdit>,
    /// Whether the model's endpoint has a prompt cache this session speaks of:
    /// false when its `caching.mode` is `none`, and for a context no session
    /// built. An edit or a compaction says what it does to that cache only when
    /// this is set.
    pub prompt_cache: bool,
    /// Whether the endpoint's last answer was a refusal to take the request for
    /// being longer than the model's window. Set when such a failure ends a
    /// turn and cleared by the next reply, so a surface can say why the meter
    /// is full even though no reply reported a count.
    pub rejected_for_length: bool,
    /// How many of [`edits`](Self::edits) the request behind
    /// [`last_input_tokens`](Self::last_input_tokens) already carried. More edits
    /// than this means the count describes a context that has since changed.
    #[serde(default)]
    pub measured_edits: usize,
}

impl ContextInfo {
    with_fields!(
        with_entries => entries: Vec<ContextEntry>,
        with_last_input_tokens => last_input_tokens: Option<u64>,
        with_limit => limit: Option<u64>,
        with_limit_source => limit_source: Option<String>,
        with_summarizer_limit => summarizer_limit: Option<u64>,
        with_edits => edits: Vec<ContextEdit>,
        with_prompt_cache => prompt_cache: bool,
        with_rejected_for_length => rejected_for_length: bool,
        with_measured_edits => measured_edits: usize,
    );

    /// How full the context is, without what it holds. An edit since the last request
    /// makes its count one of another context, so there is none until the next reply.
    #[must_use]
    pub fn in_use(&self) -> ContextUse {
        ContextUse {
            used: self
                .last_input_tokens
                .filter(|_| self.edits.len() <= self.measured_edits),
            window: self.limit,
            parts: Vec::new(),
        }
    }
}

/// How full a session's context is.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContextUse {
    /// The input tokens of the last request, when they are known and nothing was edited
    /// since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    /// The model's context window in tokens, when anything states it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    /// What the context is made of: what every request begins with, then `Conversation` and
    /// `Command output` when [`used`](Self::used) is known. What came from commands that use an
    /// MCP server is in `MCP servers` and not in `Command output`. Empty when the prompt is not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<ContextPart>,
}

impl ContextUse {
    with_fields!(
        with_used => used: Option<u64>,
        with_window => window: Option<u64>,
        with_parts => parts: Vec<ContextPart>,
    );
}

/// One kind of thing that the context holds.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContextPart {
    /// What a person calls it, such as `System prompt`, `Skills`, or `Conversation`.
    pub name: String,
    /// The estimated tokens it takes.
    pub tokens: u64,
}

impl ContextPart {
    /// The part `name`, which takes about `tokens`.
    #[must_use]
    pub fn new(name: impl Into<String>, tokens: u64) -> Self {
        Self {
            name: name.into(),
            tokens,
        }
    }
}

/// The bytes of a system prompt by what a person calls each part, from the id, the bytes, and
/// the text of its contributions. The system prompt itself comes first and the others in their
/// order. Those of one plugin are one part, which has the plugin's name. The lines of MCP
/// servers in the command index are told from the other commands by the text, which may be
/// empty where it is not known.
#[must_use]
pub fn prompt_shares<'a>(
    contributions: impl IntoIterator<Item = (&'a str, usize, &'a str)>,
) -> Vec<(String, usize)> {
    let mut shares = vec![(SYSTEM_PROMPT.to_owned(), 0)];
    let mut add =
        |name: String, bytes: usize| match shares.iter_mut().find(|(known, _)| *known == name) {
            Some((_, sum)) => *sum += bytes,
            None => shares.push((name, bytes)),
        };
    for (id, bytes, text) in contributions {
        let index = if id == COMMAND_INDEX { text } else { "" };
        let lines = index.split_inclusive('\n');
        let servers: usize = lines
            .filter(|line| line.starts_with("- mcp-"))
            .map(str::len)
            .sum();
        let servers = servers.min(bytes);
        add(prompt_part(id), bytes - servers);
        if servers > 0 {
            add(MCP_SERVERS.to_owned(), servers);
        }
    }
    shares.retain(|(_, bytes)| *bytes > 0);
    shares
}

/// What a person calls the part of the prompt that Servo wrote, or an agent was started with.
const SYSTEM_PROMPT: &str = "System prompt";

/// What a person calls all that the model is sent of MCP servers.
pub const MCP_SERVERS: &str = "MCP servers";

/// The contribution that lists the commands, a line for each.
const COMMAND_INDEX: &str = "core.index";

/// What a person calls the contribution `id`, which begins with who made it.
fn prompt_part(id: &str) -> String {
    let owner = id.split_once('.').map_or(id, |(owner, _)| owner);
    match (owner, id) {
        (_, COMMAND_INDEX) => "Commands".to_owned(),
        // The skills that an agent was started with.
        (_, "agent.skills") => "Skills".to_owned(),
        ("core" | "agent" | "", _) => SYSTEM_PROMPT.to_owned(),
        _ => {
            let words = owner.replace(['-', '_'], " ");
            let mut letters = words.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            first.chain(letters).collect()
        }
    }
}

#[cfg(test)]
mod tests;
