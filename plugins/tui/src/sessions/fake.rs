//! A library of sessions that a test has written down.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_sdk::{
    AttentionKind, Ended, Error, Listing, Result, RunningSession, RunningState, SessionId,
    SessionLibrary, SessionMeta, SessionStatus, StoredList, Warning,
};

/// What there is, and what was asked of it, in order.
#[derive(Default)]
pub(crate) struct FakeLibrary {
    pub(crate) running: Mutex<Vec<RunningSession>>,
    pub(crate) stored: Mutex<Vec<SessionMeta>>,
    pub(crate) ended: Mutex<Vec<(SessionId, Ended)>>,
    pub(crate) unread: Mutex<usize>,
    pub(crate) did: Mutex<Vec<String>>,
    /// Why the next thing that is asked for is refused, when it is.
    pub(crate) refusal: Mutex<Option<String>>,
}

impl FakeLibrary {
    pub(crate) fn of(
        running: impl IntoIterator<Item = RunningSession>,
        stored: impl IntoIterator<Item = SessionMeta>,
    ) -> Arc<Self> {
        Arc::new(Self {
            running: Mutex::new(running.into_iter().collect()),
            stored: Mutex::new(stored.into_iter().collect()),
            ..Self::default()
        })
    }

    pub(crate) fn refuses(&self, why: &str) {
        *self.refusal.lock().expect("not poisoned") = Some(why.to_owned());
    }

    /// What it was asked to do, reading aside.
    pub(crate) fn did(&self) -> Vec<String> {
        self.did.lock().expect("not poisoned").clone()
    }

    fn does(&self, what: String) -> Result<()> {
        if let Some(why) = self.refusal.lock().expect("not poisoned").take() {
            return Err(Error::Invalid(why));
        }
        self.did.lock().expect("not poisoned").push(what);
        Ok(())
    }
}

#[async_trait]
impl SessionLibrary for FakeLibrary {
    async fn running(&self) -> Result<Vec<RunningSession>> {
        Ok(self.running.lock().expect("not poisoned").clone())
    }

    async fn stored(&self) -> Result<StoredList> {
        self.did
            .lock()
            .expect("not poisoned")
            .push("read".to_owned());
        let mut listing = Listing::default();
        listing.entries = self.stored.lock().expect("not poisoned").clone();
        for _ in 0..*self.unread.lock().expect("not poisoned") {
            listing
                .warnings
                .push(Warning::new("a log could not be read", ""));
        }
        let ended = self.ended.lock().expect("not poisoned").clone();
        Ok(StoredList::new(listing).with_ended(ended))
    }

    async fn mark_seen(&self, id: &SessionId) -> Result<()> {
        self.does(format!("saw {id}"))?;
        let mut ended = self.ended.lock().expect("not poisoned");
        ended.retain(|(of, _)| of != id);
        Ok(())
    }

    async fn rename(&self, id: &SessionId, name: &str) -> Result<String> {
        self.does(format!("called {id} {name}"))?;
        let mut stored = self.stored.lock().expect("not poisoned");
        for meta in stored.iter_mut().filter(|meta| meta.id == *id) {
            meta.title = Some(name.to_owned());
        }
        Ok(name.to_owned())
    }

    async fn stop(&self, id: &SessionId) -> Result<()> {
        self.does(format!("stopped {id}"))?;
        let mut running = self.running.lock().expect("not poisoned");
        running.retain(|session| session.id != *id);
        Ok(())
    }
}

/// A session that runs in `cwd` since `since`.
pub(crate) fn runs(
    id: &str,
    title: &str,
    cwd: &str,
    state: RunningState,
    since: &str,
    line: &str,
) -> RunningSession {
    RunningSession::new(SessionId::new(id), cwd, state, since)
        .with_title(Some(title.to_owned()))
        .with_line((!line.is_empty()).then(|| line.to_owned()))
}

/// A stored session of `cwd` that was last used at `used`.
pub(crate) fn saved(id: &str, title: &str, cwd: &str, used: &str) -> SessionMeta {
    SessionMeta::new(
        SessionId::new(id),
        cwd.to_owned(),
        Some(title.to_owned()),
        used.to_owned(),
        used.to_owned(),
        "a/model".to_owned(),
        "a".to_owned(),
        "test".to_owned(),
        None,
        0,
        None,
        SessionStatus::Idle,
        "0.1.0".to_owned(),
    )
}

pub(crate) fn finished(at: &str, line: &str) -> Ended {
    Ended::new(at, AttentionKind::Finished, line)
}

pub(crate) fn failed(at: &str, line: &str) -> Ended {
    Ended::new(at, AttentionKind::Error, line)
}
