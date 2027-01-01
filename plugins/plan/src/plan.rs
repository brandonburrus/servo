//! A plan as it is kept: how it stands, the copies of it that were proposed, and its tasks.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::{PlanFacts, PlanState};

use crate::folder::{File, PLAN};
use crate::parse::{self, Draft};
use crate::tasks::Tasks;

/// The most bytes of a kept `plan.md`. What was redacted in it can have made it longer.
const MOST: u64 = 1024 * 1024;

/// A folder that was copied when the plan was proposed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Copy {
    /// Its number, which is also the name of its folder.
    pub(crate) number: u32,
    pub(crate) title: String,
    /// Why the model changed a plan that was approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) why: Option<String>,
    pub(crate) files: Vec<File>,
}

/// A copy that the owner answered, and what they wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Answered {
    pub(crate) copy: Copy,
    pub(crate) notes: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub(crate) id: u32,
    pub(crate) state: PlanState,
    /// Whether the model started it and the owner had no part in that.
    pub(crate) by_model: bool,
    pub(crate) enforced: bool,
    /// How many copies there are.
    pub(crate) copies: u32,
    /// The one that waits for the owner.
    pub(crate) proposed: Option<Copy>,
    pub(crate) answered: Option<Answered>,
    pub(crate) approved: Option<Copy>,
    pub(crate) tasks: Tasks,
    /// Why the model asks to go on without the plan, until the owner answers.
    pub(crate) leave: Option<String>,
    /// Whether they said no to that since their last message.
    pub(crate) stays: bool,
}

impl Plan {
    pub(crate) fn new(id: u32, by_model: bool, enforced: bool) -> Self {
        Self {
            id,
            state: PlanState::Planning,
            by_model,
            enforced,
            copies: 0,
            proposed: None,
            answered: None,
            approved: None,
            tasks: Tasks::default(),
            leave: None,
            stays: false,
        }
    }

    /// Nothing is done for it any more.
    pub(crate) fn end(&mut self) {
        self.state = PlanState::Ended;
        self.proposed = None;
        self.leave = None;
    }

    /// Whether the project is held for it.
    pub(crate) fn holds(&self) -> bool {
        matches!(self.state, PlanState::Planning | PlanState::Waiting)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.holds() || self.state == PlanState::Working
    }

    /// The copy that surfaces name it by.
    pub(crate) fn newest(&self) -> Option<&Copy> {
        let approved = self.approved.as_ref();
        self.proposed
            .as_ref()
            .or(approved)
            .or_else(|| self.answered.as_ref().map(|answered| &answered.copy))
    }

    pub(crate) fn facts(&self) -> PlanFacts {
        let mut facts = PlanFacts::new(self.id, self.state);
        if self.leave.is_some() {
            facts.state = PlanState::Waiting;
        }
        if let Some(copy) = self.newest() {
            facts.title.clone_from(&copy.title);
            facts.files = copy.files.iter().map(|file| file.name.clone()).collect();
        }
        facts.enforced = self.enforced;
        facts.changed = self.approved.is_some() && self.holds();
        let counts = self.tasks.counts();
        facts.tasks = self.tasks.shown();
        facts.done = counts.done;
        facts.total = counts.total;
        facts.failed = counts.failed;
        facts
    }

    /// The tasks as a copy that proposes `draft` would leave them.
    pub(crate) fn with(&self, draft: &Draft) -> Tasks {
        match self.approved {
            Some(_) => self.tasks.changed(&draft.items),
            None => Tasks::new(&draft.items),
        }
    }

    /// The same with what changed since the copy that the owner answered last.
    pub(crate) fn marked(&self, draft: &Draft, before: Option<&Draft>) -> Tasks {
        let last = self.answered.as_ref().map(|answered| answered.copy.number);
        let approved = self.approved.as_ref().map(|copy| copy.number);
        match before {
            Some(before) if last != approved => self.with(before).settled().changed(&draft.items),
            _ => self.with(draft),
        }
    }
}

/// Where the copies of plan `id` are, in the folder of the plugin.
pub(crate) fn copies(home: &Path, id: u32) -> PathBuf {
    home.join("plans").join(id.to_string())
}

/// What copy `number` of plan `id` says.
pub(crate) fn read(home: &Path, id: u32, number: u32) -> Result<Draft, String> {
    let file = copies(home, id).join(number.to_string()).join(PLAN);
    let text = files::read_text(&file, MOST)
        .map_err(|error| format!("the plan can't be read: {error}"))?
        .ok_or("the plan is not there any more")?;
    parse::read(&text)
}
