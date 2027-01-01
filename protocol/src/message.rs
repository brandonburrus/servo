use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{BlobRef, CallId, OutputAnnotation, ToolDefinition};

/// A piece of user content.
///
/// An attachment never carries its bytes: `blob` names a payload in the
/// session's blob store, so the log stays small and a fork or a replay finds the
/// same bytes by hash. A request carries the bytes beside its messages, in
/// [`ModelRequest::media`].
///
/// Non-exhaustive so a provider plugin's wildcard arm is where it reports a
/// part its dialect cannot send, and a later kind of part does not break it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContentPart {
    Text {
        text: String,
    },
    Image {
        media_type: String,
        blob: BlobRef,
        /// What the person called it, usually the file name. Absent in a log
        /// written before attachments shipped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// A document the model reads whole, such as a PDF.
    Document {
        media_type: String,
        blob: BlobRef,
        /// The name the endpoint is told and a surface shows.
        name: String,
    },
    /// A recording the model listens to. It mirrors [`ContentPart::Document`]: the
    /// bytes live in the blob store, and the name is what the endpoint is told and
    /// a surface shows.
    Audio {
        media_type: String,
        blob: BlobRef,
        name: String,
    },
}

/// Provider-owned metadata attached to one message block.
///
/// The harness never interprets it: a provider stores whatever its dialect
/// needs to carry a block back on a later request, such as a thinking
/// signature or an encrypted reasoning item, and returns it unchanged. It is
/// part of the log because a resumed session must be able to replay the same
/// bytes the live one sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ProviderOpaque(Value);

impl ProviderOpaque {
    /// Hold `value` with its keys sorted, because the hash of a reply covers it.
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self(crate::json::sorted(value))
    }

    #[must_use]
    pub fn value(&self) -> &Value {
        &self.0
    }

    #[must_use]
    pub fn into_value(self) -> Value {
        self.0
    }
}

/// A tool call the assistant made, with its arguments unparsed on purpose: a
/// parse failure is reported back to the model instead of failing the turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ToolCall {
    pub call_id: CallId,
    pub name: String,
    pub arguments_raw: String,
    /// Provider metadata attached to this call, returned untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque: Option<ProviderOpaque>,
}

impl ToolCall {
    #[must_use]
    pub fn new(call_id: CallId, name: String, arguments_raw: String) -> Self {
        Self {
            call_id,
            name,
            arguments_raw,
            opaque: None,
        }
    }

    #[must_use]
    pub fn with_opaque(mut self, opaque: Option<ProviderOpaque>) -> Self {
        self.opaque = opaque;
        self
    }
}

/// Answer text, as one block of an assistant message.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TextBlock {
    pub text: String,
    /// Provider metadata for this text, returned untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque: Option<ProviderOpaque>,
}

impl TextBlock {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            opaque: None,
        }
    }

    #[must_use]
    pub fn with_opaque(mut self, opaque: Option<ProviderOpaque>) -> Self {
        self.opaque = opaque;
        self
    }
}

/// One thought, as one block of an assistant message.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningBlock {
    pub text: String,
    /// Provider metadata for this thought, such as a signature or an
    /// encrypted reasoning item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque: Option<ProviderOpaque>,
}

impl ReasoningBlock {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            opaque: None,
        }
    }

    #[must_use]
    pub fn with_opaque(mut self, opaque: Option<ProviderOpaque>) -> Self {
        self.opaque = opaque;
        self
    }
}

/// One ordered piece of an assistant message.
///
/// The order is the provider's: a reasoning block may follow or precede text,
/// and a tool call sits where the provider emitted it. Each block carries the
/// provider metadata its dialect needs to return it on a later request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AssistantBlock {
    Text(TextBlock),
    Reasoning(ReasoningBlock),
    ToolCall(ToolCall),
}

impl AssistantBlock {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(TextBlock::new(text))
    }

    #[must_use]
    pub fn reasoning(text: impl Into<String>, opaque: Option<ProviderOpaque>) -> Self {
        Self::Reasoning(ReasoningBlock::new(text).with_opaque(opaque))
    }

    #[must_use]
    pub fn tool_call(call: ToolCall) -> Self {
        Self::ToolCall(call)
    }

    #[must_use]
    pub fn opaque(&self) -> Option<&ProviderOpaque> {
        match self {
            Self::Text(block) => block.opaque.as_ref(),
            Self::Reasoning(block) => block.opaque.as_ref(),
            Self::ToolCall(call) => call.opaque.as_ref(),
        }
    }
}

