//! The browser that an app has for the sessions of this process.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::protocol::connection::{BrowserAllowed, BrowserDone, RunBrowser};
use crate::protocol::{CallId, GrantRequest};
use crate::session::SessionOps;
use crate::{Error, Result};

/// An app that runs opens the session within this time. It looks for those that want it every
/// second.
const OPENS_WITHIN: Duration = Duration::from_secs(15);

/// Says whether an app runs that has a browser for sessions that it does not have open.
type Lent = Arc<dyn Fn() -> bool + Send + Sync>;

/// A browser that commands can use.
#[async_trait]
pub trait BrowserSurface: Send + Sync {
    /// Run one command, for as long as it takes.
    async fn run(&self, run: RunBrowser) -> Result<BrowserDone>;

    /// Nobody waits for this run any more.
    fn cancel(&self, run: u64);
}

/// The browser that was offered to the sessions of this process, shared by whatever builds
/// their plugins and whatever reaches the app. Clones are the same one.
///
/// It is serialized as whether one is offered, for the process that starts a host.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub struct BrowserLink(Arc<Mutex<Linked>>);

#[derive(Default)]
struct Linked {
    is_offered: bool,
    /// An app had one there, or started the session, so it opens the session again for it.
    is_known: bool,
    lent: Option<Lent>,
    /// How many commands wait for an app to open the session.
    waiting: usize,
    came: Arc<Notify>,
    /// The ones that are there, by number. The last to come is used.
    surfaces: Vec<(u64, Arc<dyn BrowserSurface>)>,
    /// The commands that are at work, by the number of the run.
    runs: HashMap<u64, Running>,
    /// The last number given out, to a surface or a run.
    last: u64,
}

#[derive(Clone)]
struct Running {
    /// The surface that runs it.
    at: u64,
    session: Arc<dyn SessionOps>,
    call_id: Option<CallId>,
    cancel: CancellationToken,
}

/// Keeps a browser there until it is dropped.
#[derive(Debug)]
#[must_use = "the browser is gone as soon as this is dropped"]
pub struct Attached {
    link: BrowserLink,
    id: u64,
}

/// A command waits for an app to open the session.
struct Waits<'a>(&'a BrowserLink);

/// One command, until it is over or given up.
struct Run<'a> {
    link: &'a BrowserLink,
    id: u64,
    surface: Arc<dyn BrowserSurface>,
    is_over: bool,
}

impl BrowserLink {
    /// One that an app is about to have there.
    #[must_use]
    pub fn offered() -> Self {
        Self::from(true)
    }

    /// Whether an app has a browser there, is about to, or opens the session once a command
    /// needs one.
    #[must_use]
    pub fn is_offered(&self) -> bool {
        self.lock().is_offered || self.can_come()
    }

    /// Ask `lent` whether an app runs that has a browser for any session. The commands of one
    /// that [had one before](Self::is_apps) go on while it does.
    pub fn lent_by(&self, lent: impl Fn() -> bool + Send + Sync + 'static) {
        self.lock().lent = Some(Arc::new(lent));
    }

    /// The session was started in an app, which opens it again when a command needs it.
    pub fn is_apps(&self) {
        self.lock().is_known = true;
    }

    /// Whether a command waits for an app to open the session.
    #[must_use]
    pub fn is_wanted(&self) -> bool {
        self.lock().waiting > 0
    }

    fn can_come(&self) -> bool {
        let lent = {
            let linked = self.lock();
            linked.lent.clone().filter(|_| linked.is_known)
        };
        // It looks at the disk, so nothing is held meanwhile.
        lent.is_some_and(|lent| lent())
    }

    /// Have commands use `surface`.
    pub fn attach(&self, surface: Arc<dyn BrowserSurface>) -> Attached {
        let mut linked = self.lock();
        let id = linked.number();
        linked.surfaces.push((id, surface));
        (linked.is_offered, linked.is_known) = (true, true);
        linked.came.notify_waiters();
        Attached {
            link: self.clone(),
            id,
        }
    }

