use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, json};
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    Asked, CallTimeout, CancellationToken, NetworkMode, NetworkPolicy, QuestionHost, QuestionReply,
    QuestionRequest, SandboxPosture, SecretAnswer, SecretEntry, SecretStore, SecretsSlot,
    SessionId, SessionRef, Spawned, TimeoutPaused,
};
use tokio::io::AsyncReadExt as _;

use super::*;
use crate::fetch::{Address, Pages, Served, Service as _};
use crate::http::tests::{Got, PAGE, Says, Stand, page, status};

/// What the owner does with one question.
#[derive(Clone, Debug)]
enum Does {
    /// Takes the choice that starts with this.
    Picks(&'static str),
    Pastes(&'static str),
    Types(String),
    Declines,
    Cancels,
    IsAway,
    /// Never answers.
    Waits,
}

/// Goes on to the services from either of the two boxes that offer it.
const SET_UP: Does = Does::Picks("Set up a search service");

struct Owner {
    does: Mutex<Vec<Does>>,
    asked: Mutex<Vec<QuestionRequest>>,
}

#[async_trait]
impl QuestionHost for Owner {
    async fn ask_question(&self, request: &QuestionRequest) -> Result<Asked> {
        let request = request.clone().validate()?;
        self.asked.lock().expect("asked").push(request.clone());
        let does = {
            let mut does = self.does.lock().expect("a script");
            assert!(!does.is_empty(), "one question too many: {request:?}");
            does.remove(0)
        };
        // Another search that is run together with this one gets its turn.
        tokio::task::yield_now().await;
        Ok(Asked::Answered(match does {
            Does::Picks(start) => {
                let is = |choice: &&String| choice.starts_with(start);
                let choice = request.choices.iter().find(is).expect("a choice");
                QuestionReply::AnsweredChoices {
                    choices: vec![choice.clone()],
                    context: None,
                }
            }
            Does::Pastes(key) => QuestionReply::Secret(SecretAnswer::new(key)),
            Does::Types(text) => QuestionReply::Answered(text),
            Does::Declines => return Ok(Asked::Declined),
            Does::Cancels => return Ok(Asked::Cancelled),
            Does::IsAway => return Ok(Asked::Nobody("nobody".to_owned())),
            Does::Waits => std::future::pending().await,
        }))
    }
}

#[derive(Default)]
struct Store {
    kept: Mutex<BTreeMap<String, String>>,
    broken: bool,
}

impl SecretStore for Store {
    fn id(&self) -> &str {
        "test"
    }
    fn get(&self, name: &str) -> Result<Option<SecretValue>> {
        let kept = self.kept.lock().expect("a store");
        Ok(kept.get(name).map(SecretValue::new))
    }
    fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
        if self.broken {
            return Err(Error::Other("the keychain is locked".to_owned()));
        }
        let mut kept = self.kept.lock().expect("a store");
        kept.insert(name.to_owned(), value.expose_secret().to_owned());
        Ok(())
    }
    fn remove(&self, name: &str) -> Result<bool> {
        Ok(self.kept.lock().expect("a store").remove(name).is_some())
    }
    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(Vec::new())
    }
}

/// The session, whose config is one object that a write changes at once.
struct Session {
    inner: FakeSession,
    id: SessionId,
    top: SessionId,
    depth: u8,
    dir: PathBuf,
    config: Arc<Mutex<Map<String, Value>>>,
    read_only_config: bool,
    offline: bool,
    warnings: Mutex<Vec<Warning>>,
    network: Option<NetworkPolicy>,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        self.id.clone()
    }
    fn top_id(&self) -> SessionId {
        self.top.clone()
    }
    fn top_plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
        Some(self.dir.join("top").join(plugin))
    }
    fn depth(&self) -> u8 {
        self.depth
    }
    fn dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
    fn sandbox(&self) -> Option<SandboxPosture> {
        let (program, said) = ("test".to_owned(), String::new());
        let network = self.network.clone()?;
        Some(SandboxPosture::new(
            program,
            true,
            true,
            said,
            None,
            vec![],
            vec![],
            network,
            None,
            false,
            0,
        ))
    }
    fn is_offline(&self) -> bool {
        self.offline
    }
    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, spec: servo_agent_plugin_sdk::ChildSpec) -> Result<Spawned> {
        self.inner.spawn(spec).await
    }
    async fn log_warning(&self, code: &str, warning: &Warning) -> Result<()> {
        assert_eq!(code, ID);
        self.warnings
            .lock()
            .expect("warnings")
            .push(warning.clone());
        Ok(())
    }
    async fn plugin_settings(&self, plugin: &str) -> Result<Map<String, Value>> {
        assert_eq!(plugin, ID);
        Ok(self.config.lock().expect("a config").clone())
    }
    async fn save_plugin_settings(
        &self,
        _: &str,
        settings: Vec<(Vec<String>, Value)>,
    ) -> Result<PathBuf> {
        if self.read_only_config {
            return Err(Error::Other("the file is read-only".to_owned()));
        }
        let mut config = self.config.lock().expect("a config");
        for (path, value) in settings {
            match path.as_slice() {
                [one] => config.insert(one.clone(), value),
                [one, two] => config.insert(one.clone(), json!({ two.as_str(): value })),
                _ => panic!("{path:?}"),
            };
        }
        Ok(PathBuf::from("servo.json"))
    }
}

