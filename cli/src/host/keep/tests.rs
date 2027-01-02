use std::path::Path;

use async_trait::async_trait;
use futures::channel::mpsc::UnboundedSender;
use servo_agent_core::host::{HostFiles, HostNews, NewsKind, Teller};
use servo_agent_plugin_sdk::{
    Activity, AgentLoad, AttentionKind, ChildSpec, CommittedPayload, Error, Escalation,
    HistoryPage, Input, ModelInfo, Moment, Notifications, QuestionId, Result, RunTells, RunTerms,
    SessionDriver, SessionId, SessionOps, SessionRef, SessionSnapshot, Spawned, Standing,
    TransientPayload, TurnId, TurnOutcome, Watched,
};

use super::super::notify::Notify;
use super::*;

/// What a session that does nothing says of itself.
#[derive(Default)]
struct Told {
    busy: bool,
    ended: bool,
    title: Option<String>,
    agents: usize,
    surfaces: usize,
    attended: bool,
    closing: bool,
    waiting: Vec<Event>,
    need: Option<OwnerNeed>,
    /// Whether something goes on beside the turn, such as a job.
    left: bool,
    /// Whoever listens to what happens in it.
    listening: Vec<UnboundedSender<StreamItem>>,
    /// Where it was asked to be watched from.
    asked: Vec<WatchFrom>,
    /// What the log has that nobody has read yet.
    logged: Vec<Event>,
    last: Option<Arc<TurnOutcome>>,
    /// What was kept of how its work ended.
    kept: Vec<Ended>,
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

    fn says(&self, what: TransientPayload) {
        self.has(Event::transient(what));
    }

    fn has(&self, event: Event) {
        let item = StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: None,
        };
        self.set(|told| {
            // Only the first watch is listened to, and the others are dropped.
            told.listening
                .retain(|listening| listening.unbounded_send(item.clone()).is_ok());
        });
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
                .with_last(told.last.clone())
        })
    }

    fn standing(&self) -> Standing {
        self.told(|told| Standing::default().with_empty(!told.busy && !told.left))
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
        let (says, events) = futures::channel::mpsc::unbounded();
        self.set(|told| {
            told.asked.push(from);
            told.listening.push(says);
        });
        let mut page = HistoryPage::default();
        self.set(|told| page.events = std::mem::take(&mut told.logged));
        let moment = Moment::new(page, 7).with_waiting(self.told(|told| told.waiting.clone()));
        Ok(Watched::new(moment, Box::pin(events)))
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
        attended: false,
        automation: false,
        no_messages: false,
        waits_for: Vec::new(),
        wants_browser: false,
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
            own_words: false,
            look: servo_agent_plugin_sdk::QuestionLook::default(),
            page: None,
            agent: None,
            steps: Vec::new(),
            later: false,
        },
    )
}

fn read(home: &Path) -> HostRecord {
    let found = HostFiles::new(home).find(&id()).expect("it can be read");
    found.expect("a host holds it")
}

/// Let the keeper look at `session` as it is now, and finish what it does then. Its looks are
/// counted, since a slow machine makes them take longer than [`LOOK`].
async fn looks(session: &Still) {
    let looked = || session.told(|told| told.asked.len());
    let before = looked();
    let done = async {
        // The first may have begun before the change, and the last only says that the one
        // before it is over.
        while looked() < before + 3 {
            tokio::time::sleep(LOOK / 10).await;
        }
    };
    tokio::time::timeout(LOOK * 80, done)
        .await
        .expect("it looks again");
}

