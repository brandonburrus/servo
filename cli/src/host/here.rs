//! What a terminal has of its own, and the sessions that are open in it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::{
    Dictation, Error, Result, SessionHandle, SessionId, SessionRef as _, SlashCommandEntry,
    StatusContribution,
};

/// How long a host has to answer that a surface leaves.
pub(crate) const LETS_GO: Duration = Duration::from_secs(5);

/// How long a host has to end, as long as `servo session stop` gives it.
pub(crate) const ENDS: Duration = Duration::from_secs(10);

/// What the terminal's own build contributes to it, whichever session it shows.
#[derive(Default)]
pub(crate) struct Own {
    pub(super) commands: Vec<Arc<SlashCommandEntry>>,
    pub(super) statuses: Vec<Arc<dyn StatusContribution>>,
    pub(super) dictations: Vec<Arc<dyn Dictation>>,
}

impl Own {
    /// Of `commands` only those that act on the terminal itself are kept: those for a
    /// session are its host's to run.
    pub(crate) fn of(
        commands: &[Arc<SlashCommandEntry>],
        statuses: &[Arc<dyn StatusContribution>],
        dictations: &[Arc<dyn Dictation>],
    ) -> Self {
        let commands = commands.iter().filter(|command| command.is_for_surface());
        Self {
            commands: commands.cloned().collect(),
            statuses: statuses.to_vec(),
            dictations: dictations.to_vec(),
        }
    }

    /// Whether `other` has the same things, whichever load of the plugins made them.
    pub(super) fn is_like(&self, other: &Self) -> bool {
        fn same<T>(own: &[T], other: &[T], name: impl Fn(&T) -> &str) -> bool {
            own.iter().map(&name).eq(other.iter().map(&name))
        }
        same(&self.commands, &other.commands, |command| command.name())
            && same(&self.statuses, &other.statuses, |status| status.id())
            && same(&self.dictations, &other.dictations, |source| source.id())
    }

    /// The same with its commands as `change` makes them.
    pub(crate) fn with_commands(
        mut self,
        change: impl FnOnce(Vec<Arc<SlashCommandEntry>>) -> Vec<Arc<SlashCommandEntry>>,
    ) -> Self {
        self.commands = change(self.commands);
        self
    }

    /// Its commands and those of `session`. A name that both have is the terminal's own.
    pub(crate) fn commands_with(&self, session: &RemoteSession) -> Vec<Arc<SlashCommandEntry>> {
        let has = |name: &str| {
            let mut own = self.commands.iter();
            own.any(|own| own.name() == name || own.aliases().contains(&name))
        };
        let theirs = session.slash_commands().into_iter();
        let theirs = theirs.filter(|command| !has(command.name()));
        self.commands.iter().cloned().chain(theirs).collect()
    }

    /// What `session` is waiting for comes before what the terminal does, such as a
    /// download that `/voice` began.
    pub(crate) fn statuses_with(
        &self,
        session: &RemoteSession,
    ) -> Vec<Arc<dyn StatusContribution>> {
        let mut statuses = session.statuses();
        statuses.extend(self.statuses.iter().cloned());
        statuses
    }
}

/// What was opened in a terminal and is still held by somebody, oldest first.
#[derive(Default)]
pub(crate) struct OpenHere(Mutex<Vec<Weak<RemoteSession>>>);

impl OpenHere {
    fn held(&self) -> MutexGuard<'_, Vec<Weak<RemoteSession>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn remember(&self, session: &Arc<RemoteSession>) {
        let mut open = self.held();
        open.retain(|session| session.strong_count() > 0);
        open.push(Arc::downgrade(session));
    }

    pub(crate) fn all(&self) -> Vec<Arc<RemoteSession>> {
        self.held().iter().filter_map(Weak::upgrade).collect()
    }

    pub(crate) fn newest(&self) -> Option<Arc<RemoteSession>> {
        self.held().iter().rev().find_map(Weak::upgrade)
    }

    /// Whether the session `id` is open here, and was neither left nor has ended.
    pub(crate) fn shows(&self, id: &SessionId) -> bool {
        self.all()
            .iter()
            .filter(|session| session.id() == *id && !session.is_moved())
            .any(|session| !session.was_let_go() && !session.activity().ended)
    }

    /// What was opened here as `session`. Another terminal has a handle with the same ID.
    pub(crate) fn remote(&self, session: &Arc<dyn SessionHandle>) -> Result<Arc<RemoteSession>> {
        let wanted = Arc::as_ptr(session).cast::<()>();
        self.all()
            .into_iter()
            .find(|opened| std::ptr::eq(Arc::as_ptr(opened).cast(), wanted))
            .ok_or_else(|| Error::Invalid(format!("session {} was not opened here", session.id())))
    }
}

/// Wait for what the host of `session` was asked to do, which is to `what`. A host that hangs
/// must not hold a person up.
pub(crate) async fn within(
    limit: Duration,
    session: &RemoteSession,
    what: &str,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    let done = tokio::time::timeout(limit, work).await;
    done.unwrap_or_else(|_| {
        // What else waits for its answer would hold this process up.
        session.hang_up(true);
        Err(Error::Timeout(format!(
            "session {} did not {what} within {} seconds, so it was left running",
            session.id(),
            limit.as_secs()
        )))
    })
}
