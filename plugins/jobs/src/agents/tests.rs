use std::sync::Arc;

use super::*;
use crate::stubs::StubSession;

#[tokio::test]
async fn agents_are_listed_without_the_processes_beside_them() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let host = Host::for_session(session.as_ref());
    assert!(list(&host).is_empty());

    crate::manager::start(
        &host,
        &["echo".to_owned()],
        None,
        temp.path(),
        crate::manager::Asked::default(),
        10,
    )
    .await
    .unwrap();
    fake.put_agent("parser", AgentState::Running);
    let listed: Vec<_> = list(&host)
        .into_iter()
        .map(|(agent, state)| (agent.id, agent.label, state))
        .collect();
    assert_eq!(
        listed,
        [(
            "2".to_owned(),
            Some("parser".to_owned()),
            AgentState::Running
        )]
    );
}

#[test]
fn a_session_with_no_background_service_has_no_agents() {
    assert!(list(&Host::new(None, None, None)).is_empty());
}

#[tokio::test]
async fn stopping_leaves_an_ended_agent_as_it_is_and_knows_what_is_not_one() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let running = fake.put_agent("parser", AgentState::Running);
    let failed = fake.put_agent("docs", AgentState::Failed);
    let state = |stopped: Option<(AgentInfo, Vec<String>)>| stopped.map(|(info, _)| info.state);

    assert_eq!(
        state(stop(session.as_ref(), &running).await.unwrap()),
        Some(AgentState::Stopped)
    );
    assert_eq!(
        state(stop(session.as_ref(), &failed).await.unwrap()),
        Some(AgentState::Failed)
    );
    assert_eq!(state(stop(session.as_ref(), "9").await.unwrap()), None);
    assert!(stop(session.as_ref(), "broken").await.is_err());
}

#[tokio::test]
async fn only_an_agents_log_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let id = fake.put_agent("parser", AgentState::Finished);
    let session: Arc<dyn SessionOps> = session;
    let error = refuse_log(session.as_ref(), &id, "look elsewhere", "")
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Invalid: job 1 is an agent, which has a conversation and not a log; look elsewhere"
    );
    assert!(refuse_log(session.as_ref(), "2", "", "").await.is_ok());
    assert!(
        refuse_log(session.as_ref(), "broken", "", "")
            .await
            .is_err()
    );
}
