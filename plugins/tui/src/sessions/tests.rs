use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::{FrontendHost, RunningState, SessionLibrary, Sessions, StorageAdmin};
use std::sync::Arc;

use super::fake::{FakeLibrary, failed, finished, runs, saved};
use super::watch::Heard;
use super::*;
use crate::app::{Action, App};
use crate::history::History;
use crate::surface::Shared;
use crate::view::View;

mod archiving;
mod compose;
mod deleting;
mod elsewhere;
mod preview;
mod searching;

/// 2026-12-26T12:00:00Z.
const NOW: u64 = 1_798_286_400_000;

/// A project that is not a repository, so only its own folder is it.
const HERE: &str = "/work/servo";

/// A surface with the screen up, driven as the loop drives it, with the clock stopped.
struct Surface {
    app: App,
    watch: Watch,
    library: Arc<FakeLibrary>,
    /// What the watch is given to work with. Its app is not the one on screen.
    shared: Arc<Shared>,
}

impl Surface {
    /// The screen over the session `open`, once both lists have arrived.
    async fn over(library: Arc<FakeLibrary>) -> Self {
        let mut surface = Self::empty(library);
        surface.turn().await;
        surface.turn().await;
        surface
    }

    fn empty(library: Arc<FakeLibrary>) -> Self {
        let mut app = App::new("a/model".to_owned(), History::at(None));
        app.cwd = "~/src/servo".to_owned();
        app.branch = Some("main".to_owned());
        let open = Some(SessionId::new("open"));
        let shared = Shared::detached_with(
            App::new(String::new(), History::at(None)),
            FrontendHost::new(Arc::clone(&library) as Arc<dyn Sessions>)
                .with_library(Arc::clone(&library) as Arc<dyn SessionLibrary>)
                .with_storage(Arc::clone(&library) as Arc<dyn StorageAdmin>),
        );
        app.sessions = Some(Screen::new(&app, HERE.into(), open, shared.drafts()));
        app.sessions.as_mut().expect("it is up").now_ms = NOW;
        Self {
            app,
            watch: Watch::default(),
            library,
            shared: Arc::new(shared),
        }
    }

    /// One pass of the loop: wait for whatever is next, and put it on the screen.
    async fn turn(&mut self) -> Heard {
        let library = Arc::clone(&self.library) as Arc<dyn SessionLibrary>;
        self.watch
            .follow(self.app.sessions.as_mut(), Some(&library));
        let news = tokio::time::timeout(std::time::Duration::from_secs(5), self.watch.next())
            .await
            .expect("something is waited for");
        let drafts = self.shared.drafts();
        self.watch.heard(self.app.sessions.as_mut(), &drafts, news)
    }

    /// Passes of the loop until the frame shows `text`.
    async fn until(&mut self, text: &str) -> String {
        for _ in 0..32 {
            let frame = self.frame(80, 24);
            if frame.contains(text) {
                return frame;
            }
            self.turn().await;
        }
        panic!("never drew {text:?}:\n{}", self.frame(80, 24));
    }

    fn press(&mut self, code: KeyCode) -> Option<Chosen> {
        self.chord(code, KeyModifiers::NONE)
    }

    fn ctrl(&mut self, letter: char) -> Option<Chosen> {
        self.chord(KeyCode::Char(letter), KeyModifiers::CONTROL)
    }

    /// Press a key, and give the session that is to be opened for it.
    fn chord(&mut self, code: KeyCode, held: KeyModifiers) -> Option<Chosen> {
        match self.app.key(KeyEvent::new(code, held)) {
            Action::Sessions(Ask::Open(chosen)) => Some(chosen),
            Action::Sessions(ask) => {
                self.watch.ask(ask, &self.shared);
                None
            }
            _ => None,
        }
    }

    /// Search for `text`, whether or not something was searched for before.
    fn finds(&mut self, text: &str) {
        if self.screen().searching {
            self.press(KeyCode::Esc);
        }
        self.press(KeyCode::Char('/'));
        self.types(text);
    }

