use servo_agent_plugin_sdk::protocol::rpc::{Now, RunState};

use super::*;

fn row(id: &str, state: RunState) -> (SessionId, RunningRow) {
    let now = Now::new(state, "2026-12-24T16:20:11Z");
    let id = SessionId::from(id);
    let row = RunningRow::new(id.clone(), "/work".into(), Some("a task".to_owned()), now);
    (id, row)
}

#[test]
fn only_what_is_different_is_told() {
    let before = Rows::from([
        row("stays", RunState::Idle),
        row("works", RunState::Idle),
        row("goes", RunState::Idle),
    ]);
    assert_eq!(change(&before, before.clone()), None);
    let now = Rows::from([
        row("stays", RunState::Idle),
        row("works", RunState::Working),
        row("comes", RunState::Idle),
    ]);
    let change = change(&before, now).expect("three are different");
    let changed: Vec<&str> = change.changed.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(changed, ["comes", "works"]);
    assert_eq!(change.removed, [SessionId::from("goes")]);
}

#[test]
fn a_page_goes_on_after_the_last_session_of_the_one_before() {
    crate::tests::in_throwaway_home(
        "rpc::listing::tests::a_page_goes_on_after_the_last_session_of_the_one_before",
        &[],
        |root| {
            let home = root.join("home/.servo");
            let project = root.join("project");
            for id in ["01JR0000000000000000000001", "01JR0000000000000000000002"] {
                crate::tests::store_session(root, id, &project.to_string_lossy());
            }
            let index = SessionIndex::default();
            let first = ListSessions::default().with_limit(Some(1));
            let one = page(&home, &index, &first).expect("a page");
            assert!(one.more);
            let after = Some(one.sessions[0].meta.id.clone());
            let next = first.clone().with_after(after.clone());
            let two = page(&home, &index, &next).expect("a page");
            assert!(!two.more);
            assert_ne!(Some(&two.sessions[0].meta.id), after.as_ref());

            let elsewhere = first.clone().with_cwd(Some(root.to_path_buf()));
            let none = page(&home, &index, &elsewhere).expect("a page");
            assert_eq!(none, SessionList::default());
            let gone = first.with_after(Some(SessionId::from("gone")));
            assert!(page(&home, &index, &gone).is_err());
        },
    );
}
