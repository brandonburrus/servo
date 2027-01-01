use std::fs;
use std::path::Path;

use servo_agent_plugin_sdk::{AgentState, SessionOps};

use super::*;
use crate::stubs::StubSession;

async fn start(session: &Arc<StubSession>, name: Option<&str>, cwd: &Path) -> String {
    let host = Host::for_session(session.as_ref() as &dyn SessionOps);
    let argv = ["serve".to_owned(), "--key=secret".to_owned()];
    let asked = manager::Asked::default();
    let job = manager::start(&host, &argv, name, cwd, asked, 1 << 20).await;
    job.unwrap().id
}

fn handle(session: &Arc<StubSession>) -> Arc<dyn SessionHandle> {
    Arc::clone(session) as Arc<dyn SessionHandle>
}

#[tokio::test]
async fn the_list_has_commands_and_no_agents_and_no_secret() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    fake.put_agent("parser", AgentState::Running);
    let first = start(&session, Some("the secret server"), temp.path()).await;
    let second = start(&session, None, temp.path()).await;
    App.stop(handle(&session), StopJob::new(&second))
        .await
        .unwrap();

    let jobs = App.list(handle(&session)).await.unwrap().jobs;
    let said: Vec<_> = jobs
        .iter()
        .map(|job| (&job.id, job.name.as_deref(), &*job.command, job.state))
        .collect();
    let line = "serve --key=[redacted]";
    assert_eq!(
        said,
        [
            (
                &first,
                Some("the [redacted] server"),
                line,
                JobState::Running
            ),
            (&second, None, line, JobState::Stopped),
        ]
    );
}

#[tokio::test]
async fn a_log_comes_from_its_end_and_says_when_there_is_more() {
    let temp = tempfile::tempdir().unwrap();
    let (session, _) = StubSession::new(temp.path());
    let id = start(&session, None, temp.path()).await;
    let log = |lines| App.log(handle(&session), ReadJobLog::new(&id).with_lines(lines));
    let whole = log(None).await.unwrap();
    assert_eq!((&*whole.text, whole.more), ("hello\n[redacted]\n", false));
    let last = log(Some(1)).await.unwrap();
    assert_eq!((&*last.text, last.more), ("[redacted]\n", true));

    // One line that is longer than what is sent.
    let path = session.dir.join("jobs").join(format!("{id}.log"));
    fs::write(&path, vec![b'x'; 300 * 1024]).unwrap();
    let long = log(None).await.unwrap();
    assert_eq!((long.text.len(), long.more), (256 * 1024, true));

    fs::remove_file(&path).unwrap();
    assert_eq!(log(None).await.unwrap(), JobLog::default());
}

#[tokio::test]
async fn an_agent_and_an_unknown_job_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let agent = fake.put_agent("parser", AgentState::Running);
    let refused = App.stop(handle(&session), StopJob::new(&agent)).await;
    assert!(refused.unwrap_err().message.contains("is an agent"));
    for id in [agent, "9".to_owned()] {
        let unread = App.log(handle(&session), ReadJobLog::new(id)).await;
        assert!(
            unread
                .unwrap_err()
                .message
                .contains("unknown background job")
        );
    }
    let unknown = App.stop(handle(&session), StopJob::new("9")).await;
    assert!(unknown.is_err());
}

#[test]
fn how_a_job_ended_is_one_word() {
    let mut record: Record = serde_json::from_str(r#"{"id":"1","status":"exited"}"#).unwrap();
    assert_eq!(state(&record), JobState::Failed);
    record.exit_code = Some(0);
    assert_eq!(state(&record), JobState::Finished);
    record.unverified = Some("nobody knows".to_owned());
    assert_eq!(state(&record), JobState::Unknown);
    let info = info(&record, &|text: &str| text.to_owned());
    assert_eq!(info.reason.as_deref(), Some("nobody knows"));
}