/// A message in the canonical transcript.
///
/// There is no system variant: the system prompt is a field of
/// [`ModelRequest`] and never part of the message list. A developer message is
/// instruction text the harness added on its own, such as a background job's
/// wake-up: it is conversation the model reads, but not words a person typed.
///
/// An assistant message is an ordered list of [`AssistantBlock`]s because the
/// provider decides what order its blocks came in and what metadata it needs
/// back. A tool result is a list of [`ContentPart`]s plus an error flag so a
/// dialect can carry images or a failure a string cannot express.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "role", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Message {
    User {
        content: Vec<ContentPart>,
        /// Who spoke, for an endpoint that tells speakers of one role apart.
        /// Read through [`Message::name`], which treats a blank one as absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Developer {
        content: String,
    },
    /// What agents this session started answered. It goes out in the `user` role,
    /// because an agent may have read hostile text and must not speak with the
    /// harness's authority, and it is a role of its own here because it is never
    /// the owner speaking.
    Report {
        content: String,
    },
    /// Text that somebody gave the session and said is not their own. It goes out in the
    /// `user` role, and it is a role of its own here for the reason a report is.
    Outside {
        /// What was sent, between the parts that say where it came from: see
        /// [`outside_words`].
        content: Vec<ContentPart>,
        /// Where it came from. The content says it to the model.
        from: String,
    },
    Assistant {
        blocks: Vec<AssistantBlock>,
        /// The structured form of the reasoning, verbatim from the endpoint.
        ///
        /// Some endpoints sign or index each fragment of a thought and refuse a
        /// later request whose echo of it was reflowed into plain text, so the
        /// entries are kept exactly as received instead of being derived from
        /// the reasoning blocks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_details: Option<Vec<Value>>,
        /// The field the reasoning text arrived in, when not `reasoning_content`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_field: Option<ReasoningField>,
        /// Which assistant spoke. Read through [`Message::name`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Tool {
        tool_call_id: CallId,
        content: Vec<ContentPart>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
        /// What hooks recorded about the result. No provider encodes it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        annotations: Vec<OutputAnnotation>,
    },
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let role = value
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| serde::de::Error::missing_field("role"))?
            .to_owned();
        let mut object = value.as_object().cloned().unwrap_or_default();
        // A null or mistyped optional field reads as absent, as the other
        // legacy fields below do.
        fn optional<T: serde::de::DeserializeOwned>(
            object: &mut Map<String, Value>,
            key: &str,
        ) -> Option<T> {
            object
                .remove(key)
                .and_then(|value| serde_json::from_value::<Option<T>>(value).ok())
                .flatten()
        }
        match role.as_str() {
            "user" => {
                let content = object
                    .remove("content")
                    .ok_or_else(|| serde::de::Error::missing_field("content"))
                    .and_then(|value| {
                        serde_json::from_value(value).map_err(serde::de::Error::custom)
                    })?;
                let name = optional(&mut object, "name");
                Ok(Self::User { content, name })
            }
            "developer" => {
                let content = object
                    .remove("content")
                    .ok_or_else(|| serde::de::Error::missing_field("content"))
                    .and_then(|value| {
                        serde_json::from_value(value).map_err(serde::de::Error::custom)
                    })?;
                Ok(Self::Developer { content })
            }
            "report" => {
                let content = object
                    .remove("content")
                    .ok_or_else(|| serde::de::Error::missing_field("content"))
                    .and_then(|value| {
                        serde_json::from_value(value).map_err(serde::de::Error::custom)
                    })?;
                Ok(Self::Report { content })
            }
            "outside" => {
                let mut required = |key| {
                    object
                        .remove(key)
                        .ok_or_else(|| serde::de::Error::missing_field(key))
                };
                let content = serde_json::from_value(required("content")?)
                    .map_err(serde::de::Error::custom)?;
                let from =
                    serde_json::from_value(required("from")?).map_err(serde::de::Error::custom)?;
                Ok(Self::Outside { content, from })
            }
            "assistant" => {
                let reasoning_details = optional(&mut object, "reasoning_details");
                let reasoning_field = optional(&mut object, "reasoning_field");
                let name = optional(&mut object, "name");
                if let Some(blocks) = object.remove("blocks") {
                    let blocks =
                        serde_json::from_value(blocks).map_err(serde::de::Error::custom)?;
                    return Ok(Self::Assistant {
                        blocks,
                        reasoning_details,
                        reasoning_field,
                        name,
                    });
                }
                // Schema v2 and earlier wrote the Chat Completions shape:
                // `content`, `tool_calls`, and an optional `reasoning` string.
                let text = object
                    .remove("content")
                    .and_then(|value| serde_json::from_value::<String>(value).ok())
                    .unwrap_or_default();
                let reasoning = object
                    .remove("reasoning")
                    .and_then(|value| serde_json::from_value::<Option<String>>(value).ok())
                    .flatten()
                    .filter(|text| !text.is_empty());
                let calls = object
                    .remove("tool_calls")
                    .and_then(|value| serde_json::from_value::<Vec<ToolCall>>(value).ok())
                    .unwrap_or_default();
                let mut blocks = Vec::new();
                if let Some(reasoning) = reasoning {
                    blocks.push(AssistantBlock::reasoning(reasoning, None));
                }
                if !text.is_empty() {
                    blocks.push(AssistantBlock::text(text));
                }
                blocks.extend(calls.into_iter().map(AssistantBlock::ToolCall));
                Ok(Self::Assistant {
                    blocks,
                    reasoning_details,
                    reasoning_field,
                    name,
                })
            }
            "tool" => {
                let tool_call_id: CallId = object
                    .remove("tool_call_id")
                    .ok_or_else(|| serde::de::Error::missing_field("tool_call_id"))
                    .and_then(|value| {
                        serde_json::from_value(value).map_err(serde::de::Error::custom)
                    })?;
                let content = match object.remove("content") {
                    None => Vec::new(),
                    Some(Value::String(text)) => vec![ContentPart::Text { text }],
                    Some(value) => {
                        serde_json::from_value(value).map_err(serde::de::Error::custom)?
                    }
                };
                let is_error = object
                    .remove("is_error")
                    .and_then(|value| serde_json::from_value::<bool>(value).ok())
                    .unwrap_or(false);
                let annotations = optional(&mut object, "annotations").unwrap_or_default();
                Ok(Self::Tool {
                    tool_call_id,
                    content,
                    is_error,
                    annotations,
                })
            }
            other => Err(serde::de::Error::custom(format!(
                "unknown message role {other}"
            ))),
        }
    }
}

