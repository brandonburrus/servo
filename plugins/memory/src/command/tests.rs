use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::{
    CallId, ChildSpec, MemoryNeed, MemoryStore as _, MemoryTouch, OpeningText as _, SessionId,
    SessionMemory, SessionRef, Spawned, memory_touches,
};
use tempfile::TempDir;
use tokio::io::AsyncWrite;

use super::*;
use crate::Opening;
use crate::state::Sessions;
use crate::store::Store;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct Host {
    id: &'static str,
    dir: PathBuf,
    origin: Mutex<Option<WorkOrigin>>,
    is_offline: AtomicBool,
}

impl SessionRef for Host {
    fn id(&self) -> SessionId {
        self.id.into()
    }

    fn depth(&self) -> u8 {
        0
    }

    fn dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }

    fn is_offline(&self) -> bool {
        self.is_offline.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SessionOps for Host {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("it starts none".to_owned()))
    }

    fn work_origin(&self) -> Option<WorkOrigin> {
        *self.origin.lock().unwrap()
    }
}

/// A Servo home with one project, and a session in it.
struct Setup {
    home: TempDir,
    memory: Arc<Memory>,
    host: Arc<Host>,
}

impl Setup {
    fn new(approve: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        let host = host(&home, "sess_1");
        let memory = memory(&home, approve);
        Self { home, memory, host }
    }

    /// The same project in another session.
    fn next(self, id: &'static str) -> Self {
        Self {
            host: host(&self.home, id),
            memory: memory(&self.home, false),
            home: self.home,
        }
    }

    fn from(&self, origin: Option<WorkOrigin>) {
        *self.host.origin.lock().unwrap() = origin;
    }

    async fn run(&self, argv: &[&str]) -> (i32, String) {
        self.with(argv, None).await
    }

    async fn with(&self, argv: &[&str], input: Option<&str>) -> (i32, String) {
        let argv = argv.iter().map(|word| (*word).to_owned()).collect();
        let mut invocation = Invocation::new(argv, self.home.path().into())
            .with_session(Arc::clone(&self.host) as Arc<dyn SessionOps>)
            .with_call_id(Some(CallId::from("call_1")));
        if let Some(input) = input {
            invocation = invocation.with_stdin(input.into());
        }
        let (out, err) = (Capture::default(), Capture::default());
        let io = CommandIo::new(out.clone(), err.clone());
        let command = MemoryCommand(Arc::clone(&self.memory));
        let code = command.invoke(invocation, io).await.unwrap();
        let (out, err) = (out.text(), err.text());
        assert_eq!(code == 0, err.is_empty(), "{err}");
        (code, out + &err)
    }

    fn touches(&self) -> Vec<String> {
        let taken = self
            .memory
            .sessions
            .take(self.host.as_ref(), &"call_1".into());
        let touches: Vec<MemoryTouch> = taken.map_or_else(Vec::new, |mut annotation| {
            annotation.plugin = crate::ID.to_owned();
            memory_touches(&[annotation])
        });
        touches.iter().map(MemoryTouch::sentence).collect()
    }

    async fn opening(&self) -> Option<String> {
        let opening = Opening(Arc::clone(&self.memory));
        opening
            .text(Arc::clone(&self.host) as Arc<dyn SessionOps>)
            .await
    }

    /// Write a note as the owner does in an editor.
    fn write(&self, name: &str, text: &str) {
        self.memory
            .store
            .use_now([&Key::new(Scope::Project, "x")], false)
            .unwrap();
        let projects = self.home.path().join("plugins/memory/projects");
        let folder = std::fs::read_dir(projects)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        std::fs::write(folder.path().join(format!("{name}.md")), text).unwrap();
    }
}

fn host(home: &TempDir, id: &'static str) -> Arc<Host> {
    let dir = home.path().join("sessions").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    Arc::new(Host {
        id,
        dir,
        origin: Mutex::new(Some(WorkOrigin::Owner)),
        is_offline: AtomicBool::new(false),
    })
}

fn memory(home: &TempDir, approve: bool) -> Arc<Memory> {
    Arc::new(Memory {
        store: Store::new(home.path(), Some(std::path::Path::new("/work/shop"))),
        sessions: Sessions::default(),
        approve,
        waiting: crate::page::Waits::default(),
    })
}

const PORT: [&str; 3] = ["save", "staging-port", "Staging is on port 8443"];

