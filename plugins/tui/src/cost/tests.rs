use std::time::Duration;

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::palette::{Palette, Theme};
use servo_agent_plugin_sdk::{
    Estimated, ModelNames, SpendingCost, SpendingEntry, SpendingLimit, SpendingLimitKind,
    SpendingMessage, SpendingSession, Usage,
};

use super::*;
use crate::agents::fake::FakeTree;
use crate::app::Action;
use crate::history::History;
use crate::view::{self, Settled, View};

const CENT: u64 = 10_000_000_000;

/// A surface over a session that says what was spent, driven as the loop drives it.
struct Surface {
    app: App,
    watch: Watch,
    session: Arc<dyn SessionHandle>,
    tree: Arc<FakeTree>,
}

impl Surface {
    /// The screen once it has its answer.
    async fn over(report: std::result::Result<Option<SpendingReport>, String>) -> Self {
        let tree = FakeTree::of([]);
        let mut app = App::new("a/model".to_owned(), History::at(None));
        app.palette = Palette::new(Theme::dark(), true, false);
        app.cwd = "~/src/shop".to_owned();
        app.branch = None;
        let names = ModelNames::default()
            .with_model("anthropic/claude-sonnet-5", "Sonnet 5", true)
            .with_model("anthropic/claude-haiku-5", "Haiku 5", true);
        app.cost = Some(Screen::new(names));
        let session = Arc::clone(&tree) as Arc<dyn SessionHandle>;
        let mut surface = Self {
            app,
            watch: Watch::default(),
            session,
            tree,
        };
        surface.says(report).await;
        surface
    }

    /// Have the session say `report` from here on, and hear it.
    async fn says(&mut self, report: std::result::Result<Option<SpendingReport>, String>) -> bool {
        *self.tree.spent.lock().expect("held") = report;
        self.watch.follow(&self.app, &self.session);
        let news = tokio::time::timeout(Duration::from_secs(5), self.watch.next())
            .await
            .expect("it asks again");
        heard(&mut self.app, news)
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
        self.frame(120, 36)
    }

    fn narrow(&mut self) -> String {
        self.frame(80, 24)
    }

    fn wheel(&mut self, down: bool, column: u16) -> bool {
        let kind = match down {
            true => MouseEventKind::ScrollDown,
            false => MouseEventKind::ScrollUp,
        };
        self.app.wheel(&MouseEvent {
            kind,
            column,
            row: 10,
            modifiers: KeyModifiers::NONE,
        })
    }
}

fn id(name: &str) -> SessionId {
    SessionId::new(name)
}

fn entry(session: &str, message: Option<&str>, model: &str, cents: Option<u64>) -> SpendingEntry {
    let cost = cents.map(|cents| {
        let part = cents * CENT / 10;
        SpendingCost::new(part, 2 * part, 3 * part, 4 * part, 5 * part as i64)
    });
    let mut usage = Usage::default();
    usage.input_tokens = 40_000;
    usage.output_tokens = 1_200;
    usage.cached_tokens = Some(30_000);
    SpendingEntry::new(id(session), model)
        .with_message(message.map(MsgId::new))
        .with_requests(3)
        .with_usage(usage)
        .with_cost(cost)
}

