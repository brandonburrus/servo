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
    PromptAdornmentEnv::new("~/src/servo", "claude-sonnet-5")
        .with_background_jobs(background_jobs)
        .with_tick(tick)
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

/// Agents are counted on the same piece as the jobs, behind the one spinner.
#[test]
fn agents_are_counted_beside_the_jobs() {
    let background = &builtin_slice()[0];
    let said = |jobs, agents| {
        background
            .render(&env(jobs, 0).with_agents(agents))
            .map(|spans| spans[2].text.clone())
    };
    assert_eq!(said(0, 2).as_deref(), Some("Agents: 2"));
    assert_eq!(
        said(1, 2).as_deref(),
        Some("Background Job(s): 1 \u{b7} Agents: 2")
    );
    assert_eq!(said(0, 0), None);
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
