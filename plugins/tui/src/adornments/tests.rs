use servo_agent_plugin_sdk::protocol::RunningWorkflow;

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
    assert_eq!(spans[2].text, "Background Jobs: ");
    assert_eq!(spans[2].role, Role::Dim);
    assert_eq!(spans[3].text, "2");
    assert_eq!(spans[3].role, Role::Accent);
    let turned = background
        .render(&env(2, WEDGE))
        .expect("running jobs show");
    assert_eq!(turned[0].text, spinner(1).to_string());
}

/// Agents are counted on the same piece as the jobs, before them and behind the one
/// spinner.
#[test]
fn agents_are_counted_before_the_jobs() {
    let background = &builtin_slice()[0];
    let said = |jobs, agents| -> Vec<(String, Role)> {
        background
            .render(&env(jobs, 0).with_agents(agents))
            .into_iter()
            .flatten()
            .skip(2)
            .map(|span| (span.text, span.role))
            .collect()
    };
    assert_eq!(
        said(0, 2),
        [
            ("Agents: ".to_owned(), Role::Dim),
            ("2".to_owned(), Role::Accent)
        ]
    );
    assert_eq!(
        said(1, 2),
        [
            ("Agents: ".to_owned(), Role::Dim),
            ("2".to_owned(), Role::Accent),
            (" / ".to_owned(), Role::Faint),
            ("Background Jobs: ".to_owned(), Role::Dim),
            ("1".to_owned(), Role::Accent),
        ]
    );
    assert_eq!(said(0, 0), []);
}

/// The workflow is first, by its name as people read it.
#[test]
fn a_workflow_is_named_before_its_agents() {
    let background = &builtin_slice()[0];
    let running = |at| RunningWorkflow::new("review-change", at);
    let (starting, going) = (
        running(None),
        running(Some(WorkflowAt::new("Judge #2", true))),
    );
    let of = |env: PromptAdornmentEnv<'_>, workflow| -> Vec<(String, Role)> {
        let spans = background.render(&env.with_workflow(Some(workflow)));
        let spans = spans.expect("a workflow shows").into_iter().skip(2);
        spans.map(|span| (span.text, span.role)).collect()
    };
    let said = |env| of(env, &starting);
    let name = [
        ("Workflow: ".to_owned(), Role::Dim),
        ("Review Change".to_owned(), Role::Workflow),
    ];
    assert_eq!(said(env(0, 0)), name);
    let with_agents = said(env(0, 0).with_agents(2));
    assert_eq!(with_agents[..2], name);
    assert_eq!(with_agents[2], (" / ".to_owned(), Role::Faint));
    assert_eq!(with_agents[3].0, "Agents: ");

    // Where it is stands behind that.
    let place = of(env(0, 0), &going);
    let texts: String = place.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(texts, "Workflow: Review Change (Judge #2) Needs your input");
    assert_eq!(place[4], ("#".to_owned(), Role::Dim));
    assert_eq!(place[7], (" Needs your input".to_owned(), Role::Warn));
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
