//! The vocabulary of a model-authored question to the owner and the owner's
//! reply. A question is information, never an approval.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{AskingAgent, CallId, CommittedPayload, id_type};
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
    /// The model took back a question that waited.
    Withdrawn,
}

impl QuestionOutcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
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
    /// What the owner says to each of the [`steps`](QuestionRequest::steps) of a question, in
    /// their order. Each is an [`Answered`](Self::Answered), an
    /// [`AnsweredChoices`](Self::AnsweredChoices), or nothing for one that was left out. At
    /// least one has an answer.
    AnsweredSteps(Vec<Option<QuestionReply>>),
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
    /// It waits, as [`later`](QuestionRequest::later) says. The answer comes to the model as
    /// a message.
    Waits(QuestionId),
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
            Self::Waits(id) => format!("question {id} waits for the user"),
        }))
    }
}

/// What the owner said to a question that [waited](QuestionRequest::later), as the model
/// reads it and as a person is shown it. It has no secret that Servo knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LateAnswer {
    /// What the model reads, which names the question.
    pub content: String,
    /// The words of the question, which are the model's.
    pub asked: String,
    /// What the question is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The answer. `None` when there is none, as when the owner declined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Whether nobody was there to answer, so that the owner said nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
}

impl LateAnswer {
    #[must_use]
    pub fn new(
        content: String,
        asked: String,
        title: Option<String>,
        answer: Option<String>,
    ) -> Self {
        Self {
            content,
            asked,
            title,
            answer,
            unattended: false,
        }
    }

    /// Nobody was there to answer.
    #[must_use]
    pub fn unattended(mut self) -> Self {
        self.unattended = true;
        self
    }

    /// What the question is called on one line.
    #[must_use]
    pub fn name(&self) -> String {
        let brief = || question_in_brief(&self.asked);
        self.title.clone().unwrap_or_else(brief)
    }

    /// The line that tells a person about a question that has no answer. `None` for one
    /// that has.
    #[must_use]
    pub fn refusal(&self) -> Option<String> {
        let name = self.name();
        let end = "The model hears it with its next step.";
        match (self.answer.is_some(), self.unattended) {
            (true, _) => None,
            (false, true) => Some(format!("Nobody was there to answer {name}. {end}")),
            (false, false) => Some(format!("You declined {name}. {end}")),
        }
    }
}

/// Whether a message in the role that reports have is a [`LateAnswer`], and not what agents
/// answered or a hook said.
#[must_use]
pub fn is_late_answer(content: &str) -> bool {
    const STARTS: [&str; 3] = [
        "The user answered your question q_",
        "The user declined to answer your question q_",
        "Your question q_",
    ];
    STARTS.iter().any(|start| content.starts_with(start))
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
    /// The questions that are asked together, when it is several. The request then has their
    /// titles as its own words, and nothing else to answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<QuestionStep>,
    /// Whether the call that asks does not wait for the answer, which then comes to the
    /// model as a message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub later: bool,
}

/// One of the questions that a [`QuestionRequest`] asks together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct QuestionStep {
    /// What it is called among the others, on one line.
    pub title: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiple: bool,
    /// Whether the owner may answer in their own words instead of with a choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_words: bool,
    #[serde(flatten)]
    pub look: QuestionLook,
}

impl QuestionStep {
    /// The step that asks what `request` does. `None` without a title, or for what cannot be
    /// asked together with others.
    #[must_use]
    pub fn of(request: QuestionRequest) -> Option<Self> {
        let is_plain = request.steps.is_empty()
            && request.page.is_none()
            && !request.allow_blank
            && !request.look.secret;
        Some(Self {
            title: request.title.filter(|_| is_plain)?,
            question: request.question,
            choices: request.choices,
            multiple: request.multiple,
            own_words: request.own_words,
            look: request.look,
        })
    }

    /// The question by itself.
    #[must_use]
    pub fn alone(self) -> QuestionRequest {
        QuestionRequest {
            question: self.question,
            title: Some(self.title),
            choices: self.choices,
            multiple: self.multiple,
            own_words: self.own_words,
            look: self.look,
            ..QuestionRequest::default()
        }
    }

