//! One session that asks another, over the other's socket or from its log.

use std::pin::Pin;
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::protocol::connection::{PROTOCOL, ReadLimits};
use servo_agent_plugin_sdk::testing::FakeManager;
use servo_agent_plugin_sdk::{Command, CommandIo, Invocation, OwnChoice, SessionOps};

use super::*;
use crate::config::{SessionMessageMode, SessionMessages};
use crate::connection::Server;
use crate::host::{HostFile, HostFiles, HostRecord, HostState};
use crate::store::{NewSession, SessionStore};

const QUESTION: &str = "Why Redis?";

/// What a command printed.
#[derive(Clone, Debug, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("no test poisons the lock").clone()).expect("text")
    }
}

impl tokio::io::AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.0
            .lock()
            .expect("no test poisons the lock")
            .extend(bytes);
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// What serves models in every session of one home.
#[derive(Clone, Debug)]
struct Owner {
    home: PathBuf,
    model: Arc<Model>,
    messages: SessionMessages,
    there: Option<ReadLimits>,
}

impl crate::session::Providers for Owner {
    fn resolve(&self, _spec: &str) -> Result<crate::session::ResolvedProvider> {
        Err(Error::Invalid("nothing is switched here".to_owned()))
    }

    fn own_model(&self, choice: &OwnChoice) -> Result<crate::own_model::OwnServed> {
        assert_eq!(*choice, OwnChoice::Named("test/alpha".to_owned()));
        let choice = crate::session::ModelChoice {
            provider: "test".to_owned(),
            model: "alpha".to_owned(),
            api: "chat_completions".to_owned(),
        };
        Ok(crate::own_model::OwnServed {
            served: (
                Arc::clone(&self.model) as Arc<dyn Provider>,
                choice,
                crate::config::ReasoningProfile::default(),
            ),
            price: None,
            structured: false,
            home: None,
        })
    }

    fn home(&self) -> Option<PathBuf> {
        Some(self.home.clone())
    }

    fn session_messages(&self) -> SessionMessages {
        self.messages
    }

    fn read_limits_in(&self, _folder: &Path) -> Option<ReadLimits> {
        self.there.clone()
    }
}

/// A Servo home with a folder that its sessions work in.
struct Home {
    dir: tempfile::TempDir,
    messages: SessionMessages,
    there: Option<ReadLimits>,
}

/// A stored session at work.
struct Stored {
    handle: Arc<dyn SessionHandle>,
    ops: Arc<dyn SessionOps>,
    closer: crate::actor::Closer,
    fanout: Arc<Fanout>,
    id: servo_agent_plugin_sdk::SessionId,
}

impl Home {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("a home"),
            messages: SessionMessages::default(),
            there: Some(ReadLimits::default()),
        }
    }

    fn store(&self) -> SessionStore {
        SessionStore::new(self.dir.path())
    }

    fn work(&self) -> PathBuf {
        let work = self.dir.path().join("work");
        std::fs::create_dir_all(&work).expect("a folder");
        work.canonicalize().expect("it is there")
    }

    fn open(&self, model: &Arc<Model>) -> Stored {
        let work = self.work();
        let new = NewSession {
            cwd: work.display().to_string(),
            model: "alpha".to_owned(),
            provider: "test".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.0.0".to_owned(),
        };
        let open = Arc::new(self.store().create(new).expect("a stored session"));
        let id = open.meta().id.clone();
        // The host keeps it, not the session.
        open.write(prompt().text().as_bytes())
            .expect("its prompt is kept");
        let mut set = settings(&work);
        set.session_id = id.clone();
        set.session_dir = Some(open.dir().to_path_buf());
        set.blobs = Some(Arc::clone(&open) as Arc<dyn BlobStore>);
        set.providers = Some(Arc::new(Owner {
            home: self.dir.path().to_path_buf(),
            model: Arc::clone(model),
            messages: self.messages,
            there: self.there.clone(),
        }));
        let fanout = Fanout::new(
            open.append_only(),
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            Vec::new(),
        );
        let mut session = opened(model, set, &fanout, &work);
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);
        let hosting = Hosting::new(id.clone(), 0, &work)
            .with_dir(open.dir())
            .with_context(shared);
        hosting.set_read_denied(Vec::new());
        let ops = CurrentSession::handle(
            hosting,
            Arc::new(NoChildren),
            session.emitter().clone(),
            Children::new(),
        );
        let hosted = Arc::clone(&ops);
        let started = crate::actor::start(session, hosted, Children::new(), Arc::clone(&fanout));
        Stored {
            handle: started.session,
            ops,
            closer: started.closer,
            fanout,
            id,
        }
    }

    /// A session that asks, once its owner has written to it: `model` says something first.
    async fn asker(&self, model: &Arc<Model>) -> Stored {
        let here = self.open(model);
        here.handle
            .ask("look into the store")
            .await
            .expect("a turn");
        here
    }

    /// Answer for `stored` at a socket of this home, and say so in its host file.
    fn host(&self, stored: &Stored) -> HostFile {
        let sessions =
            Arc::new(FakeManager::new(crate::fold)) as Arc<dyn servo_agent_plugin_sdk::Sessions>;
        let server = Server::new(
            Arc::clone(&stored.handle),
            servo_agent_plugin_sdk::FrontendHost::new(sessions),
            "1.2.3",
        );
        let home = Some(self.dir.path().as_os_str());
        let socket = crate::socket::socket_dir_from(home, None).join("a.sock");
        let listener = server.listen(&socket).expect("it listens");
        tokio::spawn(listener.serve());
        let record = HostRecord {
            session: stored.id.clone(),
            pid: std::process::id(),
            protocol: PROTOCOL,
            version: "1.2.3".to_owned(),
            program: PathBuf::from("/servo"),
            socket,
            cwd: self.work(),
            title: None,
            state: HostState::Idle,
            since: "2026-12-31T10:00:00Z".to_owned(),
            line: None,
            agents: 0,
            surfaces: 0,
            attended: false,
            automation: false,
            no_messages: false,
            waits_for: Vec::new(),
            wants_browser: false,
            news: None,
        };
        let files = HostFiles::new(self.dir.path());
        files.publish(&record).expect("a host file")
    }

    /// A session that was saved after its model said that it chose Redis.
    async fn saved(&self) -> servo_agent_plugin_sdk::SessionId {
        let there = self.open(&Model::new([Play::Say("Redis it is.")]));
        there.handle.ask("choose a store").await.expect("a turn");
        let closed = there
            .closer
            .close(servo_agent_plugin_sdk::EndReason::Completed)
            .await;
        closed.expect("it ends");
        there.id
    }
}

