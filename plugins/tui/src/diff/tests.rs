use std::time::Duration;

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use servo_agent_plugin_sdk::palette::{Palette, Theme};
use servo_agent_plugin_sdk::{
    AgentState, ChangeCause, ChangeStatus, DiffLine, FileDiff, Hunk, LineSide, SessionHandle,
};

mod comments;

use super::*;
use crate::agents::fake::{Compared, FakeTree, agent};
use crate::app::Action;
use crate::history::History;
use crate::view::{self, Settled, View};

const NOW: u64 = 1_766_757_900_000;

/// A surface with the screen up over a session, driven as the loop drives it.
struct Surface {
    app: App,
    watch: Watch,
    session: Arc<dyn SessionHandle>,
    tree: Arc<FakeTree>,
}

impl Surface {
    fn closed(tree: &Arc<FakeTree>) -> Self {
        let mut app = App::new("a/model".to_owned(), History::at(None));
        app.palette = Palette::new(Theme::dark(), true, false);
        app.cwd = "~/src/shop".to_owned();
        app.branch = Some("fix/invoice-cents".to_owned());
        Self {
            app,
            watch: Watch::default(),
            session: Arc::clone(tree) as Arc<dyn SessionHandle>,
            tree: Arc::clone(tree),
        }
    }

    /// The screen once everything it asked for has arrived.
    async fn over(tree: &Arc<FakeTree>) -> Self {
        Self::on(tree, None).await
    }

    async fn on(tree: &Arc<FakeTree>, view: Option<ChangeView>) -> Self {
        let mut surface = Self::closed(tree);
        surface.open(view);
        surface.settle().await;
        surface
    }

    fn open(&mut self, view: Option<ChangeView>) {
        let mut screen = Screen::new(&mut self.app, view);
        screen.now_ms = NOW;
        screen.zone = TimeZone::UTC;
        screen.level.since_ms = NOW;
        self.app.diff = Some(screen);
    }

    /// Passes of the loop until nothing is waited for but the look that comes later.
    async fn settle(&mut self) {
        loop {
            self.watch.follow(&mut self.app, &self.session);
            // The clock is paused, so this is over at once when nothing is on its way.
            let Ok(news) = tokio::time::timeout(Duration::from_secs(1), self.watch.next()).await
            else {
                return;
            };
            heard(&mut self.app, news);
        }
    }

    /// Wait until the screen has compared the files again by itself.
    async fn look(&mut self) -> bool {
        self.watch.follow(&mut self.app, &self.session);
        let news = tokio::time::timeout(Duration::from_secs(5), self.watch.next())
            .await
            .expect("it looks again");
        heard(&mut self.app, news)
    }

    async fn press(&mut self, code: KeyCode) {
        self.chord(code, KeyModifiers::NONE).await;
    }

    async fn chord(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        assert_eq!(self.app.key(KeyEvent::new(code, modifiers)), Action::None);
        self.settle().await;
    }

    async fn types(&mut self, text: &str) {
        for ch in text.chars() {
            self.press(KeyCode::Char(ch)).await;
        }
    }

    fn screen(&self) -> &Screen {
        self.app.diff.as_ref().expect("the screen is up")
    }

    fn buffer(&mut self, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
        let mut settled = Settled::default();
        terminal
            .draw(|frame| settled = view::draw(frame, &View::from(&self.app)))
            .expect("the frame renders");
        self.app.settle(settled);
        terminal.backend().buffer().clone()
    }

    fn frame(&mut self, width: u16, height: u16) -> String {
        rows(&self.buffer(width, height)).join("\n")
    }

    /// A frame of a usual size with a file beside the list.
    fn wide(&mut self) -> String {
        self.frame(120, 36)
    }
}

fn rows(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height)
        .map(|y| {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            row.trim_end().to_owned()
        })
        .collect()
}

/// The background and the marks of the first cell that `text` is drawn at.
fn cell_of(buffer: &Buffer, text: &str) -> (Color, Color, Modifier) {
    let (y, row) = rows(buffer)
        .into_iter()
        .enumerate()
        .find(|(_, row)| row.contains(text))
        .unwrap_or_else(|| panic!("{text:?} is not drawn:\n{}", rows(buffer).join("\n")));
    let at = row.find(text).expect("it is there");
    let x = row[..at].chars().count();
    let cell = &buffer[(x as u16, y as u16)];
    (cell.fg, cell.bg, cell.modifier)
}

