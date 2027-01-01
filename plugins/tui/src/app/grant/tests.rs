use crossterm::event::KeyCode;
use servo_agent_plugin_sdk::{
    ApprovalBy, AskingAgent, CommittedPayload, GrantDecision, GrantId, GrantRequest, StreamItem,
};

use crate::app::permission::tests::{app, drawn, event, press};
use crate::app::{Action, App, Front};

fn grant_event(id: &str, ports: Vec<u16>, command: &str, agent: Option<AskingAgent>) -> StreamItem {
    event(CommittedPayload::GrantRequested {
        grant_id: GrantId::from(id),
        call_id: None,
        request: GrantRequest::listen(ports, command),
        agent,
    })
}

fn resolved(id: &str, decision: GrantDecision) -> StreamItem {
    event(CommittedPayload::GrantResolved {
        grant_id: GrantId::from(id),
        decision,
        by: ApprovalBy::User,
    })
}

fn pick(app: &App) -> usize {
    app.grants.front().expect("a grant box").pick
}

#[test]
fn a_grant_request_opens_on_no_with_its_command_and_fixed_choices() {
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));

    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("Let this job listen on port 5173?"),
        "{screen}"
    );
    assert!(screen.contains("npm run dev"), "{screen}");
    assert!(screen.contains("│ No"), "{screen}");
    for choice in [
        "Yes, once",
        "Yes, for this session",
        "Yes, always in this project",
    ] {
        assert!(screen.contains(choice), "{choice}: {screen}");
    }
    assert_eq!(pick(&app), 0);
    assert!(screen.contains("↑↓ Move"), "{screen}");
    assert!(screen.contains("Enter Choose"), "{screen}");
    assert!(screen.contains("Esc Decline"), "{screen}");
}

#[test]
fn a_selection_taken_with_enter_emits_its_grant_decision() {
    for (moves, decision) in [
        (0, GrantDecision::Deny),
        (1, GrantDecision::Once),
        (2, GrantDecision::Session),
        (3, GrantDecision::Project),
    ] {
        let mut app = app();
        app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));
        drawn(&mut app, 80, 24);
        app.stands();
        for _ in 0..moves {
            assert_eq!(press(&mut app, KeyCode::Down), Action::None);
        }
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            Action::ResolveGrant(GrantId::from("grant_1"), decision)
        );
        assert!(app.grants.is_empty());
    }
}

#[test]
fn the_grant_selection_wraps_at_both_ends() {
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));
    drawn(&mut app, 80, 24);
    app.stands();

    press(&mut app, KeyCode::Up);
    assert_eq!(pick(&app), 3, "up from No wraps to the project choice");
    press(&mut app, KeyCode::Down);
    assert_eq!(pick(&app), 0, "down from the last wraps to No");
}

#[test]
fn escape_denies_the_grant_at_once() {
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));

    assert_eq!(
        press(&mut app, KeyCode::Esc),
        Action::ResolveGrant(GrantId::from("grant_1"), GrantDecision::Deny)
    );
    assert!(app.grants.is_empty());
}

#[test]
fn the_grant_box_moves_only_after_it_was_seen_and_chooses_only_once_settled() {
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));

    press(&mut app, KeyCode::Down);
    assert_eq!(pick(&app), 0, "not drawn yet");

    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::Down);
    assert_eq!(pick(&app), 1, "seen, so an arrow moves it");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "not settled yet"
    );
    assert_eq!(app.grants.len(), 1);

    app.stands();
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::ResolveGrant(GrantId::from("grant_1"), GrantDecision::Once)
    );
    assert!(app.grants.is_empty());
}

#[test]
fn a_resolved_grant_leaves_any_request_it_was_not_in_front_of() {
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));
    app.apply(grant_event("grant_2", vec![3000], "vite", None));

    app.apply(resolved("grant_2", GrantDecision::Once));
    assert_eq!(app.grants.len(), 1);
    assert_eq!(
        app.grants.front().expect("a box").id,
        GrantId::from("grant_1")
    );
}

#[test]
fn a_resolved_front_grant_removes_it_and_gives_the_next_a_new_start() {
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));
    app.apply(grant_event("grant_2", vec![3000], "vite", None));
    drawn(&mut app, 80, 24);
    app.stands();

    app.apply(resolved("grant_1", GrantDecision::Deny));
    assert_eq!(app.grants.len(), 1);
    assert_eq!(
        app.grants.front().expect("a box").id,
        GrantId::from("grant_2")
    );
    assert!(!app.grants.front().expect("a box").standing.settled());
}

#[test]
fn a_grant_request_is_in_front_of_permission_and_owner_questions() {
    let mut app = app();
    app.apply(crate::app::permission::tests::Asking::push().event());
    app.apply(grant_event("grant_1", vec![5173], "npm run dev", None));
    assert_eq!(app.front(), Front::Grant);

    app.apply(resolved("grant_1", GrantDecision::Deny));
    assert_eq!(app.front(), Front::Permission);
}

#[test]
fn a_hostile_command_and_agent_label_are_drawn_safely() {
    let command = "npm run\u{1b}[2J\u{202e}\u{7}\tdev";
    let agent = AskingAgent::new("2", "tidy\u{1b}]0;t\u{7}\u{2066}");
    let mut app = app();
    app.apply(grant_event("grant_1", vec![5173], command, Some(agent)));

    let screen = drawn(&mut app, 100, 24);
    assert!(
        screen.contains("Let this job listen on port 5173?"),
        "{screen}"
    );
    assert!(screen.contains("npm run dev"), "{screen}");
    assert!(screen.contains("Agent: tidy"), "{screen}");
    assert!(
        !screen.contains(['\u{1b}', '\u{202e}', '\u{7}', '\u{2066}']),
        "{screen:?}"
    );
}