/// A session that asked twice, started an agent for the first message, which started one
/// itself, and one more for the second.
fn report() -> SpendingReport {
    let mut report = SpendingReport::default();
    report.sessions = vec![
        SpendingSession::new(id("top")),
        SpendingSession::new(id("money"))
            .with_above(Some(id("top")))
            .with_label("money types".to_owned())
            .with_task("Find every place that rounds money".to_owned()),
        SpendingSession::new(id("rounding"))
            .with_above(Some(id("money")))
            .with_label("rounding".to_owned())
            .with_task("Read the tax code".to_owned()),
        SpendingSession::new(id("tests"))
            .with_above(Some(id("top")))
            .with_task("Write tests for the invoice total".to_owned()),
    ];
    report.messages = vec![
        SpendingMessage::new(MsgId::new("m1"), "Make every amount on the invoice cents"),
        SpendingMessage::new(MsgId::new("m2"), "Now add tests"),
    ];
    report.entries = vec![
        entry("top", Some("m1"), "anthropic/claude-sonnet-5", Some(40)),
        entry("top", Some("m1"), "anthropic/claude-haiku-5", Some(2))
            .with_purpose(Some("review".to_owned())),
        entry("top", Some("m2"), "anthropic/claude-sonnet-5", Some(30)),
        entry("money", Some("m1"), "anthropic/claude-haiku-5", Some(12)),
        entry("rounding", Some("m1"), "anthropic/claude-haiku-5", Some(6)),
        entry("tests", Some("m2"), "anthropic/claude-haiku-5", Some(10)),
    ];
    report.limits = vec![
        SpendingLimit::new(
            id("top"),
            SpendingLimitKind::Cost,
            Some(100 * CENT),
            500 * CENT,
        ),
        SpendingLimit::new(id("top"), SpendingLimitKind::Requests, Some(18), 20),
        SpendingLimit::new(
            id("money"),
            SpendingLimitKind::Cost,
            Some(18 * CENT),
            50 * CENT,
        ),
    ];
    report
}

/// The report with one agent on a model that has no known price.
fn unpriced() -> SpendingReport {
    let mut report = report();
    report.entries[3] = entry("money", Some("m1"), "local/qwen", None);
    report.unpriced_models = vec!["local/qwen".to_owned()];
    report.limits[0].used = None;
    report
}

#[tokio::test(start_paused = true)]
async fn the_list_is_by_agent_with_the_whole_session_beside_it() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    insta::assert_snapshot!(surface.wide());
}