/// Lines written the way a diff writes them.
fn hunk(before: u64, after: u64, under: &str, lines: &[&str]) -> Hunk {
    let lines = lines.iter().map(|line| {
        let side = match &line[..1] {
            "-" => LineSide::Before,
            "+" => LineSide::After,
            _ => LineSide::Both,
        };
        DiffLine::new(side, &line[1..])
    });
    Hunk::new(before, after, under, lines.collect())
}

fn changed(path: &str, status: ChangeStatus, hunks: Vec<Hunk>) -> (ChangedFile, FileDiff) {
    let count = |side| {
        hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.side == side)
            .count() as u64
    };
    let mut file =
        ChangedFile::new(path, status).with_counts(count(LineSide::After), count(LineSide::Before));
    file.content = (None, Some(format!("{hunks:?}")));
    (file, FileDiff::Hunks { hunks })
}

fn cause(label: &str, minute: u64) -> ChangeCause {
    let call = (!label.is_empty()).then(|| "call".to_owned());
    ChangeCause::new(label, 1_766_757_600_000 + minute * 60_000, call)
}

fn compared(view: ChangeView, about: &str, files: Vec<(ChangedFile, FileDiff)>) -> Compared {
    let (files, diffs) = files.into_iter().unzip();
    Ok((ChangeSet::new(view, about, files), diffs))
}

fn totals() -> (ChangedFile, FileDiff) {
    let (file, diff) = changed(
        "shop/totals.py",
        ChangeStatus::Modified,
        vec![
            hunk(
                16,
                16,
                "def line_total(price, quantity, country):",
                &[
                    " def invoice_total(lines, country):",
                    "     total = sum(lines)",
                    "-    return total.quantize(CENT, ROUND_HALF_UP)",
                    "+    return total.quantize(CENT, ROUND_HALF_EVEN)",
                    " ",
                ],
            ),
            hunk(
                40,
                40,
                "",
                &[
                    " def discount(total, percent):",
                    "+    \"\"\"Take a percentage off.\"\"\"",
                    "+    off = total * percent / 100",
                    "+    return total - off",
                ],
            ),
        ],
    );
    let file = file.with_causes(vec![cause("Round discounts once, at the end", 2)]);
    (file, diff)
}

fn tests_file() -> (ChangedFile, FileDiff) {
    let lines = [
        "+import pytest",
        "+",
        "+def test_discount():",
        "+    assert True",
    ];
    let (file, diff) = changed(
        "tests/test_discount.py",
        ChangeStatus::Added,
        vec![hunk(0, 1, "", &lines)],
    );
    (file.with_causes(vec![cause("", 3)]), diff)
}

fn picture() -> (ChangedFile, FileDiff) {
    let file = ChangedFile::new("logo.png", ChangeStatus::Modified)
        .with_sizes(Some(2_048), Some(3_000_000));
    (file.with_causes(Vec::new()), FileDiff::Binary)
}

fn readme() -> (ChangedFile, FileDiff) {
    changed(
        "README.md",
        ChangeStatus::Modified,
        vec![hunk(1, 1, "", &["-# Shop", "+# The shop"])],
    )
}

const TURN: &str = "Since you asked \u{201c}Round discounts the same way\u{201d}. Includes your \
                    own edits and jobs.";

