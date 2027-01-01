use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::{
    BlobRef, BrowserRow, ChildSpec, ConfigApplied, ConfigScope, EventStream, ModelInfo, Page,
    PageContent, Registering, ReloadReport, SecretsHandle, SessionDriver, SessionId, SessionOps,
    SessionRef, SessionSnapshot, SettingChange, Sha256Hex, Sheet, Spawned, TurnId, TurnOutcome,
    host::SecretsSlot,
};
use tokio::sync::Notify;

use super::*;
use crate::config::Resolved;
use crate::slash::tests::{Edits, Said};
use crate::testing::{self, Fake, Step, eventually, store::MemoryStore};

/// Somebody at a page. A test says what they do, and looks at what they see.
#[derive(Default)]
pub(crate) struct Person {
    pages: Mutex<Vec<Page>>,
    said: Mutex<Vec<String>>,
    asked: Mutex<Vec<PageQuestion>>,
    acts: Mutex<VecDeque<Option<PageAct>>>,
    answers: Mutex<VecDeque<Option<PageAnswer>>>,
    did: Notify,
}

impl Person {
    pub(crate) fn shown(self: &Arc<Self>, page: Page) -> Box<dyn OpenPage> {
        self.pages.lock().unwrap().push(page);
        Box::new(Hands(Arc::clone(self)))
    }

    fn does(&self, action: &str, row: &str) {
        let act = PageAct::new(action, vec![row.to_owned()]);
        self.acts.lock().unwrap().push_back(Some(act));
        self.did.notify_waiters();
    }

    fn closes(&self) {
        self.acts.lock().unwrap().push_back(None);
        self.did.notify_waiters();
    }

    fn chooses(&self, choice: usize) {
        self.answers(Some(PageAnswer::Chosen(choice)));
    }

    fn types(&self, text: &str) {
        self.answers(Some(PageAnswer::Typed(text.to_owned())));
    }

    fn goes_back(&self) {
        self.answers(None);
    }

    fn answers(&self, answer: Option<PageAnswer>) {
        self.answers.lock().unwrap().push_back(answer);
        self.did.notify_waiters();
    }

    /// The row with this id on the page that is up.
    fn row(&self, id: &str) -> Option<BrowserRow> {
        let pages = self.pages.lock().unwrap();
        let PageContent::Browser { browser, .. } = &pages.last()?.content else {
            return None;
        };
        browser.rows.iter().find(|row| row.id == id).cloned()
    }

    /// What the page says of the server called `name`.
    fn state(&self, name: &str) -> String {
        let row = self.row(&format!("server {name}"));
        row.map_or("gone".to_owned(), |row| row.cells[0].text.clone())
    }

    /// What is behind the row with this id, as text.
    fn details(&self, id: &str) -> String {
        let pages = self.pages.lock().unwrap();
        let Some(PageContent::Browser { browser, sheets }) = pages.last().map(|page| &page.content)
        else {
            return String::new();
        };
        let at = browser.rows.iter().position(|row| row.id == id);
        let parts = at.map(|at| sheets.read(at, Sheet::Details));
        parts.map(|parts| text_of(&parts)).unwrap_or_default()
    }

    fn said(&self) -> Vec<String> {
        self.said.lock().unwrap().clone()
    }

    fn asked(&self) -> Vec<PageQuestion> {
        self.asked.lock().unwrap().clone()
    }
}

/// `parts` as lines, with what each field is before a colon.
pub(super) fn text_of(parts: &[PagePart]) -> String {
    let line = |part: &PagePart| match part {
        PagePart::Text { text, .. }
        | PagePart::Note { text }
        | PagePart::Heading { text, .. }
        | PagePart::Output { text } => text.clone(),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        other => format!("{other:?}"),
    };
    parts.iter().map(line).collect::<Vec<_>>().join("\n")
}

struct Hands(Arc<Person>);

impl Hands {
    async fn next_of<T>(&self, queue: impl Fn(&Person) -> &Mutex<VecDeque<T>>) -> T {
        loop {
            let did = self.0.did.notified();
            tokio::pin!(did);
            did.as_mut().enable();
            if let Some(next) = queue(&self.0).lock().unwrap().pop_front() {
                return next;
            }
            did.await;
        }
    }
}

