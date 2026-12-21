use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::protocol::{BlobRef, CallId, ToolDefinition};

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
}

impl ToolCall {
    #[must_use]
    pub fn new(call_id: CallId, name: String, arguments_raw: String) -> Self {
        Self {
            call_id,
            name,
            arguments_raw,
        }
    }
}

/// A message in the canonical transcript.
///
/// There is no system variant: the system prompt is a field of
/// [`ModelRequest`] and never part of the message list. A developer message is
/// instruction text the harness added on its own, such as a background job's
/// wake-up: it is conversation the model reads, but not words a person typed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "role", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Message {
    User {
        content: Vec<ContentPart>,
    },
    Developer {
        content: String,
    },
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
        /// What the model thought before it said this, when the provider streams
        /// its reasoning.
        ///
        /// It is part of the message rather than of the event log alone because a
        /// tools request has to carry it back: an endpoint that reasons before it
        /// calls a tool expects the reasoning of every earlier turn in the
        /// request and rejects the call without it, and a tool result is the
        /// continuation of one turn's reasoning rather than the start of another.
        /// The encoder decides whether its own endpoint wants it, so a provider
        /// that never reasons is never sent a field it did not produce.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
    },
    Tool {
        tool_call_id: CallId,
        content: String,
    },
}

impl Message {
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            content: vec![ContentPart::Text { text: text.into() }],
        }
    }

    #[must_use]
    pub fn developer(text: impl Into<String>) -> Self {
        Self::Developer {
            content: text.into(),
        }
    }

    #[must_use]
    pub fn assistant(text: impl Into<String>) -> Self {
        Self::Assistant {
            content: text.into(),
            tool_calls: Vec::new(),
            reasoning: None,
        }
    }

    /// What the model thought before this message, when its provider streams
    /// reasoning.
    #[must_use]
    pub fn reasoning(&self) -> Option<&str> {
        match self {
            Self::Assistant { reasoning, .. } => reasoning.as_deref(),
            Self::User { .. } | Self::Developer { .. } | Self::Tool { .. } => None,
        }
    }

    /// The text of a message. Attachments contribute nothing, since there is no
    /// faithful text rendering of them.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::User { content } => content
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    ContentPart::Image { .. } | ContentPart::Document { .. } => None,
                })
                .collect(),
            Self::Assistant { content, .. } => content.clone(),
            Self::Developer { content } => content.clone(),
            Self::Tool { content, .. } => content.clone(),
        }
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
    pub output_tokens: u64,
    /// Input tokens the provider read from its prompt cache, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    /// Input tokens the provider wrote into its prompt cache, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
}

impl Usage {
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
            cached_tokens,
            cache_write_tokens,
        }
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

    /// Whether servo enumerates this ending and knows how to continue it. An
    /// endpoint's `content_filter` and any reason servo does not know end the turn
    /// with a warning rather than reading as an empty stop.
    #[must_use]
    pub fn is_unenumerated(&self) -> bool {
        !matches!(
            self.0.as_str(),
            Self::STOP | Self::LENGTH | Self::TOOL_CALLS | Self::ERROR
        )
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
                "reasoning effort `{trimmed}` must be a single token without spaces"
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

/// The whole request the model answers, in servo's own shape.
///
/// `params` holds provider knobs (temperature, reasoning effort) and is the only
/// open-ended field, so it stays a sorted map to keep encoding deterministic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelRequest {
    pub system_prompt: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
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
            media,
        }
    }
}

/// A reply the model gave, in servo's own shape: what `model.response` records,
/// minus the ids and the blob.
///
/// It is what a [`HookPoint::ModelResponse`](crate::protocol::HookPoint::ModelResponse) hook
/// is shown, and it is read-only there: the transcript holds what the model said.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelReply {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
    pub usage: Usage,
}

impl ModelReply {
    #[must_use]
    pub fn new(
        text: String,
        tool_calls: Vec<ToolCall>,
        finish_reason: FinishReason,
        usage: Usage,
    ) -> Self {
        Self {
            text,
            tool_calls,
            finish_reason,
            usage,
        }
    }
}

/// Bytes ready to put on the wire. The provider owns the URL, headers, and
/// auth, so nothing about transport appears here.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WireRequest {
    pub body: Vec<u8>,
}

impl WireRequest {
    #[must_use]
    pub fn new(body: Vec<u8>) -> Self {
        Self { body }
    }
}

impl std::fmt::Debug for WireRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireRequest")
            .field("body_len", &self.body.len())
            .finish()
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
    Reasoning {
        text: String,
    },
    Text {
        text: String,
    },
    ToolCall {
        index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<CallId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments: Option<String>,
    },
    Finish {
        finish_reason: FinishReason,
        usage: Usage,
    },
}

#[cfg(test)]
mod tests;
