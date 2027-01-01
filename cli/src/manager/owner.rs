//! What `servo run` asks of the manager as the owner of the session it opened.
//!
//! A frontend drives a session through the plugin API. `run` is part of this crate
//! and needs what that API has no words for: a failure with its hint apart, the
//! warnings apart from the `servo:` notices, the session's background wakes, and
//! how its close went.

use std::sync::{Arc, PoisonError};

use servo_agent_core::{
    AttachedEnv, Background, Closer, LastReply, OnAskDetached, OnDisconnect, ProjectConfigPolicy,
    SessionConfig, SinkError, TuiConfig, load_session_config,
};
use servo_agent_plugin_sdk::{
    AnswerResult, BackgroundWakeEvent, EndReason, Error, Opened, SessionHandle, SessionId, Warning,
};
use tokio::task::JoinHandle;

use super::{Manager, Registered, failed, forget, holds, refusal};
use crate::args::Fail;
use crate::assemble::{self, OpenError};
use crate::hint;

/// A session the manager opened, with what it had to say kept apart.
#[derive(Debug)]
pub(crate) struct Assembled {
    pub(crate) session: Arc<dyn SessionHandle>,
    /// Each is said with `warning:` in front.
    pub(crate) warnings: Vec<Warning>,
    /// Each is said with `servo:` in front.
    pub(crate) shadowed: Vec<Warning>,
    /// Where the worktree it was made in is.
    pub(crate) notes: Vec<String>,
}

impl From<Assembled> for Opened {
    fn from(assembled: Assembled) -> Self {
        let mut warnings = assembled.warnings;
        warnings.extend(assembled.shadowed);
        Self::new(assembled.session)
            .with_warnings(warnings)
            .with_notes(assembled.notes)
    }
}

/// Where a session settled before its first prompt.
pub(crate) enum Move {
    /// It stays, `note` saying why no worktree was made when there is a why.
    Kept { note: Option<String> },
    /// `opened` takes its place, in a worktree `note` names.
    Moved {
        opened: Box<Assembled>,
        note: String,
    },
}

/// Why a session could not be opened, kept short of the plugin API's [`Error`]
/// so a command line still has the hint to print on a line of its own.
#[derive(Debug)]
pub(crate) enum Unopened {
    /// The store refused.
    Store(OpenError),
    /// What was asked cannot be done.
    Refused(Fail),
    /// Putting it together failed.
    Failed(Fail),
    /// The manager's own failure.
    Manager(Error),
}

impl Unopened {
    /// The failure as the command line prints it.
    pub(crate) fn into_fail(self) -> Fail {
        match self {
            Self::Store(error) => error.into_fail(),
            Self::Refused(fail) | Self::Failed(fail) => fail,
            Self::Manager(error) => Fail::new(
                error.to_string(),
                "run it again, with --no-worktree if a worktree was being made",
            ),
        }
    }
}

impl From<Unopened> for Error {
    fn from(unopened: Unopened) -> Self {
        match unopened {
            Unopened::Store(error) => error.into(),
            Unopened::Refused(fail) => refusal(fail),
            Unopened::Failed(fail) => failed(fail),
            Unopened::Manager(error) => error,
        }
    }
}