#[tokio::test]
async fn a_note_outlasts_the_session_that_saved_it() {
    let setup = Setup::new(false);
    let saved = setup.with(&PORT, Some("Port 443 is the old one.\n")).await;
    assert_eq!(saved, (0, "saved staging-port\n".into()));
    assert_eq!(setup.touches(), ["Saved 1 memory: Staging is on port 8443"]);
    assert_eq!(
        setup.run(&PORT).await.1,
        "replaced staging-port; it said: Staging is on port 8443\n"
    );
    assert_eq!(setup.run(&PORT).await.1, "staging-port says that already\n");
    assert_eq!(
        setup.touches(),
        ["Changed 1 memory: Staging is on port 8443"]
    );

    let setup = setup.next("sess_2");
    let opening = setup.opening().await.unwrap();
    assert!(opening.ends_with("\nThis project:\n- staging-port: Staging is on port 8443\n"));
    assert!(setup.touches().is_empty());
    let (code, shown) = setup.run(&["show", "staging-port"]).await;
    assert_eq!(code, 0);
    assert!(shown.starts_with("staging-port: Staging is on port 8443\nBy the model on 20"));
    setup.run(&["show", "staging-port"]).await;
    assert_eq!(
        setup.touches(),
        ["Loaded 1 memory: Staging is on port 8443"]
    );

    let gone = setup.run(&["rm", "staging-port"]).await;
    assert_eq!(
        gone.1,
        "removed staging-port; it said: Staging is on port 8443\n"
    );
    assert_eq!(
        setup.touches(),
        ["Removed 1 memory: Staging is on port 8443"]
    );
    assert_eq!(setup.run(&["list"]).await.1, "there are no memories yet\n");
    let (code, said) = setup.run(&["show", "staging-port"]).await;
    assert_eq!(code, 1);
    assert!(
        said.contains("there is no memory called staging-port"),
        "{said}"
    );
    assert!(setup.opening().await.is_none());
}

#[tokio::test]
async fn a_note_for_every_project_says_where_it_is_from() {
    let setup = Setup::new(false);
    let save = ["save", "short", "Likes short replies", "--everywhere"];
    setup.run(&save).await;
    assert_eq!(
        setup.touches(),
        ["Saved 1 memory for every project: Likes short replies"]
    );
    let list = setup.run(&["list"]).await.1;
    assert_eq!(
        list,
        "In every project:\n- short (saved in shop): Likes short replies\n"
    );
    let shown = setup.run(&["show", "short"]).await.1;
    assert!(shown.contains(", for every project, in shop.\n"), "{shown}");
}

#[tokio::test]
async fn a_search_finds_text_anywhere_in_a_note() {
    let setup = Setup::new(false);
    setup
        .with(
            &["save", "a", "One thing"],
            Some("first\nThe PORT is 8443\n"),
        )
        .await;
    setup.run(&PORT).await;
    setup.touches();
    let found = setup.run(&["search", "port"]).await.1;
    assert_eq!(
        found,
        "- staging-port: Staging is on port 8443\n- a: One thing\n    The PORT is 8443\n"
    );
    assert_eq!(setup.touches().len(), 2);
    assert_eq!(
        setup.run(&["search", "no", "such"]).await.1,
        "no memory has no such\n"
    );
    for n in 0..MOST_CHANGES - 2 {
        setup.run(&["save", &format!("n{n}"), "One more"]).await;
    }
    let found = setup.run(&["search", "o"]).await.1;
    assert!(found.lines().count() >= MOST_FOUND, "{found}");
    let (code, said) = setup.run(&["save", "last", "Too many"]).await;
    assert_eq!(code, 1);
    assert!(said.contains("this session changed 20 memories"), "{said}");
    // It counts for the session, whoever serves it.
    let again = Setup {
        memory: memory(&setup.home, false),
        ..setup
    };
    assert_eq!(again.run(&["rm", "a"]).await.0, 1);
}

