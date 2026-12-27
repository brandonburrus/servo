use super::*;

/// What goes with `sessions` and nothing else.
fn all_of(sessions: &[&SessionId]) -> Going {
    Going {
        sessions: sessions.iter().map(|id| (*id).clone()).collect(),
        ..Going::default()
    }
}

pub(super) fn listed(home: &Home) -> Vec<SessionId> {
    let mut listed: Vec<_> = home
        .store
        .list(None)
        .expect("a listing")
        .entries
        .into_iter()
        .map(|meta| meta.id)
        .collect();
    listed.sort();
    listed
}

#[test]
fn what_a_session_holds_is_told_with_its_agents() {
    let home = Home::new();
    let top = home.session(3);
    let agent = home.agent(2, &top);
    goes_on(&home, &agent, home.now - DAY);
    let held = contents(&home.store, &top).expect("read");
    assert_eq!(held.sessions, [top.clone(), agent.clone()]);
    assert_eq!(held.title.as_deref(), Some("fix it"));
    // What an agent was told is no message of the person.
    assert_eq!(
        (held.messages, held.prompts),
        (1, vec!["fix it".to_owned()])
    );
    assert_eq!(held.folders, [PathBuf::from("/work")]);
    assert_eq!(held.last_used, rfc3339_millis(home.now - DAY));
    assert!(held.bytes > 300 * 1024, "{}", held.bytes);
    assert!(!held.kept && !held.unreadable);

    keep(&home.store, &top, true).expect("kept");
    fs::write(home.dir(&agent).join(EVENTS_FILE), "{\n{\n").expect("broken");
    assert!(contents(&home.store, &top).expect("read").kept);
    assert!(matches!(
        contents(&home.store, &SessionId::new("01NONE")),
        Err(TrimRefusal::Store(StoreError::NotFound(_)))
    ));
}

#[test]
fn an_agent_does_not_go_by_itself() {
    let home = Home::new();
    let parent = home.session(3);
    let agent = home.agent(2, &parent);
    let refused = contents(&home.store, &agent).expect_err("it is an agent's");
    assert!(matches!(refused, TrimRefusal::Agent { top, .. } if top == parent));
}

/// From the moment it is written down, whatever comes after that.
#[test]
fn what_is_written_down_is_not_there_any_more() {
    let home = Home::new();
    let top = home.session(3);
    let agent = home.agent(2, &top);
    let other = home.session(1);
    assert!(
        Deleting::resume(&home.store).expect("read").is_none(),
        "nothing was cut short"
    );
    let going = all_of(&[&top, &agent]);
    Deleting::begin(&home.store)
        .expect("nobody else is at it")
        .write_down(&going)
        .expect("written");

    assert_eq!(listed(&home), std::slice::from_ref(&other));
    let gone = |found: Result<SessionId, StoreError>| matches!(found, Err(StoreError::NotFound(_)));
    for id in [&top, &agent] {
        assert!(home.dir(id).exists());
        assert!(gone(home.store.resolve(id.as_str())));
        let opened = home.store.lock_only(id);
        assert!(gone(opened.map(|_| id.clone())), "it can still be opened");
    }

    // Whoever starts next goes on from there.
    let deleting = Deleting::resume(&home.store).expect("read");
    let deleting = deleting.expect("it was cut short");
    assert!(
        Deleting::resume(&home.store).expect("read").is_none(),
        "one at a time"
    );
    assert_eq!(
        deleting.unfinished().expect("read"),
        std::slice::from_ref(&going)
    );
    for id in &going.sessions {
        deleting.take_out(id).expect("gone");
        deleting.take_out(id).expect("gone already");
        assert!(!home.dir(id).exists());
    }
    deleting.done(&going).expect("done");
    assert!(deleting.unfinished().expect("read").is_empty());
    assert_eq!(listed(&home), [other]);
}

#[test]
fn a_session_that_is_open_is_not_taken_out() {
    let home = Home::new();
    let id = home.session(1);
    let open = home.store.lock_only(&id).expect("open");
    let deleting = Deleting::begin(&home.store).expect("nobody else is at it");
    let refused = deleting.take_out(&id).expect_err("it is open");
    assert!(matches!(refused, StoreError::SessionLocked { .. }));
    assert!(home.dir(&id).exists());
    drop(open);
}
