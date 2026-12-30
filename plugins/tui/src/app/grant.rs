//! A request to grant something the sandbox keeps out of reach, such as a job
//! listening on a local port.
//!
//! Each request waits in the conversation's queue and the first is drawn in the
//! prompt field's place, as the startup question is. A grant request takes its
//! place after a sandbox approval and the question about leaving, and before
//! permission questions and an owner question. Refusing comes first, so `No` is
//! the choice a stray `Enter` takes; `Esc` refuses at once.

use servo_agent_sdk::{
    AskingAgent, GrantDecision, GrantId, GrantRequest, StartupQuestion, display_safe,
};

use super::{Action, App, Conversation, Standing, holds_through_approval};
use crate::keymap::{KeyAction, Keymap};
use crossterm::event::KeyEvent;

/// What the choice for `decision` says.
fn said(decision: GrantDecision) -> &'static str {
    match decision {
        GrantDecision::Once => "Yes, once",
        GrantDecision::Session => "Yes, for this session",
        GrantDecision::Project => "Yes, always in this project",
        _ => "No",
    }
}

/// One grant request waiting in the prompt slot.
pub(crate) struct Grant {
    pub(crate) id: GrantId,
    /// The question and choices, drawn as the startup question is. Its `question`
    /// is what is asked and its `detail` is the command, when there is one.
    pub(crate) question: StartupQuestion,
    /// What each choice answers, in the order they are drawn.
    decisions: &'static [GrantDecision],
    /// The label of the agent that asks, when one below the session did.
    pub(crate) agent: Option<String>,
    /// The choice selected, which starts on `No`.
    pub(crate) pick: usize,
    /// Since when a key can mark or take a choice.
    pub(crate) standing: Standing,
}

impl Grant {
    pub(crate) fn new(id: GrantId, request: GrantRequest, agent: Option<AskingAgent>) -> Self {
        let question = safe_line(&request.question());
        let detail = request
            .detail()
            .map(|it| safe_line(&it))
            .unwrap_or_default();
        let agent = agent.and_then(|agent| {
            let label = safe_line(&agent.label);
            let label = match label.is_empty() {
                true => safe_line(&agent.id),
                false => label,
            };
            (!label.is_empty()).then_some(label)
        });
        let decisions = request.choices();
        let choices = decisions
            .iter()
            .map(|each| said(*each).to_owned())
            .collect();
        Self {
            id,
            question: StartupQuestion::new(detail, question, choices),
            decisions,
            agent,
            pick: 0,
            standing: Standing::default(),
        }
    }

    /// The label of the agent that asks, when one does.
    pub(crate) fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    /// The decision the selected choice answers with.
    pub(crate) fn decision(&self) -> GrantDecision {
        self.decisions[self.pick.min(self.decisions.len() - 1)]
    }

    /// Mark the choice that was clicked. It answers nothing.
    pub(super) fn marks(&mut self, choice: usize) {
        if self.standing.seen() {
            self.pick = choice.min(self.decisions.len() - 1);
        }
    }

    /// Move the selection, going round at either end as an approval does.
    pub(crate) fn step(&mut self, down: bool) {
        let count = self.decisions.len();
        self.pick = (self.pick + if down { 1 } else { count - 1 }) % count;
    }
}

/// `text` on one line, with nothing in it a terminal would act on.
fn safe_line(text: &str) -> String {
    crate::view::one_line(&display_safe(text), usize::MAX)
}

impl Conversation {
    /// Put a grant request behind the ones already waiting.
    pub(super) fn grant_requested(
        &mut self,
        id: GrantId,
        request: GrantRequest,
        agent: Option<AskingAgent>,
    ) -> bool {
        self.grants.push_back(Grant::new(id, request, agent));
        true
    }

    /// Take down a grant request somebody answered, wherever it was waiting.
    pub(super) fn grant_resolved(&mut self, id: &GrantId) -> bool {
        let front = self.grants.front().is_some_and(|grant| grant.id == *id);
        let before = self.grants.len();
        self.grants.retain(|grant| grant.id != *id);
        let changed = self.grants.len() != before;
        if changed && front {
            self.stand_grant();
            self.show_next_question();
        }
        changed
    }

    /// Start the wait of the grant request that is on screen from now on.
    pub(super) fn stand_grant(&mut self) {
        if let Some(grant) = self.grants.front_mut() {
            grant.standing = Standing::default();
        }
    }
}

impl App {
    /// A key while a grant request is on screen.
    pub(super) fn grant_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let boxed = keymap.approval(key);
        // Refusing grants nothing, so it need not wait to be meant.
        if boxed == Some(KeyAction::ApprovalDeny) {
            return self.answer_grant(GrantDecision::Deny);
        }
        let (seen, settled, decision) = {
            let Some(grant) = self.grants.front() else {
                return Action::None;
            };
            (
                grant.standing.seen(),
                grant.standing.settled(),
                grant.decision(),
            )
        };
        if !seen {
            return self.beside_grant(keymap, key);
        }
        match boxed {
            Some(KeyAction::ApprovalPrevious) => {
                if let Some(grant) = self.grants.front_mut() {
                    grant.step(false);
                }
                Action::None
            }
            Some(KeyAction::ApprovalNext) => {
                if let Some(grant) = self.grants.front_mut() {
                    grant.step(true);
                }
                Action::None
            }
            Some(KeyAction::ApprovalChoose) if settled => self.answer_grant(decision),
            Some(KeyAction::ApprovalChoose) => Action::None,
            _ => self.beside_grant(keymap, key),
        }
    }

    /// A key the box does not take: only one that interrupts or moves the view
    /// still does what it always does, as under an approval.
    fn beside_grant(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        match keymap.focus(key) {
            Some(action) if holds_through_approval(action) => self.perform(action),
            _ => Action::None,
        }
    }

    /// Close the box on `decision` and bring the next one forward.
    fn answer_grant(&mut self, decision: GrantDecision) -> Action {
        let Some(grant) = self.grants.pop_front() else {
            return Action::None;
        };
        self.stand_grant();
        self.show_next_question();
        Action::ResolveGrant(grant.id, decision)
    }
}

#[cfg(test)]
mod tests;
