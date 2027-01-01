use std::path::PathBuf;
use std::sync::Mutex;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{ChildSpec, SessionId, SessionRef, Spawned};
use tokio::io::AsyncReadExt as _;

use super::*;
use crate::fetch::open::tests::{Site, answer};

struct Session {
    home: tempfile::TempDir,
    origin: Option<WorkOrigin>,
    ctx: SessionCtx,
    offline: bool,
}

impl Session {
    fn new() -> Self {
        Self::of(Some(WorkOrigin::Owner)).0
    }

    /// One whose turn is somebody's work, with what the owner is told.
    fn of(origin: Option<WorkOrigin>) -> (Self, Arc<Mutex<Vec<String>>>) {
        let home = tempfile::tempdir().expect("a folder");
        let told = Arc::new(Mutex::new(Vec::new()));
        let state = SessionState::new();
        state.set_session_dir(Some(home.path().to_owned()));
        let log = Arc::clone(&told);
        state.set_noticer(Arc::new(move |_: NoticeKind, said: &str| {
            log.lock().expect("told").push(said.to_owned());
        }));
        let ctx = state.ctx(&SessionId::new("mine"), home.path(), crate::ID);
        let offline = false;
        let session = Self {
            home,
            origin,
            ctx,
            offline,
        };
        (session, told)
    }
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::new("mine")
    }
    fn depth(&self) -> u8 {
        0
    }
    fn dir(&self) -> Option<PathBuf> {
        Some(self.home.path().to_owned())
    }
    fn is_offline(&self) -> bool {
        self.offline
    }
    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter 2", "[REDACTED]")
    }
}

#[async_trait]
impl SessionOps for Session {
    fn work_origin(&self) -> Option<WorkOrigin> {
        self.origin
    }
    fn plugin_ctx(&self, _: &str) -> Option<SessionCtx> {
        Some(self.ctx.clone())
    }
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        unreachable!("it starts nothing")
    }
}

/// A service that a test stands in for.
struct Stand(Option<Served>);

#[async_trait]
impl Service for Stand {
    async fn page(&self, _: &Address, _: &Arc<dyn SessionOps>) -> Option<Served> {
        self.0.clone()
    }
}

fn fetch(served: Option<Served>) -> Fetch {
    Fetch {
        known: Arc::default(),
        service: Some(Arc::new(Stand(served))),
        place: Place::OfOwner,
        reach: Reach::this_computer(),
    }
}

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(ToString::to_string).collect()
}

async fn run(fetch: &Fetch, session: &Arc<Session>, argv: &[&str]) -> (i32, String, String) {
    let invocation = Invocation::new(words(argv), PathBuf::from("/"))
        .with_session(Arc::clone(session) as Arc<dyn SessionOps>);
    let (out, mut read_out) = tokio::io::duplex(1 << 20);
    let (err, mut read_err) = tokio::io::duplex(1 << 20);
    let code = fetch.invoke(invocation, CommandIo::new(out, err)).await;
    let (mut said, mut failed) = (String::new(), String::new());
    read_out.read_to_string(&mut said).await.expect("text");
    read_err.read_to_string(&mut failed).await.expect("text");
    (code.expect("it ran"), said, failed)
}

const SHELL: &[u8] = b"<div id=root></div><script src=a.js></script>";

fn html(body: &[u8]) -> Vec<u8> {
    answer("200 OK\r\nContent-Type: text/html", body)
}

#[tokio::test]
async fn a_page_is_printed_and_comes_from_its_file_the_next_time() {
    let site = Site::answering(vec![html(b"<h1>One</h1>"), html(b"<h1>Two</h1>")]).await;
    let (fetch, session) = (fetch(None), Arc::new(Session::new()));
    let address = site.at("/x").to_string();
    let (code, said, failed) = run(&fetch, &session, &[&address]).await;
    assert_eq!((code, failed.as_str()), (0, ""));
    assert!(
        said.starts_with("Web page, read 20") && said.contains("\n# One\n"),
        "{said}"
    );
    let file = session.home.path().join("plugins/search/pages/1.md");
    assert_eq!(std::fs::read_to_string(file).expect("the page"), "# One");
    assert!(site.asked.lock().expect("the log").len() == 1);
    let (_, said, _) = run(&fetch, &session, &["--new", &address]).await;
    assert!(said.contains("\n# Two\n"), "{said}");
}

#[tokio::test]
async fn a_long_page_names_its_file_through_the_session() {
    let body = format!("<h1>Top</h1><p>{}</p>", "word ".repeat(3_000));
    let site = Site::answering(vec![html(body.as_bytes())]).await;
    let session = Arc::new(Session::new());
    let (_, said, _) = run(&fetch(None), &session, &[site.at("/x").as_str()]).await;
    assert!(
        said.contains("\n  $SESSION/plugins/search/pages/1.md\n"),
        "{said}"
    );
    assert!(said.contains("\n1     Top\n") && !said.contains("word"));
    let elsewhere = name_of(Path::new("/a/b"), Some(Path::new("/c")));
    assert_eq!(elsewhere, "/a/b");
}

#[tokio::test]
async fn wrong_arguments_and_refused_addresses_are_told() {
    let (fetch, session) = (fetch(None), Arc::new(Session::new()));
    for (argv, said) in [
        (&[][..], "usage: fetch"),
        (&["--fast", "a.com"], "unknown option --fast"),
        (&["a.com", "b.com"], "give one address"),
        (&["not an address"], "not a web address"),
        (&["localhost"], "Use curl"),
        (&["--", "-x"], "Use curl"),
    ] {
        let (code, out, failed) = run(&fetch, &session, argv).await;
        assert_eq!((code, out.as_str()), (2, ""), "{argv:?}");
        assert!(
            failed.starts_with("fetch: ") && failed.contains(said),
            "{failed}"
        );
    }
}

