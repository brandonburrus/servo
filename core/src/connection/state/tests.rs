use servo_agent_plugin_sdk::{
    AgentLoad, AgentState, HelpEntry, HelpSection, PermissionAccess, PermissionEntry,
    PermissionPattern, PermissionReport, PermissionVerdict, PromptAdornmentSlot,
    PromptAdornmentSpan, Role, StoppedBy, TurnOutcome, TurnReason,
};

use super::*;

/// A folder with a git directory whose `HEAD` says `head`.
fn checkout(head: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join(".git")).unwrap();
    std::fs::write(folder.path().join(".git/HEAD"), head).unwrap();
    folder
}

#[test]
fn the_branch_is_the_one_the_checkout_around_a_folder_is_on() {
    let at = checkout("ref: refs/heads/feature/x\n");
    let inside = at.path().join("src/deep");
    std::fs::create_dir_all(&inside).unwrap();
    assert_eq!(branch_at(&inside).as_deref(), Some("feature/x"));
}

#[test]
fn a_worktree_has_the_branch_its_own_head_names() {
    let at = checkout("ref: refs/heads/main\n");
    let own = at.path().join(".git/worktrees/w");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("HEAD"), "ref: refs/heads/w\n").unwrap();
    let tree = at.path().join("w");
    std::fs::create_dir(&tree).unwrap();
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
    assert_eq!(branch_at(&tree).as_deref(), Some("w"));
}

#[test]
fn a_detached_head_and_a_folder_outside_git_have_no_branch() {
    let at = checkout("0123456789abcdef0123456789abcdef01234567\n");
    assert_eq!(branch_at(at.path()), None);
    let outside = tempfile::tempdir().expect("a folder");
    assert_eq!(branch_at(outside.path()), None);
}

#[test]
fn a_branch_is_read_again_for_another_folder() {
    let (one, two) = (
        checkout("ref: refs/heads/one\n"),
        checkout("ref: refs/heads/two\n"),
    );
    let mut live = Live::default();
    assert_eq!(live.branch(one.path()).as_deref(), Some("one"));
    assert_eq!(live.branch(two.path()).as_deref(), Some("two"));
}

/// A state with `SECRET` in every text somebody wrote, and `NAME` in all that is a name.
fn told_everything() -> State {
    let agent = AgentInfo::new("1", NAME, SECRET, AgentState::Failed)
        .with_reason(Some(SECRET.to_owned()))
        .with_activity(Some(SECRET.to_owned()))
        .with_definition(Some(NAME.to_owned()))
        .with_branch(Some(NAME.to_owned()));
    let mut permissions = PermissionReport::default();
    permissions.answers = vec![PermissionPattern::command(SECRET)];
    permissions.entries = vec![PermissionEntry::new(
        PermissionPattern::file(SECRET, PermissionAccess::Read),
        PermissionVerdict::Deny,
        Some(NAME.to_owned()),
    )];
    let mut stopped_by = StoppedBy::new(NAME.to_owned(), SECRET.to_owned());
    stopped_by.hint = Some(SECRET.to_owned());
    let turn =
        TurnOutcome::new("turn_1".into(), TurnReason::Stopped, "").with_stopped_by(stopped_by);
    let spans = vec![PromptAdornmentSpan::new(SECRET, Role::Prose)];
    let adornment = Adornment::new(NAME, PromptAdornmentSlot::AboveLeft, 0, spans);
    State::default()
        .with_session(Some(
            SessionState::new("session".into())
                .with_title(Some(SECRET.to_owned()))
                .with_branch(Some(NAME.to_owned())),
        ))
        .with_agents(Some(AgentsState::new(AgentLoad::default(), vec![agent])))
        .with_permissions(Some(permissions))
        .with_activity(Some(ActivityState::new(Phase::Idle, Some((&turn).into()))))
        .with_prompt(Some(PromptState::new(
            Some(SECRET.to_owned()),
            vec![adornment],
        )))
        .with_commands(Some(vec![SlashState::new(
            help()
                .with_subcommands(vec![help()])
                .with_section(Some(section())),
            servo_agent_plugin_sdk::CommandActivity::new("Opening help"),
            true,
            true,
        )]))
}

fn help() -> CommandDoc {
    CommandDoc::new(NAME, SECRET)
        .with_usage(SECRET)
        .with_details(SECRET)
        .with_aliases(vec![NAME.to_owned()])
}

fn section() -> HelpSection {
    let entry = HelpEntry::new(NAME, SECRET)
        .with_fact(NAME, SECRET)
        .with_text(SECRET)
        .with_insert(NAME);
    HelpSection::new(NAME, SECRET)
        .with_empty(SECRET)
        .with_entries(vec![entry])
}

const SECRET: &str = "correct-horse";
const NAME: &str = "main";

#[test]
fn every_text_somebody_wrote_is_redacted_and_the_names_are_not() {
    let written = serde_json::to_string(&told_everything()).unwrap();
    let state = redacted(told_everything(), |text| text.replace(SECRET, "[redacted]"));
    let told = serde_json::to_string(&state).unwrap();
    assert_eq!(told, written.replace(SECRET, "[redacted]"));
    assert_eq!(told.matches("[redacted]").count(), 21, "{told}");
}

#[test]
fn a_state_with_nothing_in_it_or_nothing_to_hide_is_told_as_it_is() {
    let kept = |text: &str| text.to_owned();
    assert_eq!(redacted(State::default(), kept), State::default());
    assert_eq!(redacted(told_everything(), kept), told_everything());
}

/// Whatever takes the secrets out sees each text once, and no name.
#[test]
fn a_name_that_a_secret_is_spelled_like_is_still_the_name() {
    let state = redacted(told_everything(), |text| {
        assert_ne!(text, NAME);
        String::new()
    });
    let agent = &state.agents.unwrap().list[0];
    assert_eq!((agent.id.as_str(), agent.label.as_str()), ("1", NAME));
    assert_eq!(agent.branch.as_deref(), Some(NAME));
}
