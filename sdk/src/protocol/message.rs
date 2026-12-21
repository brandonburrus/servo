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
pub struct ToolCall {
    pub call_id: CallId,
    pub name: String,
    pub arguments_raw: String,
}

/// A message in the canonical transcript.
///
/// There is no system variant: the system prompt is a field of
/// [`ModelRequest`] and never part of the message list. A developer message is
/// instruction text the harness added on its own, such as a background job's
/// wake-up: it is conversation the model reads, but not words a person typed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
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

/// Why the model stopped. Providers report reasons servo does not enumerate, so
/// this is an open string rather than an enum that would reject them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
pub struct ReasoningEffort(String);

impl ReasoningEffort {
    /// Parse a level, rejecting empty or multi-token values.
    ///
    /// # Errors
    ///
    /// Returns a message naming the problem when `value` is not a single
    /// non-empty token without control characters.
    pub fn parse(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err("a reasoning effort cannot be empty".to_owned());
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!(
                "reasoning effort `{trimmed}` must be a single token without spaces"
            ));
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
    type Err = String;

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

/// A reply the model gave, in servo's own shape: what `model.response` records,
/// minus the ids and the blob.
///
/// It is what a [`HookPoint::ModelResponse`](crate::protocol::HookPoint::ModelResponse) hook
/// is shown, and it is read-only there: the transcript holds what the model said.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelReply {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
    pub usage: Usage,
}

/// Bytes ready to put on the wire. The provider owns the URL, headers, and
/// auth, so nothing about transport appears here.
#[derive(Clone, PartialEq, Eq)]
pub struct WireRequest {
    pub body: Vec<u8>,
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
#[serde(tag = "type", rename_all = "snake_case")]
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
mod tests {
    use super::*;