/// Counts how often the clock of a call was stopped and started again.
#[derive(Clone, Default)]
struct Clock(Arc<AtomicUsize>);

struct Runs(Arc<AtomicUsize>);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl CallTimeout for Clock {
    fn pause(&self) -> Option<TimeoutPaused> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Some(TimeoutPaused::new(Runs(Arc::clone(&self.0))))
    }
}

struct Desk {
    stand: Arc<Stand>,
    owner: Arc<Owner>,
    store: Option<Arc<Store>>,
    session: Arc<Session>,
    settings: Value,
    _dir: Arc<tempfile::TempDir>,
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Takes the key `good` and refuses any other.
fn picky(got: &Got) -> Says {
    let good = got.headers.contains("bearer good") || got.headers.contains("x-api-key: good");
    if good || got.line.starts_with("GET") {
        page()
    } else {
        status(401)
    }
}

impl Desk {
    async fn new(does: impl IntoIterator<Item = Does>) -> Self {
        Self::with(does, |_, got| picky(got)).await
    }

    async fn with(
        does: impl IntoIterator<Item = Does>,
        says: impl Fn(usize, &Got) -> Says + Send + Sync + 'static,
    ) -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let id = format!("search-{}", NEXT.fetch_add(1, Ordering::SeqCst));
        Self {
            stand: Arc::new(Stand::start(says).await),
            owner: Arc::new(Owner {
                does: Mutex::new(does.into_iter().collect()),
                asked: Mutex::default(),
            }),
            store: Some(Arc::default()),
            session: Arc::new(Session {
                inner: FakeSession::new(|_| unreachable!("nothing asks for a snapshot")),
                id: SessionId::new(id.clone()),
                top: SessionId::new(id),
                depth: 0,
                dir: dir.path().to_owned(),
                config: Arc::default(),
                read_only_config: false,
                offline: false,
                warnings: Mutex::default(),
                network: None,
            }),
            settings: json!({}),
            _dir: Arc::new(dir),
        }
    }

    fn session(&mut self) -> &mut Session {
        Arc::get_mut(&mut self.session).expect("nothing else has it")
    }

    /// An agent of this one's session, with the same person at it.
    fn agent(&self, number: usize) -> Self {
        let session = &self.session;
        Self {
            stand: Arc::clone(&self.stand),
            owner: Arc::clone(&self.owner),
            store: self.store.clone(),
            session: Arc::new(Session {
                inner: FakeSession::new(|_| unreachable!("nothing asks for a snapshot")),
                id: SessionId::new(format!("{}-{number}", session.id)),
                top: session.top.clone(),
                depth: 1,
                dir: session.dir.clone(),
                config: Arc::clone(&session.config),
                read_only_config: false,
                offline: false,
                warnings: Mutex::default(),
                network: None,
            }),
            settings: self.settings.clone(),
            _dir: Arc::clone(&self._dir),
        }
    }

    fn command(&self) -> SearchCommand {
        let slot = SecretsSlot::new();
        slot.provide(self.store.clone().map(|store| store as _));
        let Value::Object(settings) = self.settings.clone() else {
            panic!("an object");
        };
        SearchCommand {
            settings: Settings::of(settings).expect("settings"),
            secrets: slot.handle(),
            web: self.stand.web(),
            known: Arc::default(),
            given: None,
            variable: |name| (name == "GOOD_KEY").then(|| "good".to_owned()),
        }
    }

    /// What the service says to a page that needs a browser.
    async fn page(&self) -> Option<Served> {
        let session = Arc::clone(&self.session) as Arc<dyn SessionOps>;
        let address = Address::read("https://a.com/x").expect("an address");
        Pages(Arc::new(self.command()))
            .page(&address, &session)
            .await
    }

    async fn run(&self, line: &str) -> (i32, String) {
        self.run_with(line, CancellationToken::new()).await
    }

    async fn run_with(&self, line: &str, cancel: CancellationToken) -> (i32, String) {
        let argv = line.split_whitespace().map(str::to_owned).collect();
        let clock = Clock::default();
        let invocation = Invocation::new(argv, self.session.dir.clone())
            .with_session(Arc::clone(&self.session) as _)
            .with_timeout(Arc::new(clock.clone()))
            .with_cancel(cancel);
        let (mut read, write) = tokio::io::duplex(64 * 1024);
        let (mut read_error, error) = tokio::io::duplex(64 * 1024);
        let io = CommandIo::new(write, error).with_question_host(Arc::clone(&self.owner) as _);
        let code = self.command().invoke(invocation, io).await.expect("it ran");
        let mut said = String::new();
        read.read_to_string(&mut said).await.expect("its output");
        read_error
            .read_to_string(&mut said)
            .await
            .expect("its errors");
        assert_eq!(clock.0.load(Ordering::SeqCst), 0, "the clock runs again");
        (code, said)
    }