impl Message {
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            content: vec![ContentPart::Text { text: text.into() }],
            name: None,
        }
    }

    #[must_use]
    pub fn developer(text: impl Into<String>) -> Self {
        Self::Developer {
            content: text.into(),
        }
    }

    #[must_use]
    pub fn report(text: impl Into<String>) -> Self {
        Self::Report {
            content: text.into(),
        }
    }

    #[must_use]
    pub fn outside(from: impl Into<String>, content: Vec<ContentPart>) -> Self {
        Self::Outside {
            content,
            from: from.into(),
        }
    }

    #[must_use]
    pub fn assistant(text: impl Into<String>) -> Self {
        Self::Assistant {
            blocks: vec![AssistantBlock::text(text)],
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        }
    }

    #[must_use]
    pub fn assistant_blocks(blocks: Vec<AssistantBlock>) -> Self {
        Self::Assistant {
            blocks,
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        }
    }

    #[must_use]
    pub fn tool(tool_call_id: CallId, content: Vec<ContentPart>, is_error: bool) -> Self {
        Self::Tool {
            tool_call_id,
            content,
            is_error,
            annotations: Vec::new(),
        }
    }

    #[must_use]
    pub fn tool_text(tool_call_id: CallId, text: impl Into<String>) -> Self {
        Self::tool(
            tool_call_id,
            vec![ContentPart::Text { text: text.into() }],
            false,
        )
    }

    /// The ordered blocks of an assistant message, or an empty slice for any
    /// other role.
    #[must_use]
    pub fn blocks(&self) -> &[AssistantBlock] {
        match self {
            Self::Assistant { blocks, .. } => blocks,
            Self::User { .. }
            | Self::Developer { .. }
            | Self::Report { .. }
            | Self::Outside { .. }
            | Self::Tool { .. } => &[],
        }
    }

    /// The tool calls an assistant message made, in block order.
    #[must_use]
    pub fn tool_calls(&self) -> Vec<ToolCall> {
        self.blocks()
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::ToolCall(call) => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    /// What the model thought before this message, when its provider streams
    /// reasoning.
    #[must_use]
    pub fn reasoning(&self) -> Option<String> {
        let mut text = String::new();
        for block in self.blocks() {
            if let AssistantBlock::Reasoning(thought) = block {
                text.push_str(&thought.text);
            }
        }
        (!text.is_empty()).then_some(text)
    }

    /// The structured reasoning this message carries, entry by entry as the
    /// endpoint sent it.
    #[must_use]
    pub fn reasoning_details(&self) -> Option<&[Value]> {
        match self {
            Self::Assistant {
                reasoning_details, ..
            } => reasoning_details.as_deref(),
            Self::User { .. }
            | Self::Developer { .. }
            | Self::Report { .. }
            | Self::Outside { .. }
            | Self::Tool { .. } => None,
        }
    }

    /// Who spoke, when the message names a speaker.
    ///
    /// A blank name is absent: an endpoint refuses an empty one, and a name that
    /// is only whitespace says nothing a reader could use. A tool message never
    /// has one, because the endpoint takes none there, a developer message is the
    /// harness's own words, which have no speaker to name, and a report names its
    /// agents in its text, as an outside message does where it came from.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::User { name, .. } | Self::Assistant { name, .. } => {
                name.as_deref().filter(|name| !name.trim().is_empty())
            }
            Self::Developer { .. }
            | Self::Report { .. }
            | Self::Outside { .. }
            | Self::Tool { .. } => None,
        }
    }

    /// The text of a message. Attachments contribute nothing, since there is no
    /// faithful text rendering of them, and reasoning is not answer text.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::User { content, .. }
            | Self::Outside { content, .. }
            | Self::Tool { content, .. } => content
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    ContentPart::Image { .. }
                    | ContentPart::Document { .. }
                    | ContentPart::Audio { .. } => None,
                })
                .collect(),
            Self::Developer { content } | Self::Report { content } => content.clone(),
            Self::Assistant { blocks, .. } => blocks
                .iter()
                .filter_map(|block| match block {
                    AssistantBlock::Text(block) => Some(block.text.as_str()),
                    AssistantBlock::Reasoning(_) | AssistantBlock::ToolCall(_) => None,
                })
                .collect(),
        }
    }
}

