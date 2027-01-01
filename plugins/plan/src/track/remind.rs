//! What a session does while it has a plan, and what the model is reminded of.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::PlanState;
use servo_agent_plugin_sdk::{ContextEdit, TurnId, TurnReason};

use super::{Pin, State, Track, Turn};
use crate::ID;
use crate::review::APPROVE;
use crate::words;

/// After how many requests of a turn without a mark the model is reminded.
const UNMARKED: [u32; 3] = [15, 30, 60];

/// What the model is to know with a message of the owner.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Told {
    /// Something that it has not read. [`Track::was_told`] forgets it.
    News(String),
    Reminder(String),
}

/// What the request that is about to be sent needs.
struct Needs {
    pin: Option<Pin>,
    reminder: Option<String>,
}

impl Track {
    pub(crate) fn turn_started(&self, id: &TurnId) {
        let mut state = self.state();
        state.turn = Some(Turn {
            id: id.clone(),
            worked: false,
        });
        state.requests = 0;
    }

    pub(crate) fn ran(&self) {
        if let Some(turn) = &mut self.state().turn {
            turn.worked = true;
        }
    }

    /// The owner said something, so what they were asked before is about something else.
    pub(super) fn owner_spoke(&self) {
        let stays = {
            let mut state = self.state();
            state.reminded = false;
            state.unwanted = false;
            state.plan().is_some_and(|plan| plan.stays)
        };
        if stays {
            self.update(|state| {
                if let Some(plan) = state.plan_mut() {
                    plan.stays = false;
                }
            });
        }
    }

    /// Read a message of the owner. Says what the model is to know with it.
    pub(crate) fn heard(&self) -> Option<Told> {
        self.owner_spoke();
        let goal = self.has_goal();
        let state = self.state();
        if let Some(owed) = state.kept.owed.as_ref().filter(|_| !state.handed) {
            return Some(Told::News(owed.text.clone()));
        }
        if let Some(untold) = &state.kept.untold {
            return Some(Told::News(untold.clone()));
        }
        let plan = state.plan()?;
        match plan.state {
            PlanState::Waiting => Some(Told::Reminder(words::WAITS.to_owned())),
            // The goal has a reminder of its own.
            PlanState::Working if goal => None,
            PlanState::Working => words::reminder(&plan.tasks).map(Told::Reminder),
            _ => None,
        }
    }

    /// The model reads `says` with the message.
    pub(crate) fn was_told(&self, says: &str) {
        self.update(|state| {
            state.kept.untold.take_if(|untold| untold == says);
            state.kept.owed.take_if(|owed| owed.text == says);
        });
    }

    /// A request with `messages` is about to be sent.
    pub(crate) async fn requested(&self, messages: usize) {
        // The owner's message is in the conversation by now.
        self.say_what_waits();
        if std::mem::take(&mut self.state().arrived) {
            // Their notes on it are in the message, as their words.
            self.answered(APPROVE, "");
        }
        if self.state().handed {
            self.update(|state| {
                state.kept.owed = None;
                state.handed = false;
            });
        }
        let needs = self.needs(messages);
        if let Some(pin) = needs.pin {
            self.pin(pin).await;
        }
        if let Some(reminder) = needs.reminder {
            self.tell(reminder, None, false);
        }
    }

    fn needs(&self, messages: usize) -> Needs {
        let goal = self.has_goal();
        let mut state = self.state();
        let State {
            pin,
            requests,
            messages: before,
            ..
        } = &mut *state;
        let pin = pin.take();
        *requests = requests.saturating_add(1);
        let requests = *requests;
        // A compaction, or the model itself, took some out, and the marks can have been in them.
        let shorter = messages < *before;
        *before = messages;
        let works = state.plan().filter(|plan| plan.state == PlanState::Working);
        let reminder = works.and_then(|plan| match UNMARKED.contains(&requests) {
            _ if shorter => Some(words::after_compaction(&plan.tasks)),
            true if !goal => words::unmarked(&plan.tasks),
            _ => None,
        });
        Needs { pin, reminder }
    }

    /// Pin the message that started plan mode.
    async fn pin(&self, pin: Pin) {
        let Ok(session) = self.session() else {
            return;
        };
        let Ok(context) = session.context().await else {
            return;
        };
        let entry = context.entries.iter().rev().find(|entry| match pin {
            Pin::Command => entry.role == "assistant" && entry.tool_calls,
            Pin::Message | Pin::Plan => entry.role == "user",
        });
        if let Some(entry) = entry {
            let says = match pin {
                Pin::Plan => words::PIN_PLAN,
                _ => words::PIN_MODE,
            };
            let edit = ContextEdit::pin_for(ID, vec![entry.id.clone()], says);
            // It is told either way.
            let _ = session.edit_context(edit).await;
        }
    }

    pub(crate) fn turn_ended(self: &Arc<Self>, id: &TurnId, reason: TurnReason) {
        self.say_what_waits();
        let reminder = {
            let mut state = self.state();
            let ended = state.turn.take_if(|turn| turn.id == *id);
            let worked = ended.is_some_and(|turn| turn.worked);
            let works = state.plan().filter(|plan| plan.state == PlanState::Working);
            let open = works.and_then(|plan| words::still_open(&plan.tasks));
            open.filter(|_| worked && !state.reminded && reason == TurnReason::Completed)
        };
        let Some(reminder) = reminder else {
            return;
        };
        let Ok(session) = self.session() else {
            return;
        };
        if session.goes_on() || session.automation().is_some() || self.has_goal() {
            return;
        }
        self.state().reminded = true;
        self.tell(reminder, None, true);
    }
}
