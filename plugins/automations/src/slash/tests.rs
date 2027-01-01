use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    CommandDoc, Error, PageAct, PageContent, PickItem, RunState, RunStatus, SessionId, Sessions,
    Switched,
};

use super::*;
use crate::check::github::tests::given_up;
use crate::desk::tests::Office;
use crate::log::{By, Line};

/// What was on the page, and what the owner does there.
#[derive(Default)]
struct Script {
    acts: Mutex<VecDeque<PageAct>>,
    answers: Mutex<VecDeque<Option<usize>>>,
    pages: Mutex<Vec<Page>>,
    asked: Mutex<Vec<PageQuestion>>,
    said: Mutex<Vec<String>>,
    /// Where the surface went when the page closed.
    went: Mutex<Option<String>>,
    no_pages: bool,
    looks: AtomicUsize,
}

struct OnPage(Arc<Script>);

#[async_trait]
impl OpenPage for OnPage {
    async fn next(&self) -> Option<PageAct> {
        // The page is looked at a few times before anything is done to it.
        if self.0.looks.fetch_add(1, Ordering::SeqCst) % 4 != 3 {
            std::future::pending::<()>().await;
        }
        self.0.acts.lock().unwrap().pop_front()
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.asked.lock().unwrap().push(question);
        let answer = self.0.answers.lock().unwrap().pop_front();
        answer.flatten().map(PageAnswer::Chosen)
    }

    fn show(&self, page: Page) {
        self.0.pages.lock().unwrap().push(page);
    }

    fn say(&self, text: &str) {
        self.0.said.lock().unwrap().push(text.to_owned());
    }
}

struct Surface(Arc<Script>);

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.0.said.lock().unwrap().push(markdown.to_owned());
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        if self.0.no_pages {
            return Err(Error::Invalid("no pages here".to_owned()));
        }
        self.0.pages.lock().unwrap().push(page);
        Ok(Box::new(OnPage(Arc::clone(&self.0))))
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("the command never asks for the sessions")
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        let SwitchTo::Stored(stored) = to else {
            return Err(Error::Invalid("not a stored one".to_owned()));
        };
        *self.0.went.lock().unwrap() = Some(stored.id.clone());
        Ok(Switched::new(SessionId::from(stored.id)))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

fn automations(office: &Office) -> Automations {
    Automations {
        desk: office.desk.clone(),
    }
}

/// Run `/automation` with an owner who does `acts`, and gives `answers` to what is asked.
async fn page(office: &Office, acts: &[(&str, &str)], answers: &[Option<usize>]) -> Arc<Script> {
    let acts = acts
        .iter()
        .map(|(act, row)| PageAct::new(*act, vec![(*row).to_owned()]));
    let script = Arc::new(Script {
        acts: Mutex::new(acts.collect()),
        answers: Mutex::new(answers.iter().copied().collect()),
        ..Script::default()
    });
    run(office, "", &script).await;
    script
}

async fn run(office: &Office, args: &str, script: &Arc<Script>) {
    let session = FakeSession::new(|_| unreachable!("nothing asks for a snapshot"));
    AutomationSlash::new(automations(office))
        .run(args, &Surface(Arc::clone(script)), Arc::new(session))
        .await
        .expect("it ran");
}

/// The page that was up last, and what is behind its row `row`.
fn last_page(script: &Script, row: usize) -> (Browser, String) {
    let pages = script.pages.lock().unwrap();
    let page = pages.last().expect("a page");
    let PageContent::Browser { browser, sheets } = &page.content else {
        panic!("not a list");
    };
    let parts = sheets.read(row, Sheet::Details);
    let said = parts.iter().map(|part| match part {
        PagePart::Heading { text, .. } => format!("# {text}"),
        PagePart::Text { text, .. } | PagePart::Note { text } => text.clone(),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        PagePart::Entry {
            mark,
            name,
            text,
            value,
            id,
            ..
        } => format!("{} {name} | {text} | {value} -> {id}", mark.text),
        other => panic!("not on this page: {other:?}"),
    });
    (browser.clone(), said.collect::<Vec<_>>().join("\n"))
}