    fn types(&mut self, text: &str) {
        for ch in text.chars() {
            self.press(KeyCode::Char(ch));
        }
    }

    /// Pick what `Ctrl+K` lists under `label`.
    fn does(&mut self, label: &str) {
        self.ctrl('k');
        let frame = self.frame(80, 24);
        assert!(frame.contains(label), "{frame}");
        let act = match label {
            "Stop" => Act::Stop,
            "Mark as seen" => Act::Seen,
            "Rename" => Act::Rename,
            "Keep its files" | "Stop keeping its files" => Act::Keep,
            "Export as Markdown" => Act::Export,
            "Archive" | "Unarchive" => Act::Archive,
            "Delete" => Act::Delete,
            _ => Act::Scope,
        };
        let at = self
            .screen()
            .acts()
            .iter()
            .position(|listed| *listed == act);
        for _ in 0..at.expect("it is listed") {
            self.press(KeyCode::Down);
        }
        self.press(KeyCode::Enter);
    }

    fn screen(&self) -> &Screen {
        self.app.sessions.as_ref().expect("the screen is up")
    }

    fn picked(&self) -> &str {
        self.screen().selected().map_or("", |row| row.id.as_str())
    }

    fn ids(&self) -> Vec<&str> {
        self.screen()
            .rows
            .iter()
            .map(|row| row.id.as_str())
            .collect()
    }

    /// The whole surface as it is drawn.
    fn frame(&self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
        terminal
            .draw(|frame| {
                crate::view::draw(frame, &View::from(&self.app));
            })
            .expect("the frame renders");
        let buffer = terminal.backend().buffer();
        let row = |y| {
            let cells = (0..buffer.area.width).map(|x| buffer[(x, y)].symbol());
            cells.collect::<String>().trim_end().to_owned()
        };
        let rows: Vec<String> = (0..buffer.area.height).map(row).collect();
        rows.join("\n")
    }
}

/// A day with something in every group, in two projects.
fn a_day() -> Arc<FakeLibrary> {
    let library = FakeLibrary::of(
        [
            runs(
                "open",
                "Sessions screen",
                HERE,
                RunningState::Working,
                "2026-12-26T11:00:00.000Z",
                "Run the tests",
            ),
            runs(
                "ask",
                "Billing export",
                "/work/billing",
                RunningState::NeedsYou,
                "2026-12-26T11:56:00.000Z",
                "Run git push origin main?",
            ),
            runs(
                "long",
                "Rate limiter",
                "/work/api",
                RunningState::Working,
                "2026-12-26T10:58:00.000Z",
                "Run the load test",
            ),
            runs(
                "rest",
                "Release notes",
                HERE,
                RunningState::Idle,
                "2026-12-26T11:30:00.000Z",
                "The notes are ready.",
            ),
        ],
        [
            saved(
                "done",
                "Flaky upload test",
                "/work/api",
                "2026-12-26T09:00:00.000Z",
            ),
            saved("broke", "Bump the tools", HERE, "2026-12-26T08:00:00.000Z"),
            saved("new", "Theme colors", HERE, "2026-12-25T12:00:00.000Z"),
            saved("old", "Docs search", HERE, "2026-12-20T12:00:00.000Z"),
            saved(
                "far",
                "Invoice layout",
                "/work/billing",
                "2026-12-24T12:00:00.000Z",
            ),
        ],
    );
    *library.ended.lock().expect("not poisoned") = vec![
        (
            SessionId::new("done"),
            finished("2026-12-26T09:00:00.000Z", "The race was in the cleanup."),
        ),
        (
            SessionId::new("broke"),
            failed("2026-12-26T08:00:00.000Z", "The model could not be reached"),
        ),
    ];
    library
}

#[tokio::test(start_paused = true)]
async fn the_list_has_what_matters_now_first_and_this_project_after_it() {
    let surface = Surface::over(a_day()).await;
    assert_eq!(
        surface.ids(),
        ["ask", "long", "open", "rest", "done", "broke", "new", "old"]
    );
    assert_eq!(surface.picked(), "ask");
    insta::assert_snapshot!(surface.frame(100, 28));
}

