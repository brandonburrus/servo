//! What the surface asked of a session and has not been answered yet.
//!
//! The loop is the only reader of keys and the only thing that draws, so it waits for no
//! answer. A call is polled once where it is made, which puts it in the session's mailbox
//! behind the calls made before it, and from then on beside the keys and the clock. What
//! it comes to lands in the loop as one more event.
//!
//! A call keeps the session it was made of, so an answer to a question can reach no other,
//! and a switch leaves it to finish: what it comes to is then nobody's to hear. Only
//! closing the session is, wherever the surface is by then.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use servo_agent_sdk::{
    Delivery, DirectLine, EndReason, Error, HistoryPage, PermissionReport, Result, SessionHandle,
    Sessions, TurnId, Warning,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::frontend::command::Ran;
use crate::frontend::directing::ForAgent;
use crate::frontend::queue;
use crate::held::{Ahead, Position, Work};
use crate::queue::Ticket;

/// What a call is for, which decides what waits for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Bringing the screen up to date. Nothing waits for it.
    Refresh,
    /// Something the session is to do. The lines that wait already go on waiting.
    Ask,
    /// Whether an agent takes a line. One that is sent after it waits, or it would go first
    /// when the session has to have it after all.
    Direct,
    /// The mode a line runs in, so one that is sent after it waits as well.
    Mode,
    /// Starting a command for the person's shell, which a line sent after it comes after.
    Shell,
    /// A `/` command at work beside the loop. A line sent meanwhile waits for it.
    Command,
    /// Closing the session, which is not on screen any more. Only leaving waits for it, and
    /// a command that could want what it still holds.
    Close,
}

impl Kind {
    /// What a line sent after such a call waits for, when it has to wait. `beside` is the
    /// work that goes on meanwhile.
    fn ahead(self, beside: Option<Work>) -> Option<Ahead> {
        match self {
            Self::Refresh | Self::Ask | Self::Close => None,
            Self::Mode | Self::Direct => Some(Ahead::Answer(beside)),
            Self::Shell => Some(Ahead::Work(Work::Shell)),
            Self::Command => Some(Ahead::Work(Work::Command)),
        }
    }
}

/// What a call came to.
pub(crate) enum Came {
    /// The prompt of `ticket` started its turn, or could not.
    Sent {
        ticket: Ticket,
        taken: Result<TurnId>,
    },
    /// The session said where the line of `ticket` went, or would not take it.
    Steered {
        ticket: Ticket,
        taken: Result<Delivery>,
    },
    /// An agent took the line, or the session is to have it, or neither can.
    Directed {
        taken: Result<Option<DirectLine>>,
        line: Box<ForAgent>,
    },
    /// The session answered about messages that wait.
    Queue(queue::Answer),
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
    /// The session was closed, or not properly.
    Closed(Result<()>),
    /// What decides the session's commands, and whether changing it went well when that is
    /// what was asked. The lines sent `since` were sent after it.
    Mode {
        changed: Result<bool>,
        /// Why `auto` was passed over, when it was.
        skipped: Option<String>,
        report: Option<Box<PermissionReport>>,
        since: Position,
    },
    /// The events that come before the one numbered `before`, or why they cannot be had.
    Older {
        before: u64,
        page: Result<HistoryPage>,
    },
    /// What came of copying an answer that is not in the conversation.
    Copied(String),
    /// The command came to an end.
    Ran(Ran),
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
    made: Instant,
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
    /// How many sessions are being closed.
    closing: watch::Sender<usize>,
}

/// One session less to be closed, once this is dropped.
struct OneLess(watch::Sender<usize>);

impl Drop for OneLess {
    fn drop(&mut self) {
        self.0.send_modify(|closing| *closing -= 1);
    }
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
            made: Instant::now(),
            answer: asking(Arc::clone(session)).boxed(),
        };
        let landed = (&mut call).now_or_never();
        if landed.is_none() {
            self.out.push(call);
        }
        landed
    }

    /// Close `session` as it is found to have ended.
    ///
    /// On a task of its own, because its hooks run and its processes stop however long the
    /// loop is held up by a command.
    pub(crate) fn close(
        &mut self,
        session: Arc<dyn SessionHandle>,
        sessions: Arc<dyn Sessions>,
        ended: impl Future<Output = EndReason> + Send + 'static,
    ) {
        let closing = Arc::clone(&session);
        self.end(session, async move {
            sessions.close(closing, ended.await).await
        });
    }

    /// Take the surface away from `session`, as `reason` if it cannot go on by itself.
    pub(crate) fn leave(
        &mut self,
        session: Arc<dyn SessionHandle>,
        sessions: Arc<dyn Sessions>,
        reason: EndReason,
    ) {
        let leaving = Arc::clone(&session);
        self.end(
            session,
            async move { sessions.leave(leaving, reason).await },
        );
    }

    /// See `session` off with `work`, on a task of its own.
    fn end(
        &mut self,
        session: Arc<dyn SessionHandle>,
        work: impl Future<Output = Result<()>> + Send + 'static,
    ) {
        self.closing.send_modify(|closing| *closing += 1);
        let closed = OneLess(self.closing.clone());
        let closing = tokio::spawn(async move {
            let _closed = closed;
            work.await
        });
        let answer = async {
            let closed = closing.await;
            Came::Closed(closed.unwrap_or_else(|died| Err(Error::Other(died.to_string()))))
        };
        self.out.push(Call {
            session,
            kind: Kind::Close,
            made: Instant::now(),
            answer: answer.boxed(),
        });
    }

    /// Since when a session is being closed, when one is.
    pub(crate) fn closing(&self) -> Option<Instant> {
        let closing = self.out.iter().filter(|call| call.kind == Kind::Close);
        closing.map(|call| call.made).min()
    }

    /// What waits until no session is being closed any more.
    pub(crate) fn all_closed(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut closing = self.closing.subscribe();
        async move {
            // With nobody left to say so, there is none either.
            let _ = closing.wait_for(|closing| *closing == 0).await;
        }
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
        self.of(session).any(|kind| kind != Kind::Refresh)
    }

    /// What a line sent to `session` now has to wait for of what was asked before it, while
    /// `beside` goes on. Work that starts is more to wait for than an answer.
    pub(crate) fn ahead(
        &self,
        session: &Arc<dyn SessionHandle>,
        beside: Option<Work>,
    ) -> Option<Ahead> {
        self.of(session)
            .filter_map(|kind| kind.ahead(beside))
            .max_by_key(|ahead| matches!(ahead, Ahead::Work(_)))
    }

    /// Whether `session` has not answered yet what the person asked it to do.
    pub(crate) fn asks(&self, session: &Arc<dyn SessionHandle>) -> bool {
        self.of(session)
            .any(|kind| matches!(kind, Kind::Ask | Kind::Direct | Kind::Mode | Kind::Shell))
    }

    /// Whether `session` is still starting a command for the person's shell.
    pub(crate) fn start_a_command(&self, session: &Arc<dyn SessionHandle>) -> bool {
        self.of(session).any(|kind| kind == Kind::Shell)
    }

    /// What `session` was asked for.
    fn of(&self, session: &Arc<dyn SessionHandle>) -> impl Iterator<Item = Kind> {
        let calls = self.out.iter();
        calls
            .filter(|call| Arc::ptr_eq(&call.session, session))
            .map(|call| call.kind)
    }
}

#[cfg(test)]
mod tests;
