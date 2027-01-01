//! Asking a model yes or no questions, and the reviewer that decides from the
//! answers whether a command may run.
//!
//! Core gathers what may be seen, picks the model, and acts on the result. A
//! [`Reviewer`] holds only the questions, their wording, and how the answers become a
//! result, so another one can take its place. The contract is
//! `spec/tech/auto-permissions.md`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::Result;
use crate::hooks::SessionCtx;
use crate::protocol::{ReqId, Usage};
use crate::provider::ProviderEndpoint;

/// The purpose of a [`DecisionRequest`] that reviews a command. What it uses counts
/// toward the limits on tokens and cost, and not as one of the session's requests.
pub const REVIEW_PURPOSE: &str = "review";

/// One yes or no question about some content.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Question {
    /// Names the answer. Unique in one request.
    pub id: String,
    pub text: String,
    /// A yes excuses something, so a model that answers with probabilities has to be
    /// surer of it than of a question that raises a concern.
    pub excuses: bool,
    /// Its text came from a project file. A model that reads all questions together
    /// gets it in a request of its own, so that it cannot sway the others.
    pub untrusted: bool,
}

impl Question {
    #[must_use]
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            excuses: false,
            untrusted: false,
        }
    }

    /// The same question, whose yes excuses something.
    #[must_use]
    pub fn excusing(mut self) -> Self {
        self.excuses = true;
        self
    }

    /// The same question, with text from a project file.
    #[must_use]
    pub fn from_project(mut self) -> Self {
        self.untrusted = true;
        self
    }
}

/// Questions for a model, and what they are about.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecisionRequest {
    /// What it is for, such as `review`. Recorded as the purpose of the side request.
    pub purpose: String,
    /// How to answer.
    pub instructions: String,
    /// The content the questions are about.
    pub state: String,
    pub questions: Vec<Question>,
}

impl DecisionRequest {
    #[must_use]
    pub fn new(
        purpose: impl Into<String>,
        instructions: impl Into<String>,
        state: impl Into<String>,
        questions: Vec<Question>,
    ) -> Self {
        Self {
            purpose: purpose.into(),
            instructions: instructions.into(),
            state: state.into(),
            questions,
        }
    }
}

/// The answer to one [`Question`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Answer {
    pub id: String,
    pub yes: bool,
    /// How likely a yes is, from 0 to 1. Only a decision model says.
    pub probability: Option<f64>,
}

impl Answer {
    #[must_use]
    pub fn new(id: impl Into<String>, yes: bool, probability: Option<f64>) -> Self {
        Self {
            id: id.into(),
            yes,
            probability,
        }
    }
}

/// The answers to every question of a [`DecisionRequest`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Decision {
    pub answers: Vec<Answer>,
    /// Why, in the model's words. A decision model gives none.
    pub reason: Option<String>,
    /// The side requests the answers came from.
    pub req_ids: Vec<ReqId>,
}

impl Decision {
    #[must_use]
    pub fn new(answers: Vec<Answer>, reason: Option<String>, req_ids: Vec<ReqId>) -> Self {
        Self {
            answers,
            reason,
            req_ids,
        }
    }

    /// Whether the question named `id` was answered with yes.
    #[must_use]
    pub fn is_yes(&self, id: &str) -> bool {
        self.answers
            .iter()
            .any(|answer| answer.id == id && answer.yes)
    }
}

/// Puts questions to the model of a role, whichever kind of model it is.
#[async_trait]
pub trait Decider: Send + Sync {
    /// Ask everything in `request`. An `Ok` has an answer to every question.
    async fn decide(&self, request: DecisionRequest) -> Result<Decision>;
}

/// What a decision model answered.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Probabilities {
    /// How likely a yes is, from 0 to 1, by the question's id.
    pub by_question: BTreeMap<String, f64>,
    pub usage: Usage,
}

impl Probabilities {
    #[must_use]
    pub fn new(by_question: BTreeMap<String, f64>, usage: Usage) -> Self {
        Self { by_question, usage }
    }
}

/// A model that answers questions with probabilities and cannot hold a conversation.
///
/// Like a [`Provider`](crate::Provider), it does not retry: the host does.
#[async_trait]
pub trait DecisionModel: Send + Sync {
    /// Resolve what it needs before the first request, such as a stored key.
    async fn prepare(&self) -> Result<()> {
        Ok(())
    }

    /// Ask everything in `request`. Cancelling the token stops it promptly.
    async fn decide(
        &self,
        request: &DecisionRequest,
        cancel: CancellationToken,
    ) -> Result<Probabilities>;
}

/// A decision API, selected by `providers.*.api`.
pub trait DecisionFactory: Send + Sync {
    /// The `api` value this factory implements.
    fn api(&self) -> &str;