/// A session with every view, and an agent that works in its own copy.
fn shop() -> Arc<FakeTree> {
    let mut exporter =
        agent("1", "csv-export", AgentState::Finished).with_ended_at_ms(Some(NOW - 65_000));
    exporter.branch = Some("servo-csv-export".to_owned());
    let tree = FakeTree::of([exporter, agent("2", "reviewer", AgentState::Running)]);
    let turn = vec![tests_file(), totals(), picture()];
    let mut all = turn.clone();
    all.push(readme());
    *tree.changes.lock().unwrap() = vec![
        (ChangeView::Turn, compared(ChangeView::Turn, TURN, turn)),
        (
            ChangeView::Uncommitted,
            compared(
                ChangeView::Uncommitted,
                "Since the last commit, \u{201c}fix: cents\u{201d}.",
                all.clone(),
            ),
        ),
        (
            ChangeView::Session,
            compared(
                ChangeView::Session,
                "Since before this session's first turn.",
                all,
            ),
        ),
        (
            ChangeView::Branch,
            compared(
                ChangeView::Branch,
                "Since fix/invoice-cents left main.",
                Vec::new(),
            ),
        ),
        (
            ChangeView::agent("1"),
            compared(
                ChangeView::agent("1"),
                "Agent csv-export works in its own copy. None of this is in your folder yet.",
                vec![changed(
                    "shop/export.py",
                    ChangeStatus::Added,
                    vec![hunk(0, 1, "", &["+import csv", "+", "+ROWS = 3"])],
                )],
            ),
        ),
    ];
    tree
}

#[tokio::test(start_paused = true)]
async fn it_opens_on_the_last_turn_with_a_file_beside_the_list() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    insta::assert_snapshot!(surface.wide());
}

#[tokio::test(start_paused = true)]
async fn a_narrow_terminal_shows_the_list_alone_and_enter_opens_the_file() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    insta::assert_snapshot!("narrow_list", surface.frame(80, 24));
    surface.press(KeyCode::Enter).await;
    insta::assert_snapshot!("narrow_file", surface.frame(80, 24));
}

#[tokio::test(start_paused = true)]
async fn changed_lines_are_filled_unless_that_is_off_or_there_are_no_exact_tones() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    let page = Color::Rgb(0x17, 0x15, 0x1c);
    let added = "total - off";
    let gone = "ROUND_HALF_UP";
    let drawn = surface.buffer(120, 36);
    let (_, green, _) = cell_of(&drawn, added);
    let (_, red, _) = cell_of(&drawn, gone);
    let (_, context, _) = cell_of(&drawn, "sum(lines)");
    assert!(
        ![green, red].contains(&page) && green != red,
        "{green:?} {red:?}"
    );
    assert_eq!(context, page);
    // The whole row is filled, not only its words.
    let y = rows(&drawn).iter().position(|row| row.contains(added));
    assert_eq!(drawn[(117, y.unwrap() as u16)].bg, green);

    surface.app.diff.as_mut().unwrap().tint = false;
    let drawn = surface.buffer(120, 36);
    assert_eq!(cell_of(&drawn, added).1, page);
    assert_eq!(cell_of(&drawn, gone).1, page);
    // What is gone is dimmed without it too.
    let dim = Color::Rgb(0x98, 0x98, 0x98);
    assert_eq!(
        cell_of(&drawn, "total.quantize(CENT, ROUND_HALF_UP)").0,
        dim
    );

    surface.app.diff.as_mut().unwrap().tint = true;
    for palette in [
        Palette::new(Theme::dark(), false, false),
        Palette::new(Theme::dark(), true, true),
        Palette::new(Theme::builtin("ansi").unwrap(), true, false),
    ] {
        surface.app.palette = palette;
        assert_eq!(cell_of(&surface.buffer(120, 36), added).1, Color::Reset);
    }
}

#[tokio::test(start_paused = true)]
async fn the_setting_of_the_session_decides_the_fill() {
    let mut surface = Surface::closed(&shop());
    surface.app.diff_tint = false;
    surface.open(None);
    assert!(!surface.screen().tint);
}

#[tokio::test(start_paused = true)]
async fn the_part_that_differs_is_marked_in_a_line_that_replaced_another() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    let marked = Modifier::BOLD | Modifier::UNDERLINED;
    // ROUND_HALF_UP became ROUND_HALF_EVEN.
    let drawn = surface.buffer(120, 36);
    for (differs, stays) in [("UP)", "ROUND_HALF_UP"), ("EVEN)", "ROUND_HALF_EVEN")] {
        let (_, stronger, style) = cell_of(&drawn, differs);
        assert_ne!(stronger, cell_of(&drawn, stays).1, "{differs}");
        assert!(!style.intersects(marked), "the fill says it already");
    }
    // Where there are no fills it is underlined.
    surface.app.diff.as_mut().unwrap().tint = false;
    let drawn = surface.buffer(120, 36);
    assert!(cell_of(&drawn, "UP)").2.contains(marked));
    assert!(cell_of(&drawn, "EVEN)").2.contains(marked));
    assert!(!cell_of(&drawn, "ROUND_HALF_EVEN").2.intersects(marked));
}

