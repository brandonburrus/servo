use servo_agent_plugin_sdk::AgentWorktree;

use super::*;

fn told(spec: &ChildSpawnSpec, forked: bool) -> String {
    about(spec, Path::new("/work"), forked, false)
}

#[test]
fn an_agent_is_told_what_its_last_message_is_for() {
    let text = told(&ChildSpawnSpec::new("go"), false);
    assert!(text.contains("Your last message is your answer"), "{text}");
    assert!(text.contains("Nobody can answer a question"), "{text}");
    assert!(!text.contains("write access"), "{text}");
    assert!(!text.contains("worktree"), "{text}");
}

#[test]
fn a_copy_is_told_what_its_prompt_does_not_say() {
    let text = told(&ChildSpawnSpec::new("go"), true);
    assert!(text.contains("a copy of this conversation"), "{text}");
    assert!(text.contains("You work in /work."), "{text}");
}

#[test]
fn a_restriction_is_told_as_strongly_as_it_is_held() {
    let mut spec = ChildSpawnSpec::new("go");
    spec.read_only = true;
    assert!(told(&spec, false).contains("You have no write access"));
    spec.unenforced = true;
    let asked = told(&spec, false);
    assert!(asked.contains("Do not change any file"), "{asked}");
    assert!(!asked.contains("You have no write access"), "{asked}");
}

#[test]
fn a_worktree_is_named_with_its_branch() {
    let mut spec = ChildSpawnSpec::new("go");
    spec.worktree = Some(AgentWorktree::new("/src", "agents/docs", "abc", None));
    let text = told(&spec, false);
    assert!(text.contains("at /work, on branch agents/docs"), "{text}");
    assert!(text.contains("nobody commits it for you"), "{text}");
    assert!(!text.contains("starts with a commit"), "{text}");
}

/// The first commit on its branch is the owner's work, which it would push with its own.
#[test]
fn an_agent_is_told_whose_changes_its_branch_starts_with() {
    let mut spec = ChildSpawnSpec::new("go");
    let base = Some("def".to_owned());
    spec.worktree = Some(AgentWorktree::new("/src", "agents/docs", "abc", base));
    let text = told(&spec, false);
    assert!(
        text.contains(
            "starts with a commit of the changes that were not committed in /src. They are not \
             your work"
        ),
        "{text}"
    );
}
