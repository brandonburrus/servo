use std::time::Duration;

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use jiff::civil::date;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::palette::{Palette, Theme};
use servo_agent_plugin_sdk::{
    Estimated, MsgId, REVIEW_PURPOSE, SessionId, Skipped, SpendingCost, SpendingEntry,
    SpendingMessage, SpendingSession, Usage, UsageRow,
};

use super::*;
use crate::agents::fake::FakeTree;
use crate::app::Action;
use crate::history::History;
use crate::sessions::fake::FakeLibrary;
use crate::view::{self, Settled, View};

const CENT: u64 = 10_000_000_000;
const SONNET: &str = "anthropic/claude-sonnet-5";
const HAIKU: &str = "anthropic/claude-haiku-5";
const LOCAL: &str = "local/qwen";

/// A surface with the screen open, driven as the loop drives it, on Sunday December 27.
struct Surface {
    app: App,
    watch: Watch,
    session: Arc<dyn SessionHandle>,
    tree: Arc<FakeTree>,
    library: Option<Arc<FakeLibrary>>,
}

impl Surface {
    fn over(news: Vec<UsageNews>) -> Self {
        Self::opened(news, |screen| screen)
    }

    fn opened(news: Vec<UsageNews>, with: impl FnOnce(Screen) -> Screen) -> Self {
        let tree = FakeTree::of([]);
        *tree.spent.lock().expect("held") = Ok(Some(session()));
        let library = FakeLibrary::of([], []);
        *library.used.lock().expect("held") = news;
        let mut app = App::new("a/model".to_owned(), History::at(None));
        app.palette = Palette::new(Theme::dark(), true, false);
        app.cwd = "~/src/shop".to_owned();
        app.branch = None;
        let names = ModelNames::default()
            .with_model(SONNET, "Sonnet 5", true)
            .with_model(HAIKU, "Haiku 5", true);
        app.names = names.clone();
        let title = Some("Round invoice totals".to_owned());
        let mut screen = Screen::new(names, title, Some(PathBuf::from("/src/shop")));
        screen.today = date(2026, 12, 27);
        app.used = Some(with(screen));
        Self {
            app,
            watch: Watch::default(),
            session: Arc::clone(&tree) as Arc<dyn SessionHandle>,
            tree,
            library: Some(library),
        }
    }

    /// Hear everything that is said before a second goes by.
    async fn hear(&mut self) {
        loop {
            let library = self.library.clone();
            let library = library.map(|library| library as Arc<dyn SessionLibrary>);
            self.watch
                .follow(&self.app, &self.session, library.as_ref());
            let next = tokio::time::timeout(Duration::from_millis(500), self.watch.next());
            let Ok(news) = next.await else { return };
            heard(&mut self.app, news);
        }
    }