impl Stored {
    fn said(&self, kind: &str) -> Vec<serde_json::Value> {
        let all = self.fanout.committed();
        let all = all
            .iter()
            .map(|event| serde_json::to_value(event).expect("JSON"));
        all.filter(|event| event["type"] == kind).collect()
    }

    /// Run `session` with `argv` as a command of this session: how it ended, and its output
    /// and errors.
    async fn run(&self, argv: &[&str]) -> (i32, String, String) {
        let (out, err) = (Capture::default(), Capture::default());
        let argv = argv.iter().map(|&word| word.to_owned()).collect();
        let mut invocation = Invocation::new(argv, PathBuf::from("/"));
        invocation.session = Some(Arc::clone(&self.ops));
        let command = crate::others::Sessions::new(None);
        let ended = command
            .invoke(invocation, CommandIo::new(out.clone(), err.clone()))
            .await;
        (ended.expect("it runs"), out.text(), err.text())
    }

    async fn asks(&self, other: &servo_agent_plugin_sdk::SessionId) -> (i32, String, String) {
        self.run(&["ask", other.as_str(), QUESTION]).await
    }

    async fn is_refused(&self, other: &servo_agent_plugin_sdk::SessionId, why: &str) {
        let (code, out, err) = self.asks(other).await;
        assert_eq!((code, &*out), (1, ""), "{err}");
        assert!(err.contains(why), "{err}");
    }
}

#[tokio::test]
async fn a_saved_session_answers_from_its_log_on_the_account_of_the_one_that_asks() {
    let home = Home::new();
    let there = home.saved().await;
    let model = Model::new([
        Play::Say("I will."),
        Play::Call("cat notes.md".to_owned()),
        Play::Say("It counts across machines."),
    ]);
    let here = home.asker(&model).await;
    let log = home.store().committed(&there).expect("a log");

    let (code, listed, _) = here.run(&["ls"]).await;
    assert_eq!(code, 0);
    assert!(listed.contains("choose a store"), "{listed}");
    let answered = here.asks(&there).await;

    assert_eq!(
        answered,
        (0, "It counts across machines.\n".to_owned(), String::new())
    );
    let asked = String::from_utf8(model.bodies().remove(1)).expect("JSON");
    assert!(asked.contains("Redis it is.") && asked.contains(QUESTION));
    let again = String::from_utf8(model.bodies().remove(2)).expect("JSON");
    assert!(again.contains("Your last try called a command."), "{again}");
    let used = here.said("model.side_request");
    assert_eq!(used.len(), 2, "each request is counted");
    assert!(used.iter().all(|used| used["purpose"] == "ask"));
    assert_eq!(
        here.said("session.questioned").len(),
        1,
        "it is one question"
    );
    assert_eq!(
        home.store().committed(&there).expect("a log").len(),
        log.len()
    );
}