#[async_trait]
impl OpenPage for Hands {
    async fn next(&self) -> Option<PageAct> {
        self.next_of(|person| &person.acts).await
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.asked.lock().unwrap().push(question);
        self.next_of(|person| &person.answers).await
    }

    fn show(&self, page: Page) {
        self.0.pages.lock().unwrap().push(page);
    }

    fn say(&self, text: &str) {
        self.0.said.lock().unwrap().push(text.to_owned());
    }
}

/// A session that takes up `next` as its config, at once or once its turn has ended.
struct Session {
    hub: Arc<Hub>,
    starter: Arc<Fake>,
    secrets: SecretsHandle,
    next: Mutex<Option<Resolved>>,
    turn: Option<Arc<Notify>>,
}

#[async_trait]
impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::new("here")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }
}

#[async_trait]
impl SessionDriver for Session {
    async fn ask(&self, _: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, _: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        Err(Error::Other("this session streams nothing".into()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Other("this session runs no turns".into()))
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        Err(Error::Other("this session has one model".into()))
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        let next = self.next.lock().unwrap().take();
        let next = next.ok_or_else(|| Error::Invalid("the config does not load".to_owned()))?;
        let (hub, secrets) = (Arc::clone(&self.hub), self.secrets.clone());
        let starter = Arc::clone(&self.starter);
        let Some(turn) = self.turn.clone() else {
            hub.go_by(&hub.set_up(next, secrets, starter, Registering::Changed));
            let digest = Sha256Hex::new("0".repeat(64));
            let blob = BlobRef::new("blob");
            return Ok(ConfigApplied::Now(ReloadReport::new(digest, blob)));
        };
        tokio::spawn(async move {
            turn.notified().await;
            hub.go_by(&hub.set_up(next, secrets, starter, Registering::Changed));
        });
        Ok(ConfigApplied::AfterTurn)
    }
}

/// `/mcp` opened in a session whose servers are `resolved`.
struct Desk {
    said: Said,
    person: Arc<Person>,
    session: Arc<Session>,
    setup: Arc<Setup>,
    starter: Arc<Fake>,
}

impl Desk {
    fn new(resolved: Resolved, starter: Fake) -> Self {
        Self::with(resolved, starter, SecretsHandle::new(), None)
    }

    fn with(
        resolved: Resolved,
        starter: Fake,
        secrets: SecretsHandle,
        turn: Option<Arc<Notify>>,
    ) -> Self {
        let starter = Arc::new(starter);
        let hub = Arc::<Hub>::default();
        let setup = hub.set_up(
            resolved,
            secrets.clone(),
            starter.clone(),
            Registering::Anew,
        );
        let person = Arc::new(Person::default());
        let mut said = Said::with(Edits::default());
        said.person = Some(Arc::clone(&person));
        let session = Session {
            hub,
            starter: Arc::clone(&starter),
            secrets,
            next: Mutex::default(),
            turn,
        };
        Self {
            said,
            person,
            session: Arc::new(session),
            setup,
            starter,
        }
    }

    /// The config the session finds when it is told to look.
    fn then(&self, resolved: Resolved) {
        *self.session.next.lock().unwrap() = Some(resolved);
    }

    async fn run(&self, person: impl Future<Output = ()>) {
        let screen = Screen::new(
            Arc::clone(&self.setup),
            Arc::clone(&self.session.hub),
            &self.said,
            self.session.clone(),
        );
        let person = async {
            person.await;
            self.person.closes();
        };
        let (ran, ()) = tokio::join!(screen.run(), person);
        assert!(matches!(ran.expect("runs"), Ran::Closed));
    }

    async fn until(&self, name: &str, state: &str) {
        let what = format!("{name} is {state:?}");
        eventually(&what, || async { self.person.state(name) == state }).await;
    }