/// What was sent of the content of an `outside.message` or [`Message::Outside`]: the files
/// and the text between the two parts that Servo puts around them.
#[must_use]
pub fn outside_words(content: &[ContentPart]) -> &[ContentPart] {
    match content {
        [_, sent @ .., _] if !sent.is_empty() => sent,
        _ => content,
    }
}

/// Token counts reported by the provider.
///
/// `input_tokens` is the whole prompt, whether or not any of it came from or went
/// into the provider's prompt cache: `cached_tokens` and `cache_write_tokens` say
/// how much of it did, and are part of it rather than added to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Usage {
    pub input_tokens: u64,
    /// All output tokens the provider reports, including any of them spent
    /// reasoning or writing tool arguments.
    pub output_tokens: u64,
    /// Output tokens spent reasoning, when the provider reports the split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Input tokens the provider read from its prompt cache, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    /// Input tokens the provider wrote into its prompt cache, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// What the provider says it charged for the reply, in billionths of a US
    /// dollar, when it says. It is the cost, whatever the token counts come to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charged_nano_usd: Option<u64>,
}

impl Usage {
    /// Whether it counts no tokens, which is how a provider that reported none reads.
    #[must_use]
    pub fn says_nothing(&self) -> bool {
        self.input_tokens == 0 && self.output_tokens == 0
    }

    #[must_use]
    pub fn new(
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
    ) -> Self {
        Self {
            input_tokens,
            output_tokens,
            reasoning_tokens: None,
            cached_tokens,
            cache_write_tokens,
            charged_nano_usd: None,
        }
    }

    #[must_use]
    pub fn with_charged_nano_usd(mut self, charged_nano_usd: Option<u64>) -> Self {
        self.charged_nano_usd = charged_nano_usd;
        self
    }

    #[must_use]
    pub fn with_reasoning_tokens(mut self, reasoning_tokens: Option<u64>) -> Self {
        self.reasoning_tokens = reasoning_tokens;
        self
    }
}

/// Why the model stopped. Providers report reasons servo does not enumerate, so
/// this is an open string rather than an enum that would reject them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct FinishReason(String);

impl FinishReason {
    pub const STOP: &'static str = "stop";
    pub const LENGTH: &'static str = "length";
    pub const TOOL_CALLS: &'static str = "tool_calls";
    /// The model declined to answer. The reply's text is what it said instead.
    pub const REFUSAL: &'static str = "refusal";
    /// The reply broke off and what arrived was recorded anyway, so a resume shows
    /// what the model had said instead of a turn that produced nothing.
    pub const ERROR: &'static str = "error";

    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A truncated reply ends the turn with a warning: continuation is the
    /// model's or the user's choice.
    #[must_use]
    pub fn is_length(&self) -> bool {
        self.0 == Self::LENGTH
    }

