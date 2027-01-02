//! The few sockets outside the sandbox that a command of the model can connect to.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crate::Denial;

/// What listens at the other end of a [`Passage`]. It stops when it is dropped.
pub trait PassageEnd: Send + Sync {
    /// What it refused since then. A command that fails after one of these is asked about, like
    /// one that the sandbox itself refused something.
    fn refused_since(&self, since: Instant) -> Vec<Denial>;
}

/// A Unix socket of something outside the sandbox, which answers commands in it.
///
/// An executor lets a command connect to it while the command has an open network, and not
/// otherwise. Whoever listens there decides what a command gets, so it has to expect anything.
#[derive(Clone)]
#[non_exhaustive]
pub struct Passage {
    /// Where the socket is.
    pub socket: PathBuf,
    /// The variables with which a program finds it.
    pub env: Vec<(String, String)>,
    /// The variables that say that a command goes another way. With one of them set, it gets
    /// none of `env`.
    pub unless: Vec<String>,
    /// What listens, for as long as this is held.
    end: Option<Arc<dyn PassageEnd>>,
}

impl Passage {
    #[must_use]
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            env: Vec::new(),
            unless: Vec::new(),
            end: None,
        }
    }

    #[must_use]
    pub fn with_env(mut self, env: Vec<(String, String)>) -> Self {
        self.env = env;
        self
    }

    #[must_use]
    pub fn with_unless(mut self, unless: Vec<String>) -> Self {
        self.unless = unless;
        self
    }

    /// Keep `end` until the last copy of this is gone.
    #[must_use]
    pub fn held_open_by(mut self, end: Arc<dyn PassageEnd>) -> Self {
        self.end = Some(end);
        self
    }

    /// What the other end refused since then.
    #[must_use]
    pub fn refused_since(&self, since: Instant) -> Vec<Denial> {
        let end = self.end.as_ref();
        end.map(|end| end.refused_since(since)).unwrap_or_default()
    }

    /// Add the variables to `env`, unless the command goes another way.
    pub fn name_in(&self, env: &mut Vec<(String, String)>) {
        let set = |name: &String| env.iter().any(|(own, _)| own == name);
        if self.unless.iter().any(set) {
            return;
        }
        for (name, value) in &self.env {
            env.retain(|(own, _)| own != name);
            env.push((name.clone(), value.clone()));
        }
    }
}

impl fmt::Debug for Passage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Passage")
            .field("socket", &self.socket)
            .field("env", &self.env)
            .field("unless", &self.unless)
            .finish_non_exhaustive()
    }
}

/// What a plugin gets to listen with.
#[cfg(unix)]
#[derive(Debug)]
#[non_exhaustive]
pub struct PassagePlace {
    /// Listens on `socket`, where only this user can connect.
    pub listener: std::os::unix::net::UnixListener,
    pub socket: PathBuf,
    /// A folder that commands can read and not write. It may not be there yet.
    pub folder: PathBuf,
    /// Whether the commands may change nothing, here or elsewhere.
    pub read_only: bool,
}

#[cfg(unix)]
impl PassagePlace {
    #[must_use]
    pub fn new(
        listener: std::os::unix::net::UnixListener,
        socket: impl Into<PathBuf>,
        folder: impl Into<PathBuf>,
    ) -> Self {
        Self {
            listener,
            socket: socket.into(),
            folder: folder.into(),
            read_only: false,
        }
    }

    #[must_use]
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
}

/// Does for a program in the sandbox what it cannot do there, such as sign in for it.
#[cfg(unix)]
pub trait PassageKeeper: Send + Sync + 'static {
    /// Listen at `place` for the commands of one session. `None` when there is nothing to do
    /// for them.
    fn open(&self, place: PassagePlace) -> Option<Passage>;
}

#[cfg(unix)]
crate::service::services!(dyn PassageKeeper => "a passage out of the sandbox");

#[cfg(test)]
mod tests;