impl Manager {
    /// What `session` is drawn with: its hints' context and terminal settings.
    pub(crate) fn style(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<(hint::Context, TuiConfig)> {
        let installed = self.registered(session, |registered| registered.installed.clone())?;
        let installed = installed.lock().unwrap_or_else(PoisonError::into_inner);
        Some((installed.hint.clone(), installed.tui().clone()))
    }

    /// The background service of `session`, whose wakes its owner may take over.
    pub(crate) fn background(&self, session: &Arc<dyn SessionHandle>) -> Option<Arc<Background>> {
        self.registered(session, |registered| registered.background.upgrade())?
    }

    /// What the model said last in the last turn of `session`, as the log has it.
    pub(crate) fn last_reply(&self, session: &Arc<dyn SessionHandle>) -> LastReply {
        self.registered(session, |registered| registered.closer.last_reply())
            .flatten()
            .unwrap_or_default()
    }

    /// Have `act` run when `session` has ended and is about to be free for others.
    pub(crate) fn before_release(
        &self,
        session: &Arc<dyn SessionHandle>,
        act: impl FnOnce() + Send + 'static,
    ) {
        self.registered(session, |registered| registered.closer.before_release(act));
    }

    /// What the commands of `session` have of the terminals that are attached to it.
    pub(crate) fn attached_env(&self, session: &Arc<dyn SessionHandle>) -> AttachedEnv {
        self.registered(session, |registered| registered.closer.attached_env())
            .unwrap_or_default()
    }

    /// What ends `session` from outside its driver, until it is being closed.
    pub(crate) fn closer(&self, session: &Arc<dyn SessionHandle>) -> Option<Closer> {
        self.registered(session, |registered| registered.closer.clone())
    }

    /// Whether `session` is being closed or was. Its hooks can take minutes, and it says that
    /// it has ended only after them.
    pub(crate) fn is_closing(&self, session: &Arc<dyn SessionHandle>) -> bool {
        self.closed()
            .iter()
            .any(|(handle, _)| holds(handle, session))
    }

    /// What this process does with a session whose terminal is lost, as the user's config has
    /// it now. One that cannot be read says nothing, and then the session goes on.
    pub(crate) fn on_disconnect(&self) -> OnDisconnect {
        self.own_session_config().on_disconnect
    }

    /// What this process does with a question while no terminal is there, as the user's config
    /// has it now. One that cannot be read says nothing, and then the question waits.
    pub(crate) fn on_ask_detached(&self) -> OnAskDetached {
        self.own_session_config().on_ask_detached
    }

    /// Whether the user turned messages between sessions off.
    pub(crate) fn takes_no_messages(&self) -> bool {
        self.own_session_config().messages.is_off()
    }

    fn own_session_config(&self) -> SessionConfig {
        let sources = self.user_sources();
        load_session_config(&sources.with_project_config(ProjectConfigPolicy::UserOnly))
            .unwrap_or_default()
    }

    /// Write to the diagnostic log where a thread of this process panics, and nothing to
    /// standard error. `session` is the one this process is for.
    pub(crate) fn log_panics(&self, session: SessionId) {
        let logging = self.inner.logging.clone();
        std::panic::set_hook(Box::new(move |panic| {
            if let Some(at) = panic.location() {
                logging.panicked(&session, &at.to_string());
            }
        }));
    }

    /// What writes down in the diagnostic log that the host of `session` told something that
    /// this process could not read.
    pub(crate) fn log_unread(&self, session: SessionId) -> impl Fn(&str) + Send + use<> {
        let logging = self.inner.logging.clone();
        move |method| logging.unread(&session, method)
    }

    /// Run the turn of `session` that reads what its agents answered.
    pub(crate) fn read_answers(&self, session: &Arc<dyn SessionHandle>) {
        self.registered(session, |registered| registered.closer.read_answers());
    }

    /// Run a settled job's wake as a developer turn of `session`.
    pub(crate) fn wake(&self, session: &Arc<dyn SessionHandle>, event: &BackgroundWakeEvent) {
        self.registered(session, |registered| registered.closer.wake(event));
    }

    /// The first write the log of `session` refused.
    pub(crate) fn log_failure(&self, session: &Arc<dyn SessionHandle>) -> Option<SinkError> {
        self.registered(session, |registered| registered.closer.log_failure())?
    }

    /// Remove the worktree of `session`, which has just closed, if it is a fork that did
    /// nothing in it.
    async fn tidy(&self, session: &Arc<dyn SessionHandle>) {
        let Some(store) = super::store_of(session) else {
            return;
        };
        let (id, given) = (session.id(), self.given().clone());
        let tidied = move || crate::forks::tidy(&store, &id, &given);
        let _ = tokio::task::spawn_blocking(tidied).await;
    }

    /// Close `session`, with the checked answer of its run when it has one, and say
    /// apart what did not stop and what was not written.
    pub(crate) async fn end(
        &self,
        session: &Arc<dyn SessionHandle>,
        reason: EndReason,
        answer: Option<AnswerResult>,
    ) -> (Option<Error>, Option<SinkError>) {
        match self.closing(session, reason, answer).await {
            Ok(Some((closer, ended))) => {
                let stopping = ended.err().filter(|error| !closer.is_log_failure(error));
                (stopping, closer.log_failure())
            }
            Ok(None) => (None, None),
            Err(error) => (Some(error), None),
        }
    }

    /// Close `session`, and give back its closer and how that went. `None` is a session that
    /// another call closed, which is over by then.
    pub(super) async fn closing(
        &self,
        session: &Arc<dyn SessionHandle>,
        reason: EndReason,
        answer: Option<AnswerResult>,
    ) -> Result<Option<(Closer, Result<(), Error>)>, Error> {
        // Decided in one step, so of two calls for a handle one closes it and
        // the other returns only once that is done.
        let first = {
            let mut closed = self.closed();
            closed.retain(|(handle, _)| handle.strong_count() > 0);
            match closed.iter().find(|(handle, _)| holds(handle, session)) {
                Some((_, done)) => Err(Arc::clone(done)),
                None => {
                    let registered = self.take(session)?;
                    let done = Arc::new(tokio::sync::Mutex::new(()));
                    // A lock nothing else has seen is free to take.
                    let held = Arc::clone(&done).try_lock_owned().ok();
                    closed.push((Arc::downgrade(session), done));
                    Ok((registered, held))
                }
            }
        };
        let (registered, _held) = match first {
            Err(done) => {
                drop(done.lock().await);
                return Ok(None);
            }
            Ok(first) => first,
        };
        let ended = registered.closer.close_with(reason, answer).await;
        if registered.moved {
            forget(session).await;
        } else {
            crate::storage::ended(&**session).await;
            self.tidy(session).await;
        }
        Ok(Some((registered.closer.clone(), ended)))
    }

    pub(super) fn keep_refresh(&self, refresh: JoinHandle<()>) {
        let mut refreshes = self
            .inner
            .refreshes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        refreshes.retain(|kept| !kept.is_finished());
        refreshes.push(refresh);
    }

    /// Let the catalog refreshes the sessions started finish.
    pub(crate) async fn settle_refreshes(&self) {
        let refreshes = std::mem::take(
            &mut *self
                .inner
                .refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for refresh in refreshes {
            assemble::settle_refresh(Some(refresh)).await;
        }
    }

    /// Read what the registry holds for exactly this instance of a session.
    pub(super) fn registered<T>(
        &self,
        session: &Arc<dyn SessionHandle>,
        read: impl FnOnce(&Registered) -> T,
    ) -> Option<T> {
        self.registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(read)
    }
}