    fn key(&mut self, code: KeyCode) -> Action {
        self.app.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press(&mut self, code: KeyCode) {
        assert_eq!(self.key(code), Action::None);
    }

    fn down(&mut self, rows: usize) {
        for _ in 0..rows {
            self.press(KeyCode::Down);
        }
    }

    fn frame(&mut self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
        let mut settled = Settled::default();
        terminal
            .draw(|frame| settled = view::draw(frame, &View::from(&self.app)))
            .expect("the frame renders");
        self.app.settle(settled);
        let buffer = terminal.backend().buffer();
        let row = |y| -> String { (0..width).map(|x| buffer[(x, y)].symbol()).collect() };
        (0..height)
            .map(|y| row(y).trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wide(&mut self) -> String {
        self.frame(120, 30)
    }

    fn asked(&self) -> Vec<String> {
        let library = self.library.as_ref().expect("a library");
        library.did.lock().expect("held").clone()
    }

    fn wheel(&mut self, down: bool) -> bool {
        let kind = match down {
            true => MouseEventKind::ScrollDown,
            false => MouseEventKind::ScrollUp,
        };
        self.app.wheel(&MouseEvent {
            kind,
            column: 10,
            row: 10,
            modifiers: KeyModifiers::NONE,
        })
    }
}

fn used(input: u64, cached: u64, output: u64) -> Usage {
    let mut usage = Usage::default();
    usage.input_tokens = input;
    usage.output_tokens = output;
    usage.cached_tokens = Some(cached);
    usage
}

fn entry(session: &str, model: &str, cents: Option<u64>) -> SpendingEntry {
    let cost = cents.map(|cents| SpendingCost::new(cents * CENT, 0, 0, 0, 0));
    SpendingEntry::new(SessionId::new(session), model)
        .with_requests(3)
        .with_usage(used(40_000, 30_000, 1_200))
        .with_cost(cost)
}

/// What the session used: one message, an agent, and a review.
fn session() -> SpendingReport {
    let mut report = SpendingReport::default();
    report.sessions = vec![
        SpendingSession::new(SessionId::new("top")),
        SpendingSession::new(SessionId::new("agent")).with_above(Some(SessionId::new("top"))),
    ];
    report.messages = vec![SpendingMessage::new(MsgId::new("m1"), "Round the discount")];
    report.entries = vec![
        entry("top", SONNET, Some(40)),
        entry("agent", HAIKU, Some(12)),
        entry("top", HAIKU, Some(2)).with_purpose(Some(REVIEW_PURPOSE.to_owned())),
    ];
    report
}

fn row(day: &str, model: &str, requests: u64, cents: Option<u64>) -> UsageRow {
    UsageRow::new(day, model)
        .with_turns(1)
        .with_requests(requests)
        .with_usage(used(requests * 40_000, requests * 30_999, requests * 700))
        .with_cost(cents.map(|cents| cents * CENT))
}

fn rows() -> Vec<UsageRow> {
    vec![
        row("2025-12-26", SONNET, 9, Some(90)),
        row("2026-11-27", HAIKU, 5, Some(50)),
        row("2026-11-28", HAIKU, 4, Some(40)),
        row("2026-12-20", SONNET, 40, Some(1_400)),
        row("2026-12-21", SONNET, 20, Some(700)),
        row("2026-12-27", HAIKU, 1_200, Some(300)),
        row("2026-12-27", SONNET, 10, Some(350)),
    ]
}

fn of(rows: Vec<UsageRow>) -> Vec<UsageNews> {
    vec![UsageNews::Report(UsageReport::new(12, rows))]
}

#[tokio::test(start_paused = true)]
async fn it_opens_on_this_session_with_its_agents() {
    let mut surface = Surface::over(of(rows()));
    surface.hear().await;
    // Three requests each, and the review is none.
    insta::assert_snapshot!(surface.wide());
    assert!(surface.asked().is_empty(), "no other session is read");
}

#[tokio::test(start_paused = true)]
async fn it_says_how_much_is_an_estimate() {
    let cut = |requests, cents| Estimated::new(requests, Some(cents * CENT));
    let mut rows = rows();
    rows[5].estimated = cut(9, 130);
    rows[6].estimated = cut(5, 8);
    let mut surface = Surface::over(of(rows));
    surface.hear().await;
    assert!(!surface.wide().contains("cut off"), "not this session");
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    let frame = surface.wide();
    let note = "14 requests were cut off. Their $1.38 is an estimate.";
    assert!(frame.contains(note), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn enter_on_this_session_goes_on_to_cost() {
    let mut surface = Surface::over(Vec::new());
    surface.hear().await;
    surface.down(1);
    surface.press(KeyCode::Enter);
    assert!(surface.app.used.is_none());
    let mut cost = crate::cost::Watch::default();
    cost.follow(&surface.app, &surface.session);
    let news = cost.next().await;
    crate::cost::heard(&mut surface.app, news);
    let frame = surface.wide();
    assert!(frame.contains("╭ Cost · "), "{frame}");
    assert!(frame.contains("│ Sonnet 5 "), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn all_sessions_have_days_and_a_period() {
    let mut surface = Surface::over(of(rows()));
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    // November 28 is the first of the last 30 days.
    insta::assert_snapshot!("thirty_days", surface.wide());
    surface.press(KeyCode::Left);
    let frame = surface.wide();
    assert!(frame.contains("Last 7 days"), "{frame}");
    assert!(frame.contains("Mon Dec 21"), "{frame}");
    assert!(!frame.contains("Sun Dec 20"), "{frame}");
    assert!(frame.contains("$13.50"), "{frame}");
    // There is none that is shorter.
    surface.press(KeyCode::Left);
    assert!(surface.wide().contains("Last 7 days"));
    for _ in 0..3 {
        surface.press(KeyCode::Right);
    }
    let frame = surface.wide();
    assert!(frame.contains("All time"), "{frame}");
    assert!(frame.contains("Fri Dec 26, 2025"), "{frame}");
    assert_eq!(surface.asked(), ["added up everything"], "it is read once");
}

#[tokio::test(start_paused = true)]
async fn the_project_is_that_of_the_folder_of_the_session() {
    let mut surface = Surface::over(of(rows()));
    surface.press(KeyCode::Tab);
    surface.hear().await;
    assert_eq!(surface.asked(), ["added up /src/shop"]);
    assert!(surface.wide().contains("12 sessions, agents included"));
    // Both are kept while the screen is open.
    surface.press(KeyCode::Tab);
    surface.hear().await;
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    assert_eq!(
        surface.asked(),
        ["added up /src/shop", "added up everything"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_folder_that_is_not_known_has_no_project() {
    let mut surface = Surface::opened(of(rows()), |mut screen| {
        screen.project = None;
        screen
    });
    surface.press(KeyCode::Tab);
    surface.hear().await;
    let frame = surface.wide();
    assert!(
        frame.contains("the folder of this session is not known"),
        "{frame}"
    );
    assert!(surface.asked().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_day_has_its_models_and_a_model_its_days() {
    let mut surface = Surface::over(of(rows()));
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    surface.down(3);
    assert!(surface.wide().contains("Its models"));
    surface.press(KeyCode::Enter);
    insta::assert_snapshot!("a_day", surface.wide());
    // The period and the scope stay while a day is shown.
    surface.press(KeyCode::Left);
    surface.press(KeyCode::Tab);
    surface.press(KeyCode::Esc);
    let frame = surface.wide();
    assert!(frame.contains("Last 30 days"), "{frame}");
    assert!(frame.contains("Its models"), "the cursor is back: {frame}");
    surface.press(KeyCode::PageUp);
    assert!(
        !surface.wide().contains("Its "),
        "a total has nothing in it"
    );
    surface.press(KeyCode::Enter);
    surface.down(1);
    assert!(surface.wide().contains("Its days"));
    surface.press(KeyCode::Enter);
    insta::assert_snapshot!("a_model", surface.wide());
    surface.press(KeyCode::Right);
    assert!(surface.wide().contains("Fri Dec 26, 2025"));
    surface.press(KeyCode::Esc);
    surface.press(KeyCode::Esc);
    assert!(surface.app.used.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_model_without_a_price_leaves_the_least_it_can_be() {
    let mut rows = rows();
    rows.push(row("2026-12-27", LOCAL, 3, None));
    let mut surface = Surface::over(of(rows));
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    insta::assert_snapshot!(surface.wide());
}

#[tokio::test(start_paused = true)]
async fn this_session_has_no_total_without_a_price_as_in_cost() {
    let mut surface = Surface::over(Vec::new());
    let mut report = session();
    report.entries.push(entry("agent", LOCAL, None));
    *surface.tree.spent.lock().expect("held") = Ok(Some(report));
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("Usage · Unknown"), "{frame}");
    assert!(!frame.contains("At least"), "{frame}");
    surface.down(1);
    surface.press(KeyCode::Enter);
    assert!(surface.app.cost.is_some());
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_cannot_be_read_leaves_this_session_without_a_total() {
    let mut surface = Surface::over(Vec::new());
    let mut report = session();
    report.unreadable = vec![SessionId::new("lost")];
    *surface.tree.spent.lock().expect("held") = Ok(Some(report));
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("Usage · Unknown"), "{frame}");
    assert!(
        frame.contains("1 session could not be read and is not counted: lost"),
        "{frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn what_is_not_counted_is_said() {
    let unread = ["a", "b", "c", "d"].map(|id| Skipped::new(SessionId::new(id), "cut off"));
    let report = UsageReport::new(12, rows())
        .with_unread(unread.to_vec())
        .with_unplaced(2);
    let mut surface = Surface::over(vec![UsageNews::Report(report)]);
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    let frame = surface.wide();
    assert!(
        frame.contains("4 sessions could not be read and are not counted: a, b, c, and 1 more"),
        "{frame}"
    );
    assert!(frame.contains("2 sessions are left out"), "{frame}");
    // On a short terminal the last row brings them along.
    assert!(!surface.frame(120, 16).contains("left out"));
    surface.press(KeyCode::Up);
    let frame = surface.frame(120, 16);
    assert!(frame.contains("left out"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn deleted_sessions_are_counted_beside_the_stored_ones() {
    for (deleted, said) in [
        (38, "12 sessions and 38 deleted ones, agents included"),
        (1, "12 sessions and 1 deleted one, agents included"),
        (0, "12 sessions, agents included"),
    ] {
        let report = UsageReport::new(12, rows()).with_deleted(deleted);
        let mut surface = Surface::over(vec![UsageNews::Report(report)]);
        surface.press(KeyCode::BackTab);
        surface.hear().await;
        let frame = surface.wide();
        assert!(frame.contains(said), "{frame}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_reading_says_how_far_it_is_and_can_be_stopped() {
    let mut surface = Surface::over(vec![UsageNews::Read { done: 40, of: 612 }]);
    surface.press(KeyCode::BackTab);
    assert!(surface.wide().contains("Reading the sessions"));
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("Reading 40 of 612 sessions"), "{frame}");
    assert!(frame.contains("Stop"), "{frame}");
    surface.press(KeyCode::Esc);
    surface.hear().await;
    assert!(surface.watch.logs.is_none(), "nobody reads on");
    assert!(
        surface
            .wide()
            .contains("Round invoice totals, with 1 agent")
    );
    // It starts over.
    surface.press(KeyCode::BackTab);
    assert!(surface.wide().contains("Reading the sessions"));
    surface.hear().await;
    assert_eq!(surface.asked().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn closing_the_screen_ends_the_reading() {
    let mut surface = Surface::over(vec![UsageNews::Read { done: 1, of: 2 }]);
    surface.press(KeyCode::Tab);
    surface.hear().await;
    assert!(surface.watch.logs.is_some());
    surface.app.used = None;
    surface.hear().await;
    assert!(surface.watch.logs.is_none());
    assert!(!heard(
        &mut surface.app,
        News::Logs(0, Ok(UsageNews::Read { done: 2, of: 2 }))
    ));
}

#[tokio::test(start_paused = true)]
async fn since_opens_on_all_sessions_from_that_day_on() {
    let day = date(2026, 12, 20);
    let mut surface = Surface::opened(of(rows()), |screen| screen.since(day));
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("12 sessions, agents included"), "{frame}");
    assert!(frame.contains("Since Dec 20, 2026"), "{frame}");
    assert!(!frame.contains("Sat Nov 28"), "{frame}");
    surface.press(KeyCode::Right);
    assert!(surface.wide().contains("Last 30 days"));
    // An older day goes after the periods that are shorter.
    let mut surface = Surface::opened(of(rows()), |screen| screen.since(date(2026, 1, 1)));
    surface.hear().await;
    surface.press(KeyCode::Left);
    assert!(surface.wide().contains("Last 30 days"));
    surface.press(KeyCode::Right);
    surface.press(KeyCode::Right);
    assert!(surface.wide().contains("All time"));
}

#[test]
fn only_a_day_can_follow_since() {
    assert_eq!(since_named(""), Some(None));
    let day = Some(Some(date(2026, 12, 1)));
    assert_eq!(since_named("--since 2026-12-01"), day);
    assert_eq!(since_named(" --since=2026-12-01 "), day);
    for other in [
        "--since",
        "--since 2026-13-01",
        "--since 2026-12-01T10:00:00",
        "--since2026-12-01",
        "2026-12-01",
        "week",
    ] {
        assert_eq!(since_named(other), None, "{other}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_time_without_any_request_says_so() {
    let mut surface = Surface::over(of(Vec::new()));
    surface.press(KeyCode::Tab);
    surface.hear().await;
    let frame = surface.wide();
    assert!(
        frame.contains("Nothing was asked of a model in this time."),
        "{frame}"
    );
    *surface.tree.spent.lock().expect("held") = Ok(Some(SpendingReport::default()));
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    let frame = surface.wide();
    assert!(
        frame.contains("Nothing was asked of a model yet."),
        "{frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn without_anything_that_counts_it_says_what_is_needed() {
    let mut surface = Surface::over(Vec::new());
    *surface.tree.spent.lock().expect("held") = Ok(None);
    let library = surface.library.as_ref().expect("a library");
    library.refuses("budgeting is off");
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("needs the budgeting plugin"), "{frame}");
    surface.press(KeyCode::Enter);
    assert!(surface.app.used.is_some(), "there is nothing to go on to");
    surface.press(KeyCode::Tab);
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("budgeting is off"), "{frame}");
    surface.library = None;
    surface.press(KeyCode::Tab);
    surface.hear().await;
    let frame = surface.wide();
    assert!(frame.contains("cannot be read from here"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_session_that_cannot_say_does_not_take_back_what_it_said() {
    let mut surface = Surface::over(Vec::new());
    *surface.tree.spent.lock().expect("held") = Err("the host is gone".to_owned());
    surface.hear().await;
    assert!(surface.wide().contains("the host is gone"));
    *surface.tree.spent.lock().expect("held") = Ok(Some(session()));
    tokio::time::sleep(AGAIN).await;
    surface.hear().await;
    assert!(surface.wide().contains("Sonnet 5"));
    *surface.tree.spent.lock().expect("held") = Err("the host is gone".to_owned());
    tokio::time::sleep(AGAIN).await;
    surface.hear().await;
    assert!(surface.wide().contains("Sonnet 5"));
}

#[tokio::test(start_paused = true)]
async fn a_narrow_terminal_leaves_out_what_there_is_no_room_for() {
    let mut surface = Surface::over(of(rows()));
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    insta::assert_snapshot!("eighty_columns", surface.frame(80, 24));
    let frame = surface.frame(44, 24);
    assert!(!frame.contains("Input"), "{frame}");
    assert!(frame.contains("$27.90"), "{frame}");
    // Too small for a box.
    surface.frame(20, 6);
}

#[tokio::test(start_paused = true)]
async fn the_wheel_and_the_page_keys_stop_at_the_ends() {
    let mut surface = Surface::over(of(rows()));
    surface.press(KeyCode::BackTab);
    surface.hear().await;
    surface.wide();
    assert!(!surface.wheel(false));
    assert!(surface.wheel(true));
    assert!(surface.wide().contains("Its days"));
    surface.press(KeyCode::PageDown);
    assert!(surface.wide().contains("Its models"));
    assert!(!surface.wheel(true));
    // The keys go round.
    surface.down(1);
    assert!(!surface.wide().contains("Its "));
}

#[tokio::test(start_paused = true)]
async fn a_click_shows_a_scope() {
    let mut surface = Surface::over(Vec::new());
    let done = surface.app.clicks_on("All sessions", 120, 36);
    assert!(done.is_some());
    let frame = surface.wide();
    assert!(frame.contains("Reading the sessions"), "{frame}");
}

/// Every screen holds the keys, so its keys are taught whatever the status line shows.
#[test]
fn the_usage_screen_has_its_keys_taught() {
    let surface = Surface::over(Vec::new());
    assert!(crate::view::View::from(&surface.app).boxed());
}
