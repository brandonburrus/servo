//! A goal, and what is known of it. All of it outlives the process.

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::SessionCtx;
use servo_agent_plugin_sdk::protocol::{GoalFacts, GoalState};

use crate::evidence::Evidence;
use crate::words;

/// How a goal stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stands {
    Working,
    /// Something else will start the next turn, such as a job that ends.
    Waiting,
    /// The owner's next message goes on with it.
    NeedsInput,
    /// It reached one of its limits, and Servo asks the owner whether it goes further.
    AtLimit,
    /// Only the owner's word goes on with it.
    Paused,
    Met,
    Ended,
}

impl Stands {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Waiting => "Waiting",
            Self::NeedsInput | Self::AtLimit => "Needs input",
            Self::Paused => "Paused",
            Self::Met => "Met",
            Self::Ended => "Ended",
        }
    }

    /// Whether Servo starts turns for it.
    pub(crate) const fn is_live(self) -> bool {
        matches!(self, Self::Working | Self::Waiting)
    }

    pub(crate) const fn is_over(self) -> bool {
        matches!(self, Self::Met | Self::Ended)
    }
}

/// What the owner asks for, before it is a goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wish {
    pub(crate) text: String,
    pub(crate) check: Option<String>,
    /// In millionths of a dollar.
    pub(crate) most_cost: u64,
    pub(crate) most_turns: u32,
}

impl Wish {
    /// Whether a message is the one that `/goal` sent for this. A surface notes the line of the
    /// command as what was typed, and can add to the message, such as a file that it names.
    pub(crate) fn sent_as(&self, message: &str, typed: Option<&str>) -> bool {
        let text = self.text.trim();
        let line = typed.and_then(|typed| typed.trim().strip_prefix("/goal"));
        message.trim() == text || line.is_some_and(|line| line.trim() == text)
    }
}

/// A turn that worked on the goal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Turn {
    pub(crate) id: String,
    /// What the model said at its end, on one line.
    pub(crate) says: String,
    /// The commands it ran, each with how it ended.
    pub(crate) commands: Vec<(String, String)>,
    pub(crate) over: bool,
}

/// The most commands that are kept of a turn, for the page.
const COMMANDS: usize = 30;

/// The most turns that are kept, for the page.
const TURNS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Goal {
    pub(crate) text: String,
    /// A command that has to succeed before the goal is met.
    pub(crate) check: Option<String>,
    pub(crate) most_cost: u64,
    pub(crate) most_turns: u32,
    pub(crate) stands: Stands,
    /// What was still missing when somebody looked last.
    pub(crate) missing: String,
    /// Whether the check succeeded, when it was last run.
    pub(crate) checked: Option<bool>,
    /// What it cost, in millionths of a dollar.
    pub(crate) spent: u64,
    /// Whether what it costs is known.
    pub(crate) priced: bool,
    /// How many turns Servo started for it.
    pub(crate) started: u32,
    /// How many turns worked on it.
    pub(crate) worked: u32,
    /// How long it was worked on or waited with, but for the time since `since_ms`.
    pub(crate) took_ms: u64,
    pub(crate) since_ms: Option<u64>,
    pub(crate) turns: Vec<Turn>,
    pub(crate) evidence: Evidence,
    /// The commit that was checked out when it was set.
    pub(crate) head: Option<String>,
    /// How many of Servo's turns in a row ran no command.
    pub(crate) idle: u32,
    /// How often in a row the model said that it is met, and it was not.
    pub(crate) refused: u32,
    /// How a state file of an older version says [`Stands::AtLimit`].
    #[serde(default, rename = "at_limit", skip_serializing)]
    pub(crate) old_at_limit: bool,
    /// Whether the model was told how to end it, with the check that it has now.
    #[serde(default)]
    pub(crate) explained: bool,
    /// The number of the session's plan that it is to carry out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plan: Option<u32>,
}

/// What is missing before anybody looked.
const NOT_LOOKED: &str = "Not looked at yet";

impl Goal {
    pub(crate) fn new(wish: Wish, now: u64) -> Self {
        Self {
            text: wish.text,
            check: wish.check,
            most_cost: wish.most_cost,
            most_turns: wish.most_turns,
            stands: Stands::Working,
            missing: NOT_LOOKED.to_owned(),
            checked: None,
            spent: 0,
            priced: true,
            started: 0,
            worked: 0,
            took_ms: 0,
            since_ms: Some(now),
            turns: Vec::new(),
            evidence: Evidence::default(),
            head: None,
            idle: 0,
            refused: 0,
            old_at_limit: false,
            explained: false,
            plan: None,
        }
    }

    /// Have it stand as `stands` from `now` on. Its clock runs while it is live.
    pub(crate) fn stand(&mut self, stands: Stands, now: u64) {
        if let Some(since) = self.since_ms.take() {
            self.took_ms += now.saturating_sub(since);
        }
        self.since_ms = stands.is_live().then_some(now);
        self.stands = stands;
    }

    pub(crate) fn took(&self, now: u64) -> u64 {
        let since = self.since_ms.map_or(0, |since| now.saturating_sub(since));
        self.took_ms + since
    }

    /// The limit it has reached, for a sentence: `$5.00` or `50 turns`.
    pub(crate) fn limit(&self) -> Option<String> {
        if self.priced && self.spent >= self.most_cost {
            return Some(words::dollars(self.most_cost));
        }
        (self.started >= self.most_turns).then(|| words::turns(self.most_turns))
    }

    /// Count what it was stopped for anew, since the owner has looked.
    pub(crate) fn go_on(&mut self, now: u64) {
        self.idle = 0;
        self.refused = 0;
        self.stand(Stands::Working, now);
    }

    /// How it stands, for the owner's conversation.
    pub(crate) fn facts(&self, ctx: &SessionCtx) -> GoalFacts {
        let mut facts = GoalFacts::default();
        facts.goal = ctx.redact(&self.text);
        facts.check = self.check.as_ref().map(|check| ctx.redact(check));
        facts.checked = self.checked;
        facts.state = match self.stands {
            Stands::Working => GoalState::Working,
            Stands::Waiting => GoalState::Waiting,
            Stands::NeedsInput | Stands::AtLimit => GoalState::NeedsInput,
            Stands::Paused => GoalState::Paused,
            Stands::Met => GoalState::Met,
            Stands::Ended => GoalState::Ended,
        };
        facts.turns = self.worked;
        facts.most_turns = self.most_turns;
        facts.cost_micros = self.priced.then_some(self.spent);
        facts.most_cost_micros = self.most_cost;
        facts
    }

    pub(crate) fn begin_turn(&mut self, id: String) {
        self.worked += 1;
        if self.turns.len() == TURNS {
            self.turns.remove(0);
        }
        self.turns.push(Turn {
            id,
            says: String::new(),
            commands: Vec::new(),
            over: false,
        });
    }

    /// The turn that works on it now.
    pub(crate) fn turn(&mut self) -> Option<&mut Turn> {
        self.turns.last_mut().filter(|turn| !turn.over)
    }

    /// Note that the turn ran `what`, which ended as `how`.
    pub(crate) fn ran(&mut self, what: &str, how: &str) {
        if let Some(turn) = self.turn() {
            if turn.commands.len() == COMMANDS {
                turn.commands.remove(0);
            }
            let what = words::line(what, 200);
            turn.commands.push((what, how.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests;