/// What the host knows beside its session.
fn beside(session: &Arc<Still>) -> Beside {
    let [first, second, third, fourth, fifth] = [(); 5].map(|()| Arc::clone(session));
    Beside {
        surfaces: Box::new(move || first.told(|told| told.surfaces)),
        attended: Box::new(move || fifth.told(|told| told.attended)),
        closing: Box::new(move || second.told(|told| told.closing)),
        ended: Arc::new(move |ended| fourth.set(|told| told.kept.push(ended))),
        needs: Box::new(move || third.told(|told| told.need)),
        browser: BrowserLink::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_file_says_what_the_session_does_now() {
    let home = tempfile::tempdir().expect("a home");
    let file = HostFiles::new(home.path()).publish(&record());
    let file: Kept = Arc::new(Mutex::new(Some(file.expect("it is published"))));
    let session = Arc::new(Still::default());
    let keeping = tokio::spawn(keep(
        Arc::clone(&file),
        record(),
        session.clone(),
        beside(&session),
        Telling::new(None, Notifications::default(), home.path()),
    ));

    // Nothing changed, so it says since when it was so before.
    looks(&session).await;
    assert_eq!(read(home.path()), record());

    session.set(|told| {
        told.busy = true;
        told.agents = 2;
        told.surfaces = 1;
        told.attended = true;
        told.title = Some("Use hunter2".to_owned());
    });
    looks(&session).await;
    let working = read(home.path());
    assert_eq!(working.state, HostState::Working);
    assert_eq!(working.agents, 2);
    assert_eq!(working.surfaces, 1);
    assert!(working.attended);
    assert_eq!(working.title.as_deref(), Some("Use [redacted]"));
    assert_ne!(working.since, record().since);

    // Something else that changes does not make the state a new one.
    session.set(|told| told.agents = 0);
    looks(&session).await;
    assert_eq!(read(home.path()).agents, 0);
    assert_eq!(read(home.path()).since, working.since);

    session.set(|told| told.waiting = vec![question()]);
    looks(&session).await;
    assert_eq!(read(home.path()).state, HostState::NeedsYou);
    assert_eq!(read(home.path()).line.as_deref(), Some("Which one?"));

    // The keychain holds up the turn, and no question of the session's says so.
    session.set(|told| {
        told.waiting.clear();
        told.need = Some(OwnerNeed::Keychain);
    });
    looks(&session).await;
    assert_eq!(read(home.path()).state, HostState::NeedsYou);
    let line = read(home.path()).line;
    assert_eq!(line.as_deref(), Some("Unlock the OS keychain"));

    // An agent or a job goes on after the turn that started it.
    session.set(|told| (told.need, told.busy, told.left) = (None, false, true));
    looks(&session).await;
    assert_eq!(read(home.path()).state, HostState::Working);

    session.set(|told| told.left = false);
    looks(&session).await;
    assert_eq!(read(home.path()).state, HostState::Idle);
    assert_eq!(read(home.path()).line, None);
    // Only what is new is read each time, however long the session is.
    assert_eq!(session.told(|told| told.asked[0]), WatchFrom::Newest(1));
    assert!(session.told(|told| {
        told.asked[1..]
            .iter()
            .all(|from| *from == WatchFrom::After(7))
    }));

    // A session that is being ended says that it has only once its hooks have run.
    session.set(|told| told.closing = true);
    looks(&session).await;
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
        beside(&session),
        Telling::new(None, Notifications::default(), home.path()),
    ));
    let taken = file.lock().expect("one at a time").take();
    taken.expect("it is there").remove().expect("it goes");
    session.set(|told| told.busy = true);
    looks(&session).await;
    session.set(|told| told.ended = true);
    keeping.await.expect("it did not fall over");
    assert_eq!(HostFiles::new(home.path()).find(&id()).expect("read"), None);
}

/// Writes down what would be shown.
#[derive(Default)]
struct Shown(Mutex<Vec<String>>);

impl Shown {
    fn all(&self) -> Vec<String> {
        self.0.lock().expect("one at a time").clone()
    }
}

#[async_trait]
impl Notify for Shown {
    async fn notify(&self, title: &str, line: &str) {
        let shown = format!("{title}: {line}");
        self.0.lock().expect("one at a time").push(shown);
    }
}

fn attention(kind: AttentionKind, line: &str) -> TransientPayload {
    TransientPayload::Attention {
        kind,
        line: line.to_owned(),
        work_ms: Some(1),
        agents: None,
    }
}

/// A session that is kept for as long as this is, with what its owner was shown.
struct Keeping {
    home: tempfile::TempDir,
    session: Arc<Still>,
    shown: Arc<Shown>,
    keeping: tokio::task::JoinHandle<()>,
}