    async fn says(&self, text: &str) {
        let what = format!("it says {text:?}");
        eventually(&what, || async {
            self.person.said().iter().any(|said| said.contains(text))
        })
        .await;
    }
}

fn off(mut resolved: Resolved, name: &str) -> Resolved {
    resolved.servers.get_mut(name).unwrap().def.disabled = true;
    resolved
}

fn of_project(mut resolved: Resolved, approved: bool) -> Resolved {
    for entry in resolved.servers.values_mut() {
        entry.scope = ConfigScope::Project;
        entry.file = "/repo/.servo.json".into();
        entry.default_cwd = None;
        entry.approved = approved;
    }
    resolved
}

#[tokio::test(start_paused = true)]
async fn the_page_opens_before_the_servers_are_up_and_fills_in() {
    let fake = Fake::offering().with_server("broken", Step::Refuse { retry: false });
    let fake = fake.with_server("remote", Step::NeedsLogin);
    let desk = Desk::new(
        off(
            testing::resolved(&["broken", "docs", "gone", "remote"]),
            "gone",
        ),
        fake,
    );
    desk.run(async {
        desk.until("docs", "Starting").await;
        assert_eq!(desk.person.state("gone"), "Off");
        desk.until("broken", "Did not start").await;
        desk.until("remote", "Needs a login").await;
        eventually("docs is up", || async {
            desk.person.state("docs").ends_with("tools")
        })
        .await;

        let details = desk.person.details("server broken");
        assert!(
            details.contains("The fixture refused to start"),
            "{details}"
        );
        let actions = |name: &str| {
            let row = desk.person.row(&format!("server {name}")).unwrap();
            let actions = row.actions.iter();
            actions
                .map(|action| action.label.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(actions("broken"), ["Try again", "Turn off", "Remove"]);
        assert_eq!(actions("remote"), ["Log in", "Turn off", "Remove"]);
        assert_eq!(actions("docs"), ["Restart", "Turn off", "Remove"]);
        assert_eq!(actions("gone"), ["Turn on", "Remove"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_server_that_failed_says_how_the_next_try_went() {
    let steps = [
        Step::Refuse { retry: false },
        Step::Refuse { retry: false },
        Step::Serve,
    ];
    let desk = Desk::new(testing::resolved(&["db"]), Fake::scripted(steps));
    desk.run(async {
        desk.until("db", "Did not start").await;
        desk.person.does(act::TRY_AGAIN, "server db");
        desk.says("It failed the same way.").await;
        desk.person.does(act::TRY_AGAIN, "server db");
        desk.says("db works now.").await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn turning_a_server_off_leaves_the_others_running() {
    let resolved = testing::resolved(&["one", "two"]);
    let desk = Desk::new(resolved.clone(), Fake::serving());
    desk.then(off(resolved, "one"));
    desk.run(async {
        eventually("both are up", || async { desk.starter.open() == 2 }).await;
        desk.person.does(act::TURN_OFF, "server one");
        desk.says("one is off. The model no longer sees it.").await;
        assert_eq!(desk.person.state("one"), "Off");
        eventually("one is stopped", || async { desk.starter.open() == 1 }).await;
        assert_eq!(desk.starter.attempts(), 2, "two was not started again");
    })
    .await;
    let edits = desk.said.manager.recorded();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].path, ["servers", "one", "disabled"]);
    assert_eq!(edits[0].change, SettingChange::Set(json!(true)));
}

#[tokio::test(start_paused = true)]
async fn a_server_that_is_turned_on_starts() {
    let resolved = testing::resolved(&["one"]);
    let desk = Desk::new(off(resolved.clone(), "one"), Fake::serving());
    desk.then(resolved);
    desk.run(async {
        desk.until("one", "Off").await;
        desk.person.does(act::TURN_ON, "server one");
        desk.says("one is on.").await;
        eventually("it is up", || async {
            desk.person.state("one").ends_with("tools")
        })
        .await;
    })
    .await;
    let edits = desk.said.manager.recorded();
    assert_eq!(edits[0].change, SettingChange::Remove);
}

#[tokio::test(start_paused = true)]
async fn a_change_during_a_turn_applies_when_it_ends() {
    let resolved = testing::resolved(&["one"]);
    let turn = Arc::new(Notify::new());
    let desk = Desk::with(
        resolved.clone(),
        Fake::serving(),
        SecretsHandle::new(),
        Some(Arc::clone(&turn)),
    );
    desk.then(off(resolved, "one"));
    desk.run(async {
        eventually("it is up", || async { desk.starter.open() == 1 }).await;
        desk.person.does(act::TURN_OFF, "server one");
        desk.says("It applies when this turn ends.").await;
        assert_eq!(desk.person.state("one"), "Waiting for the turn to end");
        assert!(desk.person.row("server one").unwrap().actions.is_empty());
        assert_eq!(desk.starter.open(), 1, "the turn still has it");
        turn.notify_one();
        desk.until("one", "Off").await;
        eventually("it is stopped", || async { desk.starter.open() == 0 }).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_config_that_does_not_load_is_said_and_the_page_goes_on() {
    let desk = Desk::new(testing::resolved(&["one"]), Fake::serving());
    desk.run(async {
        desk.person.does(act::TURN_OFF, "server one");
        desk.says("The session does not use it yet: the config does not load")
            .await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_projects_server_is_approved_exactly_as_it_was_shown() {
    let resolved = of_project(testing::resolved(&["deploys"]), false);
    let desk = Desk::new(resolved.clone(), Fake::serving());
    desk.then(of_project(resolved.clone(), true));
    desk.run(async {
        desk.until("deploys", "Needs approval").await;
        desk.person.does(act::REVIEW, "server deploys");
        desk.person.chooses(1);
        desk.says("Approved deploys.").await;
        eventually("it is up", || async { desk.starter.open() == 1 }).await;
    })
    .await;
    let asked = &desk.person.asked()[0];
    assert_eq!(asked.title, "Let this project use deploys?");
    assert_eq!(asked.start, 0, "it opens on Not now");
    let text = text_of(&asked.text);
    assert!(text.contains("outside the sandbox"), "{text}");
    assert!(
        text.contains("If /repo/.servo.json changes this, Servo asks again."),
        "{text}"
    );
    assert!(text.contains("Program: fixture"), "{text}");
    let digest = resolved.servers["deploys"].def.definition_sha256();
    assert_eq!(
        *desk.said.manager.approved.lock().unwrap(),
        [("deploys".to_owned(), digest.as_str().to_owned())]
    );
}

#[tokio::test(start_paused = true)]
async fn a_server_that_is_not_approved_is_not_started_nor_written() {
    let desk = Desk::new(
        of_project(testing::resolved(&["deploys"]), false),
        Fake::serving(),
    );
    desk.run(async {
        for answer in [Some(PageAnswer::Chosen(0)), None] {
            desk.person.does(act::REVIEW, "server deploys");
            desk.person.answers(answer);
        }
        eventually("it was asked twice", || async {
            desk.person.asked().len() == 2
        })
        .await;
    })
    .await;
    assert!(desk.said.manager.approved.lock().unwrap().is_empty());
    assert_eq!(desk.starter.attempts(), 0);
}

#[tokio::test(start_paused = true)]
async fn removing_a_server_is_asked_about_and_keeps_a_trusted_project_trusted() {
    let resolved = of_project(testing::resolved(&["one"]), true);
    let desk = Desk::new(resolved, Fake::serving());
    desk.then(testing::resolved(&[]));
    desk.run(async {
        desk.person.does(act::REMOVE, "server one");
        desk.person.chooses(0);
        desk.person.does(act::REMOVE, "server one");
        desk.person.chooses(1);
        desk.says("Removed one.").await;
        assert_eq!(desk.person.state("one"), "gone");
    })
    .await;
    let edits = desk.said.manager.recorded();
    assert_eq!(edits.len(), 1, "Keep changed nothing");
    assert_eq!(edits[0].change, SettingChange::Remove);
    assert!(edits[0].keep_trust);
}

#[tokio::test(start_paused = true)]
async fn a_prompt_starts_the_persons_message() {
    let desk = Desk::new(testing::resolved(&["docs"]), Fake::offering());
    desk.run(async {
        let id = "prompt docs review";
        eventually("it lists its prompts", || async {
            desk.person.row(id).is_some()
        })
        .await;
        desk.person.does(act::USE, id);
    })
    .await;
    let filled = desk.said.filled.as_ref().unwrap().lock().unwrap().clone();
    assert_eq!(filled, "/docs:review ");
}

#[tokio::test(start_paused = true)]
async fn a_resource_is_read_onto_the_page_and_taken_off_again() {
    let desk = Desk::new(testing::resolved(&["docs"]), Fake::offering());
    desk.run(async {
        let pages = || desk.person.pages.lock().unwrap().last().cloned();
        let readable = || {
            let PageContent::Browser { browser, .. } = pages()?.content else {
                return None;
            };
            let view = |row: &&BrowserRow| row.actions.iter().any(|action| action.id == act::VIEW);
            browser.rows.iter().find(view).map(|row| row.id.clone())
        };
        eventually("it lists its resources", || async { readable().is_some() }).await;
        let id = readable().unwrap();
        assert!(!desk.person.details(&id).contains("Contents"));
        desk.person.does(act::VIEW, &id);
        eventually("it is on the page", || async {
            desk.person.details(&id).contains("Contents")
        })
        .await;
        desk.person.does(act::VIEW, &id);
        eventually("it is off the page", || async {
            !desk.person.details(&id).contains("Contents")
        })
        .await;
    })
    .await;
}

fn keychain(held: &[&str]) -> (SecretsHandle, Arc<MemoryStore>) {
    let store = held
        .iter()
        .fold(MemoryStore::new(), |store, name| store.with(name, "kept"));
    let store = Arc::new(store);
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(Some(store.clone()));
    (handle, store)
}

#[tokio::test(start_paused = true)]
async fn a_program_is_added_with_its_key_in_the_keychain() {
    use servo_agent_plugin_sdk::SecretStore as _;
    let (secrets, store) = keychain(&["mcp-calendar"]);
    let desk = Desk::with(testing::resolved(&[]), Fake::serving(), secrets, None);
    desk.then(testing::resolved(&["calendar"]));
    desk.run(async {
        desk.person.does(act::ADD, "");
        desk.person.chooses(1);
        desk.person.types("npx -y @acme/calendar-mcp");
        desk.person.types("CALENDAR TOKEN");
        desk.person.types("CALENDAR_TOKEN");
        desk.person.types("s3cret");
        desk.person.types("calendar");
        desk.person.chooses(0);
        desk.says("Added calendar to").await;
        eventually("it is up", || async { desk.starter.open() == 1 }).await;
    })
    .await;

    let asked = desk.person.asked();
    let name = asked
        .iter()
        .find(|asked| asked.title == "What should it be called?");
    assert_eq!(name.unwrap().field.as_ref().unwrap().text, "calendar");
    let refused = asked.iter().find_map(|asked| asked.error.clone());
    assert_eq!(
        refused.unwrap(),
        "A variable's name has only letters, digits and _"
    );
    assert_eq!(asked[0].path, ["MCP servers", "Add a server"]);
    assert_eq!(
        asked[1].path,
        ["MCP servers", "Add a server", "Step 2 of 5"]
    );
    let key = asked.iter().find(|asked| asked.title == "What is the key?");
    assert!(key.unwrap().field.as_ref().unwrap().secret);

    let edits = desk.said.manager.recorded();
    let SettingChange::Set(entry) = &edits[0].change else {
        panic!("an entry is written");
    };
    assert_eq!(
        *entry,
        json!({
            "command": "npx",
            "args": ["-y", "@acme/calendar-mcp"],
            "env": { "CALENDAR_TOKEN": { "secret": "mcp-calendar-2" } },
        }),
        "a key that is there already is not replaced"
    );
    let held = |name: &str| store.get(name).unwrap().unwrap().expose_secret().to_owned();
    assert_eq!(held("mcp-calendar-2"), "s3cret");
    assert_eq!(held("mcp-calendar"), "kept");
}

#[tokio::test(start_paused = true)]
async fn a_key_does_not_stay_behind_when_the_server_is_not_written() {
    use servo_agent_plugin_sdk::SecretStore as _;
    let (secrets, store) = keychain(&[]);
    let mut desk = Desk::with(testing::resolved(&[]), Fake::serving(), secrets, None);
    desk.said = Said::with(Edits {
        refusal: Some("the project is not trusted"),
        ..Edits::default()
    });
    desk.said.person = Some(Arc::clone(&desk.person));
    desk.run(async {
        desk.person.does(act::ADD, "");
        desk.person.chooses(1);
        for text in ["calendar-mcp", "TOKEN", "s3cret", "calendar"] {
            desk.person.types(text);
        }
        desk.person.chooses(1);
        eventually("it is asked again", || async {
            let asked = desk.person.asked();
            asked.last().is_some_and(|asked| asked.error.is_some())
        })
        .await;
        for _ in 0..6 {
            desk.person.goes_back();
        }
    })
    .await;
    assert!(store.list().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_server_added_to_the_project_is_approved_with_it() {
    let desk = Desk::new(testing::resolved(&[]), Fake::serving());
    desk.then(of_project(testing::resolved(&["notion"]), true));
    desk.run(async {
        desk.person.does(act::ADD, "");
        desk.person.chooses(0);
        desk.person.types("mcp.notion.com");
        desk.person.types("https://mcp.notion.com/mcp");
        desk.person.types("notion");
        desk.person.chooses(1);
        desk.says("Added notion to /repo/.servo.json.").await;
    })
    .await;
    let asked = desk.person.asked();
    assert_eq!(
        asked[2].error.as_deref(),
        Some("Give an address that starts with https://")
    );
    assert_eq!(asked[2].field.as_ref().unwrap().text, "mcp.notion.com");
    let edits = desk.said.manager.recorded();
    assert_eq!(edits[0].scope, ConfigScope::Project);
    assert!(edits[0].keep_trust);
    assert_eq!(desk.said.manager.approved.lock().unwrap()[0].0, "notion");
}

#[tokio::test(start_paused = true)]
async fn going_back_from_the_first_question_adds_nothing() {
    let desk = Desk::new(testing::resolved(&[]), Fake::serving());
    desk.run(async {
        desk.person.does(act::ADD, "");
        desk.person.chooses(2);
        desk.person.goes_back();
        desk.person.goes_back();
        eventually("it was asked three times", || async {
            desk.person.asked().len() == 3
        })
        .await;
    })
    .await;
    assert!(desk.said.manager.recorded().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_login_the_person_stops_waiting_for_stores_nothing() {
    let mut resolved = testing::resolved(&["linear"]);
    // Nobody answers there, so the login is still under way when the person stops.
    resolved.servers.get_mut("linear").unwrap().def.transport = crate::config::Transport::Http {
        url: crate::config::Address::Ready("https://192.0.2.1/mcp".parse().unwrap()),
        headers: BTreeMap::new(),
        oauth: None,
        insecure: false,
    };
    let (secrets, store) = keychain(&[]);
    let fake = Fake::serving().with_server("linear", Step::NeedsLogin);
    let desk = Desk::with(resolved, fake, secrets, None);
    desk.run(async {
        desk.until("linear", "Needs a login").await;
        desk.person.goes_back();
        desk.person.does(act::LOG_IN, "server linear");
        desk.says("Stopped waiting. Nothing was stored.").await;
    })
    .await;
    use servo_agent_plugin_sdk::SecretStore as _;
    assert!(store.list().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn typed_changes_apply_to_the_session_at_once_and_leave_the_others_running() {
    let resolved = testing::resolved(&["one"]);
    let desk = Desk::new(resolved, Fake::serving());
    let one = desk.setup.connections.get("one").unwrap();
    one.tools().await.expect("up");
    desk.then(testing::resolved(&["one", "two"]));
    let hub = Arc::clone(&desk.session.hub);
    let slash = crate::slash::McpSlash::new(Arc::clone(&desk.setup), Arc::clone(&hub));
    use servo_agent_plugin_sdk::SlashCommand as _;
    slash
        .run("add two -- prog", &desk.said, desk.session.clone())
        .await
        .expect("adds");

    let printed = desk.said.printed();
    assert!(
        printed.contains("The model can use it from the next message"),
        "{printed}"
    );
    let latest = hub.used().unwrap();
    assert!(Arc::ptr_eq(&one, &latest.connections.get("one").unwrap()));
    assert_eq!(desk.starter.open(), 1);

    // A reload that nobody asked to keep anything starts them all again.
    let (secrets, starter) = (SecretsHandle::new(), desk.starter.clone());
    let anew = Registering::Anew;
    let reloaded = hub.set_up(latest.resolved.clone(), secrets, starter, anew);
    // Until that reload has succeeded, the session is as it was.
    assert!(Arc::ptr_eq(&latest, &hub.used().unwrap()));
    assert_eq!(desk.starter.open(), 1);
    hub.go_by(&reloaded);
    eventually("the server is stopped", || async {
        desk.starter.open() == 0
    })
    .await;
    assert!(!Arc::ptr_eq(
        &one,
        &reloaded.connections.get("one").unwrap()
    ));
}

/// A reload can register the plugin and then fail on something else.
#[tokio::test(start_paused = true)]
async fn a_registration_that_no_session_goes_by_changes_nothing() {
    let resolved = testing::resolved(&["one"]);
    let desk = Desk::new(resolved.clone(), Fake::serving());
    let hub = Arc::clone(&desk.session.hub);
    desk.setup
        .connections
        .get("one")
        .unwrap()
        .tools()
        .await
        .expect("up");
    for registering in [Registering::Anew, Registering::Changed] {
        let next = off(resolved.clone(), "one");
        drop(hub.set_up(
            next,
            SecretsHandle::new(),
            desk.starter.clone(),
            registering,
        ));
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        assert!(Arc::ptr_eq(&desk.setup, &hub.used().unwrap()));
        assert_eq!(desk.starter.open(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_projects_server_does_not_outlive_what_it_was_confined_by() {
    use servo_agent_plugin_sdk::{Confinement, ExecutorInfo, ProcessExecutor};
    let held_by = |sandboxed| {
        let info = ExecutorInfo::new(sandboxed, "for a test");
        let executor = ProcessExecutor::new("box", info);
        Some(Confinement::new(Arc::new(executor), Vec::new()))
    };
    let mut resolved = of_project(testing::resolved(&["one"]), true);
    resolved.servers.get_mut("one").unwrap().outside = false;
    let desk = Desk::new(resolved.clone(), Fake::serving());
    let hub = Arc::clone(&desk.session.hub);
    desk.setup
        .connections
        .set_cwd(std::path::Path::new("/repo"));
    desk.setup.connections.confine(move || held_by(false));
    let one = desk.setup.connections.get("one").unwrap();
    one.tools().await.expect("up");
    let changes = || {
        let secrets = SecretsHandle::new();
        let next = hub.set_up(
            resolved.clone(),
            secrets,
            desk.starter.clone(),
            Registering::Changed,
        );
        hub.go_by(&next);
        next
    };

    let next = changes();
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert_eq!(desk.starter.open(), 1, "it runs in the same as before");

    next.connections.confine(move || held_by(true));
    changes();
    eventually("it is stopped", || async { desk.starter.open() == 0 }).await;
    one.tools().await.expect("up again");
    assert_eq!(desk.starter.attempts(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_stops_while_the_page_is_up_is_started_again_once() {
    let steps = [Step::Serve, Step::Serve, Step::Serve];
    let desk = Desk::new(testing::resolved(&["db"]), Fake::scripted(steps));
    let up = || async { desk.starter.open() == 1 && desk.person.state("db").ends_with("tools") };
    desk.run(async {
        eventually("it is up", up).await;
        desk.starter.hang_up();
        eventually("it is started again", || async {
            desk.starter.attempts() == 2
        })
        .await;
        eventually("it is up again", up).await;
        desk.starter.hang_up();
        desk.until("db", "Did not start").await;
        assert_eq!(desk.starter.attempts(), 2);
        desk.person.does(act::TRY_AGAIN, "server db");
        desk.says("db works now.").await;
    })
    .await;
}
