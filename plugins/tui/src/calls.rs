//! What the surface asked of a session and has not been answered yet.
//!
//! The loop is the only reader of keys and the only thing that draws, so it waits for no
//! answer. A call is polled once where it is made, which puts it in the session's mailbox
//! behind the calls made before it, and from then on beside the keys and the clock. What
//! it comes to lands in the loop as one more event.
//!
//! A call keeps the session it was made of, so an answer to a question can reach no other,
//! and a switch leaves it to finish: what it comes to is then nobody's to hear.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use servo_agent_sdk::{Delivery, PermissionReport, Result, SessionHandle, Warning};

/// What a call is for, which decides what waits for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Bringing the screen up to date. Nothing waits for it.
    Refresh,
    /// Something the session is to do. The lines that wait already go on waiting.
    Ask,
    /// The mode a line runs in, so one that is sent after it waits as well.
    Mode,
    /// Starting a command for the person's shell, which a line sent after it comes after.
    Shell,
}

/// What a call came to.
pub(crate) enum Came {
    /// The prompt shown as `line` started its turn, or could not.
    Sent { line: String, taken: Result<()> },
    /// The session said where `line` went, or would not take it.
    Steered {
        line: String,
        taken: Result<Delivery>,
    },
    /// Something there is only word of when it fails, and then with `hint`.
    Done {
        done: Result<()>,
        hint: &'static str,
    },
    /// A command for the person's shell started, or could not.
    Shell(Result<()>),
    /// The background jobs were told to end, and did or did not.
    Stopped(Result<()>),
    /// The answer to a permission question was taken, or not.
    Permitted(Result<()>),
    /// An "always" answer was written and given, with what went wrong on the way.
    Saved(Vec<Warning>),
    /// What decides the session's commands, and whether changing it went well when that is
    /// what was asked. `ahead` is that no line waited then: the ones that do now were
    /// sent after it.
    Mode {
        changed: Result<()>,
        report: Option<PermissionReport>,
        ahead: bool,
    },
}

/// A call that was answered.
pub(crate) struct Landed {
    /// The session it was made of, which a switch may have put away since.
    pub(crate) session: Arc<dyn SessionHandle>,
    pub(crate) came: Came,
}

struct Call {
    session: Arc<dyn SessionHandle>,
    kind: Kind,
    answer: BoxFuture<'static, Came>,
}

impl Future for Call {
    type Output = Landed;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Landed> {
        self.answer.as_mut().poll(cx).map(|came| Landed {
            session: Arc::clone(&self.session),
            came,
        })
    }
}

/// The calls that are out.
#[derive(Default)]
pub(crate) struct Calls {
    out: FuturesUnordered<Call>,
}

impl Calls {
    /// Make the call `asking` is of `session`, and answer with what it came to when it
    /// came to it at once.
    pub(crate) fn make<F>(
        &mut self,
        session: &Arc<dyn SessionHandle>,
        kind: Kind,
        asking: impl FnOnce(Arc<dyn SessionHandle>) -> F,
    ) -> Option<Landed>
    where
        F: Future<Output = Came> + Send + 'static,
    {
        let mut call = Call {
            session: Arc::clone(session),
            kind,
            answer: asking(Arc::clone(session)).boxed(),
        };
        let landed = (&mut call).now_or_never();
        if landed.is_none() {
            self.out.push(call);
        }
        landed
    }

    /// The next call to be answered, or none when none is out.
    pub(crate) async fn next(&mut self) -> Option<Landed> {
        self.out.next().await
    }

    /// A call that has been answered already.
    pub(crate) fn answered(&mut self) -> Option<Landed> {
        // The loop may have used up its share of the thread, and would then be told that
        // an answer which is in hand is not.
        tokio::task::unconstrained(self.out.next())
            .now_or_never()
            .flatten()
    }

    /// Whether `session` is still to do something it was asked to.
    pub(crate) fn busy(&self, session: &Arc<dyn SessionHandle>) -> bool {
        self.any(session, |kind| kind != Kind::Refresh)
    }

    /// Whether a line sent to `session` now has to wait for what was asked before it.
    pub(crate) fn hold_lines(&self, session: &Arc<dyn SessionHandle>) -> bool {
        self.any(session, |kind| matches!(kind, Kind::Mode | Kind::Shell))
    }

    /// Whether `session` is still starting a command for the person's shell.
    pub(crate) fn start_a_command(&self, session: &Arc<dyn SessionHandle>) -> bool {
        self.any(session, |kind| kind == Kind::Shell)
    }

    fn any(&self, session: &Arc<dyn SessionHandle>, is: impl Fn(Kind) -> bool) -> bool {
        self.out
            .iter()
            .any(|call| is(call.kind) && Arc::ptr_eq(&call.session, session))
    }
}

#[cfg(test)]
mod tests;