#[tokio::test]
async fn an_open_session_answers_over_its_socket_and_keeps_a_line_of_it() {
    let home = Home::new();
    let theirs = Model::new([
        Play::Say("Redis it is."),
        Play::Say("It counts across machines."),
        Play::Cut("Because"),
        Play::Call("ls".to_owned()),
        Play::Call("ls".to_owned()),
    ]);
    let there = home.open(&theirs);
    there.handle.ask("choose a store").await.expect("a turn");
    let _host = home.host(&there);
    let here = home.asker(&Model::new([Play::Say("I will.")])).await;

    let answered = here.asks(&there.id).await;
    assert_eq!(answered.1, "It counts across machines.\n", "{answered:?}");
    let cut = here.asks(&there.id).await;
    assert_eq!(
        cut.1, "Because\n\n[The answer was cut off here.]\n",
        "{cut:?}"
    );
    here.is_refused(&there.id, "called a command twice").await;

    assert_eq!(here.said("model.side_request").len(), 4);
    assert!(
        there.said("model.side_request").is_empty(),
        "it pays nothing"
    );
    let lines = there.said("session.asked");
    assert_eq!(lines.len(), 3, "a second try has no line: {lines:?}");
    assert_eq!(lines[0]["question"], QUESTION);
    assert_eq!(lines[0]["from"], here.id.as_str());
}

/// Whoever stops waiting still owes for the request that went out.
#[tokio::test]
async fn a_question_that_is_given_up_is_counted_once_it_is_answered() {
    let home = Home::new();
    let gate = Arc::new(Notify::new());
    let theirs = Model::new([
        Play::Say("Redis it is."),
        Play::SayAfter(Arc::clone(&gate), "It counts across machines."),
    ]);
    let there = home.open(&theirs);
    there.handle.ask("choose a store").await.expect("a turn");
    let _host = home.host(&there);
    let here = home.asker(&Model::new([Play::Say("I will.")])).await;

    tokio::select! {
        answered = here.asks(&there.id) => panic!("nothing was said yet: {answered:?}"),
        () = until("the copy asks", || theirs.asked().len() == 2) => {}
    }
    assert!(here.said("model.side_request").is_empty());
    gate.notify_one();
    until("it is counted", || {
        here.said("model.side_request").len() == 1
    })
    .await;
}

#[tokio::test]
async fn a_question_that_is_refused_here_uses_up_nothing() {
    let mut home = Home::new();
    let there = home.saved().await;
    let silent = Model::new([]);

    // Its settings can't be read, so nobody knows what it could.
    home.there = None;
    let here = home.open(&silent);
    here.is_refused(&there, "could not be found out").await;
    assert!(here.said("session.questioned").is_empty());

    home.messages.mode = SessionMessageMode::Off;
    let off = home.open(&silent);
    off.is_refused(&there, "turned off").await;

    assert!(silent.asked().is_empty(), "no request went out");
}

#[tokio::test]
async fn the_limit_holds_until_the_user_writes() {
    let mut home = Home::new();
    home.messages.limit = 1;
    let there = home.saved().await;
    let model = Model::new([
        Play::Say("I will."),
        Play::Say("It counts across machines."),
        Play::Say("Go on then."),
        Play::Say("Because of the machines."),
    ]);
    let here = home.asker(&model).await;

    assert_eq!(here.asks(&there).await.0, 0);
    here.is_refused(&there, "asked 1 times since the user last wrote")
        .await;
    here.handle.ask("ask it again").await.expect("a turn");
    assert_eq!(here.asks(&there).await.0, 0);
}

#[tokio::test]
async fn a_session_that_takes_no_questions_says_so() {
    let mut home = Home::new();
    home.messages.mode = SessionMessageMode::Off;
    let theirs = Model::new([Play::Say("Redis it is.")]);
    let there = home.open(&theirs);
    there.handle.ask("choose a store").await.expect("a turn");
    let _host = home.host(&there);
    home.messages.mode = SessionMessageMode::On;
    let here = home.asker(&Model::new([Play::Say("I will.")])).await;

    here.is_refused(&there.id, "it takes no questions").await;
    assert_eq!(theirs.asked().len(), 1);
}

#[tokio::test]
async fn a_command_line_that_cannot_be_read_says_how_it_is_written() {
    let home = Home::new();
    let here = home.open(&Model::new([]));
    for argv in [
        &["ask", "01ABCD"][..],
        &["ask", "01ABCD", ""],
        &["ask", "01ABCD", "why", "Redis"],
        &["ls", "01ABCD"],
        &["ls", "--some"],
        &["wait"],
        &[],
    ] {
        let (code, out, err) = here.run(argv).await;
        assert_eq!((code, &*out), (2, ""), "{argv:?}");
        assert!(err.contains("usage: session ls [--all]"), "{argv:?}: {err}");
    }
    let (_, none, _) = here.run(&["ls"]).await;
    assert!(
        none.starts_with("This project has no other sessions."),
        "{none}"
    );
    let (_, none, _) = here.run(&["ls", "--all"]).await;
    assert_eq!(none, "There are no other sessions.\n");
}