fn cells(browser: &Browser, row: usize) -> Vec<&str> {
    let row = &browser.rows[row];
    let cells = row.cells.iter().map(|cell| cell.text.as_str());
    [row.mark.text.as_str(), row.text.as_str()]
        .into_iter()
        .chain(cells)
        .collect()
}

async fn turned_on(office: &Office) {
    office.write("once: 2090-01-02T09:00", "");
    let now = ZonedDateTime::now();
    let all = automations(office);
    let saved = all.saved("news", &now).await.expect("it");
    all.turn_on(&saved, &now).await.expect("on");
}

#[tokio::test(start_paused = true)]
async fn an_empty_list_says_how_to_make_one() {
    let office = Office::new();
    let script = page(&office, &[], &[]).await;
    let (browser, _) = last_page(&script, 0);
    assert!(browser.rows.is_empty() && browser.facts.is_empty());
    assert!(format!("{:?}", browser.empty).contains("servo automation add"));
}

#[tokio::test(start_paused = true)]
async fn one_that_is_on_says_when_it_runs_and_what_it_may_do() {
    let office = Office::new();
    turned_on(&office).await;
    let line = Line {
        session: Some(SessionId::from("sess_old")),
        answer: Some("Two need you.".to_owned()),
        why: None,
        ..Line::skipped(
            "2020-01-02T09:00:00Z".parse().expect("a time"),
            By::Time,
            Outcome::Completed,
            "",
        )
    };
    office.desk.store.add_line("news", &line).expect("a line");
    let script = page(&office, &[], &[]).await;
    let (browser, said) = last_page(&script, 0);
    assert_eq!(browser.facts[0].text, "Today $0.00 of $25.00");
    assert_eq!(
        cells(&browser, 0),
        [
            "●",
            "news",
            "Jan 2 2090, 09:00",
            "completed, Jan 2 2020",
            "$0.00"
        ]
    );
    insta::assert_snapshot!(said);
}

#[tokio::test(start_paused = true)]
async fn a_run_that_waits_comes_first_and_its_session_can_be_opened() {
    let office = Office::new();
    turned_on(&office).await;
    let store = &office.desk.store;
    let first = std::fs::read(store.file("news")).expect("the file");
    store
        .write(&store.file("a-first"), &first)
        .expect("written");
    let all = automations(&office);
    all.run("news", false, &ZonedDateTime::now())
        .await
        .expect("a run");
    office.host.is(1, RunStatus::new(RunState::NeedsYou));
    let script = page(&office, &[(OPEN, "sess_1")], &[]).await;
    let (browser, said) = last_page(&script, 0);
    assert_eq!(
        cells(&browser, 0)[..3],
        ["?", "news", "A run waits for you"]
    );
    assert_eq!(cells(&browser, 1)[..3], ["○", "a-first", "Off"]);
    assert!(
        said.contains("It waits for you | $0.00 -> sess_1"),
        "{said}"
    );
    assert_eq!(script.went.lock().unwrap().as_deref(), Some("sess_1"));
}

#[tokio::test(start_paused = true)]
async fn it_can_be_run_and_turned_off_and_on_again() {
    let office = Office::new();
    turned_on(&office).await;
    let acts = [
        (RUN, "news"),
        (RUN, "news"),
        (OFF, "news"),
        (ON, "news"),
        (ON, "news"),
    ];
    let script = page(&office, &acts, &[None, Some(1), Some(0)]).await;
    assert_eq!(
        *script.said.lock().unwrap(),
        [
            "news has started",
            "news is off",
            "news is on. It runs next on Jan 2 2090 at 09:00"
        ]
    );
    let asked = script.asked.lock().unwrap();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[0].title, "news did not start");
    assert_eq!(
        asked[0].error.as_deref(),
        Some("A run of it is at work already.")
    );
    assert_eq!(asked[0].choices, [PageChoice::new("Close")]);
    let read_first = asked[1].page.as_ref().expect("a page to read");
    assert_eq!(read_first.path, ["Turn on automation", "news"]);
    assert!(office.entry().on);
}