    #[test]
    fn assistant_tool_calls_round_trip() {
        let message = Message::Assistant {
            content: "checking".to_owned(),
            tool_calls: vec![ToolCall {
                call_id: CallId::from("call_1"),
                name: "bash".to_owned(),
                arguments_raw: r#"{"command":"ls"}"#.to_owned(),
            }],
            reasoning: None,
        };
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "role": "assistant",
                "content": "checking",
                "tool_calls": [{
                    "call_id": "call_1",
                    "name": "bash",
                    "arguments_raw": "{\"command\":\"ls\"}"
                }]
            })
        );
        assert_eq!(serde_json::from_value::<Message>(json).unwrap(), message);
    }

    /// A text-only assistant message must not grow an empty `tool_calls` key,
    /// because that changes the encoded bytes.
    #[test]
    fn assistant_without_tool_calls_omits_the_key() {
        let json = serde_json::to_value(Message::assistant("done")).unwrap();
        assert!(json.get("tool_calls").is_none());
    }

    #[test]
    fn user_message_wraps_text_in_content_parts() {
        let json = serde_json::to_value(Message::user("hi")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "role": "user",
                "content": [{"type": "text", "text": "hi"}]
            })
        );
    }

    #[test]
    fn developer_message_round_trips_as_its_own_role() {
        let message = Message::developer("a job settled");
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "role": "developer",
                "content": "a job settled"
            })
        );
        assert_eq!(serde_json::from_value::<Message>(json).unwrap(), message);
    }

    /// Params are the only open-ended field in a request, so their order must
    /// come from the map itself rather than insertion order.
    #[test]
    fn request_params_serialize_sorted() {
        let mut params = Map::new();
        params.insert("temperature".to_owned(), Value::from(0.2));
        params.insert("effort".to_owned(), Value::from("high"));
        let request = ModelRequest {
            system_prompt: "sys".to_owned(),
            messages: vec![Message::user("hi")],
            tools: Vec::new(),
            params,
            reasoning_effort: None,
            cache_markers: false,
            media: Media::default(),
        };
        let body = serde_json::to_string(&request).unwrap();
        let effort = body.find("effort").unwrap();
        let temperature = body.find("temperature").unwrap();
        assert!(effort < temperature, "{body}");
    }

    #[test]
    fn finish_reason_is_an_open_string() {
        assert!(FinishReason::new(FinishReason::LENGTH).is_length());
        assert!(!FinishReason::new(FinishReason::TOOL_CALLS).is_length());
        assert!(!FinishReason::new(FinishReason::STOP).is_unenumerated());
        assert!(!FinishReason::new(FinishReason::LENGTH).is_unenumerated());
        assert!(!FinishReason::new(FinishReason::TOOL_CALLS).is_unenumerated());
        assert!(!FinishReason::new(FinishReason::ERROR).is_unenumerated());
        assert!(FinishReason::new("content_filter").is_unenumerated());
        assert!(FinishReason::new("something_new").is_unenumerated());
        assert_eq!(
            serde_json::to_value(FinishReason::new("content_filter")).unwrap(),
            serde_json::json!("content_filter")
        );
    }

    #[test]
    fn deltas_round_trip() {
        let delta = ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::from("call_1")),
            name: Some("bash".to_owned()),
            arguments: None,
        };
        let json = serde_json::to_value(&delta).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "tool_call",
                "index": 0,
                "id": "call_1",
                "name": "bash"
            })
        );
        assert_eq!(serde_json::from_value::<ModelDelta>(json).unwrap(), delta);
    }

    #[test]
    fn reasoning_delta_is_its_own_kind() {
        let delta = ModelDelta::Reasoning {
            text: "weighing it".to_owned(),
        };
        let json = serde_json::to_value(&delta).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "type": "reasoning", "text": "weighing it" })
        );
        assert_eq!(serde_json::from_value::<ModelDelta>(json).unwrap(), delta);
    }

    #[test]
    fn reasoning_effort_trims_and_rejects_bad_tokens() {
        let effort = ReasoningEffort::parse("  high\t").unwrap();
        assert_eq!(effort.as_str(), "high");
        assert_eq!(effort.to_string(), "high");
        assert_eq!("low".parse::<ReasoningEffort>().unwrap().as_str(), "low");
        assert!(ReasoningEffort::parse("").is_err());
        assert!(ReasoningEffort::parse("   ").is_err());
        assert!(ReasoningEffort::parse("very high").is_err());
        assert!(ReasoningEffort::parse("high\n").unwrap().as_str() == "high");
        assert!(ReasoningEffort::parse("hi\u{0007}gh").is_err());
        let json = serde_json::to_value(&effort).unwrap();
        assert_eq!(json, serde_json::json!("high"));
        assert_eq!(
            serde_json::from_value::<ReasoningEffort>(json).unwrap(),
            effort
        );
        assert!(serde_json::from_value::<ReasoningEffort>(serde_json::json!("")).is_err());
    }

    /// A reply from before the field existed reads back with no write count, and
    /// one that reports none serializes without the key, so every stored reply and
    /// its blob hash are exactly what they were.
    #[test]
    fn usage_omits_unreported_cache_counts_and_keeps_a_reported_zero() {
        let silent = Usage {
            input_tokens: 7,
            output_tokens: 2,
            ..Usage::default()
        };
        let json = serde_json::to_value(silent).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"input_tokens": 7, "output_tokens": 2})
        );
        assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), silent);

        let zeroed = Usage {
            cached_tokens: Some(0),
            cache_write_tokens: Some(0),
            ..silent
        };
        let json = serde_json::to_value(zeroed).unwrap();
        assert_eq!(json["cached_tokens"], 0);
        assert_eq!(json["cache_write_tokens"], 0);
        assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), zeroed);
    }

    /// A request that asks for no markers serializes exactly as it did before the
    /// field existed, and a record from before it reads as asking for none.
    #[test]
    fn cache_markers_are_absent_when_off_and_default_to_off() {
        let mut request = ModelRequest {
            system_prompt: "sys".to_owned(),
            messages: vec![Message::user("hi")],
            tools: Vec::new(),
            params: Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            media: Media::default(),
        };
        let json = serde_json::to_value(&request).unwrap();
        assert!(json.get("cache_markers").is_none(), "{json}");
        assert!(
            !serde_json::from_value::<ModelRequest>(json)
                .unwrap()
                .cache_markers
        );

        request.cache_markers = true;
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["cache_markers"], true);
        assert_eq!(
            serde_json::from_value::<ModelRequest>(json).unwrap(),
            request
        );
    }

    #[test]
    fn request_effort_is_optional_and_round_trips() {
        let mut request = ModelRequest {
            system_prompt: "sys".to_owned(),
            messages: vec![Message::user("hi")],
            tools: Vec::new(),
            params: Map::new(),
            reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
            cache_markers: false,
            media: Media::default(),
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["reasoning_effort"], "high");
        assert_eq!(
            serde_json::from_value::<ModelRequest>(json).unwrap(),
            request
        );
        request.reasoning_effort = None;
        let json = serde_json::to_value(&request).unwrap();
        assert!(json.get("reasoning_effort").is_none());
    }

    /// A thought is recorded on the message it preceded, and a message without
    /// one keeps the bytes it had.
    #[test]
    fn assistant_reasoning_round_trips_and_is_omitted_when_absent() {
        let thought = Message::Assistant {
            content: "done".to_owned(),
            tool_calls: Vec::new(),
            reasoning: Some("weighing it".to_owned()),
        };
        let json = serde_json::to_value(&thought).unwrap();
        assert_eq!(json["reasoning"], "weighing it");
        assert_eq!(serde_json::from_value::<Message>(json).unwrap(), thought);

        let plain = serde_json::to_value(Message::assistant("done")).unwrap();
        assert!(plain.get("reasoning").is_none());
        assert_eq!(Message::assistant("done").reasoning(), None);
        assert_eq!(thought.reasoning(), Some("weighing it"));
    }

    fn image(name: Option<&str>) -> ContentPart {
        ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: BlobRef::new("sha256:abc"),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn an_image_part_round_trips_with_its_name() {
        let part = image(Some("shot.png"));
        let json = serde_json::to_value(&part).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "image",
                "media_type": "image/png",
                "blob": "sha256:abc",
                "name": "shot.png"
            })
        );
        assert_eq!(serde_json::from_value::<ContentPart>(json).unwrap(), part);
    }

    /// A log written before attachments shipped holds the image form with no
    /// name, and it must keep reading and keep its bytes when written again.
    #[test]
    fn an_image_part_without_a_name_reads_and_writes_the_original_shape() {
        let legacy = serde_json::json!({
            "type": "image",
            "media_type": "image/png",
            "blob": "sha256:abc"
        });
        let part = serde_json::from_value::<ContentPart>(legacy.clone()).unwrap();
        assert_eq!(part, image(None));
        assert_eq!(serde_json::to_value(&part).unwrap(), legacy);
    }

    #[test]
    fn a_document_part_round_trips_and_needs_its_name() {
        let part = ContentPart::Document {
            media_type: "application/pdf".to_owned(),
            blob: BlobRef::new("sha256:def"),
            name: "spec.pdf".to_owned(),
        };
        let json = serde_json::to_value(&part).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "document",
                "media_type": "application/pdf",
                "blob": "sha256:def",
                "name": "spec.pdf"
            })
        );
        assert_eq!(serde_json::from_value::<ContentPart>(json).unwrap(), part);

        let nameless = serde_json::json!({
            "type": "document",
            "media_type": "application/pdf",
            "blob": "sha256:def"
        });
        assert!(serde_json::from_value::<ContentPart>(nameless).is_err());
    }

    #[test]
    fn message_text_skips_attachments() {
        let message = Message::User {
            content: vec![
                image(None),
                ContentPart::Document {
                    media_type: "application/pdf".to_owned(),
                    blob: BlobRef::new("sha256:def"),
                    name: "spec.pdf".to_owned(),
                },
                ContentPart::Text {
                    text: "look".to_owned(),
                },
            ],
        };
        assert_eq!(message.text(), "look");
    }

    /// The bytes ride beside the messages and never into the record a hook, the
    /// log, or a stored request sees.
    #[test]
    fn request_media_is_never_serialized() {
        let mut media = Media::default();
        media.insert(BlobRef::new("sha256:abc"), vec![1u8, 2, 3]);
        let request = ModelRequest {
            system_prompt: "sys".to_owned(),
            messages: vec![Message::user("hi")],
            tools: Vec::new(),
            params: Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            media,
        };
        let json = serde_json::to_value(&request).unwrap();
        assert!(json.get("media").is_none(), "{json}");
        let back = serde_json::from_value::<ModelRequest>(json).unwrap();
        assert!(back.media.is_empty());
    }

    #[test]
    fn media_hands_back_what_it_holds_and_nothing_else() {
        let mut media = Media::default();
        assert!(media.is_empty());
        media.insert(BlobRef::new("sha256:abc"), vec![9u8, 8]);
        assert_eq!(media.len(), 1);
        assert_eq!(media.get(&BlobRef::new("sha256:abc")), Some(&[9u8, 8][..]));
        assert_eq!(media.get(&BlobRef::new("sha256:other")), None);
    }

    #[test]
    fn media_debug_prints_sizes_not_bytes() {
        let mut media = Media::default();
        media.insert(BlobRef::new("sha256:abc"), vec![0xAAu8; 5]);
        let printed = format!("{media:?}");
        assert!(printed.contains("sha256:abc"), "{printed}");
        assert!(printed.contains('5'), "{printed}");
        assert!(!printed.contains("170"), "{printed}");
        assert!(
            !printed.contains("0xAA") && !printed.contains("AA"),
            "{printed}"
        );
    }
}
