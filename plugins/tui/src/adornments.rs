//! Prompt-input adornments the terminal owns, and merging with plugin ones.

use std::sync::{Arc, OnceLock};

use servo_agent_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Role,
};

use crate::view::{WEDGE, spinner};

/// Whether background jobs are running and how many.
struct BackgroundJobs;

impl PromptAdornment for BackgroundJobs {
    fn id(&self) -> &str {
        "background-jobs"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        if env.background_jobs == 0 {
            return None;
        }
        let phase = (env.tick / WEDGE) as u8;
        Some(vec![
            PromptAdornmentSpan::new(spinner(phase).to_string(), Role::Accent),
            PromptAdornmentSpan::new(" ", Role::Dim),
            PromptAdornmentSpan::new(
                format!("Background Job(s): {}", env.background_jobs),
                Role::Dim,
            ),
        ])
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