    /// A refusal ends the turn with a warning: the text is the model's own
    /// explanation, not an answer to the request.
    #[must_use]
    pub fn is_refusal(&self) -> bool {
        self.0 == Self::REFUSAL
    }
}

/// How hard a model should think before answering, when its endpoint offers a
/// control for it.
///
/// Levels are provider-defined tokens (`low`, `high`, ...): the config decides
/// which ones a model supports and whether one is its default, so a new level
/// never requires a harness change. The value is a single token so it can be
/// written in config, on the command line, and on the wire without quoting.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "schema",
    derive(schemars::JsonSchema),
    schemars(with = "String")
)]
pub struct ReasoningEffort(String);

impl ReasoningEffort {
    /// Parse a level, rejecting empty or multi-token values.
    ///
    /// # Errors
    ///
    /// Returns an invalid-argument error naming the problem when `value` is
    /// not a single non-empty token without control characters.
    pub fn parse(value: impl Into<String>) -> crate::Result<Self> {
        let value = value.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(crate::Error::Invalid(
                "a reasoning effort cannot be empty".to_owned(),
            ));
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(crate::Error::Invalid(format!(
                "reasoning effort {trimmed} must be a single token without spaces"
            )));
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ReasoningEffort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for ReasoningEffort {
    type Err = crate::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for ReasoningEffort {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ReasoningEffort {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(serde::de::Error::custom)
    }
}

/// The bytes of the attachments a request cites, by the blob that names each.
///
/// The transcript holds references and an encoder holds no store, so the host
/// fills this in once the request is final and an encoder reads the bytes it
/// needs from it. It is never serialized: a hook sees only references, and the
/// log, a replay, and a stored `messages_blob` hold the same references the
/// request does.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Media(BTreeMap<BlobRef, Arc<[u8]>>);

impl Media {
    /// Hold `bytes` as the content `blob` names, replacing any earlier copy.
    pub fn insert(&mut self, blob: BlobRef, bytes: impl Into<Arc<[u8]>>) {
        self.0.insert(blob, bytes.into());
    }

    /// The bytes `blob` names, when the host supplied them.
    #[must_use]
    pub fn get(&self, blob: &BlobRef) -> Option<&[u8]> {
        self.0.get(blob).map(|bytes| &**bytes)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Shows what is held and how large it is, never the bytes: a request is
/// debug-printed in logs, and a payload does not belong in one.
impl fmt::Debug for Media {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|(blob, bytes)| (blob, bytes.len())))
            .finish()
    }
}

/// The role an endpoint gives the instructions at the head of a request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SystemRole {
    /// The role every OpenAI-compatible endpoint accepts.
    #[default]
    System,
    /// The role newer OpenAI models want in its place.
    Developer,
}

/// The shape in which a request echoes a model's earlier reasoning back to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReasoningEcho {
    /// Neither config nor the catalog names a shape, so only what arrived as
    /// `reasoning_content` goes back, under that name, which is what the encoder
    /// has always sent. A thought marked with another
    /// [`ReasoningField`] is not echoed: an endpoint that was never sent it may
    /// reject a request that carries it.
    #[default]
    Undeclared,
    /// A plain `reasoning_content` string on the assistant message, whichever
    /// field the thought arrived in.
    ReasoningContent,
    /// A plain `reasoning` string.
    Reasoning,
    /// The verbatim `reasoning_details` entries.
    ReasoningDetails,
    /// Nothing: the endpoint ignores or rejects an echo.
    None,
}

/// Where a reply's reasoning text arrived, recorded only when that was not a
/// `reasoning_content` field. A log written before this existed holds only
/// `reasoning_content` text, so absent means exactly that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReasoningField {
    /// The `reasoning` field of Chat Completions.
    Reasoning,
    /// The form an API other than Chat Completions has for its model's thinking.
    /// It has no place in a request to an endpoint that names no shape for it.
    Native,
}

/// The places the wire format of one API varies between endpoints, as the encoder
/// sees them.
///
/// The default is the encoder's original behavior, so a request that sets none of
/// these encodes to the same bytes as before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct Dialect {
    pub system_role: SystemRole,
    pub reasoning_echo: ReasoningEcho,
    /// Whether each tool schema is rewritten to the strict form the endpoint
    /// validates arguments against.
    pub strict_tools: bool,
    /// Whether a structured answer is asked for with the `responseFormat` of
    /// Google's own Generate Content API, and not the older `responseJsonSchema`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub google_response_format: bool,
}