    fn asked(&self) -> Vec<QuestionRequest> {
        self.owner.asked.lock().expect("asked").clone()
    }

    fn config(&self) -> Value {
        Value::Object(self.session.config.lock().expect("a config").clone())
    }

    fn warnings(&self) -> Vec<Warning> {
        self.session.warnings.lock().expect("warnings").clone()
    }

    fn stored(&self, name: &str) -> Option<String> {
        let store = self.store.as_ref().expect("a store");
        store.kept.lock().expect("a store").get(name).cloned()
    }
}

/// Somebody else can have chosen the words, which then carry what the run has read.
#[tokio::test]
async fn a_run_without_a_network_sends_and_asks_nothing() {
    let mut desk = Desk::new([]).await;
    desk.settings = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
    desk.session().offline = true;
    let (code, said) = desk.run("rust async").await;
    assert_eq!(code, 1);
    assert!(said.contains("may not use the network"), "{said}");
    assert!(desk.stand.got().is_empty() && desk.asked().is_empty());

    desk.session().offline = false;
    assert_eq!(desk.run("rust async").await.0, 0);
}

const RESULT: &str = "\n1. Found\n   https://a.com/x\n   it is here\n";

#[tokio::test]
async fn the_first_search_asks_for_a_service_and_a_key_and_then_runs() {
    let desk = Desk::new([SET_UP, Does::Picks("Tavily"), Does::Pastes(" good\n")]).await;
    let (code, said) = desk.run("rust async").await;
    assert_eq!((code, said.ends_with(RESULT)), (0, true), "{said}");
    assert!(said.starts_with("Results from the web, through Tavily."));

    let [first, service, key] = desk.asked().try_into().expect("three questions");
    assert_eq!(first.title.as_deref(), Some("Web search"));
    assert!(first.question.ends_with("wants to search for: rust async"));
    assert!(first.question.contains("Exa may use them to train models"));
    assert_eq!(
        first.choices,
        [
            "Use Exa's free trial",
            "Set up a search service",
            "Not in this session"
        ]
    );
    assert!(first.look.only_choices);
    assert_eq!(first.look.decline.as_deref(), Some("Not in this session"));
    assert_eq!(service.title.as_deref(), Some("Set up web search"));
    assert_eq!(
        service.choices,
        [
            "Tavily      1,000 free searches a month",
            "Firecrawl   About 500 free searches a month",
            "Exa         With your key: $10 of credit a month. May need a card",
            "SearXNG     Your own server",
        ]
    );
    assert!(service.look.only_choices);
    assert_eq!(service.look.decline.as_deref(), Some("Back"));
    assert_eq!(key.title.as_deref(), Some("Set up web search: Tavily"));
    assert_eq!(
        key.question,
        "Make a key at https://app.tavily.com and paste it here.\nIt is kept in your keychain. \
         The model never sees it."
    );
    assert!(key.look.secret && key.look.warning.is_none());

    assert_eq!(desk.stand.got().len(), 1, "the waiting search is the check");
    assert_eq!(desk.stored("search/tavily").as_deref(), Some("good"));
    assert_eq!(desk.config(), json!({"strategy": "tavily"}));
    assert!(desk.warnings().is_empty());

    // Before the plugin is started again with the new config, and without another question.
    let (code, _) = desk.run("rust again").await;
    assert_eq!((code, desk.asked().len()), (0, 3));
}

#[tokio::test]
async fn a_key_that_is_refused_is_asked_for_again_and_never_kept() {
    let does = [
        SET_UP,
        Does::Picks("Exa"),
        Does::Pastes("bad"),
        Does::Declines,
        Does::Picks("Exa"),
        Does::Pastes("bad"),
        Does::Pastes("good"),
    ];
    let desk = Desk::new(does).await;
    let (code, said) = desk.run("rust").await;
    assert_eq!(code, 0, "{said}");
    let asked = desk.asked();
    let warnings: Vec<_> = asked
        .iter()
        .map(|asked| asked.look.warning.clone())
        .collect();
    let refused = Some("Exa did not accept this key.".to_owned());
    assert_eq!(
        warnings,
        [None, None, None, refused.clone(), None, None, refused]
    );
    assert!(asked[3].look.refused);
    assert_eq!(desk.stored("search/exa").as_deref(), Some("good"));
    assert!(desk.warnings().is_empty(), "the box said it");
}

