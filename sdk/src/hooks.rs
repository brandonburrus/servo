//! Where a program has a say while its agent works.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use futures::future::BoxFuture;

use super::error::Error;
use super::result::Usage;
use super::tool::Context;
use servo_agent_protocol::connection::{HookAnswer, HookAt, RunHook};
use servo_agent_protocol::rpc::DescribedHook;

type Hook<At, Answer> = Arc<dyn Fn(At) -> BoxFuture<'static, Answer> + Send + Sync>;

/// Functions that run at fixed points of every run, for [`Agent::hooks`](super::Agent::hooks).
///
/// They see what the [`agents`](super::Agent::agent) below do too, where `subagent` says so. The
/// run waits for each, for a minute at most. One that fails or takes longer stops what it was
/// asked about: the line does not run, the output is left out, or the run ends.
#[derive(Clone, Default)]
pub struct Hooks {
    tool_before: Option<Hook<ToolBefore, Before>>,
    tool_after: Option<Hook<ToolAfter, Option<String>>>,
    model_before: Option<Hook<ModelBefore, Result<(), String>>>,
    run_end: Option<Hook<RunEnd, ()>>,
}

impl fmt::Debug for Hooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hooks")
            .field("tool_before", &self.tool_before.is_some())
            .field("tool_after", &self.tool_after.is_some())
            .field("model_before", &self.model_before.is_some())
            .field("run_end", &self.run_end.is_some())
            .finish()
    }
}

impl Hooks {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Look at each line before it runs, and change or refuse it. Whether the model
    /// [may run](super::Agent::permissions) what comes of it is decided after that.
    ///
    /// A line is a program in the language of a shell, so what it does can be written in many
    /// ways. To keep the model from something, do not give it the tool.
    #[must_use]
    pub fn tool_before<Fut>(
        mut self,
        hook: impl Fn(ToolBefore) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Before> + Send + 'static,
    {
        self.tool_before = Some(Arc::new(move |at| Box::pin(hook(at))));
        self
    }

    /// Look at what each line printed before the model reads it. The model reads the text that
    /// this returns instead, and with `None` what was printed.
    #[must_use]
    pub fn tool_after<Fut>(
        mut self,
        hook: impl Fn(ToolAfter) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Option<String>> + Send + 'static,
    {
        self.tool_after = Some(Arc::new(move |at| Box::pin(hook(at))));
        self
    }

    /// Know of each request before it goes to the model. An error ends the run with its text, as
    /// [`Error::Failed`].
    #[must_use]
    pub fn model_before<Fut>(
        mut self,
        hook: impl Fn(ModelBefore) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        self.model_before = Some(Arc::new(move |at| Box::pin(hook(at))));
        self
    }

    /// Know how each run ended. Whoever waits for its result gets it once this is done. A run that
    /// is dropped with its session, as that of [`Agent::run`](super::Agent::run) is, ends unheard.
    #[must_use]
    pub fn run_end<Fut>(mut self, hook: impl Fn(RunEnd) -> Fut + Send + Sync + 'static) -> Self
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.run_end = Some(Arc::new(move |at| Box::pin(hook(at))));
        self
    }

    /// Where Servo has to ask this program.
    pub(super) fn described(&self) -> Vec<DescribedHook> {
        let all = [
            (self.tool_before.is_some(), DescribedHook::ToolBefore),
            (self.tool_after.is_some(), DescribedHook::ToolAfter),
            (self.model_before.is_some(), DescribedHook::ModelBefore),
        ];
        let wanted = all.into_iter().filter(|(is_wanted, _)| *is_wanted);
        wanted.map(|(_, hook)| hook).collect()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.run_end.is_none() && self.described().is_empty()
    }

    /// What they say to `asked`, or nothing when there is no such hook.
    pub(super) async fn answer(
        &self,
        asked: RunHook,
        context: Option<Context>,
    ) -> Option<HookAnswer> {
        let subagent = asked.subagent;
        Some(match asked.at {
            HookAt::ToolBefore { line, about } => {
                let hook = self.tool_before.as_ref()?;
                let at = ToolBefore {
                    line,
                    about,
                    subagent,
                    context,
                };
                match hook(at).await {
                    Before::Continue => HookAnswer::Continue,
                    Before::Change(text) => HookAnswer::Change { text },
                    Before::Deny(reason) => HookAnswer::Refuse { reason },
                }
            }
            HookAt::ToolAfter {
                line,
                text,
                exit_code,
            } => {
                let hook = self.tool_after.as_ref()?;
                let at = ToolAfter {
                    line,
                    text,
                    exit_code,
                    subagent,
                    context,
                };
                match hook(at).await {
                    None => HookAnswer::Continue,
                    Some(text) => HookAnswer::Change { text },
                }
            }
            HookAt::ModelBefore { model, messages } => {
                let hook = self.model_before.as_ref()?;
                let at = ModelBefore {
                    model,
                    messages,
                    subagent,
                    context,
                };
                match hook(at).await {
                    Ok(()) => HookAnswer::Continue,
                    Err(reason) => HookAnswer::Refuse { reason },
                }
            }
            _ => return None,
        })
    }

    pub(super) async fn ended(&self, at: RunEnd) {
        if let Some(hook) = &self.run_end {
            hook(at).await;
        }
    }
}

macro_rules! at {
    ($name:ident { $($field:ident),* }) => {
        impl $name {
            /// What the session was given as its [context](super::Start::context), when that is
            /// a `C`.
            #[must_use]
            pub fn context<C: Any + Send + Sync>(&self) -> Option<Arc<C>> {
                self.context.clone()?.downcast().ok()
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name))
                    $(.field(stringify!($field), &self.$field))*
                    .finish_non_exhaustive()
            }
        }
    };
}

