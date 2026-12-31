//! What an agent is held to, and what it asks the program.

use std::any::Any;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;

use super::tool::Context;
use crate::protocol::{OnAsk, QuestionReply, RunTerms, SpendLimits};

/// The model requests of one run where nothing else is said.
const REQUESTS: u64 = 50;

/// What one run may use before it ends. A run is one message and all that the model does for it.
///
/// Whoever writes to an agent spends the money of whoever runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub(super) spend: SpendLimits,
    time: Option<Duration>,
}

impl Default for Limits {
    /// 50 model requests, and nothing else is limited.
    fn default() -> Self {
        let spend = SpendLimits {
            requests: Some(REQUESTS),
            ..SpendLimits::default()
        };
        Self { spend, time: None }
    }
}

impl Limits {
    /// The default: 50 model requests.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// End after so many requests to the model, its subagents included.
    #[must_use]
    pub fn requests(mut self, most: u64) -> Self {
        self.spend.requests = Some(most);
        self
    }

    /// End after so many tokens, input and output together.
    #[must_use]
    pub fn tokens(mut self, most: u64) -> Self {
        self.spend.tokens = Some(most);
        self
    }

    /// End after so many millionths of a US dollar. The prices of the model have to be known.
    #[must_use]
    pub fn cost_micros(mut self, most: u64) -> Self {
        self.spend.cost_micros = Some(most);
        self
    }

    /// End after so long.
    #[must_use]
    pub fn time(mut self, most: Duration) -> Self {
        self.time = Some(most);
        self
    }

    /// What may be spent.
    pub(super) fn spend(self) -> SpendLimits {
        self.spend
    }

    /// What a run is held to, where `asks` is whether anybody answers a question.
    pub(super) fn terms(self, asks: bool) -> RunTerms {
        let most = self.time.map(|time| time.as_millis());
        RunTerms::default()
            .with_limits(self.spend)
            .with_max_time_ms(most.map(|most| u64::try_from(most).unwrap_or(u64::MAX)))
            .with_on_ask(Some(if asks { OnAsk::Wait } else { OnAsk::Refuse }))
    }
}

/// A question of the model's to whoever it talks to, from its `ask-user` command.
#[derive(Clone)]
#[non_exhaustive]
pub struct Question {
    /// What it asks.
    pub text: String,
    /// The answers it offers. None for one in the person's own words.
    pub choices: Vec<String>,
    /// Whether more than one of the choices can be given.
    pub multiple: bool,
    pub(super) context: Option<Context>,
}

impl Question {
    /// What [`session_with`](super::Agent::session_with) was given, when that is a `C`.
    #[must_use]
    pub fn context<C: Any + Send + Sync>(&self) -> Option<Arc<C>> {
        self.context.clone()?.downcast().ok()
    }
}

impl fmt::Debug for Question {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Question")
            .field("text", &self.text)
            .field("choices", &self.choices)
            .field("multiple", &self.multiple)
            .finish_non_exhaustive()
    }
}

/// The answer to a [`Question`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply(QuestionReply);

impl Reply {
    /// An answer in the person's own words, also to a question that offers choices. An empty one
    /// is [no answer](Self::declined).
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self(QuestionReply::Answered(text.into()))
    }

    /// Some of the choices that the question offers.
    #[must_use]
    pub fn choices<T: Into<String>>(choices: impl IntoIterator<Item = T>) -> Self {
        let choices = choices.into_iter().map(Into::into).collect();
        Self(QuestionReply::AnsweredChoices {
            choices,
            context: None,
        })
    }

    /// No answer.
    #[must_use]
    pub fn declined() -> Self {
        Self(QuestionReply::Declined)
    }

    /// This as Servo takes it for a question that offers `choices`. What does not fit there, as
    /// when a person writes something else, is an answer in their own words.
    pub(super) fn wire(self, choices: &[String], multiple: bool) -> QuestionReply {
        let text = match self.0 {
            QuestionReply::Answered(text) if choices.contains(&text) => {
                return QuestionReply::AnsweredChoices {
                    choices: vec![text],
                    context: None,
                };
            }
            QuestionReply::Answered(text) => text,
            QuestionReply::AnsweredChoices { choices: given, .. } => {
                let mut once: Vec<String> = Vec::new();
                for choice in given {
                    if !once.contains(&choice) {
                        once.push(choice);
                    }
                }
                let fits = once.iter().all(|choice| choices.contains(choice));
                if fits && (once.len() == 1 || multiple && !once.is_empty()) {
                    return QuestionReply::AnsweredChoices {
                        choices: once,
                        context: None,
                    };
                }
                once.join(", ")
            }
            other => return other,
        };
        match (text.trim().is_empty(), choices.is_empty()) {
            (true, _) => QuestionReply::Declined,
            (false, true) => QuestionReply::Answered(text),
            (false, false) => QuestionReply::AnsweredChoices {
                choices: Vec::new(),
                context: Some(text),
            },
        }
    }
}

/// Something that the model wants to run and that is not decided yet.
#[derive(Clone)]
#[non_exhaustive]
pub struct Permission {
    /// The whole command line.
    pub line: String,
    /// What there is to know about it: the arguments of a [`Tool`](super::Tool) that asks.
    pub about: Vec<String>,
    pub(super) context: Option<Context>,
}

impl Permission {
    /// What [`session_with`](super::Agent::session_with) was given, when that is a `C`.
    #[must_use]
    pub fn context<C: Any + Send + Sync>(&self) -> Option<Arc<C>> {
        self.context.clone()?.downcast().ok()
    }
}

impl fmt::Debug for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Permission")
            .field("line", &self.line)
            .field("about", &self.about)
            .finish_non_exhaustive()
    }
}

/// What becomes of a [`Permission`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
    /// Run it, this once.
    Allow,
    /// Do not run it. The model reads the reason.
    Deny(Option<String>),
}

impl Decision {
    /// Do not run it, and tell the model `why`.
    #[must_use]
    pub fn deny(why: impl Into<String>) -> Self {
        Self::Deny(Some(why.into()))
    }
}

pub(super) type OnPermission =
    Arc<dyn Fn(Permission) -> BoxFuture<'static, Decision> + Send + Sync>;
pub(super) type OnQuestion = Arc<dyn Fn(Question) -> BoxFuture<'static, Reply> + Send + Sync>;

/// Who answers what a session asks.
#[derive(Clone, Default)]
pub(super) struct Handlers {
    pub(super) permission: Option<OnPermission>,
    pub(super) question: Option<OnQuestion>,
}

impl fmt::Debug for Handlers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handlers")
            .field("permission", &self.permission.is_some())
            .field("question", &self.question.is_some())
            .finish()
    }
}
