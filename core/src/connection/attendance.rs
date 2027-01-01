//! Who is at a host, and closing it to more while nobody is.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::protocol::connection::OnLost;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

/// How a client went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Left {
    /// It said it was leaving.
    Deliberately,
    /// The connection ended without a word, as when a terminal is lost.
    Lost,
    /// The session ended, and the client was told.
    Ended,
}

/// Who is connected to a host now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attendance {
    /// How many clients are a person's screen.
    pub surfaces: usize,
    /// How many of those have the session in view.
    pub in_view: usize,
    /// How many of the surfaces a session with nothing to do stays for. One that
    /// [opens it again](servo_agent_plugin_sdk::protocol::connection::Present::reopens) is
    /// among them only while it has the session in view.
    pub holding: usize,
    /// How many of them such a session stays for though a newer Servo is there: all but those
    /// that open it again, and do that in another version than the host's.
    pub pinning: usize,
    /// How many only look at the session from somewhere else, which is not being there.
    pub previews: usize,
    /// How many have not said yet what they are.
    pub arriving: usize,
    /// How many slash commands are at work, whether or not their client is still there.
    pub commands: usize,
    /// How the surface that went last did, once one has.
    pub left: Option<Left>,
    /// When that was.
    pub left_at: Option<Instant>,
}

impl Attendance {
    /// Whether a person is there, or somebody who may turn out to be one.
    #[must_use]
    pub fn anybody(&self) -> bool {
        self.people() > 0
    }

    /// How many there are of those.
    pub(super) fn people(&self) -> usize {
        self.surfaces + self.arriving
    }

    fn add(&mut self, [in_view, holding, pinning]: [usize; 3]) {
        self.in_view += in_view;
        self.holding += holding;
        self.pinning += pinning;
    }

    fn take(&mut self, [in_view, holding, pinning]: [usize; 3]) {
        self.in_view -= in_view;
        self.holding -= holding;
        self.pinning -= pinning;
    }
}

/// The attendance of one host, for all of its clients.
#[derive(Clone, Default)]
pub(super) struct Register(Arc<watch::Sender<Attendance>>);

impl Register {
    pub(super) fn now(&self) -> Attendance {
        *self.0.borrow()
    }

    pub(super) fn follow(&self) -> watch::Receiver<Attendance> {
        self.0.subscribe()
    }

    pub(super) fn arrives(&self) -> Counted {
        self.count(|now| &mut now.arriving)
    }

    pub(super) fn previews(&self) -> Counted {
        self.count(|now| &mut now.previews)
    }

    pub(super) fn runs_command(&self) -> Counted {
        self.count(|now| &mut now.commands)
    }

    /// A surface is there, which is of the `same_version` as the host or is not.
    pub(super) fn shows_surface(&self, same_version: bool) -> Screen {
        self.0.send_modify(|now| {
            now.surfaces += 1;
            now.in_view += 1;
            now.holding += 1;
            now.pinning += 1;
        });
        Screen {
            of: self.clone(),
            in_view: true,
            reopens: false,
            same_version,
            has_asked: false,
            on_lost: None,
            left: Left::Lost,
        }
    }

    fn count(&self, count: fn(&mut Attendance) -> &mut usize) -> Counted {
        self.0.send_modify(|now| *count(now) += 1);
        Counted {
            of: self.clone(),
            count,
        }
    }
}

/// One of the things a host counts, for as long as this is held.
pub(super) struct Counted {
    of: Register,
    count: fn(&mut Attendance) -> &mut usize,
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.of.0.send_modify(|now| *(self.count)(now) -= 1);
    }
}

/// A person's screen, for as long as this is held.
pub(super) struct Screen {
    of: Register,
    in_view: bool,
    /// Whether it opens the session again when its host has ended.
    reopens: bool,
    /// Whether it is of the host's version.
    same_version: bool,
    /// Whether it has asked for anything. One that gave up before never showed the session, so
    /// nothing was lost with it.
    has_asked: bool,
    /// What it means when it is lost.
    on_lost: Option<OnLost>,
    /// Lost, unless it is said to have gone otherwise.
    left: Left,
}

impl Screen {
    pub(super) fn has_view(&self) -> bool {
        self.in_view
    }

    pub(super) fn asks(&mut self) {
        self.has_asked = true;
    }

    /// Its owner looks at the session, or does not, and what its loss means is `on_lost`.
    /// Whether it `reopens` the session decides what the session stays for.
    pub(super) fn says(&mut self, in_view: bool, reopens: bool, on_lost: Option<OnLost>) {
        self.on_lost = on_lost;
        let before = self.counts();
        (self.in_view, self.reopens) = (in_view, reopens);
        let counts = self.counts();
        if counts != before {
            self.of.0.send_modify(|now| {
                now.take(before);
                now.add(counts);
            });
        }
    }

    /// What it adds to who has the session in view, and to what the session stays for.
    fn counts(&self) -> [usize; 3] {
        let holds = self.in_view || !self.reopens;
        let pins = self.same_version || !self.reopens;
        [self.in_view, holds, pins && holds].map(usize::from)
    }

    /// It goes, and did so as `left`.
    pub(super) fn goes(mut self, left: Left) -> Left {
        self.left = left;
        self.went()
    }

    fn went(&self) -> Left {
        match (self.left, self.on_lost) {
            (Left::Lost, Some(OnLost::Detach)) => Left::Deliberately,
            (left, _) => left,
        }
    }

    /// Whether its going says anything of the session.
    fn was_there(&self) -> bool {
        self.has_asked || self.left != Left::Lost
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let left = self.went();
        self.of.0.send_modify(|now| {
            now.surfaces -= 1;
            now.take(self.counts());
            if self.was_there() {
                now.left = Some(left);
                now.left_at = Some(Instant::now());
            }
        });
    }
}

/// Closes a [`Listener`](super::Listener) to more clients.
#[derive(Clone)]
pub struct Door {
    asked: mpsc::UnboundedSender<Shut>,
}

/// One time a door was asked to shut.
pub(super) struct Shut {
    pub(super) needs: fn(&Attendance) -> bool,
    pub(super) decide: BoxFuture<'static, bool>,
    pub(super) told: oneshot::Sender<bool>,
}

impl Door {
    pub(super) fn new() -> (Self, mpsc::UnboundedReceiver<Shut>) {
        let (asked, shut) = mpsc::unbounded_channel();
        (Self { asked }, shut)
    }

    /// Take no more clients in, if nobody is arriving, `needs` does not say that a surface needs
    /// the session, and `decide` says so, and say whether it is shut. The clients that are there are served to the end of
    /// the session.
    ///
    /// Whoever connects while `decide` works is answered after it: taken in when the door
    /// stays open, and turned away without a word when it does not. So `decide` can end
    /// what a client is told is there.
    pub async fn shut(
        &self,
        needs: fn(&Attendance) -> bool,
        decide: impl Future<Output = bool> + Send + 'static,
    ) -> bool {
        let (told, shut) = oneshot::channel();
        let asked = self.asked.send(Shut {
            needs,
            decide: decide.boxed(),
            told,
        });
        // Once nobody listens, it is shut for good.
        asked.is_err() || shut.await.unwrap_or(true)
    }
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Door")
            .field("shut", &self.asked.is_closed())
            .finish()
    }
}
