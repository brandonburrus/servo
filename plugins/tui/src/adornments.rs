//! Prompt-input adornments the terminal owns, and merging with plugin ones.

use std::sync::{Arc, OnceLock};

use servo_agent_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Role,
};

use crate::view::{WEDGE, spinner};

/// Whether agents or background jobs are at work and how many of each.
struct BackgroundJobs;

impl PromptAdornment for BackgroundJobs {
    fn id(&self) -> &str {
        "background-jobs"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        if env.agents + env.background_jobs == 0 {
            return None;
        }
        let phase = (env.tick / WEDGE) as u8;
        let mut spans = vec![
            PromptAdornmentSpan::new(spinner(phase).to_string(), Role::Accent),
            PromptAdornmentSpan::new(" ", Role::Dim),
        ];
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