#[tokio::test]
async fn only_a_turn_of_the_owner_changes_a_note() {
    let setup = Setup::new(false);
    setup.run(&PORT).await;
    for (origin, told) in [
        (Some(WorkOrigin::Agent), "for the session that started you"),
        (Some(WorkOrigin::Nested), "a command started"),
        (Some(WorkOrigin::Automation), "a run of an automation"),
        (Some(WorkOrigin::Outside), "a message from outside"),
        (None, "only the user's own session"),
    ] {
        setup.from(origin);
        for argv in [&PORT[..], &["rm", "staging-port"]] {
            let (code, said) = setup.run(argv).await;
            assert_eq!(code, 1);
            assert!(said.contains(told), "{said}");
        }
        assert_eq!(setup.run(&["show", "staging-port"]).await.0, 0);
        let told = !matches!(origin, Some(WorkOrigin::Agent | WorkOrigin::Nested));
        assert_eq!(setup.opening().await.is_some(), told);
    }
    setup.from(Some(WorkOrigin::Owner));
    std::fs::write(setup.host.dir.join(UNSAVED_FILE), "").unwrap();
    let (code, said) = setup.run(&["rm", "staging-port"]).await;
    assert_eq!(code, 1);
    assert!(said.contains("a session that is not saved"), "{said}");
}

#[tokio::test]
async fn a_run_that_others_have_a_say_in_has_no_notes() {
    let setup = Setup::new(false);
    setup.run(&PORT).await;
    setup.from(Some(WorkOrigin::Automation));
    assert!(setup.opening().await.is_some());
    setup.host.is_offline.store(true, Ordering::SeqCst);
    assert!(setup.opening().await.is_none());
    for argv in [
        &["list"][..],
        &["show", "staging-port"],
        &["search", "staging"],
        &["rm", "staging-port"],
    ] {
        let (code, said) = setup.run(argv).await;
        assert_eq!(code, 1);
        assert!(said.contains("this run has no memories"), "{said}");
        assert!(!said.contains("8443"), "{said}");
    }
}

#[tokio::test]
async fn a_note_is_changed_only_by_who_read_it_and_never_the_owners() {
    let setup = Setup::new(false);
    setup.run(&PORT).await;
    let setup = setup.next("sess_2");
    let change = ["save", "staging-port", "Staging is on port 9443"];
    let (code, said) = setup.run(&change).await;
    assert_eq!(code, 1);
    assert!(
        said.contains("It says now:\nstaging-port: Staging is on port 8443\n"),
        "{said}"
    );
    assert_eq!(setup.run(&change).await.0, 0);

    setup.write("mine", "Deploy on Mondays");
    for argv in [&["save", "mine", "Deploy on Fridays"][..], &["rm", "mine"]] {
        let (code, said) = setup.run(argv).await;
        assert_eq!(code, 1);
        assert!(said.contains("the user wrote mine"), "{said}");
    }
    assert!(
        setup
            .run(&["show", "mine"])
            .await
            .1
            .contains("By the user.\n")
    );
}

#[tokio::test]
async fn a_change_can_wait_for_the_owner() {
    let setup = Setup::new(true);
    let (code, said) = setup.run(&PORT).await;
    assert_eq!(
        (code, said.as_str()),
        (
            0,
            "staging-port waits for the user's approval; go on without it\n"
        )
    );
    assert_eq!(
        setup.touches(),
        ["Asked to save 1 memory: Staging is on port 8443"]
    );
    assert_eq!(setup.run(&["show", "staging-port"]).await.0, 1);
    setup
        .memory
        .store
        .settle(&setup.memory.store.waiting().unwrap()[0], true)
        .unwrap();
    setup.run(&["show", "staging-port"]).await;
    setup.run(&["rm", "staging-port"]).await;
    let shown = setup.run(&["show", "staging-port"]).await.1;
    assert!(shown.contains("A change to it waits"), "{shown}");
}

#[tokio::test]
async fn a_secret_is_neither_saved_nor_shown() {
    let setup = Setup::new(false);
    let refused = setup
        .with(&["save", "a", "The login"], Some("hunter2"))
        .await;
    assert_eq!(
        refused,
        (
            1,
            "error: not saved: it holds a secret that Servo knows\n".into()
        )
    );
    setup.write("b", "The password is hunter2");
    for argv in [&["list"][..], &["show", "b"], &["search", "password"]] {
        let shown = setup.run(argv).await.1;
        assert!(shown.contains("The password is [redacted]"), "{shown}");
    }
}