/// What a session is doing or came to is said first. One at rest names the other end of its
/// handoff, and so does the one that is open here.
#[tokio::test(start_paused = true)]
async fn both_ends_of_a_handoff_name_each_other() {
    let at = |id, title, day| saved(id, title, HERE, &format!("2026-12-{day}T12:00:00.000Z"));
    let from = |meta: SessionMeta, from| meta.with_handed_off_from(Some(SessionId::new(from)));
    let library = FakeLibrary::of(
        [
            runs(
                "open",
                "Refund mails",
                HERE,
                RunningState::Idle,
                "2026-12-26T11:30:00.000Z",
                "The mails are sent.",
            ),
            runs(
                "asks",
                "Refund tests",
                HERE,
                RunningState::NeedsYou,
                "2026-12-26T11:20:00.000Z",
                "Run the tests?",
            ),
        ],
        [
            from(at("asks", "Refund tests", "19"), "shop"),
            at("shop", "The shop", "21"),
            from(at("refunds", "Refunds", "22"), "shop"),
            from(at("page", "The refund page", "23"), "refunds"),
            from(at("open", "Refund mails", "24"), "refunds"),
            from(at("lost", "Taxes", "20"), "deleted"),
        ],
    );
    let mut surface = Surface::over(library).await;
    let frame = surface.frame(110, 28);
    for (title, line) in [
        ("Refund mails", "Handed off from \"Refunds\""),
        ("Refund tests", "Run the tests?"),
        ("The shop", "Handed off to \"Refunds\""),
        ("Refunds", "Handed off to \"Refund mails\""),
        ("The refund page", "Handed off from \"Refunds\""),
    ] {
        let said = |row: &&str| row.contains(title) && row.contains(line);
        assert!(frame.lines().any(|row| said(&row)), "{line} in\n{frame}");
    }
    let lost = frame.lines().find(|row| row.contains("Taxes"));
    assert!(!lost.expect("a row").contains("Handed"), "{frame}");
    surface.press(KeyCode::Char('/'));
    assert!(!surface.frame(110, 28).contains("Nothing"), "it draws");
}

/// The line goes first, then the time, and in a short one the blank rows.
#[tokio::test(start_paused = true)]
async fn a_small_terminal_shows_less_of_each_session() {
    let surface = Surface::over(a_day()).await;
    insta::assert_snapshot!("narrow", surface.frame(46, 24));
    insta::assert_snapshot!("very_narrow", surface.frame(26, 24));
    insta::assert_snapshot!("short", surface.frame(80, 12));
    // Too small for any of it, which must not panic.
    for (width, height) in [(1, 1), (11, 5), (12, 6), (80, 3), (20, 8)] {
        surface.frame(width, height);
    }
}

#[tokio::test(start_paused = true)]
async fn the_session_with_the_cursor_stays_on_screen_and_picked() {
    let many = (0..60).map(|at| {
        saved(
            &format!("s{at:02}"),
            &format!("Session {at:02}"),
            HERE,
            &format!("2026-12-25T12:{:02}:00.000Z", 59 - at),
        )
    });
    let mut surface = Surface::over(FakeLibrary::of([], many)).await;
    surface.frame(80, 20);
    surface.press(KeyCode::Up);
    assert_eq!(surface.picked(), "s59");
    let frame = surface.frame(80, 20);
    assert!(
        frame.contains("Session 59") && !frame.contains("Session 00"),
        "{frame}"
    );
    assert!(frame.contains("of 60"), "{frame}");
    surface.press(KeyCode::Down);
    let frame = surface.frame(80, 20);
    assert!(
        frame.contains("Session 00") && frame.contains("Saved in"),
        "{frame}"
    );
    surface.press(KeyCode::PageDown);
    assert!(surface.screen().picked > 5, "{}", surface.picked());
    surface.chord(KeyCode::Home, KeyModifiers::CONTROL);

    // Another comes above it, and the cursor stays with its session.
    surface.press(KeyCode::Down);
    let held = surface.picked().to_owned();
    surface
        .library
        .running
        .lock()
        .expect("not poisoned")
        .push(runs(
            "new",
            "A new one",
            "/work/api",
            RunningState::NeedsYou,
            "2026-12-26T11:59:30.000Z",
            "",
        ));
    surface.until("A new one").await;
    assert_eq!(surface.picked(), held);
}