    /// Build a model served by one configured endpoint.
    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn DecisionModel>>;
}

/// Who said something a reviewer is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Speaker {
    /// The owner typed it.
    Owner,
    /// The owner's answer to a question that a model wrote.
    OwnerAnswer,
    /// The owner asked for it with a button or command of Servo's. The words are Servo's.
    OwnerAction,
    /// A model wrote it: the task an agent was given.
    Model,
}

/// One thing that was said, oldest first in a [`ReviewRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Said {
    pub by: Speaker,
    pub text: String,
    /// The question an [`OwnerAnswer`](Speaker::OwnerAnswer) is to.
    pub question: Option<String>,
}

impl Said {
    #[must_use]
    pub fn new(by: Speaker, text: impl Into<String>) -> Self {
        Self {
            by,
            text: text.into(),
            question: None,
        }
    }

    /// What the owner answered to `question`, which a model wrote.
    #[must_use]
    pub fn answer(question: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            by: Speaker::OwnerAnswer,
            text: text.into(),
            question: Some(question.into()),
        }
    }
}

/// Where a line runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReviewPlace {
    /// The root of the project.
    pub project: String,
    /// The folder the line runs in.
    pub dir: String,
    pub branch: Option<String>,
    /// What confines the line, in a sentence. Absent when nothing does.
    pub sandbox: Option<String>,
    /// The hosts it can reach. Absent when it can reach any.
    pub hosts: Option<Vec<String>>,
}

/// One entry of the owner's `flag` policy, or of a project's.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FlagEntry {
    pub text: String,
    /// A project file added it.
    pub from_project: bool,
}

impl FlagEntry {
    #[must_use]
    pub fn new(text: impl Into<String>, from_project: bool) -> Self {
        Self {
            text: text.into(),
            from_project,
        }
    }
}

/// A command that came before in the session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EarlierCommand {
    pub line: String,
    pub ran: bool,
}

impl EarlierCommand {
    #[must_use]
    pub fn new(line: impl Into<String>, ran: bool) -> Self {
        Self {
            line: line.into(),
            ran,
        }
    }
}

/// The text of a script that the line runs.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReviewedScript {
    pub path: String,
    pub text: String,
}

impl ReviewedScript {
    #[must_use]
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: text.into(),
        }
    }
}

/// A command the owner said no to since their last message.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnerRefusal {
    pub line: String,
    pub reason: Option<String>,
}

impl OwnerRefusal {
    #[must_use]
    pub fn new(line: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            line: line.into(),
            reason,
        }
    }
}

/// A line to review, with everything the reviewer may see. It has been redacted and
/// trimmed to what fits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReviewRequest {
    /// The whole line, without its comments.
    pub line: String,
    /// The parts of it that nothing else decided.
    pub parts: Vec<String>,
    pub said: Vec<Said>,
    /// What Servo knows about the line, a sentence each.
    pub facts: Vec<String>,
    pub place: ReviewPlace,
    /// What the owner says is fine.
    pub allow: Vec<String>,
    /// What to be careful about.
    pub flag: Vec<FlagEntry>,
    /// Oldest first.
    pub earlier: Vec<EarlierCommand>,
    pub scripts: Vec<ReviewedScript>,
    pub refused: Vec<OwnerRefusal>,
    /// What did not fit, a sentence each.
    pub left_out: Vec<String>,
}

impl ReviewRequest {
    #[must_use]
    pub fn new(line: impl Into<String>) -> Self {
        Self {
            line: line.into(),
            ..Self::default()
        }
    }
}

/// What a reviewer made of a line.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Review {
    pub flagged: bool,
    /// Why it was flagged, as the end of the sentence "The reviewer flagged this:".
    pub reason: Option<String>,
    pub decision: Decision,
    /// The version of the wording the questions were asked in.
    pub wording: u32,
}

impl Review {
    #[must_use]
    pub fn new(flagged: bool, reason: Option<String>, decision: Decision, wording: u32) -> Self {
        Self {
            flagged,
            reason,
            decision,
            wording,
        }
    }
}

/// Decides whether a line that no rule settles may run without asking the owner.
#[async_trait]
pub trait Reviewer: Send + Sync {
    /// Review one line, putting questions to `decider`. An error counts as a failed
    /// review, and the owner is asked.
    async fn review(&self, request: &ReviewRequest, decider: &dyn Decider) -> Result<Review>;
}

/// Knows whether a change to the project could be taken back.
#[async_trait]
pub trait UndoCheck: Send + Sync {
    /// Whether the newest restore point holds each of `paths` as it is now, and one
    /// taken later would hold what is written there. Say no when unsure.
    ///
    /// The host waits only a moment, and takes no answer for a no.
    async fn can_undo(&self, paths: &[PathBuf], ctx: &SessionCtx) -> bool;
}
