//! What Servo asks the runtime for, as the bytes a request is recorded as.
//!
//! The body holds the whole conversation, as every provider's does. What of it the
//! runtime already has is worked out when the body is sent, so the bytes depend on
//! nothing but the request.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::protocol::{ContentPart, Message, ModelRequest, ReasoningEffort};
use servo_agent_sdk::{Error, Result};
use sha2::{Digest, Sha256};

/// The model name that routes a request through Copilot Fusion.
pub(crate) const FUSION: &str = "fusion";

/// The model that is whichever one Copilot picks for the conversation.
pub(crate) const AUTO: &str = "auto";

/// The Fusion tiers, which are its effort levels, cheapest first.
pub(crate) const TIERS: [&str; 3] = ["standard", "high", "max"];

/// Bumped with any change to the bytes [`encode`] makes.
pub(crate) const ENCODER_VERSION: u32 = 2;

/// What leads a developer message, which the runtime has no role for.
const DEVELOPER_PREFIX: &str =
    "The following message comes from Servo, the program running this session, not from the user.";

/// One request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Body {
    pub(crate) model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) effort: Option<String>,
    pub(crate) system: String,
    pub(crate) tools: Vec<Tool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) response_format: Option<Value>,
    pub(crate) turns: Vec<Turn>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Tool {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) parameters: Value,
}

/// One message of the conversation, in the three shapes the runtime can hold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub(crate) enum Turn {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
    },
    Assistant {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        calls: Vec<Call>,
    },
    Tool {
        call_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct File {
    pub(crate) media_type: String,
    pub(crate) name: String,
    /// The bytes, in base64.
    pub(crate) data: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Call {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The arguments as the model wrote them.
    pub(crate) arguments: String,
}

/// The sha256 of something that is compared and not kept.
pub(crate) type Mark = [u8; 32];

fn mark(value: &impl Serialize) -> Mark {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    Sha256::digest(&bytes).into()
}

impl Turn {
    /// What tells this turn from another. Arguments count by what they say, because
    /// the runtime writes them its own way.
    pub(crate) fn mark(&self) -> Mark {
        match self {
            Self::Assistant { text, calls } => {
                let calls: Vec<Value> = calls
                    .iter()
                    .map(|call| json!([call.id, call.name, call.read_arguments()]))
                    .collect();
                mark(&sorted(json!(["assistant", text, calls])))
            }
            other => mark(other),
        }
    }
}

impl Call {
    /// The arguments as JSON, or as the text they are when they are none.
    pub(crate) fn read_arguments(&self) -> Value {
        serde_json::from_str(&self.arguments)
            .unwrap_or_else(|_| Value::String(self.arguments.clone()))
    }
}

impl Body {
    /// What tells a conversation's setup from another: everything but the turns, and
    /// the reply format, which is asked for with each message.
    pub(crate) fn setup_mark(&self) -> Mark {
        mark(&sorted(json!([
            self.model,
            self.effort,
            self.system,
            self.tools
        ])))
    }

    pub(crate) fn is_fusion(&self) -> bool {
        self.model == FUSION
    }

    /// What a person calls the model when it is one that chooses others to answer.
    pub(crate) fn router(&self) -> Option<&'static str> {
        match self.model.as_str() {
            FUSION => Some("Fusion"),
            AUTO => Some("Auto"),
            _ => None,
        }
    }
}

/// Whether `effort` is one that `model` can be asked for, as far as is known here.
pub(crate) fn check_effort(model: &str, effort: &ReasoningEffort) -> Result<()> {
    if model != FUSION || TIERS.contains(&effort.as_str()) {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "Copilot Fusion has no effort level {}: use one of {}",
        effort.as_str(),
        TIERS.join(", ")
    )))
}