/// Until the person has moved, the cursor is on the first one to go to, whatever comes in.
#[tokio::test(start_paused = true)]
async fn the_cursor_begins_at_the_first_session_that_is_not_the_open_one() {
    let library = a_day();
    library
        .running
        .lock()
        .expect("not poisoned")
        .retain(|session| session.id.as_str() == "open");
    let mut surface = Surface::over(library).await;
    assert_eq!(surface.ids()[0], "open");
    assert_eq!(surface.picked(), "done");
    surface.press(KeyCode::Up);
    assert_eq!(surface.press(KeyCode::Enter), None);
    assert!(surface.app.sessions.is_none(), "it is on screen already");
}

/// The list has the keyboard, so a letter moves in it or does nothing until `/`.
#[tokio::test(start_paused = true)]
async fn letters_move_in_the_list_until_a_search_begins() {
    let mut surface = Surface::over(a_day()).await;
    surface.types("jjk");
    assert_eq!(surface.picked(), "long");
    surface.types("theme");
    surface.app.paste("theme");
    assert_eq!(surface.ids().len(), 8, "nothing is searched for");
    assert_eq!(surface.picked(), "long");

    surface.press(KeyCode::Char('/'));
    assert_eq!(surface.screen().mode(), Mode::Search(Hit::Title));
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("Words from a title or a conversation") && frame.contains("Esc Clear"),
        "{frame}"
    );
    assert!(frame.contains("Every project"), "{frame}");
    surface.types("docs/jk");
    assert_eq!(surface.ids(), Vec::<&str>::new(), "they are text now");
    for _ in 0..3 {
        surface.press(KeyCode::Backspace);
    }
    assert_eq!(surface.picked(), "old");

    // Back at the whole list, on what was found.
    surface.press(KeyCode::Esc);
    assert_eq!(surface.ids().len(), 8);
    assert_eq!(surface.picked(), "old");
    surface.types("k");
    assert_eq!(surface.picked(), "new");
    surface.press(KeyCode::Char('/'));
    surface.press(KeyCode::Esc);
    assert_eq!(surface.picked(), "new", "nothing was searched for");
    surface.press(KeyCode::Esc);
    assert!(surface.app.sessions.is_none());
}

#[tokio::test(start_paused = true)]
async fn what_is_typed_searches_titles_and_folders() {
    let mut surface = Surface::over(a_day()).await;
    surface.finds("LIMITER rate");
    assert_eq!(surface.ids(), ["long"]);
    surface.ctrl('c');
    assert_eq!(surface.ids().len(), 8, "the search is cleared first");

    surface.finds("invoice");
    assert_eq!(surface.ids(), ["far"], "a search is in every project");
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("Titles") && frame.contains("/work/billing"),
        "{frame}"
    );
    surface.press(KeyCode::Tab);
    surface
        .until("Nothing matches in this project. Tab searches every project")
        .await;
    assert_eq!(surface.press(KeyCode::Enter), None, "there is none to open");
    for _ in 0..7 {
        surface.press(KeyCode::Backspace);
    }
    surface.press(KeyCode::Tab);
    surface.app.paste("rate\nlimiter");
    assert_eq!(surface.ids(), ["long"]);

    surface.ctrl('c');
    surface.ctrl('c');
    assert!(
        surface.app.sessions.is_none(),
        "with nothing to clear it closes"
    );
}

