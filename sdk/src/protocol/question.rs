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
    /// This surface has no way to put the question to a person. It is not a no: the model is
    /// told that it can ask in its reply instead.
    Unavailable,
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
    #[serde(flatten)]
    pub look: QuestionLook,
    /// What the owner has to read before they can choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Box<QuestionPage>>,
}

/// What a surface shows of a question beside its words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct QuestionLook {
    /// One line on what is not as usual about it, which stands out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Whether the choices are all there is to answer, so that no field offers more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_choices: bool,
    /// What each choice does, in the order of the choices. Empty when they say it themselves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
    /// The choice that is selected first, counted from 0.
    #[serde(default, skip_serializing_if = "is_first")]
    pub first: usize,
    /// The workflow that the title begins with, as it is written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// Whether it waits on when the turn that runs beside it ends, because no call of that
    /// turn asked it. The host says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_beside: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_first(at: &usize) -> bool {
    *at == 0
}

/// The page of a question whose choices are only taken once it was read.
///
/// The last choice is the one that changes nothing. It is selected when the page opens, and
/// it can be taken at once. A surface takes the others only after the end of the page was on
/// screen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct QuestionPage {
    /// The way to it, such as `Proposed automation` and then its name.
    pub path: Vec<String>,
    /// What it is about, on one line.
    pub about: String,
    pub sections: Vec<QuestionSection>,
}

impl QuestionPage {
    #[must_use]
    pub fn new(
        path: Vec<String>,
        about: impl Into<String>,
        sections: Vec<QuestionSection>,
    ) -> Self {
        Self {
            path,
            about: about.into(),
            sections,
        }
    }

    /// Every text on it, for what has to change each of them.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let sections = self.sections.iter_mut().flat_map(|section| {
            let lines = section.lines.iter_mut().flat_map(|line| match line {
                QuestionLine::Field { name, value, .. } => [Some(name), Some(value)],
                QuestionLine::Text { text, .. }
                | QuestionLine::Note { text }
                | QuestionLine::Added { text }
                | QuestionLine::Removed { text } => [Some(text), None],
                QuestionLine::Unknown => [None, None],
            });
            std::iter::once(&mut section.title).chain(lines.flatten())
        });
        self.path
            .iter_mut()
            .chain(std::iter::once(&mut self.about))
            .chain(sections)
    }
}

/// A part of a [`QuestionPage`] under a title of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct QuestionSection {
    pub title: String,
    pub lines: Vec<QuestionLine>,
}

impl QuestionSection {
    #[must_use]
    pub fn new(title: impl Into<String>, lines: Vec<QuestionLine>) -> Self {
        Self {
            title: title.into(),
            lines,
        }
    }
}

/// What a [`QuestionSection`] says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum QuestionLine {
    /// One thing and what it is.
    Field {
        name: String,
        value: String,
        /// Whether it deserves a second look.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        warns: bool,
    },
    /// Text exactly as it is, of any number of lines.
    Text {
        text: String,
        /// The language that it is code in, such as `python`, for a surface that colors code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    /// Words of Servo's own about the rest.
    Note { text: String },
    /// A line that a change adds.
    Added { text: String },
    /// A line that a change takes away.
    Removed { text: String },
    /// Something that this version does not know.
    #[serde(other)]
    Unknown,
}

impl QuestionLine {
    /// Text exactly as it is.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            language: None,
        }
    }

    /// Code in `language`, such as `python`.
    #[must_use]
    pub fn code(text: impl Into<String>, language: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            language: Some(language.into()),
        }
    }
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
            look: QuestionLook::default(),
            page: None,
        }
    }

    /// Say on a line of its own what is not as usual.
    #[must_use]
    pub fn with_warning(mut self, warning: Option<String>) -> Self {
        self.look.warning = warning;
        self
    }

    /// Take one of the choices and nothing else for an answer.
    #[must_use]
    pub fn with_only_choices(mut self) -> Self {
        self.look.only_choices = true;
        self
    }

    /// Offer `choices`, each with what it does, and select the one at `first`. The owner takes
    /// one of them and says nothing else.
    #[must_use]
    pub fn with_explained(mut self, choices: Vec<(String, String)>, first: usize) -> Self {
        (self.choices, self.look.about) = choices.into_iter().unzip();
        self.look.first = first.min(self.choices.len().saturating_sub(1));
        self.with_only_choices()
    }

    /// Ask about `workflow`, by the name that a person reads, which becomes the title.
    #[must_use]
    pub fn about_workflow(mut self, workflow: &str) -> Self {
        self.look.workflow = Some(workflow.to_owned());
        self.with_title(format!("{workflow} workflow"))
    }

    /// Show `page` first. The question needs choices, of which the owner takes one.
    #[must_use]
    pub fn with_page(mut self, page: QuestionPage) -> Self {
        self.page = Some(Box::new(page));
        self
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
        if self.page.is_some() && (self.multiple || choices.is_empty()) {
            return Err(Error::Invalid(
                "a question with a page needs choices, of which one is taken".to_owned(),
            ));
        }
        self.choices = choices;
        if self
            .look
            .warning
            .as_ref()
            .is_some_and(|said| said.contains(['\n', '\r']))
        {
            return Err(Error::Invalid(
                "a question's warning must be one line".to_owned(),
            ));
        }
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
