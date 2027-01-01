//! What a slash command of the owner began, for a surface that shows more of it than the line
//! that they typed.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::plan::{PlanAnswered, PlanFacts};
use super::workflow::WorkflowGiven;

/// What a slash command began, with what is known of it by now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandFacts {
    Critic(CriticFacts),
    AutoMerge(AutoMergeFacts),
    Goal(GoalFacts),
    Plan(PlanFacts),
    Workflow(WorkflowFacts),
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// What a critic was started with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CriticFacts {
    /// The model that looks, as `provider/model`.
    pub model: String,
    /// The number of the agent that it is, such as `2`.
    pub agent: String,
    /// Whether it got the last answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer: bool,
    /// How many changed files it was told of, and the lines in them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub files: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub added: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub removed: u64,
}

impl CriticFacts {
    #[must_use]
    pub fn new(model: impl Into<String>, agent: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            agent: agent.into(),
            ..Self::default()
        }
    }
}

/// Who merges a pull request that auto-merge is on for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WhoMerges {
    /// The owner does it themselves.
    Owner,
    /// Servo does, once the owner has said yes.
    #[default]
    Asks,
    /// Servo does it by itself.
    Servo,
}

/// What auto-merge was turned on with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutoMergeFacts {
    /// The pull requests. None yet when the model is to open one first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pulls: Vec<u64>,
    /// What the model is woken for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ci: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comments: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflicts: bool,
    #[serde(default)]
    pub merges: WhoMerges,
}

/// How a goal stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GoalState {
    #[default]
    Working,
    /// Something else starts the next turn, such as a job that ends.
    Waiting,
    /// The owner's next message goes on with it.
    NeedsInput,
    Paused,
    Met,
    /// The owner gave it up, or another one took its place.
    Ended,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// A goal, and how far it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GoalFacts {
    pub goal: String,
    /// The command that has to succeed before it is met.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Whether that command succeeded when it last ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(default)]
    pub state: GoalState,
    /// How many turns worked on it, the one that runs included.
    #[serde(default)]
    pub turns: u32,
    /// How many Servo may start for it.
    #[serde(default)]
    pub most_turns: u32,
    /// What it cost, in millionths of a dollar. Absent when the price of the model is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    #[serde(default)]
    pub most_cost_micros: u64,
}

/// What a workflow was started with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowFacts {
    /// Its name, as its file has it.
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<WorkflowGiven>,
    /// How many steps it has, with a group as one. 0 until it runs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub steps: u64,
}

impl WorkflowFacts {
    #[must_use]
    pub fn new(workflow: impl Into<String>, inputs: Vec<WorkflowGiven>) -> Self {
        Self {
            workflow: workflow.into(),
            inputs,
            steps: 0,
        }
    }
}

// serde hands a reference to `skip_serializing_if`.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// What the log says of a slash command, as a `plugin.event` of the plugin that has it. The
/// model reads none of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandNews {
    /// The owner ran one that sends the model no message, so that nothing else has its line.
    #[non_exhaustive]
    Ran { line: String, facts: CommandFacts },
    /// How something stands that a message of the owner began.
    #[non_exhaustive]
    Stands {
        /// Whether their last message is the one that began it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        begins: bool,
        facts: CommandFacts,
    },
}

/// What stands before the kind of these events.
const KIND: &str = "command.";

impl CommandNews {
    #[must_use]
    pub fn ran(line: impl Into<String>, facts: CommandFacts) -> Self {
        Self::Ran {
            line: line.into(),
            facts,
        }
    }

    #[must_use]
    pub fn stands(facts: CommandFacts, begins: bool) -> Self {
        Self::Stands { begins, facts }
    }

    /// Read one from a `plugin.event`. `None` for any other, for one that this build does not
    /// know, and for one from a plugin that does not have such a command.
    #[must_use]
    pub fn read(plugin: &str, kind: &str, data: &Value) -> Option<Self> {
        let kind = kind.strip_prefix(KIND)?;
        let mut data = data.as_object()?.clone();
        data.insert("kind".to_owned(), kind.into());
        let news: Self = serde_json::from_value(Value::Object(data)).ok()?;
        let (Self::Ran { facts, .. } | Self::Stands { facts, .. }) = &news;
        let of = match facts {
            CommandFacts::Critic(_) => "agents",
            CommandFacts::AutoMerge(_) => "auto_merge",
            CommandFacts::Goal(_) => "goals",
            CommandFacts::Plan(_) => PlanAnswered::PLUGIN,
            CommandFacts::Workflow(_) | CommandFacts::Unknown => return None,
        };
        (plugin == of).then_some(news)
    }

    /// The kind and the data of its `plugin.event`.
    #[must_use]
    pub fn event(&self) -> (String, Value) {
        let mut data = serde_json::to_value(self).unwrap_or_default();
        let kind = data.as_object_mut().and_then(|data| data.remove("kind"));
        let kind = kind.as_ref().and_then(Value::as_str).unwrap_or_default();
        (format!("{KIND}{kind}"), data)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn it_is_read_back_only_from_the_plugin_that_has_the_command() {
        let facts = CommandFacts::Critic(CriticFacts::new("openai/gpt-5", "2"));
        let news = CommandNews::ran("/critic", facts);
        let (kind, data) = news.event();
        assert_eq!(kind, "command.ran");
        assert_eq!(
            data,
            json!({"line": "/critic", "facts": {"kind": "critic", "model": "openai/gpt-5", "agent": "2"}})
        );
        assert_eq!(CommandNews::read("agents", &kind, &data), Some(news));
        assert_eq!(CommandNews::read("other", &kind, &data), None);
        assert_eq!(CommandNews::read("agents", "command.newer", &data), None);
    }

    #[test]
    fn what_a_newer_build_wrote_is_no_error() {
        let facts = json!({"kind": "rocket", "to": "the moon"});
        let read: CommandFacts = serde_json::from_value(facts).unwrap();
        assert_eq!(read, CommandFacts::Unknown);
        let read: GoalFacts =
            serde_json::from_value(json!({"goal": "x", "state": "dreaming"})).unwrap();
        assert_eq!(read.state, GoalState::Unknown);
    }
}