#[tokio::test(start_paused = true)]
async fn a_long_search_shows_the_part_with_the_caret() {
    let mut surface = Surface::over(a_day()).await;
    surface.finds(&format!("{}the end", "x".repeat(200)));
    let frame = surface.frame(60, 20);
    assert!(frame.contains("the end"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn an_empty_list_says_so_once_that_is_known() {
    let mut surface = Surface::empty(FakeLibrary::of([], []));
    assert!(!surface.frame(80, 24).contains("No sessions yet"));
    surface.until("No sessions yet").await;
    surface.press(KeyCode::Down);
    assert_eq!(surface.press(KeyCode::Enter), None);
    surface.ctrl('x');
    surface.press(KeyCode::Esc);
    assert!(surface.app.sessions.is_none());
}

#[tokio::test(start_paused = true)]
async fn what_could_not_be_read_is_counted() {
    let library = a_day();
    *library.unread.lock().expect("not poisoned") = 2;
    let surface = Surface::over(library).await;
    let frame = surface.frame(80, 24);
    assert!(frame.contains("2 could not be read"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn one_that_runs_is_opened_without_its_folder_and_a_saved_one_with_it() {
    let mut surface = Surface::over(a_day()).await;
    let chosen = surface.press(KeyCode::Enter).expect("one is opened");
    assert_eq!((chosen.id.as_str(), chosen.dir), ("ask", None));
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Opening Billing export"), "{frame}");
    // It is waited for, since a session that is on its way cannot be called back.
    surface.press(KeyCode::Esc);
    assert_eq!(surface.press(KeyCode::Enter), None);
    assert_eq!(surface.screen().mode(), Mode::Opening { left: false });

    let screen = surface.app.sessions.as_mut().expect("the screen is up");
    screen.not_opened();
    screen.refuse("another servo has it");
    let frame = surface.frame(80, 24);
    assert!(frame.contains("another servo has it"), "{frame}");
    surface.finds("theme");
    let chosen = surface.press(KeyCode::Enter).expect("one is opened");
    assert_eq!(chosen.dir.as_deref(), Some(Path::new(HERE)));
}

/// Nobody is behind the screen at a start, so whoever leaves is not taken anywhere.
#[tokio::test(start_paused = true)]
async fn an_opening_at_the_start_can_be_left() {
    let mut surface = Surface::empty(a_day());
    surface.app.sessions = Some(Screen::new(
        &surface.app,
        HERE.into(),
        None,
        Drafts::default(),
    ));
    surface.turn().await;
    surface.turn().await;
    surface.press(KeyCode::Enter).expect("one is opened");
    assert_eq!(surface.screen().mode(), Mode::Opening { left: true });
    surface.press(KeyCode::Esc);
    assert!(surface.app.sessions.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_running_session_is_stopped_once_that_is_confirmed() {
    let mut surface = Surface::over(a_day()).await;
    surface.ctrl('x');
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Stop Billing export?"), "{frame}");
    let held = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    surface.app.key(held);
    assert_eq!(
        surface.screen().mode(),
        Mode::Confirm,
        "a held key is no answer"
    );
    surface.press(KeyCode::Esc);
    assert_eq!(surface.screen().mode(), Mode::List { any: true });

    surface.ctrl('x');
    surface.press(KeyCode::Enter);
    surface.until("Billing export was stopped").await;
    assert!(surface.library.did().contains(&"stopped ask".to_owned()));
    for _ in 0..3 {
        surface.turn().await;
    }
    assert!(!surface.ids().contains(&"ask"));
}

#[tokio::test(start_paused = true)]
async fn what_cannot_be_stopped_says_why() {
    let mut surface = Surface::over(a_day()).await;
    surface.finds("theme");
    surface.ctrl('x');
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Theme colors is not running"), "{frame}");
    surface.ctrl('c');
    surface.finds("screen");
    surface.ctrl('x');
    let frame = surface.frame(80, 24);
    assert!(frame.contains("/quit ends it"), "{frame}");
    surface.ctrl('c');
    surface.chord(KeyCode::Home, KeyModifiers::CONTROL);
    surface.library.refuses("it did not answer");
    surface.ctrl('x');
    surface.press(KeyCode::Enter);
    surface
        .until("Billing export could not be stopped: it did not answer")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_session_that_finished_can_be_marked_as_seen() {
    let mut surface = Surface::over(a_day()).await;
    surface.finds("flaky");
    surface.does("Mark as seen");
    for _ in 0..4 {
        surface.turn().await;
    }
    assert!(surface.library.did().contains(&"saw done".to_owned()));
    surface.ctrl('c');
    assert!(!surface.ids().contains(&"done"), "it is another project's");
    surface.finds("bump");
    surface.library.refuses("the disk is full");
    surface.does("Mark as seen");
    surface
        .until("It could not be marked as seen: the disk is full")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_session_is_renamed() {
    let mut surface = Surface::over(a_day()).await;
    surface.finds("theme");
    surface.does("Rename");
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Rename Theme colors"), "{frame}");
    surface.app.paste(" and\nfonts");
    surface.press(KeyCode::Enter);
    surface
        .until("It is called Theme colors and fonts now")
        .await;

    surface.does("Rename");
    surface.press(KeyCode::Esc);
    surface.does("Rename");
    surface.chord(KeyCode::Char('u'), KeyModifiers::CONTROL);
    for _ in 0..40 {
        surface.press(KeyCode::Backspace);
    }
    surface.press(KeyCode::Enter);
    let did = surface.library.did();
    let named = did.iter().filter(|did| did.starts_with("called")).count();
    assert_eq!(named, 1, "no name is no change: {did:?}");

    surface.library.refuses("no log yet");
    surface.does("Rename");
    surface.press(KeyCode::Enter);
    surface.until("It was not renamed: no log yet").await;
}

/// Only what fits the session is there.
#[tokio::test(start_paused = true)]
async fn the_other_actions_are_those_that_fit_the_session() {
    let mut surface = Surface::over(a_day()).await;
    let acts = |surface: &Surface| surface.screen().acts();
    assert_eq!(
        acts(&surface),
        [Act::Stop, Act::Rename, Act::Keep, Act::Export, Act::Scope]
    );
    surface.finds("screen");
    assert_eq!(
        acts(&surface),
        [Act::Rename, Act::Keep, Act::Export, Act::Scope]
    );
    surface.ctrl('c');
    surface.finds("flaky");
    assert_eq!(
        acts(&surface),
        [
            Act::Seen,
            Act::Rename,
            Act::Keep,
            Act::Export,
            Act::Archive,
            Act::Delete,
            Act::Scope
        ]
    );
    surface.ctrl('c');
    surface.finds("nothing like it");
    assert_eq!(acts(&surface), [Act::Scope]);
    surface.ctrl('c');

    surface.ctrl('k');
    insta::assert_snapshot!(surface.frame(80, 24));
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Up);
    surface.press(KeyCode::Esc);
    assert_eq!(surface.screen().mode(), Mode::List { any: true });
    surface.does("Show all projects");
    assert!(surface.ids().contains(&"far"));
    surface.does("Show only this project");
    assert!(!surface.ids().contains(&"far"));
}

/// What was refused after the person has left is said over the session.
#[tokio::test(start_paused = true)]
async fn what_was_refused_is_said_without_the_screen_too() {
    let mut surface = Surface::over(a_day()).await;
    surface.library.refuses("it did not answer");
    surface.ctrl('x');
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Esc);
    let said = surface.turn().await.refused;
    assert_eq!(
        said.as_deref(),
        Some("Billing export could not be stopped: it did not answer")
    );
}

/// Thousands of them take too long to be read every second.
#[tokio::test(start_paused = true)]
async fn the_saved_sessions_are_read_again_only_when_one_has_ended() {
    let mut surface = Surface::over(a_day()).await;
    let reads = |surface: &Surface| {
        let did = surface.library.did();
        did.iter().filter(|did| *did == "read").count()
    };
    for _ in 0..5 {
        surface.turn().await;
    }
    assert_eq!(reads(&surface), 1);
    surface
        .library
        .running
        .lock()
        .expect("not poisoned")
        .retain(|session| session.id.as_str() != "rest");
    for _ in 0..5 {
        surface.turn().await;
    }
    assert_eq!(reads(&surface), 2);
}

#[tokio::test(start_paused = true)]
async fn the_wheel_moves_the_cursor_and_stops_at_the_ends() {
    let mut surface = Surface::over(a_day()).await;
    let wheel = |surface: &mut Surface, kind| {
        surface.app.wheel(&MouseEvent {
            kind,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
    };
    wheel(&mut surface, MouseEventKind::ScrollUp);
    assert_eq!(surface.picked(), "ask");
    for _ in 0..20 {
        wheel(&mut surface, MouseEventKind::ScrollDown);
    }
    assert_eq!(surface.picked(), "old");
}

/// The marks turn and the minutes go on, and neither draws a frame that is the same.
#[tokio::test(start_paused = true)]
async fn the_clocks_go_on_without_drawing_for_nothing() {
    let mut surface = Surface::over(FakeLibrary::of(
        [runs(
            "rest",
            "Release notes",
            HERE,
            RunningState::Idle,
            "2026-12-26T11:30:00.000Z",
            "",
        )],
        [],
    ))
    .await;
    let screen = surface.app.sessions.as_mut().expect("the screen is up");
    assert!((0..8).all(|_| !screen.spin(NOW + 1_000)));
    assert!(screen.spin(NOW + 60_000));

    let mut surface = Surface::over(a_day()).await;
    let screen = surface.app.sessions.as_mut().expect("the screen is up");
    assert!((0..8).any(|_| screen.spin(NOW + 1_000)));
}

/// A repository is one project with all of its worktrees.
#[test]
fn a_worktree_belongs_to_its_project() {
    let dir = tempfile::tempdir().expect("a directory");
    let (main, tree) = (dir.path().join("main"), dir.path().join("tree"));
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{done:?}");
    };
    let path = |path: &Path| path.to_str().expect("text").to_owned();
    git(&["init", "-q", &path(&main)]);
    git(&[
        "-C",
        &path(&main),
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "a",
    ]);
    git(&["-C", &path(&main), "worktree", "add", "-q", &path(&tree)]);

    let mut project = watch::Project::of(&main);
    assert!(project.has(&path(&main)) && project.has(&path(&tree)));
    assert!(project.has(&path(&tree)), "also when it is known already");
    assert!(!project.has(&path(dir.path())));

    let mut folder = watch::Project::of(dir.path());
    assert!(folder.has(&path(dir.path())));
    assert!(!folder.has("/nowhere"));
}

#[tokio::test(start_paused = true)]
async fn a_click_selects_a_session_then_opens_it() {
    let mut surface = Surface::over(a_day()).await;
    let clicks = |surface: &mut Surface, words: &str| surface.app.clicks_on(words, 80, 24);
    assert_eq!(clicks(&mut surface, "Flaky upload"), Some(Action::None));
    let frame = surface.frame(80, 24);
    assert_eq!(
        clicks(&mut surface, "Finished"),
        None,
        "a heading is no row: {frame}"
    );
    assert!(matches!(
        clicks(&mut surface, "Flaky upload"),
        Some(Action::Sessions(Ask::Open(_)))
    ));

    let mut surface = Surface::over(a_day()).await;
    clicks(&mut surface, "/ to search");
    assert!(surface.screen().searching);
}

#[tokio::test(start_paused = true)]
async fn a_click_picks_from_what_else_there_is_to_do() {
    let mut surface = Surface::over(a_day()).await;
    surface.app.clicks_on("Flaky upload", 80, 24);
    surface.ctrl('k');
    let behind = surface.app.clicks_on("Theme colors", 80, 24);
    assert_eq!(behind, None);
    for _ in 0..2 {
        assert!(surface.app.clicks_on("Rename", 80, 24).is_some());
    }
    let frame = surface.frame(80, 24);
    assert!(
        !frame.contains("Export as Markdown"),
        "it was taken: {frame}"
    );
}
