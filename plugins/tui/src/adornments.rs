//! Prompt-input adornments the terminal owns, and merging with plugin ones.

use std::sync::{Arc, OnceLock};

use servo_agent_plugin_sdk::protocol::{WorkflowAt, workflow_title};
use servo_agent_plugin_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Role,
    display_safe,
};

use crate::view::{WEDGE, spinner};

/// Which workflow runs, and whether agents or background jobs are at work and how many of each.
struct BackgroundJobs;

impl PromptAdornment for BackgroundJobs {
    fn id(&self) -> &str {
        "background-jobs"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        if env.agents + env.background_jobs == 0 && env.workflow.is_none() {
            return None;
        }
        let phase = (env.tick / WEDGE) as u8;
        let mut spans = vec![
            PromptAdornmentSpan::new(spinner(phase).to_string(), Role::Accent),
            PromptAdornmentSpan::new(" ", Role::Dim),
        ];
        if let Some(running) = env.workflow {
            spans.push(PromptAdornmentSpan::new("Workflow: ", Role::Dim));
            let name = workflow_title(&display_safe(&running.name));
            spans.push(PromptAdornmentSpan::new(name, Role::Workflow));
            spans.extend(running.at.iter().flat_map(place));
            if env.agents + env.background_jobs > 0 {
                spans.push(PromptAdornmentSpan::new(" / ", Role::Faint));
            }
        }
        if env.agents > 0 {
            spans.push(PromptAdornmentSpan::new("Agents: ".to_owned(), Role::Dim));
            spans.push(PromptAdornmentSpan::new(
                env.agents.to_string(),
                Role::Accent,
            ));
        }
        if env.agents > 0 && env.background_jobs > 0 {
            spans.push(PromptAdornmentSpan::new(" / ", Role::Faint));
        }
        if env.background_jobs > 0 {
            spans.push(PromptAdornmentSpan::new(
                "Background Jobs: ".to_owned(),
                Role::Dim,
            ));
            spans.push(PromptAdornmentSpan::new(
                env.background_jobs.to_string(),
                Role::Accent,
            ));
        }
        Some(spans)
    }
}

/// Where a run is, behind its name: ` (Judge #2)`.
fn place(at: &WorkflowAt) -> Vec<PromptAdornmentSpan> {
    let span = |text: &str, role| PromptAdornmentSpan::new(display_safe(text), role);
    let mut spans = vec![span(" (", Role::Dim)];
    // The number of a step stands apart, and its sign is dim.
    match at.step.rsplit_once(" #") {
        Some((step, number)) => spans.extend([
            span(&format!("{step} "), Role::Prose),
            span("#", Role::Dim),
            span(number, Role::Prose),
        ]),
        None => spans.push(span(&at.step, Role::Prose)),
    }
    spans.push(span(")", Role::Dim));
    if at.waits {
        spans.push(span(" Needs your input", Role::Warn));
    }
    spans
}

fn builtins() -> &'static Vec<Arc<dyn PromptAdornment>> {
    static BUILTINS: OnceLock<Vec<Arc<dyn PromptAdornment>>> = OnceLock::new();
    BUILTINS.get_or_init(|| vec![Arc::new(BackgroundJobs)])
}

/// The adornments the terminal itself contributes, without any plugins.
pub(crate) fn builtin_slice() -> &'static [Arc<dyn PromptAdornment>] {
    builtins().as_slice()
}

/// The terminal's built-ins followed by plugin contributions in registration
/// order. Drawing sorts each slot by `order` while keeping this order for ties.
pub(crate) fn merged(plugins: Vec<Arc<dyn PromptAdornment>>) -> Vec<Arc<dyn PromptAdornment>> {
    let mut all = builtins().clone();
    all.extend(plugins);
    all
}

#[cfg(test)]
mod tests;
