//! What the commands of a session have of the environment of whoever is looking at it.
//!
//! A session can outlive the terminal it was started from, and its person comes back from
//! another one. The SSH agent and the screen of the first are gone then. So each surface that
//! connects says how its own are reached ([`SurfaceEnv`]), and a command that starts gets that
//! from the last surface that is still there. The rest of its environment is this process's.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::protocol::connection::SurfaceEnv;

/// The environments of the surfaces that are attached to one session. Its agents share it.
#[derive(Clone, Default)]
pub struct AttachedEnv(Arc<Mutex<Attached>>);

#[derive(Default)]
struct Attached {
    /// The one that came last is at the end.
    surfaces: Vec<(u64, SurfaceEnv)>,
    came: u64,
}

/// A surface that is attached, for as long as this is held.
#[derive(Debug)]
pub(crate) struct Presence {
    of: AttachedEnv,
    number: u64,
}

impl AttachedEnv {
    /// Have commands use `env` from now on, until another surface comes or this one goes.
    pub(crate) fn attach(&self, env: SurfaceEnv) -> Presence {
        let mut attached = self.lock();
        attached.came += 1;
        let number = attached.came;
        attached.surfaces.push((number, env));
        drop(attached);
        Presence {
            of: self.clone(),
            number,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Attached> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        let mut attached = self.of.lock();
        attached
            .surfaces
            .retain(|(number, _)| *number != self.number);
    }
}

impl fmt::Debug for AttachedEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let surfaces = self.lock().surfaces.len();
        write!(f, "AttachedEnv({surfaces} surfaces)")
    }
}

/// The variables that a shell's commands take from the surface that is attached.
#[derive(Clone, Debug, Default)]
pub(crate) struct Lent {
    by: AttachedEnv,
    /// Those that the config lets commands have.
    names: Vec<&'static str>,
}

impl Lent {
    /// The variables that `may_have` says a command can have. No surface is attached yet.
    pub(crate) fn of(may_have: impl Fn(&str) -> bool) -> Self {
        let none = SurfaceEnv::default();
        let names = none.vars().map(|(name, _)| name);
        Self {
            by: AttachedEnv::default(),
            names: names.filter(|name| may_have(name)).collect(),
        }
    }

    pub(crate) fn lent_by(&mut self, attached: AttachedEnv) {
        self.by = attached;
    }

    pub(crate) fn withhold(&mut self, names: &[String]) {
        self.names
            .retain(|name| !names.iter().any(|kept| kept == name));
    }

    /// `env` as a command that starts now is to have it. A variable that the surface does not
    /// have is unset, since what another one said of it is of no use here.
    pub(crate) fn over(&self, mut env: Vec<(String, String)>) -> Vec<(String, String)> {
        let attached = self.by.lock();
        let Some((_, surface)) = attached.surfaces.last() else {
            return env;
        };
        for (name, value) in surface.vars() {
            if self.names.contains(&name) {
                env.retain(|(own, _)| own != name);
                env.extend(value.map(|value| (name.to_owned(), value.to_owned())));
            }
        }
        env
    }
}

#[cfg(test)]
mod tests;
