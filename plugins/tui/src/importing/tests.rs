use std::sync::Mutex;

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{FrontendServices as _, FrontendStart, ImportFrom, ImportRow};

use super::*;
use crate::opening::tests::Desk;
use crate::setup::tests::{band, said_by, with_imports};

/// What other tools have, and what was brought of it.
#[derive(Default)]
struct Setups {
    rows: Vec<ImportRow>,
    said: Option<String>,
    tools: Vec<&'static str>,
    /// How often writing fails before it goes through.
    fails: Mutex<usize>,
    brought: Mutex<Vec<Vec<usize>>>,
    looked: Mutex<Vec<Option<String>>>,
}

impl Setups {
    fn brought(&self) -> Vec<Vec<usize>> {
        self.brought.lock().unwrap().clone()
    }
}

/// The offer of [`Setups`].
struct Found(Arc<Setups>);

#[async_trait]
impl ImportOffer for Found {
    fn rows(&self) -> &[ImportRow] {
        &self.0.rows
    }

    fn said(&self) -> Option<String> {
        self.0.said.clone()
    }

    fn warning(&self, chosen: &[usize]) -> Option<String> {
        (chosen.len() > 2).then(|| "~/.servo/AGENTS.md would be too long.".to_owned())
    }

    async fn bring(&self, chosen: &[usize]) -> Result<ImportReport> {
        let mut fails = self.0.fails.lock().unwrap();
        if *fails > 0 {
            *fails -= 1;
            return Err(Error::Other("the disk is full".to_owned()));
        }
        self.0.brought.lock().unwrap().push(chosen.to_vec());
        let place = ("~/.servo/AGENTS.md".to_owned(), "9 lines added".to_owned());
        let places = if chosen.is_empty() {
            Vec::new()
        } else {
            vec![place]
        };
        Ok(ImportReport::new(chosen.len(), places))
    }
}

struct Looks(Arc<Setups>);

#[async_trait]
impl ImportAdmin for Looks {
    async fn first_offer(&self) -> Result<Vec<String>> {
        Ok(self.0.tools.iter().map(|&tool| tool.to_owned()).collect())
    }

    async fn look(&self, only: Option<&str>) -> Result<Arc<dyn ImportOffer>> {
        let mut looked = self.0.looked.lock().unwrap();
        looked.push(only.map(str::to_owned));
        Ok(Arc::new(Found(Arc::clone(&self.0))))
    }
}

fn setups() -> Setups {
    use ImportState::{NotCopied, Ticked, Unticked, Works};
    let row = |under: &str, name: &str, state, note: &str| {
        ImportRow::new(under, name, state).with_note(note.to_owned())
    };
    Setups {
        rows: vec![
            row(
                "Claude Code",
                "Instructions",
                Ticked,
                "~/.claude/CLAUDE.md, 9 lines",
            )
            .with_details(vec!["Added to the end of ~/.servo/AGENTS.md.".to_owned()])
            .with_whole(Some(ImportWhole::Text("Prefer small commits.".to_owned()))),
            row("Claude Code", "MCP server", Ticked, "files  files-mcp")
                .with_one_of(Some("files".to_owned())),
            row(
                "Claude Code",
                "2 allowed commands",
                Unticked,
                "npm test, ls",
            )
            .with_details(vec![
                "Not ticked: these would run without a question.".to_owned(),
            ]),
            row("Cursor", "MCP server", Unticked, "files  other")
                .with_one_of(Some("files".to_owned())),
            row("Works already", "3 skills", Works, "read where they are"),
            row(
                "Not copied",
                "1 hook",
                NotCopied,
                "each tool gives them other input",
            ),
        ],
        tools: vec!["Claude Code", "Cursor"],
        ..Setups::default()
    }
}

type Doing = tokio::task::JoinHandle<Result<Option<ImportReport>>>;

/// `/import` in an open session.
async fn asked(setups: &Arc<Setups>, only: Option<&'static str>) -> (Desk, Doing) {
    let imports = Some(Arc::new(Looks(Arc::clone(setups))) as Arc<dyn ImportAdmin>);
    let desk = Desk::on(FrontendStart::default(), None, None, imports);
    desk.host.goes_on();
    desk.ready().await;
    let shared = Arc::clone(&desk.shared);
    let doing = tokio::spawn(async move { shared.import_setup(only).await });
    (desk, doing)
}

fn press(desk: &Desk, code: KeyCode) {
    desk.press(code, KeyModifiers::NONE);
}

