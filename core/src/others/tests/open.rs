//! Sessions that are open at once, each behind a socket and with a host file, as hosts have
//! them.

use servo_agent_plugin_sdk::testing::FakeManager;
use servo_agent_plugin_sdk::{
    Command as _, CommandEffect, CommandIo, FrontendHost, Input, Invocation, LineName,
    NameSource as _, NamedLine, PermissionMode, RunTerms, SessionEnd, WakeTrigger,
};
use tokio::io::AsyncReadExt as _;

use super::*;
use crate::agents::tests::{Among, Top, World, eventually};
use crate::config::{PermissionsConfig, SessionMessageMode};
use crate::connection::Server;
use crate::host::HostState;
use crate::session::{Providers, ResolvedProvider};
use crate::socket::{socket_dir_from, socket_path};
use servo_agent_plugin_sdk::protocol::connection::PROTOCOL;

const A: &str = "01J0000000000000000000000A";
const B: &str = "01K0000000000000000000000B";
const C: &str = "01M0000000000000000000000C";

/// What the config of the owner says, in the home that all of them share.
#[derive(Debug)]
struct Config(PathBuf, SessionMessages);

impl Providers for Config {
    fn resolve(&self, _: &str) -> Result<ResolvedProvider> {
        Err(Error::Invalid("there is no other model here".to_owned()))
    }

    fn home(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn session_messages(&self) -> SessionMessages {
        self.1
    }
}

/// How a session is set up, other than the usual.
#[derive(Clone, Copy, Default)]
struct Set {
    messages: SessionMessages,
    mode: PermissionMode,
    read_only: bool,
}

struct Open {
    top: Top,
    /// Ends the process, as far as another one can see.
    host: tokio::task::JoinHandle<()>,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.host.abort();
    }
}

