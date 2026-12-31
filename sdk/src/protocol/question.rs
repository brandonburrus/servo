//! The vocabulary of a model-authored question to the owner and the owner's
//! reply. A question is information, never an approval.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::protocol::{AskingAgent, CallId, CommittedPayload, id_type};
use crate::{Error, Result};

mod review;

pub use review::{
    QuestionReview, ReviewChoice, ReviewField, ReviewMore, ReviewPart, ReviewReply, ReviewTab,
    ReviewWords,
};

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
        crate::protocol::wire_name(&self)
    }
}

/// The owner's reply to a pending question.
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
    /// What the owner typed in the masked field of a question that asks for a
    /// [`secret`](QuestionLook::secret). No other question takes it, and that one takes no
    /// other answer.
    Secret(SecretAnswer),
    /// What became of the [`review`](QuestionPage::review) of a question that has one. No
    /// other question takes it, and that one takes one of its choices too, from a surface that
    /// shows no review.
    Reviewed(ReviewReply),
    /// The owner declined to answer.
    Declined,
    /// This surface has no way to put the question to a person. It is not a no: the model is
    /// told that it can ask in its reply instead.
    Unavailable,
    /// The owner stopped the command that asks, and decided nothing. A surface offers it for
    /// the question of an agent, whose command it could not stop otherwise.
    Cancelled,
}

/// A secret on its way from the owner to the command that asked for it.
///
/// It is written out only where it is sent, between a surface and the session. `Debug` does
/// not show it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SecretAnswer(String);

impl SecretAnswer {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value itself.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// What became of a question that a command asked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Asked {
    /// The owner answered. This is never [`QuestionReply::Declined`],
    /// [`QuestionReply::Unavailable`], or [`QuestionReply::Cancelled`].
    Answered(QuestionReply),
    /// The owner refused to answer.
    Declined,
    /// The turn, the call, or the session ended first, or the owner stopped the command.
    Cancelled,
    /// Nobody answers here, for the reason given.
    Nobody(String),
}

impl Asked {
    /// The answer, or an error that says why there is none, for a command that treats every
    /// other end alike.
    ///
    /// # Errors
    ///
    /// The question was not answered.
    pub fn answer(self) -> Result<QuestionReply> {
        Err(Error::Invalid(match self {
            Self::Answered(reply) => return Ok(reply),
            Self::Declined => "the user declined to answer".to_owned(),
            Self::Cancelled => "the question was cancelled".to_owned(),
            Self::Nobody(why) => why,
        }))
    }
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
    /// Whether the warning says what was wrong with the answer before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
    /// Whether the choices are all there is to answer, so that no field offers more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_choices: bool,
    /// Whether the answer is a secret, so that the field shows only how much was typed. A
    /// surface that cannot hide it does not show the question.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// Whether a free-form answer is one line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_line: bool,
    /// What the key that answers does, in a word or two, such as `Check`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<String>,
    /// What the key that refuses does, such as `Back`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decline: Option<String>,
    /// What each choice does, in the order of the choices. Empty when they say it themselves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
    /// What to say of each choice while the owner is on it, in the order of the choices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    /// The heading that each choice stands under, in the order of the choices. Choices that
    /// follow each other under the same one share it, and an empty one is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// The choices that are picked before the owner changes anything, counted from 0. Only a
    /// question that takes several has any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picked: Vec<usize>,
    /// The choice that is selected first, counted from 0.
    #[serde(default, skip_serializing_if = "is_first")]
    pub first: usize,
    /// What there is to know before answering, under the question's words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<QuestionLine>,
    /// The workflow that the title begins with, as it is written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// Whether it waits on when the turn that runs beside it ends, because no call of that
    /// turn asked it. The host says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_beside: bool,
}

impl QuestionLook {
    /// Every text it has about the choices and in its lines, for what has to change each of
    /// them.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let texts = self.about.iter_mut().chain(&mut self.details);
        let lines = self.lines.iter_mut().flat_map(QuestionLine::texts_mut);
        texts.chain(&mut self.groups).chain(lines)
    }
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
    /// What there is to read on the whole screen, with notes and answers of its own. It takes
    /// the place of everything else here, which is for a surface that can't show it. The
    /// question's choices are then the labels of its answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Box<QuestionReview>>,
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
            review: None,
        }
    }

    with_fields!(with_review => review: Option<Box<QuestionReview>>);

    /// Every text on it, for what has to change each of them.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let sections = self.sections.iter_mut().flat_map(|section| {
            let lines = section.lines.iter_mut().flat_map(QuestionLine::texts_mut);
            std::iter::once(&mut section.title).chain(lines)
        });
        self.path
            .iter_mut()
            .chain(std::iter::once(&mut self.about))
            .chain(sections)
            .chain(self.review.iter_mut().flat_map(|review| review.texts_mut()))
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
    /// A row like those of widgets.
    Row {
        row: crate::protocol::WidgetRow,
        /// The widget that would show it, when it is a line of one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        widget: Option<String>,
    },
    /// A line that a change adds.
    Added { text: String },
    /// A line that a change takes away.
    Removed { text: String },
    /// Something that this version does not know.
    #[serde(other)]
    Unknown,
}