impl Dialect {
    #[must_use]
    pub fn with_system_role(mut self, system_role: SystemRole) -> Self {
        self.system_role = system_role;
        self
    }

    #[must_use]
    pub fn with_reasoning_echo(mut self, reasoning_echo: ReasoningEcho) -> Self {
        self.reasoning_echo = reasoning_echo;
        self
    }

    #[must_use]
    pub fn with_strict_tools(mut self, strict_tools: bool) -> Self {
        self.strict_tools = strict_tools;
        self
    }

    #[must_use]
    pub fn with_google_response_format(mut self, google_response_format: bool) -> Self {
        self.google_response_format = google_response_format;
        self
    }

    /// Whether every choice is the original one, which is when a record leaves
    /// the dialect out.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// How long a provider keeps a prompt cache entry that a request marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CacheTtl {
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl CacheTtl {
    /// Every lifetime, in the order a config error lists them.
    pub const ALL: [Self; 2] = [Self::FiveMinutes, Self::OneHour];

    /// The value this lifetime is written as, in config and on the wire.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }

    /// The lifetime a config value names, or `None` for anything else.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ttl| ttl.as_str() == value)
    }
}

/// The whole request the model answers, in servo's own shape.
///
/// `params` holds provider knobs (temperature, reasoning effort) and is the only
/// open-ended field, so its keys are written sorted to keep encoding deterministic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelRequest {
    pub system_prompt: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    #[serde(serialize_with = "crate::json::serialize_sorted")]
    pub params: Map<String, Value>,
    /// The effort this request asks for, when the model supports effort
    /// control. Absent means the model's own default or no control at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// Whether the encoder marks this request for a provider whose prompt cache
    /// only caches where it is told to. It is an input to the encoding, like the
    /// effort: the session sets it from the model's `caching.mode`, and the
    /// record of the request keeps it, so the same bytes can be built again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cache_markers: bool,
    /// The wire dialect the endpoint speaks, as far as the encoder varies by it.
    ///
    /// An input to the encoding like `cache_markers`: the session resolves it
    /// from config and the model catalog, and the record of the request keeps it,
    /// so a replay builds the same bytes without asking the catalog again. The
    /// default is what the encoder sent before dialects existed.
    #[serde(default, skip_serializing_if = "Dialect::is_default")]
    pub dialect: Dialect,
    /// The most tokens the reply may hold, for an API that requires a limit. The
    /// session takes it from the model catalog; `params` can still set a lower
    /// one. Absent for an API that needs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// How long the cache entries that `cache_markers` asks for are kept. Absent
    /// means the provider's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl: Option<CacheTtl>,
    /// How many bytes of `system_prompt` sessions in other folders send as well. With
    /// `cache_markers`, the encoder has the provider cache them on their own too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_prompt: Option<u64>,
    /// Names the conversation whose prompt cache this request belongs to, for an
    /// API that takes such a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
    /// The messages, by index, whose signed or encrypted reasoning goes back to
    /// the provider, for an API that has a rule for when that is allowed.
    ///
    /// The session decides it last, after every hook, so a value a hook writes is
    /// replaced. An encoder for another kind of API ignores it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub replay_thinking: BTreeSet<usize>,
    /// The bytes behind the attachments in `messages`. See [`Media`].
    #[serde(skip)]
    pub media: Media,
}

impl ModelRequest {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        system_prompt: String,
        messages: Vec<Message>,
        tools: Vec<ToolDefinition>,
        params: Map<String, Value>,
        reasoning_effort: Option<ReasoningEffort>,
        cache_markers: bool,
        media: Media,
    ) -> Self {
        Self {
            system_prompt,
            messages,
            tools,
            params,
            reasoning_effort,
            cache_markers,
            dialect: Dialect::default(),
            max_output_tokens: None,
            cache_ttl: None,
            shared_prompt: None,
            cache_key: None,
            replay_thinking: BTreeSet::new(),
            media,
        }
    }
}

/// A reply the model gave, in servo's own shape: what `model.response` records,
/// minus the ids and the blob.
///
/// It is what a [`HookPoint::ModelResponse`](crate::HookPoint::ModelResponse) hook
/// is shown, and it is read-only there: the transcript holds what the model said.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelReply {
    /// The ordered blocks the model produced, with any provider metadata.
    pub blocks: Vec<AssistantBlock>,
    pub finish_reason: FinishReason,
    pub usage: Usage,
}