#[tokio::test(start_paused = true)]
async fn a_run_past_a_limit_of_the_day_is_the_choice_of_the_owner() {
    let office = Office::new();
    office.write("once: 2090-01-02T09:00", "limits: { day_runs: 1 }\n");
    let now = ZonedDateTime::now();
    let all = automations(&office);
    let saved = all.saved("news", &now).await.expect("it");
    all.turn_on(&saved, &now).await.expect("on");
    all.run("news", false, &now).await.expect("the first");
    office.host.is(1, RunStatus::new(RunState::Completed(None)));
    all.tick(&now).await.expect("a look");

    let acts = [(RUN, "news"), (RUN, "news")];
    let script = page(&office, &acts, &[Some(1), Some(0)]).await;
    let asked = script.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].title, "Run news anyway?");
    assert!(format!("{:?}", asked[0].text).contains("can run once a day"));
    // The first answer was no.
    assert_eq!(*script.said.lock().unwrap(), ["news has started"]);
}

#[tokio::test(start_paused = true)]
async fn a_changed_file_can_only_be_looked_at_or_deleted() {
    let office = Office::new();
    turned_on(&office).await;
    office.write("once: 2091-01-02T09:00", "");
    let script = page(&office, &[(DELETE, "news")], &[Some(0)]).await;
    let (browser, said) = last_page(&script, 0);
    assert_eq!(
        cells(&browser, 0)[..3],
        ["!", "news", "Off: the file changed"]
    );
    let labels: Vec<_> = browser.rows[0]
        .actions
        .iter()
        .map(|act| act.label.as_str())
        .collect();
    assert_eq!(labels, ["Look at the change and turn it on", "Delete it"]);
    assert!(
        said.starts_with("Off: The file is not the one you approved."),
        "{said}"
    );
    assert!(office.desk.store.file("news").exists(), "they kept it");

    let script = page(&office, &[(DELETE, "news")], &[Some(1)]).await;
    assert_eq!(*script.said.lock().unwrap(), ["news was deleted"]);
    assert!(!office.desk.store.file("news").exists());
}

#[tokio::test(start_paused = true)]
async fn a_file_that_cannot_be_read_says_why() {
    let office = Office::new();
    let store = &office.desk.store;
    store.write(&store.file("bad"), b"what").expect("written");
    let script = page(&office, &[], &[]).await;
    let (browser, said) = last_page(&script, 0);
    assert_eq!(
        cells(&browser, 0)[..3],
        ["!", "bad", "Off: the file cannot be read"]
    );
    assert!(said.starts_with("Off: the file must begin with"), "{said}");
    assert!(!said.contains("# Task"), "{said}");
}

#[tokio::test(start_paused = true)]
async fn a_surface_without_pages_prints_the_list() {
    let office = Office::new();
    turned_on(&office).await;
    let script = Arc::new(Script {
        no_pages: true,
        ..Script::default()
    });
    run(&office, "", &script).await;
    let said = script.said.lock().unwrap().join("\n");
    assert!(said.contains("NAME") && said.contains("news  on"), "{said}");
    assert!(script.pages.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn it_takes_no_arguments() {
    let office = Office::new();
    let script = Arc::new(Script::default());
    run(&office, "enable news", &script).await;
    assert!(script.pages.lock().unwrap().is_empty());
    let command = AutomationSlash::new(automations(&office));
    assert_eq!(command.name(), "automation");
    assert!(!command.summary().is_empty() && !command.details().is_empty());
}

#[tokio::test]
async fn a_search_looks_at_names_and_descriptions() {
    let office = Office::new();
    turned_on(&office).await;
    let redact: Arc<Redact> = Arc::new(str::to_owned);
    let shown = Shown::read(&automations(&office), HashMap::new(), redact, true).await;
    let shown = shown.expect("a list");
    assert_eq!(shown.find("NEW"), [0]);
    assert_eq!(shown.find("read the"), [0]);
    assert!(shown.find("other").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_branch_that_it_gave_up_on_stands_first_with_its_tries() {
    let office = given_up().await;
    let script = page(&office, &[], &[]).await;
    let (browser, said) = last_page(&script, 0);
    assert_eq!(
        cells(&browser, 0)[..3],
        ["!", "news", "Gave up on 1 branch"]
    );
    assert!(said.starts_with("Gave up: "), "{said}");
    assert!(said.contains("fix (#7)"), "{said}");
    assert!(
        said.contains("#7 Lint failed on run2: gave up after 3 tries"),
        "{said}"
    );
    assert!(said.contains("| try 3   $0.00 -> sess_1"), "{said}");
}