#[tokio::test]
async fn an_address_with_a_secret_is_not_sent() {
    let site = Site::answering(Vec::new()).await;
    let address = site.at("/x?v=hunter%202").to_string();
    let session = Arc::new(Session::new());
    let (code, _, failed) = run(&fetch(None), &session, &[&address]).await;
    assert_eq!(code, 2);
    assert!(failed.contains("has a secret in it") && !failed.contains("hunter"));
    assert!(site.asked.lock().expect("the log").is_empty());
    assert_eq!(decoded("a%2Fb%zz%4"), "a/b%zz%4");
}

#[tokio::test]
async fn a_run_without_a_network_opens_nothing_new() {
    let site = Site::answering(vec![html(b"<h1>One</h1>")]).await;
    let (fetch, mut session) = (fetch(None), Session::new());
    session.offline = true;
    let session = Arc::new(session);
    let address = site.at("/x").to_string();
    let (code, said, failed) = run(&fetch, &session, &[&address]).await;
    assert_eq!((code, said.as_str()), (1, ""));
    assert!(failed.contains("may not use the network"), "{failed}");
    assert!(site.asked.lock().expect("the log").is_empty());
}

#[tokio::test]
async fn a_page_that_needs_a_browser_comes_through_the_service() {
    let site = Site::answering(vec![html(SHELL)]).await;
    let page = Page {
        from: site.at("/x"),
        title: None,
        text: "Rendered".to_owned(),
        through: Some("Tavily".to_owned()),
    };
    let (session, told) = Session::of(Some(WorkOrigin::Owner));
    let fetch = fetch(Some(Ok(("Tavily".to_owned(), page))));
    let (code, said, _) = run(&fetch, &Arc::new(session), &[site.at("/x").as_str()]).await;
    assert_eq!(code, 0);
    assert!(
        said.contains(" through Tavily. ") && said.contains("\nRendered\n"),
        "{said}"
    );
    assert_eq!(
        *told.lock().expect("told"),
        ["Read localhost through Tavily, because the page needs a browser"]
    );
}

#[tokio::test]
async fn without_a_service_the_model_is_told_to_look_elsewhere() {
    for (served, more) in [
        (None, "paste it."),
        (Some(Err("Tavily failed.".to_owned())), "failed."),
    ] {
        let site = Site::answering(vec![html(SHELL)]).await;
        let session = Arc::new(Session::new());
        let (code, _, failed) = run(&fetch(served), &session, &[site.at("/x").as_str()]).await;
        assert_eq!(code, 1);
        assert!(failed.starts_with("fetch: this page has no text without a browser."));
        assert!(failed.trim_end().ends_with(more), "{failed}");
    }
}

#[tokio::test]
async fn it_stops_when_the_call_does() {
    let invocation = Invocation::new(words(&["a.com"]), PathBuf::from("/"));
    invocation.cancel.cancel();
    let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
    assert_eq!(
        fetch(None).invoke(invocation, io).await.expect("it ran"),
        130
    );
}

#[tokio::test]
async fn only_an_address_that_nobody_vouched_for_is_checked() {
    let command = Fetch::new(Arc::default(), None);
    command.known.typed("see a.com/x", None);
    for (argv, effect) in [
        (&["https://a.com/x#y"][..], CommandEffect::Session),
        (&["a.com/x"], CommandEffect::Session),
        (&["--new", "a.com/x"], CommandEffect::Acts),
        (&["https://a.com/x?q=1"], CommandEffect::Acts),
        (&["https://b.com"], CommandEffect::Acts),
        // These are refused, and a question about them would change nothing.
        (&["http://127.0.0.1/"], CommandEffect::Session),
        (&["--what"], CommandEffect::Session),
    ] {
        assert_eq!(command.effect(&words(argv)).await, effect, "{argv:?}");
    }
    assert!(command.honors_read_only());
    assert!(command.spec().summary_words() <= 60);
}

#[tokio::test]
async fn only_what_the_owner_wrote_themselves_is_remembered() {
    let says = |from: Option<&str>| {
        UserMessageInput::new("Read https://a.com/x and\nhttps://file.com/")
            .with_from(from.map(str::to_owned))
            .with_typed("Read https://a.com/x\n\n<stdin>\nhttps://pipe.com/\n</stdin>")
    };
    for (origin, from, is_known) in [
        (Some(WorkOrigin::Owner), None, true),
        (Some(WorkOrigin::Automation), None, true),
        (Some(WorkOrigin::Owner), Some("issue #1"), false),
        (Some(WorkOrigin::Agent), None, false),
        (Some(WorkOrigin::Nested), None, false),
        (None, None, false),
    ] {
        let (session, _) = Session::of(origin);
        let state = SessionState::new();
        state.set_session_dir(Some(session.home.path().to_owned()));
        let ctx = state.ctx(&session.id(), session.home.path(), crate::ID);
        state.set_session_handle(Some(Arc::new(session)));
        let hook = Typed(Arc::default());
        let answer = hook.call(says(from), &ctx).await.expect("an answer");
        assert_eq!(answer, UserMessageAnswer::unchanged());
        let address = Address::read("a.com/x").expect("an address");
        assert_eq!(hook.0.has(&address), is_known, "{origin:?} {from:?}");
        for other in ["file.com", "pipe.com"] {
            assert!(
                !hook.0.has(&Address::read(other).expect("an address")),
                "{other}"
            );
        }
    }
}

#[test]
fn the_word_around_a_page_is_not_in_it() {
    let word = mark("text");
    assert_eq!(word.len(), 8);
    assert_ne!(word, mark("text"));
}