impl ModelReply {
    /// Build a reply with one text block followed by one block per tool call.
    /// A non-streaming or Chat Completions-shaped reply needs no more.
    #[must_use]
    pub fn new(
        text: String,
        tool_calls: Vec<ToolCall>,
        finish_reason: FinishReason,
        usage: Usage,
    ) -> Self {
        let mut blocks = Vec::new();
        if !text.is_empty() {
            blocks.push(AssistantBlock::text(text));
        }
        blocks.extend(tool_calls.into_iter().map(AssistantBlock::ToolCall));
        Self {
            blocks,
            finish_reason,
            usage,
        }
    }

    #[must_use]
    pub fn from_blocks(
        blocks: Vec<AssistantBlock>,
        finish_reason: FinishReason,
        usage: Usage,
    ) -> Self {
        Self {
            blocks,
            finish_reason,
            usage,
        }
    }

    /// The reply's answer text, with reasoning and tool calls omitted.
    #[must_use]
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text(block) => Some(block.text.as_str()),
                AssistantBlock::Reasoning(_) | AssistantBlock::ToolCall(_) => None,
            })
            .collect()
    }

    #[must_use]
    pub fn tool_calls(&self) -> Vec<ToolCall> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::ToolCall(call) => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    #[must_use]
    pub fn reasoning(&self) -> Option<String> {
        let mut text = String::new();
        for block in &self.blocks {
            if let AssistantBlock::Reasoning(thought) = block {
                text.push_str(&thought.text);
            }
        }
        (!text.is_empty()).then_some(text)
    }
}

/// What the endpoint says served a reply, which can differ from what was asked
/// for: a gateway may route a request to another model, and a dated snapshot
/// answers to an alias.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ServedBy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// The models that a router chose for the reply, when a router is what was asked. It is
    /// apart from `model` because none of them is a surprise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed: Option<Routed>,
}

/// What a router did with a reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Routed {
    /// What a person calls the router, such as `Fusion`.
    pub router: String,
    /// The ids of the models it used, each once, in the order they were first used.
    pub models: Vec<String>,
}

impl Routed {
    #[must_use]
    pub fn new(router: impl Into<String>, models: Vec<String>) -> Self {
        Self {
            router: router.into(),
            models,
        }
    }
}

impl ServedBy {
    #[must_use]
    pub fn new(
        model: Option<String>,
        system_fingerprint: Option<String>,
        service_tier: Option<String>,
    ) -> Self {
        Self {
            model,
            system_fingerprint,
            service_tier,
            routed: None,
        }
    }

    /// The same with the models that a router chose.
    #[must_use]
    pub fn with_routed(mut self, routed: Option<Routed>) -> Self {
        self.routed = routed;
        self
    }
}

/// Bytes ready to put on the wire. The provider owns the URL, headers, and
/// auth, so nothing about transport appears here.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WireRequest {
    pub body: Vec<u8>,
    stream: Option<bool>,
}

impl WireRequest {
    #[must_use]
    pub fn new(body: Vec<u8>) -> Self {
        Self { body, stream: None }
    }

    /// Record whether the encoder asked the endpoint to stream, so a provider
    /// does not have to parse the body it just produced to find out.
    #[must_use]
    pub fn with_stream(mut self, stream: bool) -> Self {
        self.stream = Some(stream);
        self
    }

    /// Whether the encoder declared this request as streaming, when it knows.
    #[must_use]
    pub fn declared_stream(&self) -> Option<bool> {
        self.stream
    }
}

impl std::fmt::Debug for WireRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireRequest")
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// A piece of answer text, streamed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TextDelta {
    pub text: String,
    /// Which block of the reply this belongs to, for an endpoint that says.
    /// Pieces of one kind with the same number join, even when they are not
    /// adjacent, and a new number starts a block. `None` joins the newest block
    /// when it is the same kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<u32>,
    /// Provider metadata for this text, returned untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque: Option<ProviderOpaque>,
}

impl TextDelta {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            block: None,
            opaque: None,
        }
    }

    #[must_use]
    pub fn with_block(mut self, block: Option<u32>) -> Self {
        self.block = block;
        self
    }

    #[must_use]
    pub fn with_opaque(mut self, opaque: Option<ProviderOpaque>) -> Self {
        self.opaque = opaque;
        self
    }
}

