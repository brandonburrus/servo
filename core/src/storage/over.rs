//! Deleting whole sessions when trimming does not make enough room.
//!
//! It happens only when the person has set it. A session that holds work is passed over
//! and named: what it left in git, and what becomes of that, is the host's to know.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::SessionId;

use super::deleting::contents_of;
use super::index::{Index, Pass};
use super::{
    Contents, Deleting, Going, Survey, Trim, Trimmed, Unit, Untouched, Whole, enough, lock_unit,
};
use crate::store::{SessionStore, StoreError, last_activity};

/// How long to wait for another process that deletes sessions.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);

/// A session that was deleted with its agents, or would be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    /// The session.
    pub id: SessionId,
    /// What it was called, when it had a title.
    pub title: Option<String>,
    /// The space it took once everything was trimmed that may be.
    pub bytes: u64,
}

/// A session that is not deleted for space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holding {
    /// The session.
    pub id: SessionId,
    /// What it is called, when it has a title.
    pub title: Option<String>,
    /// What it holds.
    pub what: String,
}

/// What the host makes of a session that is to be deleted for space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// It can go, and this goes with it.
    Goes(Going),
    /// It holds this, and stays.
    Holds(String),
}

/// How whole sessions are deleted, which takes what only the host knows.
pub trait Deletes {
    /// Whether a session with these contents can go. It changes nothing.
    fn plan(&self, contents: Contents) -> Plan;

    /// Remove all of `going`, which is written down, and say what is still there.
    fn carry_out(&self, deleting: &Deleting<'_>, going: Going) -> Vec<String>;
}

pub(super) struct Over<'a> {
    pub(super) store: &'a SessionStore,
    pub(super) pass: &'a Pass,
    pub(super) trim: &'a Trim,
    pub(super) deletes: &'a dyn Deletes,
    /// When to begin no other session.
    pub(super) until: Option<Instant>,
}

/// Why one session was not deleted.
enum Stays {
    /// It is open, kept, in use again, or gone already.
    Untouched,
    Holds(String),
    Failed(String),
}

impl From<Untouched> for Stays {
    fn from(why: Untouched) -> Self {
        match why {
            Untouched::Failed(error) => error.into(),
            _ => Self::Untouched,
        }
    }
}

impl From<StoreError> for Stays {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(_) | StoreError::SessionLocked { .. } => Self::Untouched,
            error => Self::Failed(error.to_string()),
        }
    }
}

impl Over<'_> {
    /// Delete sessions of `survey` until enough room is made, when the trimming in `done`
    /// did not make it. A pass that can be cut short remembers in `index` how far it came.
    pub(super) fn delete(
        &self,
        survey: &Survey,
        done: &mut Trimmed,
        mut index: Option<&mut Index>,
    ) {
        let wanted = self.trim.whole != Whole::None && !done.unfinished;
        let limit = self
            .trim
            .limit
            .filter(|limit| wanted && done.total > *limit);
        let Some(limit) = limit else {
            return;
        };
        let deleting = match self.trim.dry_run {
            true => None,
            false => match Deleting::begin_within(self.store, PATIENCE) {
                Ok(deleting) => Some(deleting),
                Err(error) => {
                    done.left.push(error.to_string());
                    done.unfinished = true;
                    return;
                }
            },
        };
        for unit in &survey.units {
            if done.total <= enough(limit) {
                return;
            }
            let id = &unit.top.id;
            let seen = index.as_ref().is_some_and(|index| index.is_passed_over(id));
            if !self.trim.may_delete(unit) || seen {
                continue;
            }
            if self.until.is_some_and(|until| Instant::now() >= until) {
                done.unfinished = true;
                return;
            }
            let stays = match self.one(unit, deleting.as_ref(), done, index.as_deref_mut()) {
                Ok(()) | Err(Stays::Untouched) => continue,
                Err(stays) => stays,
            };
            match stays {
                Stays::Holds(what) => done.holding.push(Holding {
                    id: id.clone(),
                    title: unit.top.title.clone(),
                    what,
                }),
                Stays::Failed(why) => done.failed.push((id.clone(), why)),
                Stays::Untouched => {}
            }
            if let Some(index) = index.as_deref_mut() {
                index.pass_over(id);
            }
        }
    }

    /// Delete `unit`. Without `deleting` it is only said that it would go.
    fn one(
        &self,
        unit: &Unit,
        deleting: Option<&Deleting<'_>>,
        done: &mut Trimmed,
        index: Option<&mut Index>,
    ) -> Result<(), Stays> {
        // Git can take a while, so nobody waits for this look. What it saw still holds
        // when the session was not used since.
        let contents = contents_of(self.store, unit.members.clone(), unit.top.title.clone())?;
        if contents.unreadable {
            return Err(Stays::Holds("a log that cannot be read".to_owned()));
        }
        let going = match self.deletes.plan(contents) {
            Plan::Goes(going) => going,
            Plan::Holds(what) => return Err(Stays::Holds(what)),
        };
        let locked = lock_unit(self.store, self.pass, &unit.members)?;
        if locked.used > unit.last_used {
            return Err(Stays::Untouched);
        }

        let trimmed = done.freed.iter().find(|freed| freed.id == unit.top.id);
        let trimmed = trimmed.map_or(0, |freed| freed.kinds.values().sum());
        let gone = Gone {
            id: unit.top.id.clone(),
            title: unit.top.title.clone(),
            bytes: unit.sizes.total().saturating_sub(trimmed),
        };
        if let Some(deleting) = deleting {
            deleting.write_down(&going)?;
            // The lock of an agent is not held, but nobody can take it from here on. So
            // this is the last look at whether somebody did.
            if self.is_used(unit) {
                deleting.done(&going)?;
                return Err(Stays::Untouched);
            }
            if let Some(index) = index {
                index.delete(gone.clone());
            }
            drop(locked);
            done.left.extend(self.deletes.carry_out(deleting, going));
        }
        done.total = done.total.saturating_sub(gone.bytes);
        done.deleted.push(gone);
        Ok(())
    }

    /// Whether somebody has or had an agent of `unit` open since it was looked at.
    fn is_used(&self, unit: &Unit) -> bool {
        unit.members
            .iter()
            .skip(1)
            .any(|id| match self.store.lock_now(id) {
                Ok(locked) => last_activity(locked.dir()).unwrap_or_default() > unit.last_used,
                Err(StoreError::NotFound(_)) => false,
                Err(_) => true,
            })
    }
}
