use servo_agent_plugin_sdk::ReasoningEffort;

use super::*;

const OTHERS: &str = "---\n# Ours\nname: reviewer\ndescription: >\n  Reviews a diff.\n\n  Slowly.\n\
tools: [Read, Grep]\nmaxTurns: 9\nskills:\n- one\n- two\nisolation: worktree\n---\n\nRead it.\n";

fn asked() -> WriteAgent {
    WriteAgent::new("reviewer", "Reviews a diff.\nSlowly.", "Read it.")
}

#[test]
fn a_field_that_an_app_does_not_know_stays_where_it_is() {
    let mut limits = SpendLimits::default();
    limits.requests = Some(9);
    let same = asked().with_worktree(true).with_limits(limits);
    assert_eq!(written(Some(OTHERS), &same).as_deref(), Ok(OTHERS));

    limits.requests = None;
    limits.cost_micros = Some(1_500_000);
    let mut other = same.with_limits(limits).with_worktree(false);
    other.description = "Use when: asked".to_owned();
    other.instructions = "Read all of it.".to_owned();
    let text = written(Some(OTHERS), &other).expect("written");
    assert_eq!(
        text,
        "---\n# Ours\nname: reviewer\ndescription: \"Use when: asked\"\n\
tools: [Read, Grep]\nskills:\n- one\n- two\nisolation: worktree\nworktree: false\n\
limits: { cost: 1.5 }\n---\n\nRead all of it.\n"
    );
}

#[test]
fn a_new_one_says_only_what_was_asked_for() {
    let effort = ReasoningEffort::parse("high").expect("a level");
    let new = asked()
        .with_model(Some("anthropic/claude-opus-5-6".to_owned()))
        .with_effort(Some(effort))
        .with_read_only(true);
    assert_eq!(
        written(None, &new).expect("written"),
        "---\nname: reviewer\ndescription: \"Reviews a diff.\\nSlowly.\"\n\
model: anthropic/claude-opus-5-6\neffort: high\nread_only: true\n---\n\nRead it.\n"
    );
}

#[test]
fn what_could_be_read_as_something_else_is_refused_or_quoted() {
    for name in ["", "Reviewer", "a b", "a\nread_only: true"] {
        let mut new = asked();
        new.name = name.to_owned();
        assert!(written(None, &new).is_err(), "{name}");
    }
    for description in [
        "yes", "12", "null", "- a", "a: b", "a # b", "it's", "\"a\"", "---",
    ] {
        let mut new = asked();
        new.description = description.to_owned();
        new.instructions = "---\nread_only: true\n---".to_owned();
        let text = written(None, &new).expect(description);
        let read = definition::parse(&text, Path::new("")).expect("a definition");
        assert_eq!(read.description, description);
        assert!(!read.read_only);
    }
    let both = asked().with_read_only(true).with_worktree(true);
    assert!(written(None, &both).is_err());
    let flow = "---\n{name: reviewer, description: Reviews}\n---\n";
    assert!(written(Some(flow), &asked()).is_err());
}