    /// Every text of it, for what has to change each of them.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let Self {
            title,
            question,
            choices,
            multiple: _,
            own_words: _,
            look,
        } = self;
        [title, question]
            .into_iter()
            .chain(choices)
            .chain(look.all_texts_mut())
    }
}

/// The most questions that are asked together.
pub const MOST_STEPS: usize = 4;

/// The most lines and bytes that the preview of a choice has.
pub const PREVIEW_LINES: usize = 100;
pub const PREVIEW_BYTES: usize = 8 * 1024;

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
    /// The choice that the asker would take, counted from 0. It only sets a label: where the
    /// selection starts is [`first`](Self::first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    /// What each choice looks like, such as code or a layout, in the order of the choices.
    /// An empty one is none. It is Markdown where [`markdown`](Self::markdown) says so, and
    /// otherwise shown exactly as it is, but for a [fence](preview_of) around all of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previews: Vec<String>,
    /// What there is to know before answering, under the question's words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<QuestionLine>,
    /// The workflow that the title begins with, as it is written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// The sentence of the question that asks, word for word, when more stands around it than
    /// a person reads at once. Only what wrote the question says it, so that no text from
    /// elsewhere in it can pass for what is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
    /// Whether the words of the question, its `details`, and its `previews` are Markdown as
    /// GitHub reads it in a comment, which keeps line breaks, with `mermaid` fences for
    /// diagrams. Otherwise they are plain text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub markdown: bool,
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
        let texts = texts.chain(&mut self.previews);
        let lines = self.lines.iter_mut().flat_map(QuestionLine::texts_mut);
        let texts = texts.chain(&mut self.groups).chain(&mut self.asks);
        texts.chain(lines)
    }

    /// Every text it has.
    ///
    /// The destructuring names every field, so a new one does not compile until it is
    /// yielded here or named as having no text.
    fn all_texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let Self {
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
            recommended: _,
            previews,
            lines,
            workflow,
            asks,
            markdown: _,
            is_beside: _,
        } = self;
        warning
            .iter_mut()
            .chain(submit)
            .chain(decline)
            .chain(about)
            .chain(details)
            .chain(groups)
            .chain(previews)
            .chain(lines.iter_mut().flat_map(QuestionLine::texts_mut))
            .chain(workflow)
            .chain(asks)
    }
}

/// The text of a preview, and the language to color it in, when all of it is one fenced block
/// of Markdown. Any other is returned as it is.
#[must_use]
pub fn preview_of(preview: &str) -> (&str, Option<&str>) {
    let fenced = || {
        let trimmed = preview.trim();
        let ticks = trimmed.len() - trimmed.trim_start_matches('`').len();
        if ticks < 3 {
            return None;
        }
        let (first, rest) = trimmed[ticks..].split_once('\n')?;
        let (body, last) = match rest.rsplit_once('\n') {
            Some((body, last)) => (body, last),
            None => ("", rest),
        };
        let fence = &trimmed[..ticks];
        let is_one = last.trim_end() == fence
            && !first.contains('`')
            && !body
                .lines()
                .any(|line| line.trim_start().starts_with(fence));
        let language = first.split_whitespace().next();
        is_one.then_some((body, language))
    };
    fenced().unwrap_or((preview, None))
}

