use servo_agent_plugin_sdk::PermissionMode;

use super::*;

fn host(id: &str, waits: &[(&str, &str)]) -> HostRecord {
    let waits = waits
        .iter()
        .map(|(on, since)| SessionWait::new(SessionId::new(*on), *since));
    HostRecord {
        session: SessionId::new(id),
        pid: 1,
        protocol: 1,
        version: String::new(),
        program: "servo".into(),
        socket: "socket".into(),
        cwd: "/w".into(),
        title: None,
        state: HostState::Working,
        since: String::new(),
        line: None,
        agents: 0,
        surfaces: 0,
        attended: false,
        automation: false,
        no_messages: false,
        waits_for: waits.collect(),
        wants_browser: false,
        news: None,
    }
}

#[test]
fn a_ring_is_found_through_any_number_of_sessions_and_the_last_to_begin_gives_way() {
    let id = SessionId::new;
    let mut hosts = vec![
        host("A", &[("D", "1"), ("B", "1")]),
        host("B", &[("C", "3")]),
        host("C", &[]),
        host("D", &[]),
        host("E", &[("B", "1")]),
    ];
    assert_eq!(ring(&id("A"), &hosts), None);
    hosts[2] = host("C", &[("A", "2")]);
    let found = ring(&id("A"), &hosts).expect("they wait for each other");
    assert_eq!(found.len(), 3);
    assert!(is_last(&id("B"), &found));
    assert!(!is_last(&id("A"), &found) && !is_last(&id("C"), &found));
    // One that waits for a ring it isn't in closes none.
    assert_eq!(ring(&id("E"), &hosts), None);
    // Two that began at once go by their IDs.
    let pair = [host("A", &[("B", "1")]), host("B", &[("A", "1")])];
    let found = ring(&id("A"), &pair).expect("they wait for each other");
    assert!(is_last(&id("B"), &found) && !is_last(&id("A"), &found));
}

fn news(came: Came) -> News {
    News {
        from: SessionId::new("01K3TAXX"),
        short: "01K3TA".to_owned(),
        title: Some("Rate limiter".to_owned()),
        came,
    }
}

#[test]
fn a_turn_says_how_the_session_ended_and_never_has_a_reply_whose_limits_do_not_hold() {
    for (how, said) in [
        (SessionEnd::Finished, "Session 01K3TA finished."),
        (SessionEnd::Stopped, "Session 01K3TA was stopped."),
        (SessionEnd::Failed, "Session 01K3TA ended with an error."),
    ] {
        let came = Came::Ended(Box::new(SessionWaited::new(how, None)));
        let (text, trigger) = news(came).into_turn(None);
        assert_eq!(text, said);
        assert!(matches!(trigger, WakeTrigger::Session { how: told, .. } if told == how));
    }
    let limits = servo_agent_plugin_sdk::SessionLimits::new(PermissionMode::All, "/w");
    let reply = SessionReply::new("31 tests pass.", limits, None, 20);
    let came = Came::Ended(Box::new(SessionWaited::new(
        SessionEnd::Finished,
        Some(reply),
    )));
    let (text, _) = news(came).into_turn(None);
    assert!(text.contains("Its last reply is left out:"), "{text}");
    assert!(!text.contains("31 tests pass."), "{text}");
    let (text, _) = news(Came::TimeUp(Duration::from_secs(3600), true)).into_turn(None);
    assert!(
        text.starts_with("1h is up. Session 01K3TA waits for the user.\n"),
        "{text}"
    );
}