#[tokio::test]
async fn what_cannot_be_saved_says_why() {
    let setup = Setup::new(false);
    let long = "x".repeat(151);
    let cases: [(&[&str], &str); 16] = [
        (&[], "say save, show, search, list, or rm"),
        (&["forget"], "forget is not a memory command"),
        (&["save", "a"], "takes a name and one line in quotes"),
        (&["save", "A b", "x"], "lower-case letters"),
        (&["save", "a", " "], "is empty"),
        (&["save", "a", "\u{200b}"], "is empty"),
        (&["save", "a", "x\ny"], "has to be one line"),
        (
            &["save", "a", &long],
            "has 151 characters, and 150 is the most",
        ),
        (&["save", "a", "x", "--force"], "memory save has no --force"),
        (&["show"], "needs the name"),
        (&["search"], "needs text"),
        (&["search", "x", "--everywhere"], "has no --everywhere"),
        (&["list", "x"], "takes nothing more"),
        (&["rm"], "takes the name of one note"),
        (&["rm", "a", "b"], "takes the name of one note"),
        (&["show", "../a"], "lower-case letters"),
    ];
    for (argv, told) in cases {
        let (code, said) = setup.run(argv).await;
        assert_eq!(code, 2, "{argv:?}");
        assert!(said.contains(told), "{said}");
    }
    let (code, said) = setup
        .with(&PORT, Some(&"x".repeat(DETAILS_BYTES + 1)))
        .await;
    assert_eq!(code, 2);
    assert!(said.contains("4097 bytes, and 4096 is the most"), "{said}");
    assert_eq!(setup.run(&["save", "--", "a", "--force"]).await.0, 0);
}

#[test]
fn each_subcommand_has_a_page_with_its_usage() {
    let spec = MemoryCommand(Setup::new(false).memory).spec();
    for (name, help) in pages::PAGES {
        let usage = help
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("usage: "));
        let usage = usage.expect("how it is used comes first");
        assert!(usage.starts_with(&format!("memory {name}")), "{usage}");
        assert!(pages::HELP.contains(usage), "{usage}");
        assert_eq!(
            spec.subcommand_help(&[name.to_owned(), "--help".to_owned()]),
            Some(help)
        );
    }
}

#[tokio::test]
async fn only_help_runs_outside_the_models_own_line() {
    let command = MemoryCommand(Setup::new(false).memory);
    let only = |argv: &[&str]| {
        let argv: Vec<_> = argv.iter().map(|word| Some((*word).to_owned())).collect();
        command.model_only(&argv)
    };
    assert!(!only(&["--help"]) && !only(&["save", "--help"]));
    assert!(only(&["list"]) && only(&["save", "a", "--help"]) && command.has_model_only());
    assert!(command.model_only(&[None]) && command.honors_read_only());
    assert_eq!(command.effect(&[]).await, CommandEffect::Session);
    let (out, err) = (Capture::default(), Capture::default());
    let alone = Invocation::new(vec!["list".into()], "/".into());
    let io = CommandIo::new(out.clone(), err.clone());
    assert_eq!(command.invoke(alone, io).await.unwrap(), 1);
    assert_eq!(err.text(), "error: memory works only in a session\n");
}

/// What reflection asks about a session later.
#[tokio::test]
async fn a_session_keeps_what_it_started_with_and_what_it_opened() {
    let setup = Setup::new(false);
    // One that starts without any note has none that could have helped it.
    let opening = |setup: &Setup| {
        let (memory, host) = (Arc::clone(&setup.memory), Arc::clone(&setup.host));
        async move { Opening(memory).text(host).await }
    };
    assert!(opening(&setup).await.is_none());
    setup
        .run(&["save", "port", "Staging is on port 8443"])
        .await;
    setup.run(&["show", "port"]).await;
    assert!(opening(&setup).await.is_some());
    let serves = |setup: &Setup| crate::serves::Serves {
        memory: Arc::clone(&setup.memory),
        approve: false,
    };
    let first = SessionId::new("sess_1");
    assert_eq!(serves(&setup).at_start(&first).await, Ok(Vec::new()));

    let next = setup.next("sess_2");
    assert!(opening(&next).await.is_some());
    let second = SessionId::new("sess_2");
    let had = || serves(&next);
    let port = SessionMemory::new("port").with_listed(true);
    assert_eq!(had().at_start(&second).await, Ok(vec![port.clone()]));
    next.run(&["show", "port"]).await;
    let opened = port.with_opened(true);
    assert_eq!(had().at_start(&second).await, Ok(vec![opened]));

    let used = MemoryNeed::Used;
    let needs = vec![
        ("port".to_owned(), false, used),
        ("none".to_owned(), true, used),
    ];
    assert_eq!(had().needed(&second, needs).await, Ok(()));
    assert_eq!(next.memory.store.uses().unwrap()["port"].needed.len(), 1);
    assert_eq!(had().mark("port").await, Ok(true));
    assert_eq!(had().mark("port").await, Ok(false));
}