#[tokio::test]
async fn a_key_that_is_there_is_used_until_it_is_refused() {
    let desk = Desk::new([SET_UP, Does::Picks("Firecrawl")]).await;
    let store = desk.store.as_ref().expect("a store");
    let put = |key: &str| store.set("search/firecrawl", &SecretValue::new(key));
    put("good").expect("stored");
    // Firecrawl has a reply of its own form, which the stand-in does not give.
    let (code, _) = tokio::time::timeout(Duration::from_secs(5), async {
        let declines = [Does::Declines, Does::Declines, Does::Declines];
        desk.owner.does.lock().expect("a script").extend(declines);
        desk.run("rust").await
    })
    .await
    .expect("it ends");
    assert_eq!(code, 1);
    let warning = desk.asked()[2].look.warning.clone().expect("a refusal");
    assert_eq!(
        warning,
        "Firecrawl was not usable: its reply could not be read."
    );
}

#[tokio::test]
async fn a_stored_key_that_works_needs_no_second_question() {
    let desk = Desk::new([SET_UP, Does::Picks("Tavily")]).await;
    let store = desk.store.as_ref().expect("a store");
    store
        .set("search/tavily", &SecretValue::new("good"))
        .expect("stored");
    let (code, _) = desk.run("rust").await;
    assert_eq!((code, desk.asked().len()), (0, 2));
    assert_eq!(desk.config(), json!({"strategy": "tavily"}));
}

