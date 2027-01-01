//! One question to a model that the owner chose, on nobody's account but their own.
//!
//! A plugin that works beside the conversation, such as reflection, asks this way. What a
//! project's files say about models does not count here, because the project would then
//! choose who reads the owner's text. What a request uses is kept for the reports without a
//! session, and counts toward no session's limit.

use async_trait::async_trait;
use serde_json::Value;

use crate::protocol::Result;
use crate::protocol::{ModelRef, Usage};
use crate::session::ReplyEnd;

/// A model that answers one question at a time, without tools. See
/// [`SessionOps::own_model`](crate::SessionOps::own_model).
#[async_trait]
pub trait OwnModel: Send + Sync {
    /// Which one it is. Its provider is who receives the text.
    fn model(&self) -> ModelRef;

    /// How many tokens a request and its answer may have, when that is known.
    fn context_window(&self) -> Option<u64>;

    /// The most that `request` can cost, in millionths of a US dollar. `None` when the model
    /// has no known price.
    fn most(&self, request: &OwnRequest) -> Option<u64>;

    /// Ask `request`. No other model takes its place when the provider is down, because its
    /// provider may never have had the text.
    ///
    /// # Errors
    ///
    /// It can cost more than [`OwnRequest::limit_micros`], and then nothing was sent, or the
    /// model gave no answer.
    async fn ask(&self, request: OwnRequest) -> Result<OwnReply>;
}

/// Which model [`SessionOps::own_model`](crate::SessionOps::own_model) gives.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OwnChoice {
    /// The one that the owner names, as `provider/model`.
    Named(String),
    /// One for work beside a session that ran on this model: the owner's own
    /// `model.summarizer`, or else a small model of the same provider when Servo knows one, or
    /// else this one. So nobody gets the text who did not have it, unless the owner chose them.
    Beside(ModelRef),
}

/// What an [`OwnModel`] is asked.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct OwnRequest {
    /// What the request is for, as the reports of what was used call it.
    pub purpose: String,
    /// What the model is told it is for.
    pub instructions: String,
    /// The text it works on.
    pub input: String,
    /// The JSON Schema of the answer. It is sent to a model that is known to keep to one, and
    /// the instructions have to describe the answer all the same.
    pub schema: Option<Value>,
    /// The most tokens of the answer.
    pub max_output_tokens: u64,
    /// The most that it may cost, in millionths of a US dollar. A model without a known price
    /// is not held to it.
    pub limit_micros: Option<u64>,
}

impl OwnRequest {
    /// Ask for what `instructions` say to be done with `input`, in at most 4,096 tokens.
    #[must_use]
    pub fn new(
        purpose: impl Into<String>,
        instructions: impl Into<String>,
        input: impl Into<String>,
    ) -> Self {
        Self {
            purpose: purpose.into(),
            instructions: instructions.into(),
            input: input.into(),
            schema: None,
            max_output_tokens: 4_096,
            limit_micros: None,
        }
    }

    with_fields!(
        with_schema => schema: Option<Value>,
        with_max_output_tokens => max_output_tokens: u64,
        with_limit_micros => limit_micros: Option<u64>,
    );
}

/// What an [`OwnModel`] answered.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnReply {
    pub text: String,
    /// Whether `text` is the whole answer.
    pub end: ReplyEnd,
    pub usage: Usage,
    /// What it cost with every try before it, in millionths of a US dollar. `None` when that
    /// is not known.
    pub cost_micros: Option<u64>,
}

impl OwnReply {
    /// An answer that said `text` and ended as `end` says.
    #[must_use]
    pub fn new(text: impl Into<String>, end: ReplyEnd) -> Self {
        Self {
            text: text.into(),
            end,
            usage: Usage::default(),
            cost_micros: None,
        }
    }

    with_fields!(
        with_usage => usage: Usage,
        with_cost_micros => cost_micros: Option<u64>,
    );
}