/// The sentence of a question in Markdown that stands for it on one line, without its marks.
///
/// It is the first line that ends with a question mark, or else the first one, and never one
/// of a fence or a table while there are others.
#[must_use]
pub fn question_in_brief(markdown: &str) -> String {
    let mut fence: Option<&str> = None;
    let mut first = None;
    for line in markdown.lines() {
        let line = line.trim();
        let ticks = line.len() - line.trim_start_matches('`').len();
        match fence {
            Some(open) => {
                if line.len() == ticks && ticks >= open.len() {
                    fence = None;
                }
                continue;
            }
            None if ticks >= 3 => {
                fence = Some(&line[..ticks]);
                continue;
            }
            None => {}
        }
        if line.starts_with('|') {
            continue;
        }
        let words = line.trim_start_matches(|c: char| c.is_whitespace() || "#>*-+".contains(c));
        let words = match words.len() == line.len() || line.starts_with("**") {
            true => line,
            false => words,
        };
        let words = words.replace("**", "").replace('`', "");
        let words = words.trim();
        if words.is_empty() {
            continue;
        }
        if words.ends_with('?') {
            return words.to_owned();
        }
        first.get_or_insert_with(|| words.to_owned());
    }
    first.unwrap_or_else(|| {
        markdown
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    })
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
        row: crate::WidgetRow,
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
                .flat_map(crate::WidgetPiece::texts_mut)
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
            steps: Vec::new(),
            later: false,
        }
    }

    /// Several questions that are answered together.
    #[must_use]
    pub fn of_steps(steps: Vec<QuestionStep>) -> Self {
        let titles: Vec<_> = steps.iter().map(|step| step.title.trim()).collect();
        let mut request = Self::new(titles.join(", "));
        request.steps = steps;
        request
    }

    /// Do not wait for the answer.
    #[must_use]
    pub fn for_later(mut self) -> Self {
        self.later = true;
        self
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
            steps,
            later: _,
        } = self;
        std::iter::once(question)
            .chain(title)
            .chain(choices)
            .chain(look.all_texts_mut())
            .chain(steps.iter_mut().flat_map(QuestionStep::texts_mut))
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
            steps,
            later,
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
            steps,
            later,
            agent,
        }
    }

    /// The question that `payload` is the [record](Self::requested) of.
    #[must_use]
    pub fn recorded(payload: &crate::EventPayload) -> Option<(QuestionId, Self)> {
        let crate::EventPayload::QuestionRequested {
            question_id,
            call_id: _,
            question,
            title,
            choices,
            multiple,
            allow_blank,
            own_words,
            look,
            page,
            steps,
            later,
            agent: _,
        } = payload
        else {
            return None;
        };
        let request = Self {
            question: question.clone(),
            title: title.clone(),
            choices: choices.clone(),
            multiple: *multiple,
            allow_blank: *allow_blank,
            own_words: *own_words,
            look: look.clone(),
            page: page.clone(),
            steps: steps.clone(),
            later: *later,
        };
        Some((question_id.clone(), request))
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

    /// Say which sentence of it asks, word for word.
    #[must_use]
    pub fn with_asks(mut self, asks: Option<String>) -> Self {
        self.look.asks = asks;
        self
    }

    /// Show the question, its details, and its previews as Markdown, with diagrams.
    #[must_use]
    pub fn with_markdown(mut self) -> Self {
        self.look.markdown = true;
        self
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

    /// Name the choice at `at` as the one that the asker would take, and select it first.
    #[must_use]
    pub fn with_recommended(mut self, at: usize) -> Self {
        self.look.recommended = Some(at);
        self.look.first = at;
        self
    }

    /// Show what each choice looks like while the owner is on it.
    #[must_use]
    pub fn with_previews(mut self, previews: Vec<String>) -> Self {
        self.look.previews = previews;
        self
    }

    /// Check the questions that are asked together, and that nothing else is.
    fn validate_steps(&mut self) -> Result<()> {
        let refused = |why: &str| Err(Error::Invalid(why.to_owned()));
        if self.steps.is_empty() {
            return Ok(());
        }
        if self.steps.len() > MOST_STEPS {
            return Err(Error::Invalid(format!(
                "at most {MOST_STEPS} questions can be asked together"
            )));
        }
        if !self.choices.is_empty() || self.page.is_some() || self.look.secret {
            return refused("several questions have their choices each");
        }
        for step in std::mem::take(&mut self.steps) {
            let step = QuestionStep::of(step.alone().validate()?)
                .ok_or_else(|| Error::Invalid("a question for a secret stands alone".to_owned()))?;
            if self.steps.iter().any(|other| other.title == step.title) {
                return refused("the titles of several questions must be distinct");
            }
            self.steps.push(step);
        }
        Ok(())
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
        if let Some(at) = look.recommended
            && (self.multiple || at >= self.choices.len())
        {
            return Err(Error::Invalid(
                "a recommended choice must be one of the choices, of which one is taken".to_owned(),
            ));
        }
        if look
            .previews
            .iter()
            .any(|preview| preview.len() > PREVIEW_BYTES || preview.lines().count() > PREVIEW_LINES)
        {
            return Err(Error::Invalid(format!(
                "a preview has at most {PREVIEW_LINES} lines and {} KiB",
                PREVIEW_BYTES / 1024
            )));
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
        self.validate_steps()?;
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