#[tokio::test(start_paused = true)]
async fn tab_goes_round_the_views_and_keeps_the_file() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Tab).await;
    let frame = surface.wide();
    assert!(frame.contains("│ shop/totals.py "), "{frame}");
    assert!(frame.contains("fix: cents"), "{frame}");
    assert!(frame.contains("4 files"), "{frame}");
    surface.press(KeyCode::Tab).await;
    assert_eq!(surface.screen().level.view, ChangeView::Session);
    surface.press(KeyCode::Tab).await;
    assert!(surface.wide().contains("No files changed."));
    surface.press(KeyCode::Tab).await;
    assert_eq!(surface.screen().level.view, ChangeView::Turn);
    surface.press(KeyCode::BackTab).await;
    assert_eq!(surface.screen().level.view, ChangeView::Branch);
}

#[tokio::test(start_paused = true)]
async fn brackets_go_from_change_to_change_and_say_when_there_is_no_other() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Enter).await;
    let frame = surface.wide();
    assert!(frame.contains("shop/totals.py › change 1 of 2"), "{frame}");
    assert!(
        !frame.contains("logo.png"),
        "the file has the screen: {frame}"
    );
    assert!(
        frame
            .contains("[ ] Change  ← → File  e Editor  Space Select  c Comment  Esc Back to files"),
        "{frame}"
    );
    surface.press(KeyCode::Char('[')).await;
    assert!(
        surface
            .wide()
            .contains("That was the first change in this file")
    );
    surface.press(KeyCode::Char(']')).await;
    let frame = surface.wide();
    assert!(frame.contains("change 2 of 2"), "{frame}");
    assert!(!frame.contains("That was"), "{frame}");
    surface.press(KeyCode::Char(']')).await;
    assert!(
        surface
            .wide()
            .contains("That was the last change in this file")
    );
    surface.press(KeyCode::Esc).await;
    assert!(surface.wide().contains("logo.png"));
    surface.press(KeyCode::Esc).await;
    assert!(surface.app.diff.is_none());
}

#[tokio::test(start_paused = true)]
async fn the_cursor_passes_over_a_gap_and_stops_at_the_ends() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Enter).await;
    let line = |surface: &Surface| {
        let screen = surface.screen();
        screen.number(screen.open.expect("a file is open"))
    };
    assert_eq!(line(&surface), Some(18));
    for expected in [18, 19, 40, 41, 42, 43, 43] {
        surface.press(KeyCode::Char('j')).await;
        assert_eq!(line(&surface), Some(expected));
    }
    surface.chord(KeyCode::Home, KeyModifiers::CONTROL).await;
    assert_eq!(line(&surface), Some(16));
    surface.press(KeyCode::Up).await;
    assert_eq!(line(&surface), Some(16));
    surface.wide();
    surface.press(KeyCode::PageDown).await;
    assert_eq!(line(&surface), Some(43));
}

#[tokio::test(start_paused = true)]
async fn left_and_right_go_from_file_to_file_in_the_order_of_the_list() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Enter).await;
    let frame = surface.wide();
    assert!(frame.contains("Before  2.0 KB   After  2.9 MB"), "{frame}");
    assert!(frame.contains("Changed before this session"), "{frame}");
    assert!(frame.contains("not a text file"), "{frame}");
    assert!(!frame.contains("Change  "), "it has none: {frame}");
    surface.press(KeyCode::Right).await;
    assert!(surface.wide().contains("shop/totals.py › change 1 of 2"));
    surface.press(KeyCode::Right).await;
    let frame = surface.wide();
    assert!(
        frame.contains("Diff › Last turn › tests/test_discount.py › change 1 of 1 ─"),
        "{frame}"
    );
    assert!(frame.contains("│ +4  New file "), "{frame}");
    assert!(
        frame.contains("Not changed by a command. You or another program did."),
        "{frame}"
    );
    surface.press(KeyCode::Right).await;
    assert!(surface.wide().contains("Diff › Last turn › logo.png"));
    surface.press(KeyCode::Left).await;
    assert!(surface.wide().contains("tests/test_discount.py"));
}