impl Keeping {
    async fn start() -> Self {
        Self::telling(Notifications::default()).await
    }

    /// One whose owner wants to be told `of` these.
    async fn telling(of: Notifications) -> Self {
        let home = tempfile::tempdir().expect("a home");
        let file = HostFiles::new(home.path()).publish(&record());
        let file: Kept = Arc::new(Mutex::new(Some(file.expect("it is published"))));
        let session = Arc::new(Still::default());
        session.set(|told| told.title = Some("Use hunter2".to_owned()));
        let shown = Arc::new(Shown::default());
        let notify: Arc<dyn Notify> = shown.clone();
        let keeping = tokio::spawn(keep(
            file,
            record(),
            session.clone(),
            beside(&session),
            Telling::new(Some(notify), of, home.path()),
        ));
        looks(&session).await;
        Self {
            home,
            session,
            shown,
            keeping,
        }
    }

    fn news(&self) -> Option<HostNews> {
        read(self.home.path()).news
    }

    /// Wait for the record to say what `done` looks for. It is written to a disk that may
    /// be busy, so how many looks that takes is not known.
    async fn until_news(&self, done: impl Fn(Option<&HostNews>) -> bool) -> Option<HostNews> {
        let written = async {
            loop {
                let news = self.news();
                if done(news.as_ref()) {
                    return news;
                }
                looks(&self.session).await;
            }
        };
        tokio::time::timeout(LOOK * 80, written)
            .await
            .expect("the record says it in the end")
    }

    /// Wait for the record to say `line`.
    async fn until_line(&self, line: &str) {
        let written = async {
            while read(self.home.path()).line.as_deref() != Some(line) {
                tokio::time::sleep(LOOK / 10).await;
            }
        };
        tokio::time::timeout(LOOK * 80, written)
            .await
            .expect("the record says it in the end");
    }
}

#[tokio::test]
async fn the_owner_is_told_of_a_session_that_no_surface_shows() {
    let kept = Keeping::start().await;
    kept.session
        .says(attention(AttentionKind::NeedsYou, "Needs you: question"));
    let news = kept.until_news(|news| news.is_some()).await;
    let news = news.expect("another terminal finds it");
    assert_eq!(kept.shown.all(), ["Use [redacted]: Needs you: question"]);
    assert_eq!(news.kind, NewsKind::NeedsYou);
    assert_eq!(news.line, "Needs you: question");
    assert_ne!(news.at, record().since);

    // Work that was over at once is nothing to tell, and what was told stays as it was.
    kept.session
        .says(attention(AttentionKind::Finished, "Finished in 0s"));
    looks(&kept.session).await;
    assert_eq!(kept.shown.all().len(), 1);
    assert_eq!(kept.news(), Some(news));

    // Whoever attaches has seen it.
    kept.session.set(|told| {
        told.surfaces = 1;
        told.attended = true;
    });
    assert_eq!(kept.until_news(|news| news.is_none()).await, None);
}

#[tokio::test]
async fn an_owner_who_has_the_session_open_is_told_nothing() {
    let kept = Keeping::start().await;
    kept.session.set(|told| {
        told.surfaces = 1;
        told.attended = true;
    });
    kept.session
        .says(attention(AttentionKind::Error, "Stopped: error"));
    looks(&kept.session).await;
    kept.session.set(|told| {
        told.surfaces = 0;
        told.attended = false;
    });
    looks(&kept.session).await;
    assert_eq!(kept.shown.all(), [""; 0]);
    assert_eq!(kept.news(), None);
}

/// A surface behind other windows shows a notification itself, and an app reads what for.
#[tokio::test]
async fn the_file_has_the_news_of_a_session_that_is_open_and_not_in_view() {
    let kept = Keeping::start().await;
    kept.session.set(|told| told.surfaces = 1);
    kept.session
        .says(attention(AttentionKind::Error, "Stopped: error"));
    let news = kept.until_news(|news| news.is_some()).await;
    assert_eq!(news.expect("an app finds it").line, "Stopped: error");
    kept.session.set(|told| told.attended = true);
    assert_eq!(kept.until_news(|news| news.is_none()).await, None);
    assert_eq!(kept.shown.all(), [""; 0]);
}

