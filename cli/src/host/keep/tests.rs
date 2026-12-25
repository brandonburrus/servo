use std::path::Path;

use async_trait::async_trait;
use servo_agent_core::host::HostFiles;
use servo_agent_sdk::{
    Activity, AgentLoad, ChildSpec, CommittedPayload, Error, Event, EventStream, HistoryPage,
    Input, ModelInfo, Moment, QuestionId, Result, SessionDriver, SessionId, SessionOps, SessionRef,
    SessionSnapshot, Spawned, TurnId, TurnOutcome, Watched,
};

use super::*;

/// What a session that does nothing says of itself.
#[derive(Default)]
struct Told {
    busy: bool,
    ended: bool,
    title: Option<String>,
    agents: usize,
    surfaces: usize,
    closing: bool,
    waiting: Vec<Event>,
    /// Where it was asked to be watched from.
    asked: Vec<WatchFrom>,
}

#[derive(Default)]
struct Still(Mutex<Told>);

impl Still {
    fn set(&self, change: impl FnOnce(&mut Told)) {
        change(&mut self.0.lock().expect("one at a time"));
    }

    fn told<T>(&self, read: impl FnOnce(&Told) -> T) -> T {
        read(&self.0.lock().expect("one at a time"))
    }
}

fn id() -> SessionId {
    SessionId::new("01JR0000000000000000000HST")
}

fn refused<T>() -> Result<T> {
    Err(Error::Invalid("it does nothing".to_owned()))
}

#[async_trait]
impl SessionRef for Still {
    fn id(&self) -> SessionId {
        id()
    }

    fn depth(&self) -> u8 {
        0
    }

    fn title(&self) -> Option<String> {
        self.told(|told| told.title.clone())
    }

    fn activity(&self) -> Activity {
        self.told(|told| {
            Activity::default()
                .with_busy(told.busy)
                .with_ended(told.ended)
        })
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }
}

#[async_trait]
impl SessionOps for Still {
    fn agent_load(&self) -> AgentLoad {
        self.told(|told| AgentLoad::new(told.agents, 0))
    }

    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        refused()
    }
}

#[async_trait]
impl SessionDriver for Still {
    async fn ask(&self, _: &str) -> Result<String> {
        refused()
    }

    async fn send(&self, _: Input) -> Result<TurnId> {
        refused()
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        refused()
    }

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        self.set(|told| told.asked.push(from));
        let moment = Moment::new(HistoryPage::default(), 7)
            .with_waiting(self.told(|told| told.waiting.clone()));
        Ok(Watched::new(moment, Box::pin(futures::stream::empty())))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        refused()
    }

    async fn interrupt(&self) -> Result<()> {
        refused()
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        refused()
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        refused()
    }
}

fn record() -> HostRecord {
    HostRecord {
        session: id(),
        pid: std::process::id(),
        protocol: 1,
        version: "0.0.0".to_owned(),
        program: "/servo".into(),
        socket: "/socket".into(),
        cwd: "/work".into(),
        title: None,
        state: HostState::Idle,
        since: "2026-01-01T00:00:00.000Z".to_owned(),
        line: None,
        agents: 0,
        surfaces: 0,
        news: None,
    }
}

fn question() -> Event {
    Event::committed(
        3,
        "2026-01-01T00:00:00.000Z",
        CommittedPayload::QuestionRequested {
            question_id: QuestionId::new("q"),
            call_id: "call".into(),
            question: "Which one?".to_owned(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
        },
    )
}

fn read(home: &Path) -> HostRecord {
    let found = HostFiles::new(home).find(&id()).expect("it can be read");
    found.expect("a host holds it")
}

/// Let the keeper look at least twice, once at what it saw before and once at what is new.
async fn looks() {
    tokio::time::sleep(LOOK * 2 + LOOK / 2).await;
}

/// What the host knows beside its session.
fn beside<T>(session: &Arc<Still>, read: fn(&Told) -> T) -> impl Fn() -> T + use<T> {
    let session = Arc::clone(session);
    move || session.told(read)
}

#[tokio::test]
async fn the_file_says_what_the_session_does_now() {
    let home = tempfile::tempdir().expect("a home");
    let file = HostFiles::new(home.path()).publish(&record());
    let file: Kept = Arc::new(Mutex::new(Some(file.expect("it is published"))));
    let session = Arc::new(Still::default());
    let keeping = tokio::spawn(keep(
        Arc::clone(&file),
        record(),
        session.clone(),
        beside(&session, |told| told.surfaces),
        beside(&session, |told| told.closing),
    ));

    // Nothing changed, so it says since when it was so before.
    looks().await;
    assert_eq!(read(home.path()), record());

    session.set(|told| {
        told.busy = true;
        told.agents = 2;
        told.surfaces = 1;
        told.title = Some("Use hunter2".to_owned());
    });
    looks().await;
    let working = read(home.path());
    assert_eq!(working.state, HostState::Working);
    assert_eq!(working.agents, 2);
    assert_eq!(working.surfaces, 1);
    assert_eq!(working.title.as_deref(), Some("Use [redacted]"));
    assert_ne!(working.since, record().since);

    // Something else that changes does not make the state a new one.
    session.set(|told| told.agents = 0);
    looks().await;
    assert_eq!(read(home.path()).agents, 0);
    assert_eq!(read(home.path()).since, working.since);

    session.set(|told| told.waiting = vec![question()]);
    looks().await;
    assert_eq!(read(home.path()).state, HostState::NeedsYou);

    session.set(|told| {
        told.waiting.clear();
        told.busy = false;
    });
    looks().await;
    assert_eq!(read(home.path()).state, HostState::Idle);
    // Only what is new is read each time, however long the session is.
    assert_eq!(session.told(|told| told.asked[0]), WatchFrom::Newest(1));
    assert!(session.told(|told| {
        told.asked[1..]
            .iter()
            .all(|from| *from == WatchFrom::After(7))
    }));

    // A session that is being ended says that it has only once its hooks have run.
    session.set(|told| told.closing = true);
    looks().await;
    assert_eq!(read(home.path()).state, HostState::Ending);
    assert!(!keeping.is_finished());

    session.set(|told| told.ended = true);
    tokio::time::timeout(LOOK * 40, keeping)
        .await
        .expect("it ends with the session")
        .expect("it did not fall over");
    assert_eq!(read(home.path()).state, HostState::Ending);
}

/// The file goes while the session still has its lock, and must not come back: whoever
/// opens the session next would find a host that is gone.
#[tokio::test]
async fn a_file_that_was_removed_is_not_written_again() {
    let home = tempfile::tempdir().expect("a home");
    let file = HostFiles::new(home.path()).publish(&record());
    let file: Kept = Arc::new(Mutex::new(Some(file.expect("it is published"))));
    let session = Arc::new(Still::default());
    let keeping = tokio::spawn(keep(
        Arc::clone(&file),
        record(),
        session.clone(),
        beside(&session, |told| told.surfaces),
        beside(&session, |told| told.closing),
    ));
    let taken = file.lock().expect("one at a time").take();
    taken.expect("it is there").remove().expect("it goes");
    session.set(|told| told.busy = true);
    looks().await;
    session.set(|told| told.ended = true);
    keeping.await.expect("it did not fall over");
    assert_eq!(HostFiles::new(home.path()).find(&id()).expect("read"), None);
}