impl Open {
    async fn new(home: &Home, id: &str, set: Set) -> Self {
        let world = Arc::new(World::default());
        home.keep(id, &world.cwd(), &format!("the work of {id}"), json!({}));
        let id = SessionId::from(id);
        let config = PermissionsConfig {
            mode: set.mode,
            ..PermissionsConfig::default()
        };
        *world.among.lock().unwrap() = Some(Among {
            id: id.clone(),
            providers: Arc::new(Config(home.0.path().to_owned(), set.messages)),
            dir: home.store().dir(&id).expect("a path"),
            permissions: Arc::new(Permissions::new(&config)),
            read_only: set.read_only,
        });
        let top = Top::over(world).await;
        let manager = Arc::new(FakeManager::new(crate::fold));
        let session = Arc::clone(&top.session);
        let server = Server::new(session, FrontendHost::new(manager), "1.2.3");
        let folder = socket_dir_from(Some(home.0.path().as_os_str()), None);
        let socket = folder.join(socket_path().file_name().expect("a name"));
        let listener = server.listen(&socket).expect("it listens");
        let mut record = HostRecord {
            session: id,
            pid: std::process::id(),
            protocol: PROTOCOL,
            version: "1.2.3".to_owned(),
            program: "servo".into(),
            socket,
            cwd: top.world.cwd(),
            title: None,
            state: HostState::Working,
            since: String::new(),
            line: None,
            agents: 0,
            surfaces: 0,
            attended: true,
            automation: false,
            no_messages: false,
            waits_for: Vec::new(),
            wants_browser: false,
            news: None,
        };
        let mut file = HostFiles::new(home.0.path())
            .publish(&record)
            .expect("published");
        let own = top.hosting.place().own.clone();
        let says = async move {
            loop {
                record.waits_for = own.waits_for();
                file.update(&record).expect("updated");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let host = tokio::spawn(async move {
            tokio::select! {
                () = listener.serve() => {}
                () = says => {}
            }
        });
        Self { top, host }
    }

    fn others(&self) -> Arc<dyn OtherSessions> {
        self.top.model.other_sessions().expect("the others")
    }

    async fn send(&self, to: &str, text: &str) -> std::result::Result<String, String> {
        let sent = self.others().send(to, text, true).await;
        sent.map_err(|error| error.to_string())
    }

    async fn wake_on(
        &self,
        on: &str,
        within: Option<Duration>,
    ) -> std::result::Result<String, String> {
        match self.others().wake_on(on, within, true).await {
            Ok(WakeOnSession::Armed(short)) => Ok(format!("armed for {short}")),
            Ok(WakeOnSession::Nothing(line)) => Ok(line),
            Err(error) => Err(error.to_string()),
            _ => panic!("another answer"),
        }
    }

    /// Say `text` as the owner, and leave the turn running.
    async fn starts(&self, text: &str) {
        self.top.session.send(Input::new(text)).await.expect("sent");
        eventually(|| {
            self.top
                .world
                .was_asked()
                .iter()
                .any(|it| it == text)
                .then_some(())
        })
        .await;
    }

    async fn says(&self, text: &str) {
        self.top.session.send(Input::new(text)).await.expect("sent");
        self.finished().await;
    }

    async fn finished(&self) {
        eventually(|| self.top.session.standing().finished.then_some(())).await;
    }

    /// What a wake brought: how the other one ended, and what the model read.
    async fn woken(&self) -> (SessionEnd, String) {
        eventually(|| {
            self.top
                .events()
                .into_iter()
                .find_map(|event| match event.payload {
                    EventPayload::DeveloperMessage {
                        content,
                        trigger: Some(WakeTrigger::Session { how, .. }),
                        ..
                    } => Some((how, content)),
                    _ => None,
                })
        })
        .await
    }

    fn logged(&self, wanted: impl Fn(&EventPayload) -> bool) -> usize {
        let events = self.top.events();
        events.iter().filter(|it| wanted(&it.payload)).count()
    }

    fn woken_times(&self) -> usize {
        self.logged(|it| {
            let trigger = match it {
                EventPayload::DeveloperMessage { trigger, .. } => trigger.as_ref(),
                _ => None,
            };
            matches!(trigger, Some(WakeTrigger::Session { .. }))
        })
    }

    fn is_held(&self) -> bool {
        self.top.hosting.permissions().is_held()
    }

    /// Run `session` with `argv` in it, and give its exit code and all that it printed.
    async fn runs(&self, argv: &[&str]) -> (i32, String) {
        let argv = argv.iter().map(|&word| word.to_owned()).collect();
        let mut call = Invocation::new(argv, self.top.world.cwd());
        call.session = Some(Arc::clone(&self.top.model));
        let (out, mut from) = tokio::io::duplex(64 * 1024);
        let (err, mut wrong) = tokio::io::duplex(64 * 1024);
        let io = CommandIo::new(out, err);
        let command = Sessions::new(None);
        let code = command.invoke(call, io).await.expect("it ran");
        let mut said = String::new();
        from.read_to_string(&mut said).await.expect("text");
        wrong.read_to_string(&mut said).await.expect("text");
        (code, said)
    }
}

#[tokio::test]
async fn a_message_reaches_an_open_session_and_holds_it_until_its_user_writes() {
    let home = Home::new();
    let manual = Set {
        mode: PermissionMode::Manual,
        ..Set::default()
    };
    let all = Set {
        mode: PermissionMode::All,
        ..Set::default()
    };
    let (a, b) = (
        Open::new(&home, A, manual).await,
        Open::new(&home, B, all).await,
    );
    let sent = a
        .runs(&["send", B, "RetryPolicy takes a Duration now.", "--all"])
        .await;
    assert_eq!(
        sent,
        (0, "Sent to 01K000, which starts a turn on it.\n".to_owned())
    );
    b.finished().await;
    assert_eq!(
        a.logged(|it| matches!(it, EventPayload::SessionSent { to } if to.as_str() == B)),
        1
    );
    assert!(b.is_held());
    let policy = b.top.hosting.permissions();
    assert_eq!(policy.policy().mode, PermissionMode::Manual);
    let looser = policy.choose(PermissionMode::All).expect_err("it is held");
    assert!(looser.to_string().contains("until you send a message"));
    let arrived = |it: &EventPayload| matches!(it, EventPayload::OutsideMessage { from, .. } if from.ends_with(A));
    assert_eq!(b.logged(arrived), 1);

    b.starts("hold:x").await;
    assert!(!b.is_held());
    let sent = a.send(B, "And it is not optional.").await.expect("sent");
    assert!(
        sent.ends_with("which reads it before its next step."),
        "{sent}"
    );
    b.top.world.open("x");
    // The model here answers what its user wrote last, in the next step too.
    b.top.world.open("x");
    b.finished().await;
    assert_eq!(b.logged(arrived), 2);
}

#[tokio::test]
async fn what_cannot_be_sent_is_refused_and_says_why() {
    let home = Home::new();
    let few = Set {
        messages: SessionMessages {
            limit: 1,
            ..SessionMessages::default()
        },
        ..Set::default()
    };
    let (a, b) = (
        Open::new(&home, A, few).await,
        Open::new(&home, B, few).await,
    );
    home.keep(C, &a.top.world.cwd(), "a saved one", json!({}));
    let why = |sent: std::result::Result<String, String>| sent.expect_err("it is refused");
    assert!(why(a.send(C, "hello").await).contains("it is saved, not open"));
    assert!(why(a.send(B, &"x".repeat(8_001)).await).contains("more than 8,000"));
    assert!(why(a.send(B, " ").await).contains("the message is empty"));
    a.send(B, "one").await.expect("sent");
    b.finished().await;
    assert!(why(a.send(B, "two").await).contains("1 messages went between"));

    let named = Set {
        messages: SessionMessages {
            mode: SessionMessageMode::Named,
            ..SessionMessages::default()
        },
        ..Set::default()
    };
    let reads = Set {
        read_only: true,
        ..Set::default()
    };
    drop((a, b));
    let (a, b) = (
        Open::new(&home, A, named).await,
        Open::new(&home, B, reads).await,
    );
    assert!(why(a.send(B, "hello").await).contains("has to name a session with &"));
    let (code, said) = b.runs(&["send", A, "write it for me", "--all"]).await;
    assert_eq!(code, 1);
    assert!(
        said.contains("a read-only session can't send messages"),
        "{said}"
    );

    let off = Set {
        messages: SessionMessages {
            mode: SessionMessageMode::Off,
            ..SessionMessages::default()
        },
        ..Set::default()
    };
    let c = Open::new(&home, C, off).await;
    assert!(why(b.send(C, "hello").await).contains("it takes no messages"));
    assert!(why(b.wake_on(C, None).await).contains("it can't be waited for"));
    assert!(why(c.send(B, "hello").await).contains("turned off"));
}

#[tokio::test]
async fn no_message_gets_into_the_run_of_an_automation() {
    let home = Home::new();
    let (a, b) = (
        Open::new(&home, A, Set::default()).await,
        Open::new(&home, B, Set::default()).await,
    );
    let task = Input::new("hold:x").with_terms(Some(RunTerms::default()));
    b.top.session.send(task).await.expect("it begins");
    eventually(|| (b.top.world.was_asked() == ["hold:x"]).then_some(())).await;
    let why = a.send(B, "hello").await.expect_err("it is refused");
    assert!(why.contains("a run is at work in it"), "{why}");
    b.top.world.open("x");
    b.finished().await;
}

#[tokio::test]
async fn a_wake_brings_the_last_reply_and_the_limits_of_the_session_that_finished() {
    let home = Home::new();
    let strict = Set {
        mode: PermissionMode::Manual,
        ..Set::default()
    };
    let loose = Set {
        mode: PermissionMode::All,
        ..Set::default()
    };
    let (a, b) = (
        Open::new(&home, A, loose).await,
        Open::new(&home, B, strict).await,
    );
    b.says("hello").await;
    let done = a.wake_on(B, None).await;
    assert_eq!(
        done.unwrap(),
        "session 01K000 has finished already; no wake armed"
    );

    b.starts("hold:x").await;
    assert_eq!(a.wake_on(B, None).await.unwrap(), "armed for 01K000");
    // Another wait for the same one takes its place, so it is told once.
    assert_eq!(a.wake_on(B, None).await.unwrap(), "armed for 01K000");
    assert!(!a.top.session.standing().finished, "it waits");
    assert!(a.woken_times() == 0);
    b.top.world.open("x");
    let (how, text) = a.woken().await;
    assert_eq!(how, SessionEnd::Finished);
    assert!(
        text.starts_with("Session 01K000 finished.") && text.contains("said hold:x"),
        "{text}"
    );
    assert!(a.is_held());
    assert_eq!(
        a.top.hosting.permissions().policy().mode,
        PermissionMode::Manual
    );
    a.finished().await;
    assert_eq!(a.woken_times(), 1);
}

#[tokio::test]
async fn a_wake_says_when_the_time_is_up_and_when_the_session_is_gone() {
    let home = Home::new();
    let (a, b) = (
        Open::new(&home, A, Set::default()).await,
        Open::new(&home, B, Set::default()).await,
    );
    home.keep(C, &a.top.world.cwd(), "a saved one", json!({}));
    assert!(
        a.wake_on(C, None)
            .await
            .unwrap()
            .contains("is saved, not open")
    );
    b.starts("hold:x").await;
    let soon = Some(Duration::from_millis(50));
    a.wake_on(B, soon).await.expect("armed");
    let (how, text) = a.woken().await;
    assert_eq!(how, SessionEnd::Working);
    assert!(text.contains("Session 01K000 is still at work."), "{text}");
    a.finished().await;
    drop(a);

    let a = Open::new(&home, A, Set::default()).await;
    a.wake_on(B, None).await.expect("armed");
    b.host.abort();
    let (how, text) = a.woken().await;
    assert_ne!(how, SessionEnd::Working, "{text}");
}

#[tokio::test]
async fn a_session_that_failed_says_so_and_a_read_only_one_keeps_its_reply() {
    let home = Home::new();
    let reads = Set {
        read_only: true,
        ..Set::default()
    };
    let (a, b) = (
        Open::new(&home, A, Set::default()).await,
        Open::new(&home, B, reads).await,
    );
    b.starts("hold:x").await;
    a.wake_on(B, None).await.expect("armed");
    b.top.world.open("x");
    let (_, text) = a.woken().await;
    assert!(text.contains("Its last reply is left out: "), "{text}");
    assert!(text.contains("that session is read-only"), "{text}");
    assert!(!a.is_held());

    b.says("fail").await;
    let done = a.wake_on(B, None).await.unwrap();
    assert!(done.contains("ended with an error already"), "{done}");
}

#[tokio::test]
async fn two_sessions_never_wait_for_each_other() {
    let home = Home::new();
    let (a, b) = (
        Open::new(&home, A, Set::default()).await,
        Open::new(&home, B, Set::default()).await,
    );
    a.starts("hold:x").await;
    b.starts("hold:x").await;
    a.wake_on(B, None).await.expect("armed");
    let why = b.wake_on(A, None).await.expect_err("neither could finish");
    assert!(why.contains("it is waiting for this session"), "{why}");
}

#[tokio::test]
async fn an_open_session_answers_a_question_from_what_it_knows() {
    let home = Home::new();
    let (a, b) = (
        Open::new(&home, A, Set::default()).await,
        Open::new(&home, B, Set::default()).await,
    );
    b.says("the limit is five").await;
    let (code, said) = a.runs(&["ask", B, "Which limit?", "--all"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Which limit?"), "{said}");
    assert_eq!(
        a.logged(|it| matches!(it, EventPayload::SessionQuestioned { .. })),
        1
    );
    assert_eq!(
        b.logged(|it| matches!(it, EventPayload::SessionAsked { .. })),
        1
    );
}

#[tokio::test]
async fn a_session_that_cannot_hold_the_limits_gets_no_message() {
    let home = Home::new();
    let auto = Set {
        mode: PermissionMode::Auto,
        ..Set::default()
    };
    let all = Set {
        mode: PermissionMode::All,
        ..Set::default()
    };
    // Nothing there can review commands.
    let (a, b) = (
        Open::new(&home, A, auto).await,
        Open::new(&home, B, all).await,
    );
    let why = a.send(B, "hello").await.expect_err("it is refused");
    assert!(why.contains("its limits can't be held here"), "{why}");
    assert!(!b.is_held());
    assert!(b.top.world.was_asked().is_empty());
}

#[tokio::test]
async fn the_box_that_asks_shows_the_session_and_the_whole_message() {
    let home = Home::new();
    home.keep(B, &home.folder("api"), "Rate limiter", json!({}));
    let command = Sessions::new(Some(home.0.path().to_owned()));
    let argv = |words: &[&str]| -> Vec<String> { words.iter().map(|&it| it.to_owned()).collect() };
    let shown = async |words: &[&str]| {
        let preview = command.preview(&argv(words), &[]).await.expect("read");
        preview.map(|it| (it.question, it.about))
    };
    let about = |heading: &str, lines: &[&str]| Some((heading.to_owned(), argv(lines)));
    assert_eq!(
        shown(&["send", B, "one\ntwo"]).await,
        about(
            "Send this message to another session?",
            &[&format!("Session: Rate limiter ({B})"), "one", "two"]
        )
    );
    assert_eq!(
        shown(&["ask", "01Z", "why?"]).await,
        about("Ask another session?", &["Session: 01Z", "why?"])
    );
    assert_eq!(shown(&["ls"]).await, None);

    for (words, effect) in [
        (["send", B, "one"].as_slice(), CommandEffect::Acts),
        (&["ask", B, "why?"], CommandEffect::Acts),
        (&["ls"], CommandEffect::Session),
        (&["send", "--help"], CommandEffect::Session),
    ] {
        assert_eq!(command.effect(&argv(words)).await, effect, "{words:?}");
    }
}

#[tokio::test]
async fn the_session_that_a_line_names_is_told_to_its_model() {
    let home = Home::new();
    let a = Open::new(&home, A, Set::default()).await;
    home.keep(B, &a.top.world.cwd(), "Rate limiter", json!({}));
    let source = naming::Named;
    assert!(source.holds("anything", false));
    assert!(source.resolve("01K000").await.expect("read").is_none());
    let line = NamedLine::new("look at &01K000", vec![LineName::new("01K000", 8..15)]);
    let note = source.note(&line, Arc::clone(&a.top.model)).await;
    let note = note.expect("a note").text;
    assert!(
        note.contains("&01K000 is session 01K000, which is saved"),
        "{note}"
    );
}