#[tokio::test(start_paused = true)]
async fn find_looks_at_names_and_at_changed_lines() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Char('/')).await;
    surface.types("PERCENTage").await;
    let frame = surface.wide();
    assert!(frame.contains("1 of 3 files"), "{frame}");
    assert!(frame.contains("/ PERCENTage▏"), "{frame}");
    assert!(frame.contains("M totals.py"), "{frame}");
    assert!(!frame.contains("csv-export"), "{frame}");
    assert!(frame.contains("Enter Keep  Esc Clear"), "{frame}");
    // A line that did not change is not what is looked for.
    surface
        .chord(KeyCode::Char('u'), KeyModifiers::CONTROL)
        .await;
    surface.types("def invoice_total").await;
    assert!(surface.wide().contains("Nothing matches"));
    for _ in 0..20 {
        surface.press(KeyCode::Backspace).await;
    }
    surface.app.paste("test_\ndisc");
    surface.settle().await;
    assert!(
        surface.wide().contains("Nothing matches"),
        "a paste is one line"
    );
    surface
        .chord(KeyCode::Char('u'), KeyModifiers::CONTROL)
        .await;
    surface.types("test_disc").await;
    surface.press(KeyCode::Enter).await;
    let frame = surface.wide();
    assert!(frame.contains("A test_discount.py"), "{frame}");
    assert!(frame.contains("Esc Clear"), "{frame}");
    surface.press(KeyCode::Esc).await;
    let frame = surface.wide();
    assert!(
        frame.contains("3 files") && frame.contains("Esc Close"),
        "{frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn enter_goes_into_an_agents_own_copy_and_esc_back() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Up).await;
    insta::assert_snapshot!("agent_row", surface.wide());
    surface.press(KeyCode::Enter).await;
    let frame = surface.wide();
    assert!(
        frame.contains("Diff › Agent csv-export · 1 file"),
        "{frame}"
    );
    assert!(frame.contains("│ shop/export.py "), "{frame}");
    assert!(
        frame.contains("None of this is in your folder yet."),
        "{frame}"
    );
    assert!(frame.contains("Esc Back to last turn"), "{frame}");
    assert!(!frame.contains("Uncommitted"), "{frame}");
    // There is one comparison of it, so Tab has nowhere to go.
    surface.press(KeyCode::Tab).await;
    assert!(surface.wide().contains("Diff › Agent csv-export"));
    surface.press(KeyCode::Enter).await;
    assert!(surface.wide().contains("shop/export.py › change 1 of 1"));
    surface.press(KeyCode::Esc).await;
    surface.press(KeyCode::Esc).await;
    let frame = surface.wide();
    assert!(
        frame.contains("Agent csv-export"),
        "on the row it left: {frame}"
    );
    assert!(frame.contains("Finished 1m ago"), "{frame}");
    surface.press(KeyCode::Esc).await;
    assert!(surface.app.diff.is_none());
}

/// Put another set in the place of the one of `view`.
fn change(tree: &FakeTree, view: &ChangeView, files: Vec<(ChangedFile, FileDiff)>) {
    let mut changes = tree.changes.lock().unwrap();
    let held = changes.iter_mut().find(|(each, _)| each == view);
    held.expect("there is such a view").1 = compared(view.clone(), TURN, files);
}