#[tokio::test(start_paused = true)]
async fn the_list_has_what_can_be_ticked_and_what_cannot() {
    let setups = Arc::new(setups());
    let (desk, doing) = asked(&setups, Some("claude")).await;
    desk.step("Nothing is written").await;
    insta::assert_snapshot!("list", band(&desk));
    // Of two that share a name, a tick on one takes it off the other.
    for _ in 0..3 {
        press(&desk, KeyCode::Down);
    }
    press(&desk, KeyCode::Char(' '));
    desk.step("Bring 2").await;
    press(&desk, KeyCode::Up);
    press(&desk, KeyCode::Char(' '));
    desk.step("would be too long").await;
    insta::assert_snapshot!("ticked", band(&desk));
    assert!(setups.brought().is_empty(), "nothing is written yet");
    desk.enter();
    let report = doing.await.unwrap().unwrap().expect("a report");
    assert_eq!(report.brought, 3);
    assert_eq!(setups.brought(), [[0, 2, 3]]);
    assert_eq!(*setups.looked.lock().unwrap(), [Some("claude".to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn leaving_the_list_writes_nothing() {
    let setups = Arc::new(setups());
    let (desk, doing) = asked(&setups, None).await;
    desk.step("Nothing is written").await;
    desk.escape();
    assert_eq!(doing.await.unwrap().unwrap(), None);
    assert!(setups.brought().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_whole_text_is_read_without_losing_a_tick() {
    let setups = Arc::new(setups());
    let (desk, doing) = asked(&setups, None).await;
    desk.step("Nothing is written").await;
    press(&desk, KeyCode::Char(' '));
    desk.step("Bring 1").await;
    press(&desk, KeyCode::Char('v'));
    desk.shows("Prefer small commits.").await;
    desk.escape();
    desk.step("Bring 1").await;
    desk.enter();
    doing.await.unwrap().unwrap().expect("a report");
    assert_eq!(setups.brought(), [[1]]);
}

#[tokio::test(start_paused = true)]
async fn nothing_to_bring_is_said_without_a_list() {
    let setups = Arc::new(Setups {
        said: Some("No setup of Pi was found on this computer.".to_owned()),
        ..Setups::default()
    });
    let (desk, doing) = asked(&setups, Some("pi")).await;
    assert_eq!(doing.await.unwrap().unwrap(), None);
    desk.shows("No setup of Pi was found").await;
}

#[tokio::test(start_paused = true)]
async fn servo_import_opens_no_session() {
    let setups = Arc::new(setups());
    let imports = Some(Arc::new(Looks(Arc::clone(&setups))) as Arc<dyn ImportAdmin>);
    let from = ImportFrom::Tool("cursor".to_owned());
    let start = FrontendStart::default().with_import(Some(from));
    let desk = Desk::on(start, None, None, imports);
    desk.step("Nothing is written").await;
    assert!(!desk.host.open.asked());
    desk.enter();
    assert_eq!(desk.running.await.unwrap().unwrap(), 0);
    assert_eq!(setups.brought(), [[0, 1]]);
    assert_eq!(*setups.looked.lock().unwrap(), [Some("cursor".to_owned())]);
}

fn looks(setups: &Arc<Setups>) -> Arc<dyn ImportAdmin> {
    Arc::new(Looks(Arc::clone(setups)))
}

#[tokio::test(start_paused = true)]
async fn a_first_setup_asks_once_and_writes_with_the_rest() {
    let setups = Arc::new(setups());
    let (admin, desk, doing) = with_imports(looks(&setups)).await;
    desk.enter();
    desk.step("Bring your setup from Claude Code and Cursor?")
        .await;
    insta::assert_snapshot!("first_setup", band(&desk));
    assert!(
        setups.looked.lock().unwrap().is_empty(),
        "nothing is read yet"
    );
    desk.enter();
    desk.step("Nothing is written").await;
    // Back asks again, and the list is there again.
    desk.escape();
    desk.step("Bring your setup from Claude Code and Cursor?")
        .await;
    desk.enter();
    desk.step("Nothing is written").await;
    assert!(admin.added().is_empty(), "nor is the provider");
    desk.enter();
    let said = said_by(doing).await;
    assert!(said.contains("Brought 2 things"), "{said}");
    assert_eq!(setups.brought(), [[0, 1]]);
    assert_eq!(admin.added().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn not_now_and_escape_say_where_to_find_it_later() {
    for down in [true, false] {
        let setups = Arc::new(setups());
        let (admin, desk, doing) = with_imports(looks(&setups)).await;
        desk.enter();
        desk.step("Bring your setup from").await;
        match down {
            true => {
                press(&desk, KeyCode::Down);
                desk.enter();
            }
            false => desk.escape(),
        }
        let said = said_by(doing).await;
        assert!(
            said.ends_with("/import brings your setup from other tools whenever you like"),
            "{said}"
        );
        assert_eq!(admin.added().len(), 1);
        assert!(setups.looked.lock().unwrap().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_first_setup_goes_on_when_nothing_could_be_written() {
    for (again, brought) in [(true, 1), (false, 0)] {
        let setups = Arc::new(Setups {
            fails: Mutex::new(1),
            ..setups()
        });
        let (admin, desk, doing) = with_imports(looks(&setups)).await;
        desk.enter();
        desk.step("Bring your setup from").await;
        desk.enter();
        desk.step("Nothing is written").await;
        desk.enter();
        desk.step("the disk is full").await;
        assert_eq!(admin.added().len(), 1, "the provider is there");
        if !again {
            press(&desk, KeyCode::Down);
        }
        desk.enter();
        doing.await.unwrap().unwrap().expect("it is set up");
        assert_eq!(setups.brought().len(), brought);
    }
}

#[tokio::test(start_paused = true)]
async fn a_first_setup_without_other_tools_does_not_ask() {
    let setups = Arc::new(Setups::default());
    let (_, desk, doing) = with_imports(looks(&setups)).await;
    desk.enter();
    let said = said_by(doing).await;
    assert!(!said.contains("/import"), "{said}");
}