    /// Run a `browser` command for `session`, until it is over or `cancel` says so.
    pub async fn run(
        &self,
        session: Arc<dyn SessionOps>,
        call_id: Option<CallId>,
        args: Vec<String>,
        cwd: &str,
        cancel: CancellationToken,
    ) -> Result<BrowserDone> {
        let stopped = || Error::Other("the browser command was stopped".to_owned());
        let there = cancel.run_until_cancelled(self.there()).await;
        let (at, surface) = there.ok_or_else(stopped)??;
        let mut run = {
            let mut linked = self.lock();
            let id = linked.number();
            let running = Running {
                at,
                session,
                call_id,
                cancel: cancel.clone(),
            };
            linked.runs.insert(id, running);
            Run {
                link: self,
                id,
                surface,
                is_over: false,
            }
        };
        let asked = run.surface.run(RunBrowser::new(run.id, args, cwd));
        let Some(done) = cancel.run_until_cancelled(asked).await else {
            return Err(stopped());
        };
        run.is_over = true;
        done
    }

    /// The browser to use. While no app has the session open, one that runs is waited for.
    async fn there(&self) -> Result<(u64, Arc<dyn BrowserSurface>)> {
        let last = || self.lock().surfaces.last().cloned();
        if let Some(there) = last() {
            return Ok(there);
        }
        if !self.can_come() {
            return Err(Error::Invalid(
                "the browser is in the Servo app for Mac, which is not running".to_owned(),
            ));
        }
        let came = Arc::clone(&self.lock().came);
        let _waits = Waits::of(self);
        let comes = async {
            loop {
                let mut next = std::pin::pin!(came.notified());
                // From here on none is missed.
                next.as_mut().enable();
                if let Some(there) = last() {
                    return there;
                }
                next.await;
            }
        };
        tokio::time::timeout(OPENS_WITHIN, comes)
            .await
            .map_err(|_| {
                Error::Other("the Servo app runs, but did not open this session".to_owned())
            })
    }

    fn lock(&self) -> MutexGuard<'_, Linked> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Linked {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
}

impl Attached {
    /// Whether the run `run` of this browser may do what `wants` says. The session it is for
    /// asks its owner, which can go on after the browser is gone.
    pub fn ask(
        &self,
        run: u64,
        wants: GrantRequest,
    ) -> impl Future<Output = Result<BrowserAllowed>> + Send + use<> {
        let running = self.link.lock().runs.get(&run).cloned();
        let running = running.filter(|running| running.at == self.id);
        async move {
            let running = running.ok_or_else(|| {
                Error::Invalid(format!("run {run} is not at work in this browser"))
            })?;
            let call_id = running.call_id.as_ref();
            let asked = running.session.ask_browser(wants, call_id, &running.cancel);
            asked.await
        }
    }
}

impl<'a> Waits<'a> {
    fn of(link: &'a BrowserLink) -> Self {
        link.lock().waiting += 1;
        Self(link)
    }
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.lock().waiting -= 1;
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let mut linked = self.link.lock();
        linked.surfaces.retain(|(id, _)| *id != self.id);
        linked.is_offered = !linked.surfaces.is_empty();
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        self.link.lock().runs.remove(&self.id);
        if !self.is_over {
            self.surface.cancel(self.id);
        }
    }
}

impl From<bool> for BrowserLink {
    fn from(is_offered: bool) -> Self {
        let link = Self::default();
        link.lock().is_offered = is_offered;
        link
    }
}

impl From<BrowserLink> for bool {
    fn from(link: BrowserLink) -> Self {
        link.is_offered()
    }
}

impl PartialEq for BrowserLink {
    fn eq(&self, other: &Self) -> bool {
        // Not both locked at once, since they can be the same one.
        self.is_offered() == other.is_offered()
    }
}

impl Eq for BrowserLink {}

impl fmt::Debug for BrowserLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BrowserLink")
            .field(&self.is_offered())
            .finish()
    }
}

#[cfg(test)]
mod tests;
