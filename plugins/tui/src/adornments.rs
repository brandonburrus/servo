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
mod tests {
    use super::*;

    struct Marker(&'static str);

    impl PromptAdornment for Marker {
        fn id(&self) -> &str {
            self.0
        }

        fn slot(&self) -> PromptAdornmentSlot {
            PromptAdornmentSlot::AboveLeft
        }

        fn render(&self, _: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
            None
        }
    }

    fn env(background_jobs: usize, tick: u64) -> PromptAdornmentEnv<'static> {
        PromptAdornmentEnv {
            cwd: "~/src/servo",
            model: "claude-sonnet-5",
            effort: None,
            busy: false,
            turn_ms: None,
            background_jobs,
            tick,
        }
    }

    #[test]
    fn background_jobs_are_hidden_without_jobs_and_spin_with_ticks() {
        let background = &builtin_slice()[0];
        assert_eq!(background.id(), "background-jobs");
        assert_eq!(background.slot(), PromptAdornmentSlot::AboveRight);
        assert_eq!(background.order(), 0);
        assert!(background.render(&env(0, 0)).is_none());
        let spans = background.render(&env(2, 0)).expect("running jobs show");
        assert_eq!(spans[0].text, spinner(0).to_string());
        assert_eq!(spans[0].role, Role::Accent);
        assert_eq!(spans[1].text, " ");
        assert_eq!(spans[2].text, "Background Job(s): 2");
        assert_eq!(spans[2].role, Role::Dim);
        let turned = background
            .render(&env(2, WEDGE))
            .expect("running jobs show");
        assert_eq!(turned[0].text, spinner(1).to_string());
    }

    #[test]
    fn merging_keeps_the_builtins_before_plugins() {
        let first: Arc<dyn PromptAdornment> = Arc::new(Marker("first"));
        let second: Arc<dyn PromptAdornment> = Arc::new(Marker("second"));
        let all = merged(vec![first, second]);
        assert_eq!(
            all.iter().map(|item| item.id()).collect::<Vec<_>>(),
            ["background-jobs", "first", "second"]
        );
    }
}
