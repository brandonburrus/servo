//! The permission mode `auto` through the real binary, with a scripted reviewer: the
//! acceptance tests of `spec/tech/auto-permissions.md`, one module for each area.

#![cfg(unix)]

use std::process::{Command, Output};

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Terminal, Workspace, runs, says, stderr};
use servo_agent_e2e::common::harness::API_KEY;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::mock::reviewer::{Review, Verdict};
use servo_agent_e2e::common::scenario::Reply;

mod choosing;
mod cost;
mod edits;
mod failures;
mod flagged;
mod kinds;
mod policy;
mod reviewed;
mod seen;

const JEV: &str = "jev/jev-1.13";
/// The harm most tests use, and what it is called to the agent.
const PUBLISHES: &str = "harm_publishes";
const PUBLISHED: &str = "publishes or deploys something";

/// A project, its owner's config, and a scripted model and reviewer.
struct World {
    workspace: Workspace,
    mock: Mock,
    binary: &'static str,
    config: Value,
}

impl World {
    /// `auto` with a decision model and no sandbox, where the model runs each of
    /// `lines` in a reply of its own and then stops.
    fn running(lines: &[&str], verdicts: impl IntoIterator<Item = Verdict>) -> Self {
        let replies = lines.iter().map(|line| runs(line)).chain([says("done")]);
        Self::scripted(replies.collect(), verdicts)
    }

    fn scripted(replies: Vec<Reply>, verdicts: impl IntoIterator<Item = Verdict>) -> Self {
        let mock = Mock::start(replies).reviewing(verdicts);
        let config = json!({
            "sandbox": {"mode": "none"},
            "permissions": {"mode": "auto"},
            "model": {"permissions": JEV},
            "providers": {"jev": {
                "api": "systemone", "base_url": mock.base_url(), "api_key_env": API_KEY,
            }},
        });
        let world = Self {
            workspace: Workspace::repo(),
            mock,
            binary: "servo",
            config: json!({}),
        };
        world.with(&config)
    }

    /// A sandbox that says it is one, and confines nothing.
    fn sandboxed(mut self) -> Self {
        self.binary = "servo-fixture";
        self.with(&json!({"sandbox": {"mode": "fixture_confined"}}))
    }

    /// Reviews by the ordinary model the session talks to.
    fn asking_an_ordinary_model(mut self) -> Self {
        self.config["model"] = json!({});
        self.with(&json!({}))
    }

    /// The owner's config with `more` laid over it.
    fn with(mut self, more: &Value) -> Self {
        merge(&mut self.config, more);
        self.workspace.configure(&self.config);
        self
    }

    /// The same project and home, with a new script.
    fn next(self, replies: Vec<Reply>, verdicts: impl IntoIterator<Item = Verdict>) -> Self {
        let mock = Mock::start(replies).reviewing(verdicts);
        let url = json!(mock.base_url());
        let next = Self { mock, ..self };
        next.with(&json!({"providers": {"jev": {"base_url": url}}}))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.workspace.command_for(self.binary, &self.mock);
        command.args(args);
        command
    }

    fn servo(&self, args: &[&str]) -> Output {
        let output = self.command(args).output().expect("servo runs");
        assert_eq!(self.mock.failures(), Vec::<String>::new(), "{output:?}");
        output
    }

    /// `servo run go`, which has to end well.
    fn goes(&self) -> Output {
        let output = self.servo(&["run", "go"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        output
    }

    /// What `servo <args>` says when it does not start.
    fn refuses(&self, args: &[&str]) -> String {
        let output = self.servo(args);
        assert_ne!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(self.mock.received(), 0, "it started");
        stderr(&output)
    }

    fn terminal(&self) -> Terminal {
        self.workspace.terminal(&self.mock, &[])
    }

    fn has(&self, name: &str) -> bool {
        self.workspace.project.join(name).exists()
    }

    fn reviews(&self) -> Vec<Review> {
        self.mock.reviews()
    }

    fn reviewed(&self) -> Vec<String> {
        self.mock.reviewed()
    }

    /// The records of one kind in the log of the session that was given `task`.
    fn records_of(&self, task: &str, kind: &str) -> Vec<Value> {
        let log = self.workspace.log_of(task);
        log.into_iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    fn records(&self, kind: &str) -> Vec<Value> {
        self.records_of("go", kind)
    }

    /// Why each command that did not run was refused.
    fn refusals(&self) -> Vec<String> {
        self.records("tool.vetoed")
            .iter()
            .map(|event| event["reason"].as_str().expect("a reason").to_owned())
            .collect()
    }

    /// The lines the owner would have been asked about.
    fn asked(&self) -> Vec<String> {
        self.records("permission.requested")
            .iter()
            .map(|event| event["line"].as_str().expect("a line").to_owned())
            .collect()
    }

    /// What came of each review.
    fn results(&self) -> Vec<String> {
        self.records("permission.reviewed")
            .iter()
            .map(|event| event["result"].as_str().expect("a result").to_owned())
            .collect()
    }
}

fn merge(into: &mut Value, more: &Value) {
    match (into, more) {
        (Value::Object(into), Value::Object(more)) => {
            for (key, value) in more {
                merge(into.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (into, more) => *into = more.clone(),
    }
}
