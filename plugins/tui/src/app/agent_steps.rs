//! What the log says of the agents a session started, for the titles of their answers.

use std::collections::VecDeque;

use servo_agent_sdk::{AgentState, ProgramVersion};

/// What the log has said about one agent.
#[derive(Debug, Default)]
pub(crate) struct SeenAgent {
    label: String,
    /// The other program that it is, if it is one.
    program: Option<ProgramVersion>,
    /// When it was last given work, in milliseconds since the epoch.
    began: Option<i64>,
    /// How it ended and after how long, for each ending whose answer has not come yet:
    /// one that is held back can be given more to do, and end again, before it is read.
    ended: VecDeque<(AgentState, Option<u64>)>,
    /// All of it, oldest first, while an older page may have more to say before it.
    pub(super) steps: Vec<Step>,
}

/// One thing the log says of an agent.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// The session names one whose start is not loaded.
    Known {
        label: String,
    },
    Queued {
        label: String,
        program: Option<ProgramVersion>,
        at: Option<i64>,
    },
    Ended {
        state: AgentState,
        at: Option<i64>,
    },
    /// Its answer, which is the block numbered `block`.
    Reported {
        block: usize,
    },
}

/// What is said of an agent above its answer.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Heading {
    pub(crate) title: String,
    pub(crate) state: Option<AgentState>,
    pub(crate) took_ms: Option<u64>,
    /// The other program that it is, whose name comes first in the title.
    pub(crate) program: Option<ProgramVersion>,
}

impl SeenAgent {
    /// Go on with `step` of the agent `id`. Its answer gives what is said above it.
    pub(super) fn step(&mut self, id: &str, step: &Step) -> Option<Heading> {
        match step {
            // The log says it better, once that part of it is loaded.
            Step::Known { label } => {
                if self.label.is_empty() {
                    self.label.clone_from(label);
                }
                None
            }
            // One that is given more to do after it ended begins again.
            Step::Queued { label, program, at } => {
                self.label.clone_from(label);
                self.program.clone_from(program);
                self.began = *at;
                None
            }
            Step::Ended { state, at } => {
                // An interrupted one is written down when the session is opened again,
                // which says nothing about how long it worked.
                let took = self
                    .began
                    .zip(*at)
                    .filter(|_| *state != AgentState::Interrupted)
                    .and_then(|(began, at)| u64::try_from(at - began).ok());
                self.ended.push_back((*state, took));
                None
            }
            Step::Reported { .. } => {
                let ended = self.ended.pop_front();
                let state = ended.map(|(state, _)| state);
                Some(Heading {
                    title: format!("{} {}", self.name(id), how_it_ended(state)),
                    state,
                    took_ms: ended.and_then(|(_, took)| took),
                    program: self.program.clone(),
                })
            }
        }
    }

    /// What the agent `id` is called. One that was given no name has only its number: core
    /// labels it `agent`, which would not tell two of them apart.
    fn name(&self, id: &str) -> String {
        if let Some(program) = &self.program {
            let name = program.name.as_str();
            return match self.label.as_str() {
                label if label == name || label.is_empty() => format!("@{name}"),
                label => format!("@{name} {label}"),
            };
        }
        match self.label.as_str() {
            "" | "agent" => format!("Agent {id}"),
            label => format!("{label} agent"),
        }
    }

    /// The block at `at` is gone, so the ones after it moved up.
    pub(super) fn shift(&mut self, at: usize) {
        self.steps.retain_mut(|step| match step {
            Step::Reported { block } => {
                let moved = super::shifted(Some(*block), at);
                *block = moved.unwrap_or(*block);
                moved.is_some()
            }
            _ => true,
        });
    }
}

/// What became of an agent, after its name.
fn how_it_ended(state: Option<AgentState>) -> &'static str {
    match state {
        Some(AgentState::Finished) => "completed",
        Some(AgentState::Failed) => "failed",
        Some(AgentState::Limited) => "was stopped by a limit",
        Some(AgentState::Stopped) => "was stopped",
        Some(AgentState::Interrupted) => "was cut off when Servo exited",
        // A copy of a conversation has the answers in it and not how each agent ended.
        _ => "answered",
    }
}
