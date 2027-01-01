//! What stays of a session's plans when the process ends.

use std::io;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{MsgId, SessionCtx};
use tokio::sync::watch;

use super::hand::{self, Handing};
use super::{Goals, Pin, State, Track, lock};
use crate::plan::Plan;

/// The file in the plugin's folder of the session.
pub(super) const FILE: &str = "plan.json";
/// The most bytes that are read of it.
pub(super) const MOST: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Kept {
    /// The number of the last plan. None is used twice.
    pub(super) last: u32,
    /// The newest one last.
    pub(super) plans: Vec<Plan>,
    /// What the owner wrote in a review and did not send.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) notes: String,
    /// What the model reads with the owner's next message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) untold: Option<String>,
    /// The owner's answer, until the model has read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) owed: Option<Owed>,
    /// What was pinned for the plan that was set aside for the newest one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) before: Option<MsgId>,
    /// The plan that the owner handed off, which the new session looks for here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) handing: Option<Handing>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Owed {
    pub(super) text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pin: Option<String>,
}

/// The file that the plans are written to.
#[derive(Default)]
pub(super) struct Keeping {
    /// It is still there and could not be read.
    stuck: bool,
    /// What it says, when that is known. A write waits for the drive, so one that changes
    /// nothing is left out.
    says: Option<Vec<u8>>,
}

impl Track {
    pub(super) fn load(ctx: SessionCtx, goals: Goals) -> Self {
        let home = ctx.plugin_dir();
        let from = ctx.handed_off_dir();
        let is_new = home.as_ref().is_some_and(|home| !home.join(FILE).exists());
        let from = from.filter(|_| is_new);
        let taken = from
            .as_ref()
            .zip(home.as_ref())
            .and_then(|(from, home)| hand::take(&ctx, from, home));
        let (kept, stuck) = match (&taken, &home) {
            (Some(taken), _) => (taken.kept.clone(), false),
            (None, Some(home)) => read_or_move(&ctx, &home.join(FILE)),
            (None, None) => (Kept::default(), false),
        };
        // It is written down that nothing came along, so that it isn't looked for again.
        let says = (from.is_none() && !stuck && kept == Kept::default())
            .then(|| serde_json::to_vec(&kept).ok())
            .flatten();
        let mut state = State {
            kept,
            ..State::default()
        };
        state.shown = state.plan().map(Plan::facts);
        if let Some(taken) = taken {
            state.pin = Some(Pin::Plan);
            state.arrived = true;
            // The log has nothing of it yet.
            state.shown = None;
            state.saying.push(taken.says);
        }
        let track = Self {
            ctx,
            state: Mutex::new(state),
            changed: watch::Sender::new(0),
            keeping: Mutex::new(Keeping { stuck, says }),
            one: tokio::sync::Mutex::default(),
            goals,
        };
        if from.is_some() {
            track.update(|_| ());
        }
        track
    }

    /// Change what is known, and keep it.
    pub(super) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let out = change(&mut self.state());
        if let Err(error) = self.keep() {
            self.ctx.warn(
                &format!("The plan couldn't be written down: {error}"),
                "check the disk space and the permissions of the session's folder",
            );
        }
        self.changed.send_modify(|count| *count += 1);
        out
    }

    fn keep(&self) -> io::Result<()> {
        let Some(home) = self.ctx.plugin_dir() else {
            return Ok(());
        };
        let mut keeping = lock(&self.keeping);
        let kept = serde_json::to_vec(&self.state().kept)?;
        if keeping.says.as_ref() == Some(&kept) {
            return Ok(());
        }
        files::private_dir(&home)?;
        let file = home.join(FILE);
        if keeping.stuck {
            files::set_aside(&file)?;
            keeping.stuck = false;
        }
        // Until it is written, nobody knows what the file says.
        keeping.says = None;
        files::replace(&file, &kept)?;
        keeping.says = Some(kept);
        Ok(())
    }
}

/// What the file at `path` holds. One that can't be read is moved aside and the owner is told.
/// `true` when it could not be moved.
fn read_or_move(ctx: &SessionCtx, path: &Path) -> (Kept, bool) {
    let error = match files::read_json::<Kept>(path, MOST) {
        Ok(kept) => {
            let mut kept = kept.unwrap_or_default();
            // The process ended before the new session was open, or the new one says itself
            // that it has the plan.
            kept.handing = kept.handing.filter(Handing::is_done);
            return (kept, false);
        }
        Err(error) => error,
    };
    let (hint, stuck) = match files::set_aside(path) {
        Ok(aside) => (
            format!("it was moved to {}. /plan starts a plan", aside.display()),
            false,
        ),
        Err(_) => (
            "check the permissions of the session's folder. No plan is written over the file"
                .to_owned(),
            true,
        ),
    };
    ctx.warn(
        &format!("The session's plan couldn't be read: {error}"),
        &hint,
    );
    (Kept::default(), stuck)
}