#[tokio::test(start_paused = true)]
async fn an_agent_has_its_own_figures_its_limit_and_what_it_started() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.down(2);
    insta::assert_snapshot!(surface.wide());
    surface.down(1);
    let frame = surface.wide();
    assert!(frame.contains("│ rounding "), "{frame}");
    // With no room beside the list its details name what it is under.
    surface.narrow();
    surface.press(KeyCode::Enter);
    let narrow = surface.narrow();
    let path = "╭ Cost › By agent › Agent money types › Agent rounding ─";
    assert!(narrow.contains(path), "{narrow}");
    assert!(!frame.contains("it started"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn the_details_say_how_much_is_an_estimate_and_titles_are_no_requests() {
    let mut report = report();
    let before = Surface::over(Ok(Some(report.clone()))).await.wide();
    let requests = |frame: &str| {
        let line = frame.lines().find(|line| line.contains(" requests"));
        line.map(str::to_owned)
    };
    report.entries[0].estimated = Estimated::new(2, Some(4 * CENT));
    let title = entry("top", Some("m1"), "anthropic/claude-haiku-5", Some(0));
    report
        .entries
        .push(title.with_purpose(Some("title".to_owned())));
    let mut surface = Surface::over(Ok(Some(report))).await;
    let frame = surface.wide();
    assert!(requests(&frame).is_some());
    assert_eq!(requests(&frame), requests(&before));
    assert!(frame.contains("2 requests were cut off. Their"), "{frame}");
    assert!(frame.contains("is an estimate."), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn an_agent_without_a_name_goes_by_its_task_said_once() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.down(4);
    let frame = surface.wide();
    // In the details. The list has room for less.
    let task = "Write tests for the invoice total";
    assert_eq!(frame.matches(task).count(), 1, "{frame}");
}

#[tokio::test(start_paused = true)]
async fn the_other_views_are_by_message_and_by_model() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.press(KeyCode::Tab);
    surface.down(1);
    insta::assert_snapshot!("by_message", surface.wide());
    surface.press(KeyCode::Tab);
    surface.down(1);
    insta::assert_snapshot!("by_model", surface.wide());
    surface.press(KeyCode::Tab);
    assert!(surface.wide().contains("● This session only"));
    surface.press(KeyCode::BackTab);
    assert!(surface.wide().contains("  Sonnet 5 "));
}

#[tokio::test(start_paused = true)]
async fn what_was_asked_before_the_first_message_has_a_row_of_its_own() {
    let mut report = report();
    report.entries.push(entry("top", None, "a/b", Some(1)));
    let mut surface = Surface::over(Ok(Some(report))).await;
    surface.press(KeyCode::Tab);
    let frame = surface.wide();
    assert!(frame.contains("Before the first message"), "{frame}");
    surface.down(1);
    surface.wide();
    // No step of the session is that message.
    assert_eq!(surface.key(KeyCode::Enter), Action::None);
}

#[tokio::test(start_paused = true)]
async fn a_model_without_a_price_leaves_no_total_and_says_where_to_set_one() {
    let mut surface = Surface::over(Ok(Some(unpriced()))).await;
    insta::assert_snapshot!(surface.wide());
    surface.press(KeyCode::Tab);
    surface.press(KeyCode::Tab);
    surface.down(1);
    let frame = surface.wide();
    assert!(frame.contains("│ local/qwen "), "it comes first: {frame}");
}

#[tokio::test(start_paused = true)]
async fn a_log_that_cannot_be_read_leaves_no_total() {
    let mut report = report();
    report.entries.remove(4);
    report.unreadable = vec![id("rounding")];
    let mut surface = Surface::over(Ok(Some(report))).await;
    let frame = surface.wide();
    assert!(frame.contains("Cost · Unknown of $5.00"), "{frame}");
    assert!(
        frame.contains("The log of rounding could not be read"),
        "{frame}"
    );
    surface.down(2);
    let frame = surface.wide();
    assert!(frame.contains("$0.12"), "its own is known: {frame}");
    assert!(
        frame.contains("Unknown with the agent it started"),
        "{frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn enter_goes_on_to_the_steps_of_what_the_cursor_is_on() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    assert!(surface.wide().contains("Steps in /inspect"));
    let asks = |what: &str| Action::Inspect(what.to_owned());
    assert_eq!(surface.key(KeyCode::Enter), asks("cost"));
    surface.down(1);
    assert_eq!(surface.key(KeyCode::Enter), asks("cost"));
    surface.down(1);
    assert_eq!(surface.key(KeyCode::Enter), asks("cost money"));
    surface.press(KeyCode::Tab);
    surface.down(2);
    assert_eq!(surface.key(KeyCode::Enter), asks("cost m2"));
    // The steps of a model are all over the session.
    surface.press(KeyCode::Tab);
    surface.down(1);
    assert_eq!(surface.key(KeyCode::Enter), Action::None);
    assert!(!surface.wide().contains("Steps in /inspect"));
}

#[tokio::test(start_paused = true)]
async fn a_narrow_terminal_shows_the_details_over_the_list() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    insta::assert_snapshot!("narrow_list", surface.narrow());
    surface.down(2);
    surface.press(KeyCode::Enter);
    insta::assert_snapshot!("narrow_details", surface.narrow());
    // The view stays while there is no list to see it change.
    surface.press(KeyCode::Tab);
    assert!(surface.narrow().contains("By agent"));
    assert_eq!(
        surface.key(KeyCode::Enter),
        Action::Inspect("cost money".to_owned())
    );
    // Made wider, there is nothing over the list to go back from.
    surface.wide();
    surface.narrow();
    surface.press(KeyCode::Esc);
    assert!(surface.narrow().contains("Whole session"));
    surface.press(KeyCode::Esc);
    assert!(surface.app.cost.is_none());
}

#[tokio::test(start_paused = true)]
async fn the_page_keys_move_the_details() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.frame(120, 16);
    surface.press(KeyCode::PageDown);
    let frame = surface.frame(120, 16);
    assert!(frame.contains("Whole session"), "the list stays: {frame}");
    assert!(!frame.contains("Limits"), "{frame}");
    // With no details to be seen it is the list that they move.
    surface.narrow();
    surface.press(KeyCode::PageDown);
    let frame = surface.narrow();
    assert!(frame.contains("Write tests"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn it_follows_along_and_the_cursor_stays_on_its_row() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.down(4);
    assert!(!surface.says(Ok(Some(report()))).await, "nothing is new");
    let mut more = report();
    more.sessions.insert(
        1,
        SpendingSession::new(id("early"))
            .with_above(Some(id("top")))
            .with_label("early".to_owned()),
    );
    more.entries
        .push(entry("tests", Some("m2"), "a/b", Some(5)));
    assert!(surface.says(Ok(Some(more.clone()))).await);
    let frame = surface.wide();
    assert!(
        frame.contains("│ Write tests for the invoice total "),
        "{frame}"
    );
    assert!(frame.contains("$0.15"), "{frame}");
    // A failure keeps what was right a second ago.
    assert!(!surface.says(Err("gone".to_owned())).await);
    assert!(surface.wide().contains("$0.15"));
    // A row that is gone leaves the cursor on the first.
    more.sessions.pop();
    assert!(surface.says(Ok(Some(more))).await);
    assert_eq!(
        surface.key(KeyCode::Enter),
        Action::Inspect("cost".to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn with_nothing_to_show_it_says_why() {
    let mut surface = Surface::over(Ok(None)).await;
    let frame = surface.wide();
    assert!(frame.contains("needs the budgeting plugin"), "{frame}");
    let hints = frame.lines().last().unwrap_or_default().to_owned();
    assert!(!hints.contains("Enter"), "{hints}");
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Tab);
    assert_eq!(surface.key(KeyCode::Enter), Action::None);

    assert!(surface.says(Err("the log is gone".to_owned())).await);
    assert!(surface.wide().contains("the log is gone"));
    assert!(surface.says(Ok(Some(report()))).await);
    assert!(surface.wide().contains("Whole session"));
}

#[tokio::test(start_paused = true)]
async fn a_session_that_asked_nothing_yet_spent_nothing() {
    let mut empty = SpendingReport::default();
    empty.sessions = vec![SpendingSession::new(id("top"))];
    let mut surface = Surface::over(Ok(Some(empty))).await;
    let frame = surface.wide();
    assert!(frame.contains("Cost · $0.00"), "{frame}");
    assert!(!frame.contains("What it went on"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn steps_are_not_shown_while_a_command_runs() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.wide();
    surface.app.running = true;
    surface.app.status = crate::app::Status::Thinking;
    assert_eq!(surface.key(KeyCode::Enter), Action::None);
    let frame = surface.wide();
    assert!(frame.contains("A command is running"), "{frame}");
    assert!(frame.contains("still running"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn the_wheel_moves_what_the_pointer_is_over() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    surface.wide();
    assert!(surface.wheel(true, 5));
    assert!(surface.wide().contains("│ This session only "));
    assert!(surface.wheel(false, 5));
    assert!(!surface.wheel(false, 5), "the list stops at its end");
    // The details are longer than a low screen, and stop at their end as well.
    surface.frame(120, 16);
    assert!(surface.frame(120, 16).contains("Limits"));
    for _ in 0..30 {
        surface.wheel(true, 100);
        surface.frame(120, 16);
    }
    let end = surface.frame(120, 16);
    assert!(end.contains("Models"), "{end}");
    surface.wheel(false, 100);
    assert_ne!(surface.frame(120, 16), end, "it did not go past the end");
}

#[tokio::test(start_paused = true)]
async fn no_size_is_too_small_to_draw() {
    for report in [Ok(Some(unpriced())), Ok(None)] {
        let mut surface = Surface::over(report).await;
        for (width, height) in [(1, 1), (12, 5), (20, 8), (40, 10), (109, 12), (110, 9)] {
            surface.frame(width, height);
            surface.key(KeyCode::Enter);
            surface.frame(width, height);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_click_selects_a_row_then_opens_it_and_shows_a_view() {
    let mut surface = Surface::over(Ok(Some(report()))).await;
    let clicks = |surface: &mut Surface, words: &str| surface.app.clicks_on(words, 80, 24);
    assert_eq!(clicks(&mut surface, "◇ rounding"), Some(Action::None));
    let frame = surface.narrow();
    assert!(frame.contains("Enter Details"), "{frame}");
    clicks(&mut surface, "◇ rounding");
    let frame = surface.narrow();
    assert!(
        frame.contains("Esc Back to list") && frame.contains("Read the tax code"),
        "{frame}"
    );
    clicks(&mut surface, "Back to list");
    clicks(&mut surface, "By model");
    let frame = surface.narrow();
    assert!(frame.contains("Haiku 5"), "{frame}");
    assert_eq!(clicks(&mut surface, "~/src/shop"), None);
}