#[tokio::test]
async fn a_host_shows_nothing_while_an_app_tells_the_owner() {
    let kept = Keeping::start().await;
    let teller = Teller::begin(kept.home.path()).expect("an app is there");
    kept.session
        .says(attention(AttentionKind::NeedsYou, "Needs you: question"));
    let news = kept.until_news(|news| news.is_some()).await;
    assert_eq!(news.expect("the app finds it").kind, NewsKind::NeedsYou);
    kept.session.set(|told| told.ended = true);
    // What it began to show is waited for.
    kept.keeping.await.expect("it did not fall over");
    drop(teller);
    assert_eq!(kept.shown.all(), [""; 0]);
}

#[tokio::test]
async fn an_owner_is_told_only_of_what_they_chose() {
    let chosen = Notifications::default()
        .with_error(false)
        .with_min_work_s(0);
    let kept = Keeping::telling(chosen).await;
    kept.session
        .says(attention(AttentionKind::Error, "Stopped: error"));
    looks(&kept.session).await;
    assert_eq!(kept.shown.all(), [""; 0]);
    assert_eq!(kept.news(), None);
    kept.session
        .says(attention(AttentionKind::Finished, "Finished in 0s"));
    looks(&kept.session).await;
    assert_eq!(kept.shown.all(), ["Use [redacted]: Finished in 0s"]);
}

/// An automation can go on in a session of the owner's, whose own turns are told as before.
#[tokio::test]
async fn a_run_that_began_with_a_message_is_told_as_its_automation_says() {
    let kept = Keeping::telling(Notifications::default().with_min_work_s(0)).await;
    let session = &kept.session;
    let message = || {
        logged(CommittedPayload::UserMessage {
            keyed: Vec::new(),
            msg_id: "msg".into(),
            content: Vec::new(),
            steered: false,
            queue_id: None,
            typed: None,
            drafted: false,
        })
    };
    let run = |tells| {
        let terms = RunTerms::default().with_tells(Some(tells));
        session.has(logged(CommittedPayload::RunStarted { terms }));
        session.has(message());
    };
    let ended = || {
        session.has(logged(CommittedPayload::RunEnded {
            turn_id: None,
            reason: TurnReason::Completed,
            stopped_by: None,
            result: None,
        }));
    };
    run(RunTells::Never);
    session.says(attention(AttentionKind::Error, "Stopped: error"));
    ended();
    session.says(attention(AttentionKind::Finished, "Finished in 1s"));
    looks(session).await;
    assert_eq!(kept.shown.all(), [""; 0]);

    session.has(message());
    session.says(attention(AttentionKind::Finished, "Finished in 2s"));
    looks(session).await;
    assert_eq!(kept.shown.all(), ["Use [redacted]: Finished in 2s"]);
}

/// Its process ends right after it, and would take along what waits for its turn.
#[tokio::test]
async fn what_a_session_ends_with_is_told_before_its_process_ends() {
    let kept = Keeping::start().await;
    kept.session
        .says(attention(AttentionKind::NeedsYou, "Needs you: permission"));
    looks(&kept.session).await;
    kept.session
        .says(attention(AttentionKind::Error, "Stopped: error"));
    kept.session.set(|told| told.ended = true);
    tokio::time::timeout(LOOK * 8, kept.keeping)
        .await
        .expect("it does not wait until the next one may be shown")
        .expect("it did not fall over");
    assert_eq!(
        kept.shown.all(),
        [
            "Use [redacted]: Needs you: permission",
            "Use [redacted]: Stopped: error"
        ]
    );
}