/// `req` for `model`, in the bytes that are recorded and sent.
pub(crate) fn encode(model: &str, req: &ModelRequest) -> Result<Vec<u8>> {
    if let Some(effort) = &req.reasoning_effort {
        check_effort(model, effort)?;
    }
    let body = Body {
        model: model.to_owned(),
        effort: req
            .reasoning_effort
            .as_ref()
            .map(|effort| effort.as_str().to_owned()),
        system: req.system_prompt.clone(),
        tools: req
            .tools
            .iter()
            .map(|tool| Tool {
                name: tool.function.name.clone(),
                description: tool.function.description.clone(),
                // In the order they are declared in, which is the order a model
                // writes them in.
                parameters: tool.function.parameters.clone(),
            })
            .collect(),
        response_format: response_format(&req.params)?.map(sorted),
        turns: req
            .messages
            .iter()
            .map(|message| turn(message, req))
            .collect::<Result<_>>()?,
    };
    serde_json::to_vec(&body)
        .map_err(|error| Error::Invalid(format!("the request could not be encoded: {error}")))
}

/// The reply format `params` ask for. Any other knob is refused, because the runtime
/// decides the rest of a model request itself.
fn response_format(params: &Map<String, Value>) -> Result<Option<Value>> {
    let mut format = None;
    for (name, value) in params {
        match name.as_str() {
            _ if value.is_null() => {}
            // The runtime always streams, and runs the calls of one reply together.
            "stream" | "parallel_tool_calls" => {}
            "tool_choice" if value == "auto" => {}
            "response_format" if value["type"] == "text" => {}
            "response_format" if value["type"] == "json_schema" => {
                format = Some(json!({
                    "type": "json_schema",
                    "jsonSchema": value["json_schema"],
                }));
            }
            _ => {
                return Err(Error::Invalid(format!(
                    "GitHub Copilot does not take the setting {name}: remove it from this \
                     provider's or model's request settings"
                )));
            }
        }
    }
    Ok(format)
}

fn turn(message: &Message, req: &ModelRequest) -> Result<Turn> {
    match message {
        Message::User { content, .. } => user(content, "\n\n", req),
        // The lines Servo puts around the words are one text with them.
        Message::Outside { content, .. } => user(content, "", req),
        Message::Developer { content } => Ok(said(format!("{DEVELOPER_PREFIX}\n\n{content}"))),
        Message::Report { content } => Ok(said(content.clone())),
        Message::Assistant { .. } => Ok(Turn::Assistant {
            text: message.text(),
            calls: message
                .tool_calls()
                .into_iter()
                .map(|call| Call {
                    id: call.call_id.to_string(),
                    name: call.name,
                    arguments: call.arguments_raw,
                })
                .collect(),
        }),
        Message::Tool {
            tool_call_id,
            content,
            is_error,
            ..
        } => {
            let mut text = String::new();
            for part in content {
                let ContentPart::Text { text: piece } = part else {
                    return Err(untakable("a file in a command's result"));
                };
                text.push_str(piece);
            }
            Ok(Turn::Tool {
                call_id: tool_call_id.to_string(),
                text,
                failed: *is_error,
            })
        }
        _ => Err(untakable("a message of this kind")),
    }
}

fn said(text: String) -> Turn {
    Turn::User {
        text,
        files: Vec::new(),
    }
}

fn user(content: &[ContentPart], between: &str, req: &ModelRequest) -> Result<Turn> {
    let mut texts = Vec::new();
    let mut files = Vec::new();
    for part in content {
        let (media_type, blob, name) = match part {
            ContentPart::Text { text } => {
                texts.push(text.as_str());
                continue;
            }
            ContentPart::Image {
                media_type,
                blob,
                name,
            } => (media_type, blob, name.as_deref().unwrap_or("image")),
            ContentPart::Document {
                media_type,
                blob,
                name,
            } => (media_type, blob, name.as_str()),
            ContentPart::Audio { .. } => return Err(untakable("a recording")),
            _ => return Err(untakable("an attachment of this kind")),
        };
        let bytes = req.media.get(blob).ok_or_else(|| {
            Error::Invalid(format!("the contents of {name} were not in the request"))
        })?;
        files.push(File {
            media_type: media_type.clone(),
            name: name.to_owned(),
            data: STANDARD.encode(bytes),
        });
    }
    Ok(Turn::User {
        text: texts.join(between),
        files,
    })
}

fn untakable(what: &str) -> Error {
    Error::Invalid(format!("GitHub Copilot cannot be sent {what}"))
}

#[cfg(test)]
mod tests;
