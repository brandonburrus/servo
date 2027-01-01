//! What the plugins of a session in another process draw around the prompt.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use servo_agent_plugin_sdk::protocol::connection::Adornment;
use servo_agent_plugin_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan,
    StatusContribution, Waiting,
};

use super::RemoteSession;

/// The most adornments that are drawn. A surface asks each of them for every frame.
const ADORNMENTS_MOST: usize = 32;

/// The objects a surface draws the host's status and adornments with.
#[derive(Default)]
pub(super) struct Drawn {
    status: Mutex<Option<Arc<Status>>>,
    adornments: Mutex<Vec<Arc<Drawing>>>,
}

impl Drawn {
    /// The one that says what the plugin with something to show says. It is the same for
    /// as long as the session is held.
    pub(super) fn status(&self, session: &Weak<RemoteSession>) -> Arc<dyn StatusContribution> {
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        let made = || Arc::new(Status(Weak::clone(session)));
        Arc::clone(status.get_or_insert_with(made)) as _
    }

    /// Those that have something to draw, as the host told of them last. They stay the
    /// same objects while only what they draw changes.
    pub(super) fn adornments(
        &self,
        session: &Weak<RemoteSession>,
        told: &[Adornment],
    ) -> Vec<Arc<dyn PromptAdornment>> {
        let told = &told[..told.len().min(ADORNMENTS_MOST)];
        let mut made = self
            .adornments
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let same = made.len() == told.len()
            && made
                .iter()
                .zip(told)
                .all(|(drawing, told)| drawing.is_of(told));
        if !same {
            *made = told
                .iter()
                .enumerate()
                .map(|(at, told)| {
                    Arc::new(Drawing {
                        session: Weak::clone(session),
                        at,
                        id: told.id.clone(),
                        slot: told.slot,
                        order: told.order,
                    })
                })
                .collect();
        }
        made.iter()
            .map(|drawing| Arc::clone(drawing) as _)
            .collect()
    }
}

struct Status(Weak<RemoteSession>);

impl StatusContribution for Status {
    fn id(&self) -> &str {
        "host"
    }

    fn status(&self) -> Option<String> {
        let session = self.0.upgrade()?;
        session.told(|state| state.prompt.as_ref()?.status.clone())
    }
}

/// One adornment of the host.
struct Drawing {
    session: Weak<RemoteSession>,
    /// Its place among those the host told of.
    at: usize,
    id: String,
    slot: PromptAdornmentSlot,
    order: i32,
}

impl Drawing {
    /// What `read` takes of what the host said last of this one.
    fn told<T>(&self, read: impl FnOnce(&Adornment) -> Option<T>) -> Option<T> {
        self.session.upgrade()?.told(|state| {
            let told = state.prompt.as_ref()?.adornments.get(self.at)?;
            self.is_of(told).then(|| read(told))?
        })
    }

    fn is_of(&self, told: &Adornment) -> bool {
        (self.id.as_str(), self.slot, self.order) == (told.id.as_str(), told.slot, told.order)
    }
}

impl PromptAdornment for Drawing {
    fn id(&self) -> &str {
        &self.id
    }

    fn slot(&self) -> PromptAdornmentSlot {
        self.slot
    }

    fn order(&self) -> i32 {
        self.order
    }

    /// The host drew it, from what it knows of its session.
    fn render(&self, _: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        self.told(|told| Some(told.spans.clone()))
    }

    fn waits(&self) -> Option<Waiting> {
        self.told(|told| told.waits.clone())
    }
}