#[test]
fn a_question_is_one_line_in_the_file() {
    let asked = |rerun| {
        let payload = CommittedPayload::PermissionRequested {
            permission_id: "perm_1".into(),
            call_id: None,
            line: "git push origin main".to_owned(),
            items: Vec::new(),
            unreadable: None,
            rerun,
            agent: None,
            shell: None,
            view: None,
        };
        asks(&Event::committed(3, "2026-01-01T00:00:00.000Z", payload))
    };
    assert_eq!(asked(false).as_deref(), Some("Run `git push origin main`?"));
    assert_eq!(
        asked(true).as_deref(),
        Some("Run `git push origin main` again?")
    );
    let escalation = CommittedPayload::ApprovalRequested {
        approval_id: "apr_1".into(),
        call_id: "call_1".into(),
        detail: Escalation::new(Some(1), Vec::new(), None),
    };
    let escalation = Event::committed(3, "2026-01-01T00:00:00.000Z", escalation);
    assert_eq!(
        asks(&escalation).as_deref(),
        Some("Run a command again with more access?")
    );
    let port = CommittedPayload::GrantRequested {
        grant_id: "grant_1".into(),
        call_id: None,
        request: servo_agent_plugin_sdk::GrantRequest::listen(vec![5173], "npm run dev"),
        agent: None,
    };
    assert_eq!(
        asks(&Event::committed(3, "2026-01-01T00:00:00.000Z", port)).as_deref(),
        Some("Let this job listen on port 5173?")
    );
}

fn logged(payload: CommittedPayload) -> Event {
    Event::committed(8, "2026-01-01T00:00:00.000Z", payload)
}

fn started(call: &str, description: &str) -> Event {
    logged(CommittedPayload::ToolStarted {
        allowed: None,
        call_id: call.into(),
        description: description.to_owned(),
        command: "make".to_owned(),
        timeout_s: 1,
        shell: None,
    })
}

fn turn(reason: TurnReason, text: &str) -> Option<Arc<TurnOutcome>> {
    Some(Arc::new(TurnOutcome::new("turn".into(), reason, text)))
}

#[tokio::test]
async fn the_file_says_in_words_what_the_session_does() {
    let kept = Keeping::start().await;
    kept.session.set(|told| {
        told.busy = true;
        told.logged = vec![started("a", "Building with hunter2")];
    });
    kept.until_line("Building with [redacted]").await;

    kept.session.set(|told| {
        told.busy = false;
        told.logged = vec![logged(CommittedPayload::TurnFinished {
            turn_id: "turn".into(),
            reason: TurnReason::Completed,
            stopped_by: None,
        })];
        told.last = turn(TurnReason::Completed, "\n## Built the docs\n\nMore of it.");
    });
    kept.until_line("Built the docs").await;
}

#[tokio::test]
async fn words_that_change_while_it_works_are_written_once_a_second() {
    let kept = Keeping::start().await;
    // From before the first words are written, so a slow machine only makes it longer.
    let began = Instant::now();
    kept.session.set(|told| {
        told.busy = true;
        told.logged = vec![started("a", "First")];
    });
    kept.until_line("First").await;
    kept.session
        .set(|told| told.logged = vec![started("b", "Second")]);
    kept.until_line("Second").await;
    assert!(began.elapsed() >= WORDS_APART, "{:?}", began.elapsed());
}

#[tokio::test]
async fn how_work_ended_is_kept_only_while_nobody_is_there() {
    let kept = Keeping::start().await;
    let ends = |told: &mut Told| {
        told.logged = vec![logged(CommittedPayload::ModelError {
            req_id: "req".into(),
            error_kind: servo_agent_plugin_sdk::ErrorKind::new("other"),
            status: None,
            message: "The provider refused hunter2".to_owned(),
        })];
        told.last = turn(TurnReason::Error, "");
    };
    kept.session.set(ends);
    kept.session
        .says(attention(AttentionKind::Error, "Stopped: error"));
    looks(&kept.session).await;
    let all = kept.session.told(|told| told.kept.clone());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].kind, AttentionKind::Error);
    assert_eq!(all[0].line, "The provider refused [redacted]");

    kept.session.set(|told| told.surfaces = 1);
    kept.session
        .says(attention(AttentionKind::Finished, "Finished in 1m"));
    looks(&kept.session).await;
    kept.session.set(|told| told.surfaces = 0);
    looks(&kept.session).await;
    assert_eq!(kept.session.told(|told| told.kept.len()), 1);
}