#[tokio::test]
async fn a_server_of_ones_own_is_set_up_by_its_address() {
    let mut desk = Desk::new([]).await;
    let address = desk.stand.address.clone();
    *desk.owner.does.lock().expect("a script") = vec![
        SET_UP,
        Does::Picks("SearXNG"),
        Does::Types("search.example.com".to_owned()),
        Does::Types(address.clone()),
    ];
    let (code, said) = desk.run("--site a.com rust").await;
    // The address is good, and this search needs what no SearXNG server has.
    assert_eq!(code, 2, "{said}");
    assert!(said.contains("SearXNG cannot search with --site"), "{said}");
    let asked = desk.asked();
    assert!(asked[2].look.one_line && !asked[2].look.secret);
    let warning = asked[3].look.warning.as_deref();
    assert_eq!(warning, Some("The address is not a web address."));
    let expected = json!({"strategy": "searxng", "searxng": {"url": address}});
    assert_eq!(desk.config(), expected);

    desk.settings = desk.config();
    let (code, said) = desk.run("--json rust").await;
    assert_eq!(code, 0);
    assert!(said.starts_with(r#"{"strategy":"searxng","results":[{"title":"Found""#));
}

#[tokio::test]
async fn an_owner_who_wants_no_search_stops_it_for_the_session() {
    let desk = Desk::new([SET_UP, Does::Declines, Does::Picks("Not in this session")]).await;
    let (code, said) = desk.run("rust").await;
    assert_eq!(code, 1);
    assert_eq!(
        said,
        "search: web search has stopped for this session. The user chose not to use web search in \
         this session. Do not run search again: it will fail. Go on with what you have, and tell \
         the user what you could not look up.\n"
    );
    let first = said;
    let (code, said) = desk.run("rust").await;
    assert_eq!((code, said), (1, first.clone()));
    // Also when the session is opened again.
    state::forget(&desk.session.id);
    let (code, said) = desk.run("rust").await;
    assert_eq!((code, said), (1, first));
    assert_eq!((desk.asked().len(), desk.stand.got().len()), (3, 0));

    // A service in the config is a later word of theirs.
    let config = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
    let Value::Object(config) = config else {
        unreachable!("an object");
    };
    *desk.session.config.lock().expect("a config") = config;
    assert_eq!(desk.run("rust").await.0, 0);
}

#[tokio::test]
async fn an_interrupted_question_decides_nothing() {
    let does = [
        Does::Cancels,
        SET_UP,
        Does::Picks("Tavily"),
        Does::Cancels,
        Does::Declines,
    ];
    let desk = Desk::new(does).await;
    for _ in 0..2 {
        let (code, said) = desk.run("rust").await;
        assert_eq!(
            (code, said.as_str()),
            (1, "search: the search was interrupted.\n")
        );
    }
    assert!(desk.run("rust").await.1.contains("has stopped"));
}

#[tokio::test]
async fn where_nobody_is_only_that_search_fails() {
    let desk = Desk::new([
        Does::IsAway,
        Does::IsAway,
        SET_UP,
        Does::Picks("Tavily"),
        Does::Pastes("good"),
    ])
    .await;
    for _ in 0..2 {
        let (code, said) = desk.run("rust").await;
        assert_eq!(code, 1);
        assert!(
            said.contains("has not chosen a web search service"),
            "{said}"
        );
    }
    let [warning] = desk.warnings().try_into().expect("one warning");
    assert!(warning.hint.contains("search.strategy"));
    assert_eq!(desk.stand.got().len(), 0);
    assert_eq!(desk.run("rust").await.0, 0);
}

#[tokio::test]
async fn an_agent_asks_too_and_the_answer_holds_for_all() {
    let mut desk = Desk::new([Does::IsAway, Does::Declines]).await;
    desk.session().depth = 1;
    let (code, said) = desk.run("rust").await;
    assert_eq!(code, 1);
    assert!(said.contains("has to be set up from the main"), "{said}");
    let asked = desk.asked().remove(0).question;
    assert!(asked.contains("The agent wants to search for"), "{asked}");
    assert!(desk.run("rust").await.1.contains("has stopped"));
    let other = desk.agent(2);
    assert!(other.run("rust").await.1.contains("has stopped"));
    assert_eq!(desk.asked().len(), 2);

    let mut other = Desk::new([]).await;
    other.session().depth = 1;
    other.settings = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
    assert_eq!(other.run("rust").await.0, 0);
}

#[tokio::test]
async fn what_cannot_be_kept_holds_until_servo_closes() {
    let set_up = || [SET_UP, Does::Picks("Tavily"), Does::Pastes("good")];
    let mut no_store = Desk::new(set_up()).await;
    no_store.store = None;
    let mut broken = Desk::new(set_up()).await;
    broken.store = Some(Arc::new(Store {
        broken: true,
        ..Store::default()
    }));
    let mut no_config = Desk::new(set_up()).await;
    no_config.session().read_only_config = true;
    let mut variable = Desk::new(set_up()).await;
    variable.settings = json!({"tavily": {"api_key_env": "UNSET"}});
    let whys = [
        (no_store, "nowhere to keep its key", false),
        (broken, "the keychain is locked", true),
        (no_config, "the file is read-only", true),
        (variable, "its key is read from UNSET", false),
    ];
    for (desk, why, says_kept) in whys {
        for _ in 0..2 {
            assert_eq!(desk.run("rust").await.0, 0, "{why}");
        }
        let asked = desk.asked();
        assert_eq!(asked.len(), 3, "{why}");
        let said_kept = asked[2].question.contains("in your keychain");
        assert_eq!(said_kept, says_kept, "{why}");
        assert_eq!(desk.config(), json!({}), "{why}");
        let [warning] = desk.warnings().try_into().expect("one warning");
        assert!(warning.message.contains(why), "{warning:?}");
        assert!(warning.hint.contains("api_key_env"), "{warning:?}");
        assert!(!format!("{warning:?}").contains("good"));
    }
}

#[tokio::test]
async fn searches_at_once_share_one_setup() {
    let desk = Desk::new([SET_UP, Does::Picks("Tavily"), Does::Pastes("good")]).await;
    let (one, two, three) = tokio::join!(desk.run("first"), desk.run("second"), desk.run("third"));
    assert_eq!((one.0, two.0, three.0), (0, 0, 0));
    assert_eq!((desk.asked().len(), desk.stand.got().len()), (3, 3));

    let desk = Desk::new([Does::Declines]).await;
    let (one, two) = tokio::join!(desk.run("first"), desk.run("second"));
    assert!(one.1.contains("has stopped") && two.1.contains("has stopped"));
}

#[tokio::test]
async fn the_next_search_asks_when_the_one_that_asked_goes_away() {
    let desk = Desk::new([Does::Waits, Does::Declines]).await;
    let cancel = CancellationToken::new();
    let first = desk.run_with("first", cancel.clone());
    let second = async {
        while desk.asked().is_empty() {
            tokio::task::yield_now().await;
        }
        let second = desk.run("second");
        let stop = async {
            tokio::task::yield_now().await;
            cancel.cancel();
        };
        tokio::join!(second, stop).0
    };
    let (first, second) = tokio::join!(first, second);
    assert!(first.1.contains("interrupted"));
    assert!(second.1.contains("has stopped"));
    assert!(desk.asked()[1].question.ends_with("second"));
}

#[tokio::test]
async fn a_service_of_the_owners_that_fails_does_not_ask() {
    let cases = [
        (
            429,
            "its limit is reached",
            "the limit of the search service was reached",
        ),
        (401, "did not accept the key", "did not accept the key"),
        (500, "HTTP 500", "HTTP 500"),
    ];
    for (code, owner, model) in cases {
        let mut desk = Desk::with([], move |_, _| status(code)).await;
        desk.settings = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
        for _ in 0..2 {
            let (exit, said) = desk.run("rust").await;
            assert_eq!(exit, 1);
            assert!(
                said.contains(model) && said.contains("The user was told"),
                "{said}"
            );
            assert!(!said.contains("search.") || code == 500, "{said}");
        }
        let [warning] = desk.warnings().try_into().expect("one warning");
        assert!(warning.message.contains(owner), "{warning:?}");
    }
}

#[tokio::test]
async fn a_service_without_its_key_or_address_sends_nothing() {
    let cases = [
        (
            json!({"strategy": "tavily", "tavily": {"api_key_env": "UNSET"}}),
            "UNSET",
        ),
        (json!({"strategy": "exa"}), "search/exa"),
        (json!({"strategy": "searxng"}), "search.searxng.url"),
    ];
    for (settings, names) in cases {
        let mut desk = Desk::new([]).await;
        desk.settings = settings;
        let (code, said) = desk.run("rust").await;
        assert_eq!(code, 1);
        assert!(said.contains("not set up correctly"), "{said}");
        assert!(!said.contains(names), "the model cannot set it up: {said}");
        let [warning] = desk.warnings().try_into().expect("one warning");
        assert!(warning.hint.contains(names), "{warning:?}");
        assert_eq!(desk.stand.got().len(), 0);
    }
}

#[tokio::test]
async fn a_secret_is_never_searched_for() {
    let mut desk = Desk::new([]).await;
    desk.settings = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
    for line in [
        "what is hunter2",
        "--site hunter2.com rust",
        "--exclude hunter2.com rust",
    ] {
        let (code, said) = desk.run(line).await;
        assert_eq!(code, 1);
        assert!(
            said.contains("holds a secret") && !said.contains("hunter2"),
            "{said}"
        );
    }
    assert_eq!(desk.stand.got().len(), 0);
}

#[tokio::test]
async fn bad_usage_asks_nobody() {
    let desk = Desk::new([]).await;
    let (code, said) = desk.run("--limit 40 rust").await;
    assert_eq!(code, 2);
    assert!(said.starts_with("search: --limit must be"), "{said}");
    assert!(said.ends_with("Run `search --help` for the options.\n"));
}

#[tokio::test]
async fn a_long_query_leaves_room_for_the_rest_of_the_box() {
    let desk = Desk::new([Does::Declines]).await;
    desk.run(&"word ".repeat(80)).await;
    let question = desk.asked()[0].question.clone();
    let shown = question.lines().last().expect("the query");
    assert!(
        shown.chars().count() < 150 && shown.ends_with('…'),
        "{shown}"
    );
}

#[test]
fn the_help_and_the_summary_fit() {
    assert!(SUMMARY.split_whitespace().count() <= 60);
    for option in ["--limit", "--site", "--exclude", "--since", "--json"] {
        assert!(HELP.contains(option));
    }
    assert!(PAGE.contains("Found"));
}

#[tokio::test]
async fn what_a_search_found_may_be_read_without_a_check() {
    let mut desk = Desk::new([]).await;
    desk.settings = json!({ "strategy": "tavily", "tavily": { "api_key_env": "GOOD_KEY" } });
    let command = desk.command();
    let argv = vec!["rust".to_owned()];
    let invocation = Invocation::new(argv, desk.session.dir.clone())
        .with_session(Arc::clone(&desk.session) as _);
    let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
    assert_eq!(command.invoke(invocation, io).await.expect("it ran"), 0);
    assert!(
        command
            .known
            .has(&Address::read("a.com/x").expect("an address"))
    );
}

fn text_of_a_page(_: usize, got: &Got) -> Says {
    assert!(got.body.contains("https://a.com/x"), "{got:?}");
    let reply = json!({ "results": [{ "raw_content": "# One" }] });
    (200, String::new(), reply.to_string())
}

#[tokio::test]
async fn a_page_is_read_through_the_service_that_the_owner_chose() {
    let mut desk = Desk::with([], text_of_a_page).await;
    assert!(desk.page().await.is_none(), "no service is chosen");
    desk.settings = json!({ "strategy": "tavily", "tavily": { "api_key_env": "GOOD_KEY" } });
    let (name, page) = desk.page().await.expect("an answer").expect("a page");
    assert_eq!((name.as_str(), page.text.as_str()), ("Tavily", "# One"));
    assert!(desk.stand.got()[0].line.starts_with("POST /extract "));

    desk.settings["page_service"] = json!(false);
    assert!(desk.page().await.is_none(), "it is turned off");
    desk.settings["page_service"] = json!(true);
    let limits = [
        NetworkPolicy::default().with_mode(NetworkMode::Off),
        NetworkPolicy::default()
            .with_mode(NetworkMode::Open)
            .with_deny(vec![
                servo_agent_plugin_sdk::HostPort::parse("b.com").expect("a rule"),
            ]),
    ];
    for network in limits {
        desk.session().network = Some(network);
        assert!(desk.page().await.is_none(), "the network has a limit");
    }
    desk.settings = json!({ "strategy": "searxng", "searxng": { "url": "http://a.com" } });
    desk.session().network = None;
    assert!(desk.page().await.is_none(), "SearXNG reads no pages");
    desk.settings = json!({ "strategy": "exa-free" });
    assert!(desk.page().await.is_none(), "the trial reads no pages");
    assert_eq!(desk.stand.got().len(), 1);
}

#[tokio::test]
async fn a_service_that_does_not_read_a_page_says_why() {
    for (code, said, warned) in [
        (401, "did not accept the key. The user was told.", 1),
        (429, "its limit is reached. The user was told.", 1),
        (403, "it refused this page.", 0),
        (500, "HTTP 500.", 0),
    ] {
        let mut desk = Desk::with([], move |_, _| status(code)).await;
        desk.settings = json!({ "strategy": "exa", "exa": { "api_key_env": "GOOD_KEY" } });
        for _ in 0..2 {
            let failed = desk.page().await.expect("an answer").expect_err("no page");
            assert!(failed.starts_with("Exa was asked too, but "), "{failed}");
            assert!(failed.ends_with(said), "{failed}");
        }
        assert_eq!(desk.warnings().len(), warned, "{code}");
    }
}

const TRIAL: Does = Does::Picks("Use Exa's free trial");

fn free(result: &Value) -> Says {
    let message = json!({"jsonrpc": "2.0", "id": 1, "result": result});
    let body = format!("event: message\ndata: {message}\n\n");
    (200, String::new(), body)
}

fn free_page() -> Says {
    let text =
        "Title: Found\nURL: https://a.com/x\nPublished: N/A\nAuthor: N/A\nHighlights:\nit is here";
    free(&json!({"content": [{"type": "text", "text": text}]}))
}

fn free_limit() -> Says {
    free(&json!({
        "content": [{"type": "text", "text": "Create an API key"}],
        "isError": true,
        "_meta": {"ai.exa/rateLimited": true},
    }))
}

/// Exa's trial, which answers `trial` after `allowed` searches, next to services with a key.
fn trial_of(allowed: usize, trial: fn() -> Says) -> impl Fn(usize, &Got) -> Says + Send + Sync {
    let had = AtomicUsize::new(0);
    move |_, got| match got.line.starts_with("POST /mcp") {
        true if had.fetch_add(1, Ordering::SeqCst) < allowed => free_page(),
        true => trial(),
        false => picky(got),
    }
}

#[tokio::test]
async fn the_trial_needs_one_yes_and_no_key() {
    let desk = Desk::with([TRIAL], trial_of(9, free_limit)).await;
    let (code, said) = desk.run("rust async").await;
    assert_eq!((code, said.ends_with(RESULT)), (0, true), "{said}");
    assert!(said.starts_with("Results from the web, through Exa."));
    assert_eq!(desk.config(), json!({"strategy": "exa-free"}));
    assert_eq!(desk.run("rust again").await.0, 0);

    // Another session has it from the config, and an agent may use it too.
    let mut other = Desk::with([], trial_of(9, free_limit)).await;
    other.settings = desk.config();
    let (code, said) = other.run("--json rust").await;
    assert!(code == 0 && said.starts_with(r#"{"strategy":"exa-free""#));
    other.session().depth = 1;
    assert_eq!(other.run("rust").await.0, 0);
    assert_eq!((desk.asked().len(), other.asked().len()), (1, 0));
}

#[tokio::test]
async fn at_the_limit_the_search_waits_for_a_service_and_runs_with_it() {
    for allowed in [0, 1] {
        for limit in [free_limit, || status(429)] {
            let does = [
                TRIAL,
                SET_UP,
                Does::Declines,
                SET_UP,
                Does::Picks("Tavily"),
                Does::Pastes("good"),
            ];
            let desk = Desk::with(does, trial_of(allowed, limit)).await;
            for _ in 0..=allowed {
                let (code, said) = desk.run("rust").await;
                assert_eq!((code, said.ends_with(RESULT)), (0, true), "{said}");
                assert!(!said.contains("limit"), "the model is not told: {said}");
            }
            let asked = desk.asked();
            let paused = &asked[1];
            assert_eq!(paused.title.as_deref(), Some("Web search is paused"));
            assert!(
                paused
                    .question
                    .contains("the limit of that trial has been reached.")
            );
            assert_eq!(
                paused.choices,
                [
                    "Set up a search service",
                    "Continue without web search in this session"
                ]
            );
            let decline = paused.look.decline.as_deref();
            assert_eq!(decline, Some("Continue without search"));
            assert_eq!(asked[3], *paused, "Esc goes back to it");
            assert_eq!(desk.config(), json!({"strategy": "tavily"}));
            assert_eq!(desk.stand.got().len(), allowed + 2, "no second try");
            assert!(desk.warnings().is_empty());
        }
    }
}

#[tokio::test]
async fn an_owner_who_goes_on_without_search_ends_the_trial_for_the_session() {
    type Case = (fn() -> Says, &'static str, &'static str);
    let cases: [Case; 2] = [
        (
            free_limit,
            "The free search limit was reached, and",
            "has been reached",
        ),
        (
            || status(403),
            "The free search service refuses this network, and",
            "which does not work from this network",
        ),
    ];
    for (trial, model, owner) in cases {
        for leaves in [Does::Declines, Does::Picks("Continue without")] {
            let mut desk = Desk::with([leaves], trial_of(0, trial)).await;
            desk.settings = json!({"strategy": "exa-free"});
            for _ in 0..2 {
                let (code, said) = desk.run("rust").await;
                assert_eq!(code, 1);
                assert!(said.contains(model) && said.contains("Do not run search again"));
                // Also when the session is opened again.
                state::forget(&desk.session.id);
            }
            assert!(desk.asked()[0].question.contains(owner));
            assert_eq!((desk.asked().len(), desk.stand.got().len()), (1, 1));

            // A service of their own is a later word.
            let tavily = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
            let tavily = tavily.as_object().expect("an object").clone();
            *desk.session.config.lock().expect("a config") = tavily;
            assert_eq!(desk.run("rust").await.0, 0);
        }
    }
}

#[tokio::test]
async fn an_interrupted_or_unanswered_limit_decides_nothing() {
    let does = [Does::Cancels, Does::IsAway, Does::IsAway, Does::Declines];
    let mut desk = Desk::with(does, trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    assert!(desk.run("rust").await.1.contains("interrupted"));
    for _ in 0..2 {
        let (code, said) = desk.run("rust").await;
        assert_eq!(code, 1);
        assert!(said.contains("nobody is here to set up"), "{said}");
    }
    assert_eq!(desk.warnings().len(), 1);
    assert!(desk.run("rust").await.1.contains("has stopped"));
}

/// One box for the session and its agents, whoever meets the limit first.
#[tokio::test]
async fn agents_at_the_limit_share_one_box() {
    let set_up = [SET_UP, Does::Picks("Tavily"), Does::Pastes("good")];
    let mut desk = Desk::with(set_up, trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    let agents = [desk.agent(1), desk.agent(2)];
    let (one, two, own) = tokio::join!(
        agents[0].run("first"),
        agents[1].run("second"),
        desk.run("third")
    );
    assert_eq!((one.0, two.0, own.0), (0, 0, 0), "{one:?} {two:?} {own:?}");
    let asked = desk.asked();
    assert_eq!(asked.len(), 3);

    // One that is stopped decides nothing for the others, so the next one asks.
    let mut desk = Desk::with([Does::Cancels, Does::Declines], trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    let agents = [desk.agent(1), desk.agent(2), desk.agent(3)];
    let (one, two, three) = tokio::join!(
        agents[0].run("first"),
        agents[1].run("second"),
        agents[2].run("third")
    );
    let said = [one.1, two.1, three.1];
    let had = |words: &str| said.iter().filter(|said| said.contains(words)).count();
    assert_eq!((had("interrupted"), had("limit was reached")), (1, 2));
    assert_eq!(desk.asked().len(), 2);
    // Also for the session above, and once it is opened again.
    state::forget(&desk.session.id);
    assert!(desk.run("rust").await.1.contains("limit was reached"));
}

#[tokio::test]
async fn an_agent_at_the_limit_with_nobody_there_says_so_once() {
    let mut desk = Desk::with([Does::IsAway, Does::IsAway], trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    desk.session().depth = 1;
    for _ in 0..2 {
        let (code, said) = desk.run("rust").await;
        assert_eq!(code, 1);
        assert!(said.contains("set up from the main session"), "{said}");
    }
    assert_eq!(desk.warnings().len(), 1);
    let asked = desk.asked();
    let why = "This agent has stopped. To go on, set up a search service, or continue without \
               web search. Your answer holds for this session and all of its agents.";
    assert!(asked[0].question.ends_with(why), "{}", asked[0].question);
}

#[tokio::test]
async fn a_trial_that_breaks_does_not_halt() {
    let mut desk = Desk::with([], trial_of(0, || status(500))).await;
    desk.settings = json!({"strategy": "exa-free"});
    let (code, said) = desk.run("rust").await;
    assert_eq!(code, 1);
    assert!(said.contains("HTTP 500"), "{said}");
}

#[tokio::test]
async fn searches_at_the_limit_share_one_box() {
    let set_up = [SET_UP, Does::Picks("Tavily"), Does::Pastes("good")];
    let mut desk = Desk::with(set_up, trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    let (one, two, three) = tokio::join!(desk.run("first"), desk.run("second"), desk.run("third"));
    assert_eq!((one.0, two.0, three.0), (0, 0, 0));
    assert_eq!(desk.asked().len(), 3);

    let mut desk = Desk::with([Does::Declines], trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    let (one, two) = tokio::join!(desk.run("first"), desk.run("second"));
    assert!(one.1.contains("limit was reached") && two.1.contains("limit was reached"));
}

#[tokio::test]
async fn a_service_that_another_session_set_up_is_used_at_the_limit() {
    let mut desk = Desk::with([], trial_of(0, free_limit)).await;
    desk.settings = json!({"strategy": "exa-free"});
    let tavily = json!({"strategy": "tavily", "tavily": {"api_key_env": "GOOD_KEY"}});
    *desk.session.config.lock().expect("a config") = tavily.as_object().expect("one").clone();
    assert_eq!(desk.run("rust").await.0, 0);
    assert!(desk.asked().is_empty());
}

#[tokio::test]
async fn a_trial_that_cannot_be_written_down_holds_until_servo_closes() {
    let mut desk = Desk::with([TRIAL], trial_of(9, free_limit)).await;
    desk.session().read_only_config = true;
    for _ in 0..2 {
        assert_eq!(desk.run("rust").await.0, 0);
    }
    let [warning] = desk.warnings().try_into().expect("one warning");
    assert!(warning.hint.contains("exa-free"), "{warning:?}");
}