#[tokio::test(start_paused = true)]
async fn it_says_when_the_files_changed_and_shows_them_when_asked() {
    let tree = shop();
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Down).await;
    assert!(!surface.look().await, "nothing changed");
    surface
        .chord(KeyCode::Char('r'), KeyModifiers::CONTROL)
        .await;
    assert!(surface.wide().contains("Nothing has changed since"));

    let mut files = vec![totals(), readme()];
    change(&tree, &ChangeView::Turn, files.clone());
    // One question may still be out from before the refresh.
    while !surface.look().await {}
    let frame = surface.wide();
    assert!(
        frame.contains("Files changed since you opened this  Ctrl+R shows them"),
        "{frame}"
    );
    assert!(frame.contains("logo.png"), "what it shows stays: {frame}");

    tree.heard.lock().unwrap().clear();
    surface.press(KeyCode::Enter).await;
    surface.press(KeyCode::Char(']')).await;
    surface
        .chord(KeyCode::Char('r'), KeyModifiers::CONTROL)
        .await;
    let frame = surface.wide();
    assert!(
        frame.contains("Showing the files as they are now"),
        "{frame}"
    );
    assert!(!frame.contains("since you opened"), "{frame}");
    assert!(
        frame.contains("shop/totals.py › change 2 of 2"),
        "in place: {frame}"
    );
    let heard = tree.heard.lock().unwrap().clone();
    assert!(
        !heard.contains(&"file shop/totals.py".to_owned()),
        "it was here already: {heard:?}"
    );

    // An open file that is as it was committed again closes.
    files.remove(0);
    change(&tree, &ChangeView::Turn, files);
    surface
        .chord(KeyCode::Char('r'), KeyModifiers::CONTROL)
        .await;
    let frame = surface.wide();
    assert!(frame.contains("│ README.md  +1 -1"), "{frame}");
    assert!(frame.contains("Esc Close"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_comparison_that_fails_later_keeps_what_is_shown() {
    let tree = shop();
    let mut surface = Surface::over(&tree).await;
    tree.changes.lock().unwrap()[0].1 = Err("git is gone".to_owned());
    assert!(!surface.look().await);
    surface
        .chord(KeyCode::Char('r'), KeyModifiers::CONTROL)
        .await;
    let frame = surface.wide();
    assert!(
        frame.contains("could not be compared: git is gone"),
        "{frame}"
    );
    assert!(frame.contains("M totals.py"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_view_that_cannot_be_given_says_why_and_the_others_work() {
    let tree = shop();
    tree.changes.lock().unwrap()[0].1 = Err("the checkpoints are damaged".to_owned());
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Up).await;
    let frame = surface.frame(80, 24);
    assert!(frame.contains("the checkpoints are damaged"), "{frame}");
    surface.press(KeyCode::Tab).await;
    assert!(surface.frame(80, 24).contains("M totals.py"));
}

#[tokio::test(start_paused = true)]
async fn without_the_last_turn_it_opens_on_what_there_is_and_says_why() {
    let tree = shop();
    let is_of_git = |view: &ChangeView| !matches!(view, ChangeView::Turn | ChangeView::Session);
    tree.changes
        .lock()
        .unwrap()
        .retain(|(view, _)| is_of_git(view));
    let mut surface = Surface::over(&tree).await;
    let frame = surface.wide();
    assert_eq!(surface.screen().level.view, ChangeView::Uncommitted);
    assert!(
        frame.contains("needs a git checkout and the checkpoints plugin"),
        "{frame}"
    );
    assert!(!frame.contains("Last turn"), "{frame}");

    tree.changes.lock().unwrap().clear();
    let mut surface = Surface::on(&tree, Some(ChangeView::Branch)).await;
    let frame = surface.wide();
    assert!(
        frame.contains("There is nothing to compare here."),
        "{frame}"
    );
    surface.press(KeyCode::Down).await;
    surface.press(KeyCode::Enter).await;
    surface.press(KeyCode::Right).await;
    surface.press(KeyCode::Esc).await;
    assert!(surface.app.diff.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_turn_that_changed_nothing_points_at_what_is_not_committed() {
    let tree = shop();
    change(&tree, &ChangeView::Turn, Vec::new());
    let mut surface = Surface::over(&tree).await;
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("The last turn changed no files. Tab shows what is not committed."),
        "{frame}"
    );
    // The agent's row is still there to go into.
    assert!(frame.contains("◇ csv-export"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_turn_that_runs_is_named_on_the_last_turn_alone() {
    let mut surface = Surface::over(&shop()).await;
    assert!(!surface.wide().contains("still running"));
    surface.app.status = crate::app::Status::Thinking;
    assert!(surface.wide().contains("+8 -1 · still running"));
    surface.press(KeyCode::Tab).await;
    assert!(!surface.wide().contains("still running"));
}

#[tokio::test(start_paused = true)]
async fn names_and_lines_cannot_act_on_the_terminal() {
    let tree = shop();
    let hostile = changed(
        "shop/a\u{202e}b\u{1b}[31m.py",
        ChangeStatus::Added,
        vec![hunk(0, 1, "", &["+x = \"\u{1b}]0;title\u{7}\u{200b}\""])],
    );
    let file = hostile.0.with_causes(vec![cause("say\u{1b}[2J hello", 1)]);
    change(&tree, &ChangeView::Turn, vec![(file, hostile.1)]);
    let mut surface = Surface::over(&tree).await;
    let frame = surface.wide();
    assert!(frame.contains("a\\u{202e}b\\u{1b}[31m.py"), "{frame}");
    assert!(frame.contains("\\u{1b}]0;title\\u{7}\\u{200b}"), "{frame}");
    let acts =
        |ch: char| ch != '\n' && (ch.is_control() || servo_agent_plugin_sdk::is_invisible(ch));
    assert!(!frame.chars().any(acts), "{frame:?}");
}

#[tokio::test(start_paused = true)]
async fn a_long_line_goes_on_in_the_next_row() {
    let tree = shop();
    let long = format!("+{}END", "abcdefghij".repeat(12));
    let file = changed(
        "long.txt",
        ChangeStatus::Added,
        vec![hunk(0, 1, "", &[&long, "+next"])],
    );
    change(&tree, &ChangeView::Turn, vec![file]);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter).await;
    let frame = surface.frame(80, 24);
    assert!(frame.contains("   1 + abcdefghij"), "{frame}");
    assert!(frame.contains("END"), "{frame}");
    assert!(frame.contains("   2 + next"), "{frame}");
    surface.press(KeyCode::Down).await;
    assert_eq!(surface.screen().open, Some(1));
}

#[tokio::test(start_paused = true)]
async fn the_cursor_stays_in_view_in_a_file_longer_than_the_screen() {
    let tree = shop();
    let lines: Vec<String> = (1..=300).map(|line| format!("+line {line}")).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let file = changed(
        "many.txt",
        ChangeStatus::Added,
        vec![hunk(0, 1, "", &lines)],
    );
    change(&tree, &ChangeView::Turn, vec![file]);
    let mut surface = Surface::over(&tree).await;
    surface.wide();
    // Beside the list a page key scrolls the file and leaves the cursor on it.
    surface.press(KeyCode::PageDown).await;
    let frame = surface.wide();
    assert!(
        !frame.contains("line 1 ") && frame.contains("line 40"),
        "{frame}"
    );
    assert!(surface.screen().open.is_none());

    surface.press(KeyCode::Enter).await;
    surface.wide();
    for _ in 0..40 {
        surface.press(KeyCode::Down).await;
        surface.wide();
    }
    let frame = surface.wide();
    assert!(frame.contains("line 41"), "{frame}");
    assert!(frame.contains(" of 300 "), "{frame}");
    surface.chord(KeyCode::End, KeyModifiers::CONTROL).await;
    assert!(surface.wide().contains("line 300"));
}

fn turned(kind: MouseEventKind, column: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row: 10,
        modifiers: KeyModifiers::NONE,
    }
}

#[tokio::test(start_paused = true)]
async fn the_wheel_moves_what_the_pointer_is_over() {
    let mut surface = Surface::over(&shop()).await;
    surface.wide();
    assert!(
        !surface.app.wheel(&turned(MouseEventKind::ScrollUp, 5)),
        "at the top"
    );
    assert!(surface.app.wheel(&turned(MouseEventKind::ScrollDown, 5)));
    assert_eq!(
        surface.screen().picked(),
        Some(Place::File("shop/totals.py".to_owned()))
    );
    assert!(surface.app.wheel(&turned(MouseEventKind::ScrollDown, 80)));
    assert_eq!(surface.screen().level.beside.get(), NOTCH);
    surface.press(KeyCode::Enter).await;
    assert!(surface.app.wheel(&turned(MouseEventKind::ScrollUp, 80)));
    assert!(!surface.app.wheel(&turned(MouseEventKind::ScrollUp, 80)));
}

#[tokio::test(start_paused = true)]
async fn a_question_waits_behind_it_and_no_key_answers_it() {
    let mut surface = Surface::over(&shop()).await;
    surface.app.question = Some(crate::app::Question::new(
        servo_agent_plugin_sdk::QuestionId::from("q1".to_owned()),
        "Round up or down?".to_owned(),
        None,
        vec!["Up".to_owned(), "Down".to_owned()],
        false,
        false,
    ));
    let frame = surface.wide();
    assert!(
        frame.contains("? Servo asks: Round up or down?  Close this screen to answer"),
        "{frame}"
    );
    surface.press(KeyCode::Enter).await;
    assert!(surface.screen().open.is_some(), "it opened a file");
    assert!(surface.app.question.is_some());
    surface.press(KeyCode::Esc).await;
    surface.press(KeyCode::Esc).await;
    let frame = surface.wide();
    assert!(surface.app.diff.is_none());
    assert!(
        frame.contains("Round up or down?") && !frame.contains("Servo asks"),
        "{frame}"
    );
}

#[tokio::test(start_paused = true)]
async fn what_was_asked_for_a_screen_that_closed_is_dropped() {
    let tree = shop();
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Esc).await;
    assert!(surface.app.diff.is_none());
    surface.watch.follow(&mut surface.app, &surface.session);
    assert!(surface.watch.look.is_none());
    assert!(!heard(&mut surface.app, News::Copies(Vec::new())));
    assert_eq!(
        surface
            .tree
            .heard
            .lock()
            .unwrap()
            .iter()
            .filter(|call| *call == "changes Turn")
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn it_fits_any_size() {
    let mut surface = Surface::over(&shop()).await;
    for open in [false, true] {
        if open {
            surface.press(KeyCode::Down).await;
            surface.press(KeyCode::Enter).await;
        }
        for width in [1, 20, 24, 40, 80, 109, 110, 200] {
            for height in [1, 6, 10, 14, 24, 50] {
                surface.frame(width, height);
            }
        }
    }
}

#[test]
fn a_view_is_named_or_it_is_none() {
    assert_eq!(view_named(""), Some(None));
    assert_eq!(view_named("branch"), Some(Some(ChangeView::Branch)));
    assert_eq!(view_named("turn"), None);
    assert_eq!(view_named("HEAD~3"), None);
}

#[tokio::test(start_paused = true)]
async fn a_click_selects_a_file_then_opens_it_and_shows_a_view() {
    let mut surface = Surface::over(&shop()).await;
    let clicks = |surface: &mut Surface, words: &str| surface.app.clicks_on(words, 120, 36);
    clicks(&mut surface, "test_discount.py");
    let file = Place::File("tests/test_discount.py".to_owned());
    assert_eq!(surface.screen().picked(), Some(file));
    surface.settle().await;
    assert!(surface.wide().contains("Enter Open"));
    clicks(&mut surface, "A test_discount.py");
    let frame = surface.wide();
    assert!(frame.contains("Back to files"), "{frame}");
    // The path is the way back.
    clicks(&mut surface, "Last turn");
    let frame = surface.wide();
    assert!(!frame.contains("Back to files"), "{frame}");
    clicks(&mut surface, "Uncommitted");
    surface.settle().await;
    let frame = surface.wide();
    assert_eq!(surface.screen().level.view, ChangeView::Uncommitted);
}

/// What was asked for the list is answered while an agent's work is over it.
#[tokio::test(start_paused = true)]
async fn a_list_that_waited_under_an_agents_work_compares_again() {
    let mut surface = Surface::over(&shop()).await;
    surface.press(KeyCode::Up).await;
    let screen = surface.app.diff.as_mut().expect("the screen is up");
    screen.level.asking = true;
    surface.press(KeyCode::Enter).await;
    surface.press(KeyCode::Esc).await;
    let level = &surface.screen().level;
    assert!(!level.asking && !level.again, "it was asked for and came");
}