impl QuestionLine {
    /// Every text in it, for what has to change each of them.
    pub fn texts_mut(&mut self) -> Vec<&mut String> {
        match self {
            Self::Field { name, value, .. } => vec![name, value],
            Self::Text { text, .. }
            | Self::Note { text }
            | Self::Added { text }
            | Self::Removed { text } => vec![text],
            // The name comes from a folder that Servo has checked.
            Self::Row { row, .. } => row
                .iter_mut()
                .flat_map(crate::protocol::WidgetPiece::texts_mut)
                .collect(),
            Self::Unknown => Vec::new(),
        }
    }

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

    /// Every text of it that the owner sees and the log keeps, for what has to change each
    /// of them.
    ///
    /// The destructuring names every field, so a new one does not compile until it is
    /// yielded here or named as having no text.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let Self {
            question,
            title,
            choices,
            multiple: _,
            allow_blank: _,
            own_words: _,
            look,
            page,
        } = self;
        let QuestionLook {
            warning,
            refused: _,
            only_choices: _,
            secret: _,
            one_line: _,
            submit,
            decline,
            about,
            details,
            groups,
            picked: _,
            first: _,
            lines,
            workflow,
            is_beside: _,
        } = look;
        std::iter::once(question)
            .chain(title)
            .chain(choices)
            .chain(warning)
            .chain(submit)
            .chain(decline)
            .chain(about)
            .chain(details)
            .chain(groups)
            .chain(lines.iter_mut().flat_map(QuestionLine::texts_mut))
            .chain(workflow)
            .chain(page.iter_mut().flat_map(|page| page.texts_mut()))
    }

    /// The record of this question once `call_id` asks it as `question_id`, for `agent` when
    /// it comes from one below the session.
    #[must_use]
    pub fn requested(
        self,
        question_id: QuestionId,
        call_id: CallId,
        agent: Option<AskingAgent>,
    ) -> CommittedPayload {
        let Self {
            question,
            title,
            choices,
            multiple,
            allow_blank,
            own_words,
            look,
            page,
        } = self;
        CommittedPayload::QuestionRequested {
            question_id,
            call_id,
            question,
            title,
            choices,
            multiple,
            allow_blank,
            own_words,
            look,
            page,
            agent,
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

    /// Ask for a secret, on one line. The answer is a [`QuestionReply::Secret`].
    #[must_use]
    pub fn with_secret(mut self) -> Self {
        self.look.secret = true;
        self.with_one_line()
    }

    /// Take one line for an answer.
    #[must_use]
    pub fn with_one_line(mut self) -> Self {
        self.look.one_line = true;
        self
    }

    /// Ask again after an answer that did not do, and say `why` on one line.
    #[must_use]
    pub fn with_refusal(mut self, why: Option<String>) -> Self {
        self.look.refused = why.is_some();
        self.look.warning = why;
        self
    }

    /// Say what the key that answers and the one that refuses do, in a word or two each.
    #[must_use]
    pub fn with_keys(mut self, submit: impl Into<String>, decline: impl Into<String>) -> Self {
        self.look.submit = Some(submit.into());
        self.look.decline = Some(decline.into());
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

    /// Say what there is to know before answering, under the question's words.
    #[must_use]
    pub fn with_lines(mut self, lines: Vec<QuestionLine>) -> Self {
        self.look.lines = lines;
        self
    }

    /// Say `details` of the choices, each while the owner is on that choice.
    #[must_use]
    pub fn with_details(mut self, details: Vec<String>) -> Self {
        self.look.details = details;
        self
    }

    /// Put each choice under the heading at its place in `groups`.
    #[must_use]
    pub fn with_groups(mut self, groups: Vec<String>) -> Self {
        self.look.groups = groups;
        self
    }

    /// Start with the choices at `picked` picked. The question has to take several.
    #[must_use]
    pub fn with_picked(mut self, picked: Vec<usize>) -> Self {
        self.look.picked = picked;
        self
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
        if self.look.secret && (!self.choices.is_empty() || self.allow_blank) {
            return Err(Error::Invalid(
                "a question for a secret takes no choices and no blank answer".to_owned(),
            ));
        }
        let look = &self.look;
        if !look.picked.is_empty() && !self.multiple {
            return Err(Error::Invalid(
                "only a multi-select question can start with choices selected".to_owned(),
            ));
        }
        if look.picked.iter().any(|at| *at >= self.choices.len()) {
            return Err(Error::Invalid(
                "a choice that starts selected must be one of the choices".to_owned(),
            ));
        }
        let lines = [&look.warning, &look.submit, &look.decline];
        if lines
            .into_iter()
            .flatten()
            .any(|said| said.contains(['\n', '\r']))
        {
            return Err(Error::Invalid(
                "a question's warning and the words of its keys must be one line each".to_owned(),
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
