//! The vocabulary of a model-authored question to the owner and the owner's
//! reply. A question is information, never an approval.

use serde::{Deserialize, Serialize};

use crate::protocol::{CallId, id_type};
use crate::{Error, Result};

id_type! {
    /// Identifies one question from the model, separate from an approval.
    QuestionId
}

/// How the owner answered a question.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QuestionOutcome {
    /// The owner supplied an answer. The answer itself is command output, not
    /// part of this record.
    Answered,
    /// The owner declined to answer.
    Declined,
    /// The turn, call, or surface ended before an answer was resolved.
    Cancelled,
}

impl QuestionOutcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
        }
    }
}

/// The owner's reply to a pending question.
///
/// Cancellation and unavailability are errors to the waiting command, not an
/// owner reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QuestionReply {
    /// The owner's non-blank free-form answer, preserved exactly.
    Answered(String),
    /// The owner's chosen offered choices and optional non-blank free-form
    /// context. Choices are distinct and in the order submitted. With no choice, the
    /// context is the whole answer, which only a question that takes
    /// [`own_words`](QuestionRequest::own_words) accepts.
    AnsweredChoices {
        choices: Vec<String>,
        context: Option<String>,
    },
    /// The owner declined to answer.
    Declined,
}

/// What the model asked: its question, an optional title, and optional
/// one-line choices. A choice question answers with offered choices and may
/// include optional free-form context.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct QuestionRequest {
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default)]
    pub multiple: bool,
    /// Whether a free-form answer may be empty or whitespace-only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_blank: bool,
    /// Whether the owner may answer in their own words instead of with a choice. The
    /// asker then has to read an [`AnsweredChoices`](QuestionReply::AnsweredChoices) with
    /// no choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_words: bool,
}

impl QuestionRequest {
    /// A question with no title and a free-form answer.
    #[must_use]
    pub fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
            own_words: false,
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    #[must_use]
    pub fn with_choices(mut self, choices: Vec<String>, multiple: bool) -> Self {
        self.choices = choices;
        self.multiple = multiple;
        self
    }

    #[must_use]
    pub fn with_allow_blank(mut self, allow_blank: bool) -> Self {
        self.allow_blank = allow_blank;
        self
    }

    #[must_use]
    pub fn with_own_words(mut self, own_words: bool) -> Self {
        self.own_words = own_words;
        self
    }

    /// Trim the title and choices and refuse blank or multiline metadata. The
    /// question keeps its exact whitespace for display.
    pub fn validate(mut self) -> Result<Self> {
        if self.question.trim().is_empty() {
            return Err(Error::Invalid("question must not be blank".to_owned()));
        }
        if let Some(title) = self.title {
            let title = title.trim();
            if title.is_empty() {
                return Err(Error::Invalid(
                    "question title must not be blank".to_owned(),
                ));
            }
            if title.contains(['\n', '\r']) {
                return Err(Error::Invalid("question title must be one line".to_owned()));
            }
            self.title = Some(title.to_owned());
        }
        let mut choices = Vec::with_capacity(self.choices.len());
        for choice in self.choices {
            let choice = choice.trim();
            if choice.is_empty() {
                return Err(Error::Invalid(
                    "question choices must not be blank".to_owned(),
                ));
            }
            if choice.contains(['\n', '\r']) {
                return Err(Error::Invalid(
                    "question choices must be one line".to_owned(),
                ));
            }
            if choices.iter().any(|existing| existing == choice) {
                return Err(Error::Invalid(
                    "question choices must be distinct".to_owned(),
                ));
            }
            choices.push(choice.to_owned());
        }
        if self.multiple && choices.is_empty() {
            return Err(Error::Invalid(
                "a multi-select question needs choices".to_owned(),
            ));
        }
        self.choices = choices;
        Ok(self)
    }
}

/// One question as the log tells it. The answer is never stored here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct QuestionRecord {
    pub question_id: QuestionId,
    pub call_id: CallId,
    pub question: String,
    pub title: Option<String>,
    pub choices: Vec<String>,
    pub multiple: bool,
    /// Absent while the question is pending.
    pub outcome: Option<QuestionOutcome>,
}

impl QuestionRecord {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        question_id: QuestionId,
        call_id: CallId,
        question: String,
        title: Option<String>,
        choices: Vec<String>,
        multiple: bool,
        outcome: Option<QuestionOutcome>,
    ) -> Self {
        Self {
            question_id,
            call_id,
            question,
            title,
            choices,
            multiple,
            outcome,
        }
    }
}

#[cfg(test)]
mod tests;