/// A piece of what the model is thinking, streamed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningDelta {
    pub text: String,
    /// Which block of the reply this belongs to, as on [`TextDelta::block`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<u32>,
    /// Provider metadata for this thought, such as a signature or an
    /// encrypted reasoning item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque: Option<ProviderOpaque>,
    /// The structured entries this fragment carried, verbatim, for an
    /// endpoint that streams them beside the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Vec<Value>>,
    /// Where `text` arrived, when not in `reasoning_content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<ReasoningField>,
}

impl ReasoningDelta {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            block: None,
            opaque: None,
            details: None,
            field: None,
        }
    }

    #[must_use]
    pub fn with_block(mut self, block: Option<u32>) -> Self {
        self.block = block;
        self
    }

    #[must_use]
    pub fn with_opaque(mut self, opaque: Option<ProviderOpaque>) -> Self {
        self.opaque = opaque;
        self
    }

    #[must_use]
    pub fn with_details(mut self, details: Option<Vec<Value>>) -> Self {
        self.details = details;
        self
    }

    #[must_use]
    pub fn with_field(mut self, field: Option<ReasoningField>) -> Self {
        self.field = field;
        self
    }
}

/// One piece of a model reply, streamed. A non-streaming reply yields a single
/// `Text`, one `ToolCall` per call, then `Finish`, with a `Reasoning` ahead of
/// the text when the provider reasoned first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelDelta {
    /// What the model is thinking before it answers. It is its own kind rather
    /// than text so a surface can tell a thought from an answer without reading
    /// it, and so a turn's answer is what the transcript's text is.
    Reasoning(ReasoningDelta),
    /// Who the endpoint says served the reply. Sent once, before `Finish`.
    Served(ServedBy),
    /// Something to tell the person now, such as how a router goes about the request. It
    /// becomes a `session.notice`, and no part of the reply.
    Notice {
        message: String,
        /// The ids of the models that `message` names, each a word of its own.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        models: Vec<String>,
    },
    Text(TextDelta),
    ToolCall {
        index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<CallId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments: Option<String>,
        /// Provider metadata for this call, such as a thought signature.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opaque: Option<ProviderOpaque>,
    },
    /// What the request has used so far, from a provider that says it before the reply is
    /// over. It is no part of the reply, and counts only when no `Finish` follows.
    Usage(Usage),
    Finish {
        finish_reason: FinishReason,
        usage: Usage,
    },
}

/// Changes the texts of a message in place. Each method says whether it changed anything.
pub trait RewriteTexts {
    /// A text, or a name that the provider gets.
    fn text(&self, text: &mut String) -> bool;
    /// The name of whoever sent a message. It stays one line.
    fn name(&self, name: &mut String) -> bool;
    /// Blocks of one kind of prose, which a reader sees as one text.
    fn run_together(&self, blocks: Vec<&mut String>) -> bool;
    /// The endpoint's own reasoning entries.
    fn details(&self, details: &mut Option<Vec<serde_json::Value>>) -> bool;
    fn tool_call(&self, call: &mut ToolCall) -> bool;
}

impl Message {
    /// Hands every text of the message that the model gets to `texts`, and says whether
    /// anything changed. It is here, beside the type, because only here does the compiler
    /// refuse a new kind of message or block that it leaves out.
    pub fn rewrite(&mut self, texts: &impl RewriteTexts) -> bool {
        match self {
            Message::User { content, name } => {
                let mut changed = name.as_mut().is_some_and(|name| texts.text(name));
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= texts.text(text);
                    }
                }
                changed
            }
            Message::Outside { content, from } => {
                let mut changed = texts.name(from);
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= texts.text(text);
                    }
                }
                changed
            }
            Message::Assistant {
                blocks,
                reasoning_details,
                name,
                ..
            } => {
                let mut changed = name.as_mut().is_some_and(|name| texts.text(name));
                changed |= texts.details(reasoning_details);
                let (mut thoughts, mut words) = (Vec::new(), Vec::new());
                for block in blocks {
                    match block {
                        AssistantBlock::Text(TextBlock { text, .. }) => words.push(text),
                        AssistantBlock::Reasoning(ReasoningBlock { text, .. }) => {
                            thoughts.push(text);
                        }
                        AssistantBlock::ToolCall(call) => changed |= texts.tool_call(call),
                    }
                }
                changed |= texts.run_together(thoughts);
                changed |= texts.run_together(words);
                changed
            }
            Message::Developer { content } | Message::Report { content } => texts.text(content),
            Message::Tool { content, .. } => {
                let mut changed = false;
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= texts.text(text);
                    }
                }
                changed
            }
        }
    }
}

#[cfg(test)]
mod tests;
