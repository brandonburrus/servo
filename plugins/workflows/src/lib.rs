//! Workflows: steps written in a `WORKFLOW.md` that agents and commands carry out.
//!
//! [`file`] reads the text into steps, and [`check`] says whether they can work together.
//! Neither runs anything. A [`Run`] decides which step starts next and what a name stands for,
//! and leaves the work itself to whoever holds it.

mod app;
mod ask;
mod change;
mod check;
mod command;
mod condition;
mod file;
mod files;
mod flows;
mod folder;
mod given;
mod graph;
mod headless;
mod live;
mod outside;
mod page;
mod paint;
mod plan;
mod prepare;
mod prompt;
mod python;
mod run;
mod shelf;
mod shell;
mod show;
mod slash;
mod sources;
mod start;
mod store;
mod task;
mod template;
#[cfg(test)]
mod testing;
mod typed;
mod value;
mod words;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::WorkflowNews;
use servo_agent_plugin_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SessionCtx, SessionStartAnswer,
    SessionStartHook, SessionStartInput, SessionWorkflows, SlashCommandOptions, WorkflowSources,
    WorkflowSupport,
};

pub use check::check;
pub use condition::{Condition, Many, Operand, Reference, Sign, Term};
pub use file::{
    Count, Each, Entries, Flow, Input, Kind, Limits, Next, Parallel, Problem, Repeat, Retry, Step,
    Then, With, Workflow, parse,
};
pub use headless::{Ready, stands};
pub use outside::{Answer, Ask, DrawTable, answer, workflows};
pub use run::{Action, Ended, Run, State};
pub use shelf::{Runs, Shelf};
pub use value::{Field, Type, Value};

/// The manifest id, which is also the top-level config key.
pub const ID: &str = "workflows";

/// The workflows plugin, for the CLI composition root.
///
/// It lists workflows on any host, and runs them on one that has [`WorkflowSupport`].
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Workflows)
}

#[derive(Clone, Copy, Debug)]
struct Workflows;

#[async_trait]
impl Plugin for Workflows {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Runs workflows of agents and commands.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        let shelves = folder::Shelves::of(config.host());
        registry.service::<dyn WorkflowSources>(Arc::new(sources::Sources(shelves.clone())));
        let held_back = shelves.held_back();
        if held_back > 0 {
            registry.warning(
                format!(
                    "{held_back} workflow(s) of this project were not read because it is not \
                     trusted"
                ),
                "trust the project with servo trust grant",
            );
        }
        let host = config.host().extension::<WorkflowSupport>().cloned();
        let workflows = Arc::new(start::Workflows::new(shelves, host));
        report(registry, &workflows.listed);
        for found in &workflows.listed.found {
            let Ok(workflow) = &found.read else {
                continue;
            };
            registry.slash_command_with(
                Arc::new(slash::Start::new(Arc::clone(&workflows), workflow)),
                SlashCommandOptions::default()
                    .yielding_last()
                    .with_kind("Workflow"),
            );
        }
        registry.slash_command_with(
            Arc::new(slash::Manage::new(Arc::clone(&workflows))),
            SlashCommandOptions::new().topic(HelpTopic::Background),
        );
        if let Some(index) = prompt::Index::new(&workflows.listed) {
            registry.prompt(Arc::new(index));
        }
        registry.snippet_reader(Arc::new(paint::Reader));
        registry.service::<dyn SessionWorkflows>(Arc::new(app::App(Arc::clone(&workflows))));
        registry.command(Arc::new(command::WorkflowCommand::new(workflows)));
        registry.hook_session_start(Arc::new(TellOfInterrupted));
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

/// Say what is left out, once for each kind: `/workflows list` has the rest.
fn report(registry: &mut Registry, listed: &folder::Listed) {
    let broken = listed.found.iter().filter(|found| found.read.is_err());
    let broken: Vec<&str> = broken.map(|found| found.name.as_str()).collect();
    if !broken.is_empty() {
        registry.warning(
            format!("these workflows do not work: {}", broken.join(", ")),
            "run servo workflow check <name>, then fix what it says",
        );
    }
    if !listed.shadowed.is_empty() {
        let names: Vec<&str> = listed.shadowed.iter().map(|it| it.name.as_str()).collect();
        registry.warning(
            format!(
                "your own workflows of these names give way to the project's: {}",
                names.join(", ")
            ),
            "rename them in ~/.servo/workflows to have both",
        );
    }
}

/// Tells the session of a run that it was working on when Servo exited.
struct TellOfInterrupted;

#[async_trait]
impl SessionStartHook for TellOfInterrupted {
    async fn call(&self, _: SessionStartInput, ctx: &SessionCtx) -> Result<SessionStartAnswer> {
        if let Some(session) = ctx.session()
            && live::of(session.as_ref()).is_none()
            && let Some(state) = session.plugin_dir(ID)
            && let Some((moment, is_news)) = store::interrupted(&store::runs(&state))
        {
            let name = &moment.run.workflow().name;
            let state = live::standing(moment.run.state());
            let reason = moment.run.reason().unwrap_or_default();
            if is_news {
                let news = WorkflowNews::paused(name, moment.stored.number, state, reason);
                let (kind, data) = news.event();
                // The run can be resumed without the line.
                let _ = session.log_event(ID, &kind, data);
            }
            session.leave_note(&format!(
                "The workflow {name} is {state}, because {reason}, with {}. `workflow show` has \
                 what its steps gave, `workflow resume` goes on with it, and `workflow stop` ends \
                 it. Do neither unless the user wants it.",
                show::progress(&moment.run)
            ))?;
        }
        Ok(SessionStartAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