/// A line that the model wants to run.
#[derive(Clone)]
#[non_exhaustive]
pub struct ToolBefore {
    /// The line.
    pub line: String,
    /// What it does, in the model's words.
    pub about: String,
    /// Whether one of the agents below wants it.
    pub subagent: bool,
    context: Option<Context>,
}

at!(ToolBefore {
    line,
    about,
    subagent
});

/// What becomes of a [`ToolBefore`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Before {
    /// Go on with the line as it is.
    Continue,
    /// Go on with this line instead.
    Change(String),
    /// Do not run it. The model reads the reason.
    Deny(String),
}

impl Before {
    /// Go on with `line` instead.
    #[must_use]
    pub fn change(line: impl Into<String>) -> Self {
        Self::Change(line.into())
    }

    /// Do not run it, and tell the model `why`.
    #[must_use]
    pub fn deny(why: impl Into<String>) -> Self {
        Self::Deny(why.into())
    }
}

/// A line that ran.
#[derive(Clone)]
#[non_exhaustive]
pub struct ToolAfter {
    /// The line.
    pub line: String,
    /// What it printed.
    pub text: String,
    /// How it exited. None for one that was stopped.
    pub exit_code: Option<i32>,
    /// Whether one of the agents below ran it.
    pub subagent: bool,
    context: Option<Context>,
}

at!(ToolAfter {
    line,
    text,
    exit_code,
    subagent
});

/// A request that is about to go to the model.
#[derive(Clone)]
#[non_exhaustive]
pub struct ModelBefore {
    /// The model, as `provider/model`.
    pub model: String,
    /// How many messages of the conversation it has.
    pub messages: u64,
    /// Whether it is one of the agents below that asks.
    pub subagent: bool,
    context: Option<Context>,
}

at!(ModelBefore {
    model,
    messages,
    subagent
});

/// A run that is over.
#[derive(Clone)]
#[non_exhaustive]
pub struct RunEnd {
    /// What the model answered, or why there is no answer.
    pub output: Result<String, Error>,
    /// What it used.
    pub usage: Usage,
    pub(super) context: Option<Context>,
}

at!(RunEnd { output, usage });

impl RunEnd {
    pub(super) fn new(
        output: Result<String, Error>,
        usage: Usage,
        context: Option<Context>,
    ) -> Self {
        Self {
            output,
            usage,
            context,
        }
    }
}
