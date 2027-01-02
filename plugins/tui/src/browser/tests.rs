use std::sync::{Arc, Mutex};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::palette::{Palette, Role, Theme};
use servo_agent_plugin_sdk::{
    BrowserCell, BrowserColumn, BrowserSource, BrowserView, ChangeStatus, DiffLine, FileDiff, Hunk,
    LineCounts, LineSide, PagePart,
};

use super::*;
use crate::palette_style::PaletteStyle;

fn palette() -> &'static Palette {
    static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| Palette::new(Theme::dark(), true, false))
}

/// The places of the rows of [`page`].
const WHOLE: usize = 0;
const FIRST: usize = 1;
const BUILD: usize = 2;
const TEST: usize = 3;
const AGENT: usize = 4;
const TASK: usize = 6;
const PEEK: usize = 7;
const SECOND: usize = 8;
const DONE: usize = 9;

const ALL: usize = 0;
const PROBLEMS: usize = 1;
const COST: usize = 2;

const RECORD: &str = r#"{"seq":7,"ts":"now","type":"tool.started","zeta":1,"alpha":{"b":"two","a":[1,2]},"many":"one\ntwo","arguments_raw":"{\"command\":\"make\"}"}"#;

/// A session of two messages, where the first started an agent that ran one step.
fn page() -> sdk::Browser {
    let views = vec![
        BrowserView::new("Everything", vec![0]),
        BrowserView::new("Problems", vec![0])
            .with_within(true)
            .with_other(true),
        BrowserView::new("Cost", vec![1, 2])
            .with_headings(true)
            .with_within(true),
    ];
    let columns = vec![
        BrowserColumn::new("Result"),
        BrowserColumn::new("Time").with_sorted(Some("Slowest".to_owned())),
        BrowserColumn::new("Cost").with_sorted(Some("Most expensive".to_owned())),
    ];
    let mark = |mark: &str| BrowserCell::new(mark, Role::Accent);
    let row = |text: &str, views: Vec<usize>| BrowserRow::new(text, mark("·"), views);
    let whole = |text: &str| {
        row(text, vec![ALL])
            .with_kind(BrowserRowKind::Whole)
            .with_facts(vec![
                BrowserCell::new(format!("facts of {text}"), Role::Dim),
                BrowserCell::new("1 failed", Role::Warn),
            ])
    };
    let head = |text: &str| row(text, vec![ALL]).with_kind(BrowserRowKind::Head);
    let figures = |result: &str, time: u64, cost: u64| {
        vec![
            BrowserCell::new(result, Role::Dim),
            BrowserCell::new(format!("{time}s"), Role::Dim).with_value(Some(time)),
            BrowserCell::new(format!("${cost}"), Role::Dim).with_value(Some(cost)),
        ]
    };
    let every = vec![
        Sheet::Details,
        Sheet::Records,
        Sheet::Request,
        Sheet::RequestBody,
    ];
    let rows = vec![
        whole("Whole session").with_name(Some("Session".to_owned())),
        head("First message"),
        row("Build it", vec![ALL, COST])
            .with_under(Some(FIRST))
            .with_sheets(every.clone())
            .with_at("10:00:01".to_owned())
            .with_cells(figures("ok", 5, 1)),
        row("Test it", vec![ALL, PROBLEMS, COST])
            .with_under(Some(FIRST))
            .with_other(Some("make test".to_owned()))
            .with_sheets([every, vec![Sheet::Review, Sheet::ReviewBody]].concat())
            .with_cells(figures("exit 2", 9, 2)),
        row("Agent reader", vec![ALL]).with_under(Some(FIRST)),
        whole("Whole agent")
            .with_within(Some(AGENT))
            .with_name(Some("Agent reader".to_owned())),
        head("Read it all").with_within(Some(AGENT)),
        row("Peek", vec![ALL, PROBLEMS, COST])
            .with_within(Some(AGENT))
            .with_under(Some(TASK))
            .with_cells(figures("exit 1", 20, 1)),
        head("Second message"),
        row("Done", vec![ALL, COST])
            .with_under(Some(SECOND))
            .with_title(Some("Its reply".to_owned()))
            .with_cells(figures("", 1, 7)),
    ];
    sdk::Browser::new(views, columns, rows).with_start(DONE)
}

/// Answers with what it was asked, and keeps count of it.
#[derive(Clone, Default)]
struct Source(Arc<Mutex<Vec<String>>>);

impl Source {
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().expect("not poisoned"))
    }
}

impl BrowserSource for Source {
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        let asked = format!("{sheet:?} of {row}");
        self.0.lock().expect("not poisoned").push(asked.clone());
        let fold = |name: &str, new, open| PagePart::Fold {
            name: name.to_owned(),
            preview: format!("starts of {name}"),
            size: "9 tokens".to_owned(),
            new,
            open,
            parts: vec![PagePart::text(format!("inside {name}"))],
        };
        match sheet {
            Sheet::Details => vec![
                PagePart::text(asked),
                PagePart::text((0..40).map(|n| format!("line {n}\n")).collect::<String>()),
                link("To the test", Some(TEST), None),
                link("To what was peeked at", Some(PEEK), None),
                link("Its records", None, Some(Sheet::Records)),
                link("Its request", None, Some(Sheet::Request)),
            ],
            Sheet::Records => vec![PagePart::Record {
                seq: 7,
                kind: "tool.started".to_owned(),
                clock: "10:00:01".to_owned(),
                json: Some(RECORD.to_owned()),
            }],
            Sheet::Review => vec![fold("shown", true, true), fold("asks", false, false)],
            Sheet::Request => vec![
                fold("old", false, false),
                fold("fresh", true, true),
                link("The exact body", None, Some(Sheet::RequestBody)),
            ],
            _ => vec![PagePart::Output {
                text: "{\"exact\":\u{1b}}".to_owned(),
            }],
        }
    }

    fn find(&self, text: &str) -> Vec<usize> {
        self.0
            .lock()
            .expect("not poisoned")
            .push(format!("find {text}"));
        match text {
            "peek" => vec![PEEK],
            "line 30" => vec![BUILD],
            "its" => vec![2, 5],
            _ => vec![TEST, PEEK, 99],
        }
    }
}

fn link(text: &str, row: Option<usize>, sheet: Option<Sheet>) -> PagePart {
    PagePart::Link {
        text: text.to_owned(),
        row,
        sheet,
    }
}

/// A person at the page, which is given what it asks for at once.
struct Desk {
    browser: Browser,
    source: Source,
    width: u16,
    height: u16,
}

impl Desk {
    fn wide() -> Self {
        Self::of(page(), 140, 24)
    }

    fn narrow() -> Self {
        Self::of(page(), 80, 24)
    }

    fn of(page: sdk::Browser, width: u16, height: u16) -> Self {
        let source = Source::default();
        let sheets = BrowserSheets::new(source.clone());
        let mut desk = Self {
            browser: Browser::new("Inspect".to_owned(), page, sheets),
            source,
            width,
            height,
        };
        let asks = desk.browser.wants();
        desk.answers(asks);
        desk.screen();
        desk
    }

    fn answers(&mut self, asks: Vec<Ask>) {
        let mut asks = asks;
        while let Some(ask) = asks.pop() {
            let sheets = self.browser.sheets();
            let got = match ask {
                Ask::Sheet(row, sheet) => Got::Sheet(row, sheet, Read::of(sheets.read(row, sheet))),
                Ask::Find(text) => {
                    let rows = sheets.find(&text);
                    Got::Found(text, rows)
                }
                Ask::Preview(..) | Ask::Copy(_) | Ask::Open(_) | Ask::Picture(_) => {
                    panic!("nothing is asked on the page")
                }
            };
            asks.extend(self.browser.got(got));
        }
    }

    fn chord(&mut self, modifiers: KeyModifiers, code: KeyCode) -> Control {
        let key = KeyEvent::new(code, modifiers);
        let control = self.browser.key(Keymap::standard(), key);
        let control = match control {
            Control::Ask(asks) => {
                self.answers(asks);
                Control::Stay
            }
            other => other,
        };
        self.screen();
        control
    }

    fn press(&mut self, code: KeyCode) {
        assert!(
            matches!(self.chord(KeyModifiers::NONE, code), Control::Stay),
            "{code:?} stays on the page"
        );
    }

    fn types(&mut self, keys: &str) {
        for key in keys.chars() {
            self.press(KeyCode::Char(key));
        }
    }

    /// Whether the bottom row teaches that `key` does `verb` now.
    fn teaches(&self, key: &str, verb: &str) -> bool {
        let hints = self.browser.hints();
        hints.contains(&(key.to_owned(), verb.to_owned()))
    }

    fn screen(&self) -> Vec<String> {
        let mut terminal =
            Terminal::new(TestBackend::new(self.width, self.height)).expect("a buffer");
        terminal
            .draw(|frame| draw(frame, frame.area(), &self.browser, palette()))
            .expect("the frame renders");
        let buffer = terminal.backend().buffer();
        (0..self.height)
            .map(|y| (0..self.width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    /// Where `text` is on the screen.
    #[track_caller]
    fn place(&self, text: &str) -> (u16, u16) {
        let screen = self.screen();
        let found = screen.iter().enumerate().find_map(|(y, row)| {
            let at = row.find(text)?;
            Some((row[..at].chars().count() as u16, y as u16))
        });
        found.unwrap_or_else(|| panic!("{text:?} is not on:\n{}", screen.join("\n")))
    }

    #[track_caller]
    fn click(&mut self, text: &str) {
        let (x, y) = self.place(text);
        let asks = self.browser.click(x, y);
        self.answers(asks);
        self.screen();
    }

    #[track_caller]
    fn shows(&self, what: &[&str]) {
        for what in what {
            self.place(what);
        }
    }

    #[track_caller]
    fn hides(&self, what: &str) {
        let screen = self.screen().join("\n");
        assert!(!screen.contains(what), "{what:?} is on:\n{screen}");
    }

    /// The path on the edge, without the facts after it.
    fn path(&self) -> String {
        let edge = self.screen()[0].clone();
        let (path, _) = edge.split_once(" ─").expect("an edge");
        let path = path.trim_start_matches(['╭', ' ']);
        path.split(" · ").next().unwrap_or(path).to_owned()
    }

    /// What the row under the cursor says.
    fn on(&self) -> &str {
        &self.browser.page.rows[self.browser.at].text
    }

    #[track_caller]
    fn closes(&mut self) {
        let control = self.chord(KeyModifiers::NONE, KeyCode::Esc);
        assert!(matches!(control, Control::Close), "nothing to go back to");
    }
}

/// The page opens on the last row, with what the page is on its edge, the views and how many rows each
/// has, and what is behind it beside the list.
#[test]
fn it_opens_on_the_last_row_with_what_is_behind_it() {
    let desk = Desk::wide();
    assert_eq!(desk.browser.at, DONE);
    assert_eq!(desk.path(), "Inspect", "the list shows its own row");
    desk.shows(&[
        "Inspect · facts of Whole session · 1 failed",
        "Everything 4",
        "Problems 2",
        "Cost 4",
        "First message",
        "Its reply",
        "Details of 9",
        "7 of 7",
    ]);
    desk.hides("Peek");
    assert_eq!(desk.source.asked(), ["Details of 9"]);
}

/// A row of the past has a line beside it that joins it to the others like it.
#[test]
fn a_faded_row_is_marked() {
    let mut page = page();
    page.rows[TEST].faded = true;
    let desk = Desk::of(page, 120, 24);
    desk.shows(&["┊ · Test it", "  · Build it"]);
}

/// What stands at the end of a row is cut before it takes the name away or runs into what is
/// beside the list.
#[test]
fn a_long_end_of_a_row_stays_in_the_list() {
    let mut page = page();
    page.rows[TEST].cells[0].text =
        "Test (sdk and plugins) failed, 10 passed, 10 running, 4 skipped".to_owned();
    page.rows[BUILD].text =
        "Build all of it, for each system that there is a release of".to_owned();
    page.rows[BUILD].cells[0].text = page.rows[TEST].cells[0].text.clone();
    let desk = Desk::of(page, 110, 24);
    let rows = desk.screen();
    let screen = rows.join("\n");
    let divider = |line: &str| line.char_indices().filter(|(_, ch)| *ch == '│').count();
    for name in ["Test it", "Build all of it"] {
        let line = rows.iter().find(|line| line.contains(name));
        let line = line.unwrap_or_else(|| panic!("no {name}: {screen}"));
        assert!(line.contains("Test (sdk"), "{screen}");
        assert!(line.contains('…'), "{screen}");
        assert_eq!(divider(line), 3, "{screen}");
    }
}

/// Up and down go through the list and around its ends, and what was read is not asked
/// for again.
#[test]
fn moving_reads_each_row_once() {
    let mut desk = Desk::wide();
    desk.source.asked();
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, WHOLE);
    desk.press(KeyCode::Up);
    assert_eq!(desk.browser.at, DONE);
    desk.types("kj");
    desk.press(KeyCode::Home);
    desk.press(KeyCode::End);
    assert_eq!(desk.browser.at, DONE);
    assert_eq!(desk.source.asked(), ["Details of 0", "Details of 8"]);
    desk.types("[");
    assert_eq!(desk.browser.at, SECOND);
    desk.types("[");
    assert_eq!(desk.browser.at, FIRST);
    desk.types("]");
    assert_eq!(desk.browser.at, SECOND);
}

/// Each view has its own rows and cells, and the row the person is on stays when the view
/// has it.
#[test]
fn the_views_are_gone_through_in_order() {
    let mut desk = Desk::wide();
    desk.press(KeyCode::Tab);
    assert_eq!(desk.browser.view, PROBLEMS);
    desk.shows(&["make test", "exit 2", "Agent reader: ", "Peek"]);
    desk.hides("Second message");
    assert_eq!(desk.browser.at, PEEK, "one that is there");
    desk.press(KeyCode::Tab);
    desk.shows(&["In order", "Time", "9s", "$2"]);
    assert_eq!(desk.browser.at, PEEK);
    desk.press(KeyCode::Tab);
    assert_eq!(desk.browser.view, ALL);
    desk.press(KeyCode::BackTab);
    assert_eq!(desk.browser.view, COST);
    desk.click("Everything");
    assert_eq!(desk.browser.view, ALL);
}

/// Sorting puts the most of a column first, wherever it is, then of the next one, and then
/// the rows are in order again.
#[test]
fn sorting_puts_the_most_first() {
    let mut desk = Desk::wide();
    desk.press(KeyCode::BackTab);
    desk.types("o");
    desk.shows(&["Slowest"]);
    assert_eq!(desk.browser.visible(), [PEEK, TEST, BUILD, DONE]);
    assert_eq!(desk.browser.at, PEEK);
    desk.types("o");
    desk.shows(&["Most expensive"]);
    assert_eq!(desk.browser.visible(), [DONE, TEST, BUILD, PEEK]);
    desk.types("o");
    desk.shows(&["In order"]);
}

/// Left folds the steps of a message away and right brings them back.
#[test]
fn a_message_folds() {
    let mut desk = Desk::wide();
    desk.press(KeyCode::Left);
    assert_eq!(desk.browser.at, SECOND);
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, WHOLE, "nothing is under it now");
    desk.press(KeyCode::Up);
    desk.press(KeyCode::Right);
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, DONE);
}

/// An agent is gone into, with its own rows and facts and the path back, and `Esc` is back
/// where the person was.
#[test]
fn an_agent_is_gone_into_and_out_of() {
    let mut desk = Desk::wide();
    desk.click("Agent reader");
    assert_eq!(desk.browser.at, AGENT);
    assert!(desk.teaches("Enter", "Go in"));
    desk.press(KeyCode::Enter);
    assert_eq!(desk.browser.within, Some(AGENT));
    desk.shows(&["facts of Whole agent", "Peek"]);
    desk.hides("Build it");
    assert_eq!(desk.path(), "Inspect › Agent reader");
    desk.press(KeyCode::End);
    assert_eq!(
        (desk.path().as_str(), desk.on()),
        ("Inspect › Agent reader", "Peek")
    );
    desk.press(KeyCode::Esc);
    assert_eq!((desk.browser.within, desk.browser.at), (None, AGENT));

    desk.press(KeyCode::Enter);
    desk.click("Inspect ›");
    assert_eq!((desk.browser.within, desk.browser.at), (None, WHOLE));
    desk.closes();
}

/// A row of an agent that a view lists from outside leads into the agent.
#[test]
fn a_row_seen_from_outside_leads_in() {
    let mut desk = Desk::wide();
    desk.press(KeyCode::Tab);
    desk.shows(&["In Agent reader. Go into it"]);
    assert!(desk.teaches("g", "Go in"));
    desk.types("g");
    assert_eq!((desk.browser.within, desk.browser.at), (Some(AGENT), PEEK));
    desk.press(KeyCode::Esc);
    assert_eq!((desk.browser.view, desk.browser.at), (PROBLEMS, PEEK));
    desk.click("Go into it");
    assert_eq!(desk.browser.within, Some(AGENT));
}

/// A search leaves the rows that say it, in agents too, under the messages they belong to.
/// What it was typed for stays until `Esc`.
#[test]
fn a_search_leaves_the_rows_that_say_it() {
    let mut desk = Desk::wide();
    desk.source.asked();
    desk.types("/");
    assert_eq!(
        desk.browser.hints(),
        [("Enter", "Keep"), ("Esc", "Clear")].map(|(key, verb)| (key.to_owned(), verb.to_owned()))
    );
    desk.types("teq");
    desk.press(KeyCode::Backspace);
    assert_eq!(desk.source.asked()[..2], ["find t", "Details of 7"]);
    let asks = desk.browser.paste("st\n");
    desk.answers(asks);
    desk.shows(&["/ test", "Everything 2", "First message", "Test it", "Peek"]);
    desk.hides("Build it");
    desk.press(KeyCode::Enter);
    desk.types("j");
    desk.shows(&["/ test"]);
    desk.press(KeyCode::Esc);
    desk.hides("/ test");
    desk.shows(&["Build it"]);

    desk.types("/peek");
    desk.press(KeyCode::Esc);
    desk.hides("/ peek");
    desk.types("/te");
    desk.press(KeyCode::Down);
    desk.shows(&["/ te"]);
    assert!(!desk.browser.typing, "an arrow goes to the rows");
}

/// An answer for text that has been typed past is not shown.
#[test]
fn a_late_answer_is_left() {
    let mut desk = Desk::wide();
    desk.types("/peek");
    let late = desk.browser.got(Got::Found("pe".to_owned(), vec![DONE]));
    assert!(late.is_empty());
    assert_eq!(desk.browser.visible(), [TASK, PEEK]);
}

/// What was found is on the screen, however far down it is.
#[test]
fn what_was_found_is_scrolled_to() {
    let mut desk = Desk::wide();
    desk.types("/line 30");
    assert_eq!(desk.browser.at, BUILD);
    desk.shows(&["line 30"]);
}

/// `Enter` gives what is behind a row the whole page. There the arrows scroll it, left and
/// right go to the rows beside it, and `Tab` goes through what leads somewhere.
#[test]
fn an_open_row_has_the_whole_page() {
    let mut desk = Desk::wide();
    desk.click("· Build it");
    desk.click("· Build it");
    assert!(desk.browser.open);
    desk.hides("Everything");
    desk.shows(&["Build it", "10:00:01", "of 48"]);
    assert_eq!(desk.path(), "Inspect › First message › Build it");
    desk.press(KeyCode::Down);
    desk.hides("10:00:01");
    desk.press(KeyCode::Up);
    desk.shows(&["10:00:01"]);
    desk.press(KeyCode::Right);
    assert_eq!(desk.browser.at, TEST);
    desk.press(KeyCode::Left);
    desk.press(KeyCode::Left);
    desk.press(KeyCode::Left);
    assert_eq!(desk.browser.at, WHOLE, "it stops at the end");

    desk.press(KeyCode::Tab);
    desk.shows(&["To the test"]);
    desk.press(KeyCode::Enter);
    assert_eq!(desk.browser.at, TEST);
    assert!(desk.browser.open);
    desk.press(KeyCode::End);
    desk.click("To what was peeked at");
    assert_eq!((desk.browser.within, desk.browser.at), (Some(AGENT), PEEK));
    desk.press(KeyCode::BackTab);
    desk.press(KeyCode::Enter);
    assert_eq!(desk.browser.sheet(), Sheet::Details, "it has no request");
    desk.press(KeyCode::Esc);
    assert!(!desk.browser.open);
}

/// The records are laid out in the order they were written, and are the exact lines the
/// second time, which are what is copied.
#[test]
fn records_are_laid_out_and_then_exact() {
    let mut desk = Desk::wide();
    desk.click("Build it");
    assert!(desk.teaches("r", "Records"));
    desk.types("r");
    assert!(desk.path().ends_with("› Build it › Records"));
    desk.shows(&[
        "tool.started",
        "10:00:01  record 7",
        "arguments",
        "command",
        "make",
    ]);
    let (_, zeta) = desk.place("zeta");
    let (_, alpha) = desk.place("alpha");
    let (_, inner) = desk.place("1, 2");
    assert!(zeta < alpha && alpha < inner, "as they were written");
    desk.shows(&["│ one", "│ two"]);
    desk.hides("\"zeta\"");

    desk.types("r");
    assert!(desk.path().ends_with("› Exact lines"));
    desk.shows(&["{\"seq\":7"]);
    let copied = desk.chord(KeyModifiers::NONE, KeyCode::Char('c'));
    assert!(matches!(copied, Control::Copy(text) if text == RECORD));
    desk.browser.tell("Copied 1 line".to_owned());
    assert_eq!(desk.browser.told(), Some("Copied 1 line"));
    desk.types("r");
    assert_eq!(desk.browser.told(), None, "the next key takes it away");
    desk.shows(&["Details of 2"]);
    desk.types("c");
}

/// What was sent has what is new in it open. Each part opens on its own, and all at once.
#[test]
fn a_request_has_what_is_new_in_it_open() {
    let mut desk = Desk::wide();
    desk.types("m");
    assert_eq!(desk.browser.sheet(), Sheet::Details, "the row has none");
    desk.click("Build it");
    assert!(desk.teaches("m", "Sent"));
    desk.types("m");
    assert!(desk.path().ends_with("› Sent to the model"));
    desk.shows(&[
        "▸ old",
        "starts of old",
        "9 tokens",
        "▾ fresh",
        "New",
        "│ inside fresh",
    ]);
    desk.hides("inside old");
    desk.click("▸ old");
    desk.shows(&["▾ old", "inside old"]);
    desk.types("e");
    desk.shows(&["inside old", "inside fresh"]);
    assert!(desk.teaches("e", "Only new"));
    desk.types("e");
    desk.hides("inside old");

    desk.click("The exact body");
    assert_eq!(desk.browser.sheet(), Sheet::RequestBody);
    assert!(desk.path().ends_with("› Exact body"));
    // The person sees what a terminal would act on, and copies what was sent.
    let copied = desk.chord(KeyModifiers::NONE, KeyCode::Char('c'));
    assert!(matches!(copied, Control::Copy(text) if text == "{\"exact\":\u{1b}}"));
    desk.types("r");
    assert_eq!(desk.browser.sheet(), Sheet::Request);
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, TEST);
    assert_eq!(desk.browser.sheet(), Sheet::Request, "it goes along");
    desk.press(KeyCode::Down);
    assert_eq!(
        desk.browser.sheet(),
        Sheet::Details,
        "to where there is one"
    );
    desk.press(KeyCode::Up);
    desk.types("mmm");
    assert_eq!(desk.browser.sheet(), Sheet::Details);
    desk.types("m");
    desk.press(KeyCode::Esc);
    assert_eq!(desk.browser.sheet(), Sheet::Details);
    desk.closes();
}

/// `m` goes on from what the model was sent to what the reviewer was, and back.
#[test]
fn what_the_reviewer_was_sent_comes_after_what_the_model_was() {
    for (mut desk, wide) in [(Desk::wide(), true), (Desk::narrow(), false)] {
        desk.click("Test it");
        if !wide {
            desk.press(KeyCode::Enter);
        }
        desk.types("m");
        assert_eq!(desk.browser.sheet(), Sheet::Request);
        assert!(desk.teaches("m", "Sent to reviewer"));
        desk.types("m");
        assert_eq!(desk.browser.sheet(), Sheet::Review);
        assert!(desk.path().ends_with("› Sent to the reviewer"));
        desk.shows(&["inside shown", "▸ asks"]);
        desk.types("e");
        desk.shows(&["inside asks"]);
        desk.types("r");
        assert_eq!(desk.browser.sheet(), Sheet::ReviewBody);
        assert!(desk.path().ends_with("› As kept"));
        desk.types("r");
        assert_eq!(desk.browser.sheet(), Sheet::Review);
        desk.types("m");
        assert_eq!(desk.browser.sheet(), Sheet::Details);
        if wide {
            desk.types("mm");
            desk.press(KeyCode::Esc);
            assert_eq!(desk.browser.sheet(), Sheet::Details);
        }
    }
}

/// Two rows that hold others, listed the newest first, with one view that has no name.
fn nameless() -> sdk::Browser {
    let row = |text: &str| BrowserRow::new(text, BrowserCell::default(), vec![0]);
    let rows = vec![
        row("Two"),
        row("Added")
            .with_kind(BrowserRowKind::Head)
            .with_within(Some(0)),
        row("Its change").with_under(Some(1)).with_within(Some(0)),
        row("One"),
        row("Fixed")
            .with_kind(BrowserRowKind::Head)
            .with_within(Some(3)),
        row("Its repair").with_under(Some(4)).with_within(Some(3)),
    ];
    sdk::Browser::new(vec![BrowserView::new("", Vec::new())], Vec::new(), rows)
}

/// One view with no name takes no line until something is looked for, and a page with
/// neither other views nor records teaches no key for them.
#[test]
fn a_view_with_no_name_has_no_line() {
    let mut desk = Desk::of(nameless(), 120, 24);
    let hints = desk.browser.hints();
    let keys: Vec<_> = hints.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(keys, ["↑↓", "Enter", "/", "Esc"]);
    assert!(desk.screen()[1].contains("Two"), "{:?}", desk.screen());
    desk.types("r");
    assert_eq!(desk.browser.sheet(), Sheet::Details);
    desk.types("/");
    assert!(desk.screen()[1].contains("/ ▏"), "{:?}", desk.screen());
}

/// Going into a row that has no row for the whole of it starts on the first thing in it,
/// and the start of the path leads back out.
#[test]
fn going_in_starts_past_the_heading() {
    let mut desk = Desk::of(nameless(), 120, 24);
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Enter);
    assert_eq!(desk.browser.at, 5);
    assert_eq!(desk.path(), "Inspect › One");
    assert_eq!(desk.on(), "Its repair");
    desk.click("Inspect ›");
    assert_eq!((desk.browser.within, desk.browser.at), (None, 3));
}

/// A search goes to the next row that says it, and leaving it goes to the row that holds
/// what it was on.
#[test]
fn a_search_stays_near() {
    let mut desk = Desk::of(nameless(), 120, 24);
    desk.browser.typing = true;
    let asks = desk.browser.paste("its");
    desk.answers(asks);
    assert_eq!(desk.browser.at, 2);
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, 5);
    desk.press(KeyCode::Esc);
    assert_eq!(desk.browser.at, 3);
}

/// Markdown is laid out as a reply is, in the colours of one, and what a terminal would act
/// on is spelled out.
#[test]
fn markdown_is_drawn_as_a_reply_is() {
    let turned = HashSet::new();
    let chrome = crate::markdown::Chrome::new(palette());
    let part = PagePart::markdown("Run `servo -r` to\ncome back\u{1b}[2J");
    let read = Read::of(vec![part]);
    let way = lay::Way {
        width: 20,
        all: false,
        turned: &turned,
        lines: false,
        chrome,
        read: &read,
    };
    let lines = Layout::of(&way).lines;
    let said: Vec<String> = lines
        .iter()
        .map(|line| line.iter().map(|(text, _)| text.as_str()).collect())
        .collect();
    assert_eq!(said, ["Run servo -r to come", "back\\u{1b}[2J"]);
    let drawn = |text: &str| {
        let mut all = lines.iter().flatten();
        all.find(|(said, _)| said.contains(text))
            .and_then(|(_, ink)| ink.drawn)
    };
    assert_eq!(drawn("servo").and_then(|style| style.fg), chrome.accent.fg);
    assert_eq!(drawn("come").and_then(|style| style.fg), chrome.prose.fg);
}

/// A window with no room for both has the list alone, and what is behind a row in its
/// place when it is opened.
#[test]
fn a_narrow_window_has_one_at_a_time() {
    let mut desk = Desk::narrow();
    desk.hides("Details of 9");
    desk.shows(&["Build it"]);
    let scroll = KeyModifiers::CONTROL;
    desk.chord(scroll, KeyCode::Home);
    assert_eq!(desk.browser.at, WHOLE, "the list is what scrolls");
    desk.chord(scroll, KeyCode::End);
    assert_eq!(desk.browser.at, DONE);
    desk.press(KeyCode::Enter);
    desk.shows(&["Details of 9"]);
    desk.hides("Build it");
    desk.chord(scroll, KeyCode::End);
    desk.shows(&["Its request"]);
    desk.chord(scroll, KeyCode::Home);
    desk.shows(&["Details of 9"]);
}

/// The keys that scroll a transcript scroll what is behind the row beside the list, and so
/// does the wheel over it. Over the list the wheel goes through the rows.
#[test]
fn what_is_behind_a_row_scrolls_beside_the_list() {
    let mut desk = Desk::wide();
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('d'));
    assert_eq!(desk.browser.at, DONE);
    desk.hides("Details of 9");
    let (x, y) = desk.place("line 2");
    let from = desk.browser.scroll.get();
    desk.browser.wheel(true, 2, x, y);
    assert_eq!(desk.browser.scroll.get(), from + 2);
    let (x, y) = desk.place("Build it");
    let asks = desk.browser.wheel(false, 2, x, y);
    desk.answers(asks);
    assert_eq!(desk.browser.at, SECOND);
    assert_eq!(desk.browser.scroll.get(), 0);
}

/// Every size draws, whatever is up, and what the person went into is in the path to the
/// last.
#[test]
fn every_size_draws() {
    for width in [1, 5, 20, 40, 60, 109, 110, 200] {
        for height in [1, 3, 8, 17, 18, 40] {
            let mut desk = Desk::of(page(), width, height);
            for keys in ["r", "r", "r", "m", "/te"] {
                desk.types(keys);
            }
            desk.press(KeyCode::Enter);
            desk.press(KeyCode::Tab);
            desk.press(KeyCode::Tab);
            desk.press(KeyCode::Enter);
        }
    }
    let mut desk = Desk::of(page(), 40, 24);
    desk.types("/peek");
    desk.press(KeyCode::Enter);
    desk.types("g");
    let path = desk.path();
    assert!(path.contains("Inspect › Agent reader"), "{path}");
}

/// A page with nothing on it, or one whose rows name rows it does not have, is drawn all
/// the same.
#[test]
fn a_page_that_says_nothing_is_drawn() {
    let mut desk = Desk::of(sdk::Browser::default(), 120, 20);
    desk.shows(&["There is nothing here"]);
    desk.press(KeyCode::Enter);
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Left);
    desk.types("rmgo[]");

    let mut lost = page();
    lost.start = 99;
    lost.rows[BUILD].under = Some(77);
    lost.rows[BUILD].within = Some(77);
    let desk = Desk::of(lost, 120, 24);
    assert_eq!(desk.browser.at, DONE);
    desk.shows(&["Build it"]);
}

/// Nothing a row or a sheet says is acted on by the terminal.
#[test]
fn control_characters_are_spelled_out() {
    let mut page = page();
    page.rows[DONE].text = "Done\u{1b}[2J\nand more".to_owned();
    page.views[0].name = "Every\u{7}thing".to_owned();
    let desk = Desk::of(page, 140, 24);
    for row in desk.screen() {
        assert!(!row.contains(['\u{1b}', '\u{7}', '\n']), "{row:?}");
    }
}

/// The lines of `parts` at `width`, as text.
fn laid(parts: &[PagePart], width: usize) -> Vec<String> {
    let turned = HashSet::new();
    let read = Read::of(parts.to_vec());
    let way = lay::Way {
        width,
        all: false,
        turned: &turned,
        lines: false,
        chrome: crate::markdown::Chrome::default(),
        read: &read,
    };
    let lines = Layout::of(&way).lines;
    let text = |line: lay::Strip| line.into_iter().map(|(text, _)| text).collect::<String>();
    lines
        .into_iter()
        .map(|line| text(line).trim_end().to_owned())
        .collect()
}

/// Each kind of part has its own shape, and the names and values of a run of them line up.
#[test]
fn each_part_has_its_shape() {
    let bar = |name: &str, fill: Vec<(u16, u16)>, value: &str| PagePart::Bar {
        name: name.to_owned(),
        fill,
        value: value.to_owned(),
        tone: Role::Accent,
    };
    let parts = [
        PagePart::Command {
            text: "make\ntest".to_owned(),
        },
        PagePart::Output {
            text: "\u{1b}[31mred\u{1b}[0m \u{1b}[2J".to_owned(),
        },
        PagePart::Preview {
            title: "Output".to_owned(),
            text: "\u{1b}[31mred\u{1b}[0m\nand a line that has no room for all of it".to_owned(),
        },
        PagePart::heading_with("Time", "4.0s", Role::Prose),
        bar("Model", vec![(0, 500)], "2.0s"),
        bar("Commands", vec![(500, 0)], "10ms"),
        PagePart::field("Folder", "/work"),
        PagePart::Note {
            text: "said aside".to_owned(),
        },
        PagePart::Rule,
    ];
    assert_eq!(
        laid(&parts, 30),
        [
            "$ make",
            "  test",
            "red \\u{1b}[2J",
            "╭─ Output ───────────────────╮",
            "│ red                        │",
            "│ and a line that has no ro… │",
            "╰────────────────────────────╯",
            "",
            "Time  4.0s ───────────────────",
            "Model        █████        2.0s",
            "Commands          █       10ms",
            "Folder       /work",
            "said aside",
            "──────────────────────────────",
        ]
    );
}

/// The counts of a file that lost nothing have no zero, and files under each other line up.
#[test]
fn changed_files_have_their_counts_beside_them() {
    let file = |path: &str, status, note: &str, counts: Option<(u64, u64)>| PagePart::File {
        path: path.to_owned(),
        status,
        note: note.to_owned(),
        counts: counts.map(|(added, removed)| LineCounts::new(added, removed)),
    };
    let parts = [
        PagePart::heading_of("3 files change", LineCounts::new(4, 1)),
        file(
            "src/cart.js",
            ChangeStatus::Modified,
            "Changed back",
            Some((1, 1)),
        ),
        file(
            "test/a\u{7}.js",
            ChangeStatus::Deleted,
            "Removed",
            Some((0, 3)),
        ),
        file("logo.png", ChangeStatus::Added, "Re-created", None),
    ];
    assert_eq!(
        laid(&parts, 44),
        [
            "3 files change  +4 -1 ──────────────────────",
            "~ src/cart.js     Changed back  +1 -1",
            "✗ test/a\\u{7}.js  Removed       -3",
            "+ logo.png        Re-created",
        ]
    );
    // Both ends of a long name are what tells it from another.
    let long = file(
        "a/very/long/way/down/to/lib.rs",
        ChangeStatus::Modified,
        "",
        None,
    );
    assert_eq!(laid(&[long], 30), ["~ a/very/l…/lib.rs"]);
}

/// A page whose one row has the changed lines of a file behind it, in a part that opens too.
struct Lines;

impl BrowserSource for Lines {
    fn read(&self, _: usize, _: Sheet) -> Vec<PagePart> {
        let line = |side, text: &str| DiffLine::new(side, text);
        let mut lines = vec![
            line(LineSide::Before, "let old = 1;"),
            line(LineSide::After, "let new = \u{7}2;"),
        ];
        lines.extend((0..60).map(|n| line(LineSide::Both, &format!("same {n}"))));
        lines.push(line(LineSide::After, "let last = 3;"));
        let diff = |hunks| PagePart::Diff {
            path: "src/lib.rs".to_owned(),
            diff: FileDiff::Hunks { hunks },
            file: None,
        };
        vec![
            diff(vec![Hunk::new(7, 7, "fn total()", lines)]),
            PagePart::heading("After it"),
            PagePart::Fold {
                name: "inside".to_owned(),
                preview: String::new(),
                size: String::new(),
                new: false,
                open: true,
                parts: vec![
                    PagePart::text("first"),
                    diff(vec![Hunk::new(
                        1,
                        1,
                        "",
                        vec![line(LineSide::After, "in a fold")],
                    )]),
                    diff(Vec::new()),
                ],
            },
        ]
    }

    fn find(&self, _: &str) -> Vec<usize> {
        vec![0]
    }
}

#[test]
fn changed_lines_are_drawn_as_the_diff_screen_draws_them() {
    let row = BrowserRow::new("a file", BrowserCell::new("~", Role::Steer), vec![0]);
    let page = sdk::Browser::new(
        vec![BrowserView::new("Files", Vec::new())],
        Vec::new(),
        vec![row],
    );
    let mut desk = Desk {
        browser: Browser::new("Undo".to_owned(), page, BrowserSheets::new(Lines)),
        source: Source::default(),
        width: 140,
        height: 24,
    };
    let asks = desk.browser.wants();
    desk.answers(asks);
    desk.shows(&[
        "⋯   fn total()",
        " 7 - let old = 1;",
        " 7 + let new = \\u{7}2;",
    ]);
    let style = |desk: &Desk, text: &str| {
        let (x, y) = desk.place(text);
        let mut terminal =
            Terminal::new(TestBackend::new(desk.width, desk.height)).expect("a buffer");
        terminal
            .draw(|frame| draw(frame, frame.area(), &desk.browser, palette()))
            .expect("the frame renders");
        terminal.backend().buffer()[(x, y)].style()
    };
    let gone = palette().style(Role::Alert).fg;
    assert_eq!(style(&desk, "- let old").fg, gone, "what goes away is red");
    let plain = style(&desk, "same 0").bg;
    assert_ne!(style(&desk, "- let old").bg, plain);
    desk.browser.set_tint(false);
    assert_eq!(style(&desk, "- let old").bg, plain);

    // What is looked for is brought into view inside a file too.
    desk.types("/");
    desk.types("let last");
    desk.shows(&["+ let last = 3;"]);
    desk.press(KeyCode::Enter);
    desk.press(KeyCode::Enter);
    desk.press(KeyCode::End);
    desk.shows(&[
        "After it",
        "│ first",
        "1 + in a fold",
        "│ None of its lines changed.",
    ]);
}

/// A heading is never in the ink of the text under it, and its rule sets it apart where
/// there is no colour. One that tells how something came out keeps its tone.
#[test]
fn a_heading_stands_apart_from_what_it_heads() {
    let turned = HashSet::new();
    let parts = [
        PagePart::heading("Cost"),
        PagePart::text("Cost"),
        PagePart::heading_with("Failed", "", Role::Alert),
        PagePart::heading("A heading of two whole lines"),
    ];
    let read = Read::of(parts.to_vec());
    let way = lay::Way {
        width: 20,
        all: false,
        turned: &turned,
        lines: false,
        chrome: crate::markdown::Chrome::default(),
        read: &read,
    };
    let lines = Layout::of(&way).lines;
    let heads = |text: &str| {
        let line = lines
            .iter()
            .find(|line| {
                line.first()
                    .is_some_and(|(said, _)| said.trim_end() == text)
            })
            .expect("it");
        let said: String = line[1..].iter().map(|(text, _)| text.as_str()).collect();
        (line[0].1.role, line[0].1.bold, said)
    };
    assert_eq!(
        heads("Cost"),
        (lay::HEADED, true, " ───────────────".to_owned())
    );
    assert_eq!(
        heads("Failed"),
        (Role::Alert, true, " ─────────────".to_owned())
    );
    assert_eq!(
        heads("A heading of two"),
        (lay::HEADED, true, String::new())
    );
    assert_eq!(
        heads("whole lines"),
        (lay::HEADED, true, " ────────".to_owned())
    );
    assert_ne!(lay::HEADED, Role::Prose);
}

/// A record that is no JSON, or that is not on disk, is said as it is.
#[test]
fn a_record_that_cannot_be_laid_out_is_as_it_is() {
    let record = |json: Option<&str>| PagePart::Record {
        seq: 3,
        kind: "x".to_owned(),
        clock: String::new(),
        json: json.map(str::to_owned),
    };
    assert_eq!(
        laid(&[record(Some("not json")), record(None)], 40),
        [
            "x ───────────────────────────── record 3",
            "not json",
            "",
            "x ───────────────────────────── record 3",
            "It is not in the log on disk",
        ]
    );
    let odd = r#"{"none":null,"yes":true,"half":1.5,"less":-2,"empty":{},"no":[],"all":[{"a":1},{"a":2},3]}"#;
    assert_eq!(
        laid(&[record(Some(odd))], 40)[1..],
        [
            "none                null",
            "yes                 true",
            "half                1.5",
            "less                -2",
            "empty               {}",
            "no                  []",
            "all",
            "  a                   1",
            "",
            "  a                   2",
            "",
            "                      3",
        ]
    );
}

/// Rules in two groups under labels, a row that others are within, and one that grows.
fn rules() -> sdk::Browser {
    let mark = || BrowserCell::new("·", Role::Dim);
    let row = |id: &str, text: &str| {
        BrowserRow::new(text, mark(), vec![0])
            .with_id(id.to_owned())
            .with_actions(vec![
                PageAction::new("change", Some(PageKey::Enter), "Change"),
                PageAction::new("remove", Some(PageKey::Letter('x')), "Remove"),
            ])
    };
    let label =
        |text: &str| BrowserRow::new(text, mark(), vec![0]).with_kind(BrowserRowKind::Label);
    let rows = vec![
        label("Refused"),
        row("push", "git push").with_under(Some(0)),
        label("Runs"),
        row("make", "make").with_under(Some(2)),
        row("test", "cargo test").with_under(Some(2)),
        BrowserRow::new("Reviews", mark(), vec![0]).with_id("reviews".to_owned()),
        BrowserRow::new("The first review", mark(), vec![0]).with_within(Some(5)),
        BrowserRow::new("Watcher", mark(), vec![0])
            .with_id("log".to_owned())
            .with_follow(true)
            .with_sheets(vec![Sheet::Details, Sheet::Whole]),
    ];
    let view = vec![BrowserView::new("All", Vec::new())];
    sdk::Browser::new(view, Vec::new(), rows).with_actions(vec![
        PageAction::new("add", Some(PageKey::Letter('a')), "Add"),
        PageAction::new("save", Some(PageKey::Ctrl('S')), "Save"),
        PageAction::new("other", Some(PageKey::Letter('x')), "Never"),
        PageAction::new("taken", Some(PageKey::Letter('j')), "Hidden"),
    ])
}

fn acted(control: Control) -> (String, Vec<String>) {
    match control {
        Control::Act(act) => (act.action, act.rows),
        other => panic!("{other:?} does nothing"),
    }
}

/// A label names a group. The person goes past it, and it is gone with its last row.
#[test]
fn a_label_is_no_stop() {
    let mut desk = Desk::of(rules(), 140, 24);
    assert_eq!(desk.browser.at, 1);
    desk.shows(&["Refused", "1 of 5"]);
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, 3);
    desk.press(KeyCode::Up);
    desk.press(KeyCode::Up);
    assert_eq!(desk.browser.at, 7, "from one end to the other");
    desk.press(KeyCode::Home);
    desk.press(KeyCode::Left);
    desk.shows(&["git push"]);
    desk.click("Runs");
    assert_eq!(desk.browser.at, 1, "a click on it is none on a row");
    assert_eq!(desk.on(), "git push");
    desk.hides("All 5");
    desk.types("/make");
    desk.shows(&["/ make", "Runs"]);
    desk.hides("Refused");
}

/// Rows that stand under labels inside others say whose they are when a search shows them
/// side by side.
#[test]
fn a_row_that_is_found_under_a_label_says_whose_it_is() {
    let mut page = rules();
    page.rows[2].within = Some(5);
    page.rows[3].within = Some(5);
    let mut desk = Desk::of(page, 140, 24);
    desk.types("/make");
    desk.shows(&["Reviews: make"]);
}

/// The keys of the row come before those of the page, both before the page's own letters,
/// and a key that is the surface's own does what it always does.
#[test]
fn a_key_does_what_the_row_or_the_page_has_for_it() {
    let mut desk = Desk::of(rules(), 140, 24);
    let mut press = |modifiers, code| acted(desk.chord(modifiers, code));
    let push = || vec!["push".to_owned()];
    let none = KeyModifiers::NONE;
    assert_eq!(press(none, KeyCode::Enter), ("change".to_owned(), push()));
    assert_eq!(
        press(none, KeyCode::Char('x')),
        ("remove".to_owned(), push())
    );
    assert_eq!(press(none, KeyCode::Char('a')), ("add".to_owned(), push()));
    let save = press(KeyModifiers::CONTROL, KeyCode::Char('s'));
    assert_eq!(save, ("save".to_owned(), push()));
    for (key, verb) in [
        ("Enter", "Change"),
        ("x", "Remove"),
        ("a", "Add"),
        ("Ctrl+S", "Save"),
    ] {
        assert!(desk.teaches(key, verb), "{key} {verb}");
    }
    assert!(desk.teaches("Ctrl+K", "More"), "one has no key");
    assert!(!desk.teaches("Tab", "View"), "there is one view");
    assert!(!desk.teaches("r", "Records"), "there are none");

    desk.types("j");
    assert_eq!(desk.browser.at, 3);
    desk.types("/x");
    assert_eq!(
        desk.browser.find, "x",
        "letters are text while one searches"
    );
    desk.press(KeyCode::Esc);

    // A click on the row the person is on is `Enter`.
    let (x, y) = desk.place("· make");
    assert_eq!(desk.browser.click(x, y), []);
    let act = desk.browser.take_act().expect("an act");
    assert_eq!((act.action.as_str(), act.row()), ("change", Some("make")));
}

/// Where the details are not on screen, they are what the first `Enter` shows.
#[test]
fn a_narrow_window_shows_the_row_before_it_is_changed() {
    let mut desk = Desk::of(rules(), 80, 24);
    assert!(desk.teaches("Enter", "Open"));
    desk.press(KeyCode::Enter);
    desk.shows(&["Details of 1"]);
    assert!(desk.teaches("Enter", "Change"));
    let (action, _) = acted(desk.chord(KeyModifiers::NONE, KeyCode::Enter));
    assert_eq!(action, "change");
    desk.press(KeyCode::Esc);

    // Rows within one are gone into, and one with nothing to read is not opened.
    desk.browser.select(5);
    desk.screen();
    assert!(desk.teaches("Enter", "Go in"));
    let mut bare = rules();
    bare.rows[1].sheets.clear();
    bare.rows[3].sheets.clear();
    bare.rows[3].actions.clear();
    let mut desk = Desk::of(bare, 80, 24);
    let (action, _) = acted(desk.chord(KeyModifiers::NONE, KeyCode::Enter));
    assert_eq!(action, "change");
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Enter);
    assert!(!desk.browser.open);
}

/// What grows is read from its end, and stays there until the person goes up.
#[test]
fn what_grows_is_followed() {
    let mut desk = Desk::of(rules(), 140, 24);
    desk.press(KeyCode::End);
    desk.shows(&["Its request"]);
    desk.press(KeyCode::Enter);
    assert_eq!(desk.browser.sheet(), Sheet::Whole);
    desk.shows(&["exact"]);
    desk.press(KeyCode::Esc);
    assert_eq!(desk.browser.sheet(), Sheet::Details);
    desk.shows(&["Its request"]);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('u'));
    desk.hides("Its request");
    assert_ne!(desk.browser.scroll.get(), usize::MAX);
    desk.chord(KeyModifiers::CONTROL, KeyCode::End);
    assert_eq!(desk.browser.scroll.get(), usize::MAX);
    desk.press(KeyCode::Enter);
    desk.press(KeyCode::Tab);
    desk.press(KeyCode::Up);
}

impl Desk {
    /// Show the page anew, without an answer to what it asks for then.
    fn shows_anew(&mut self, page: sdk::Browser) -> Vec<Ask> {
        let sheets = BrowserSheets::new(self.source.clone());
        self.browser.show("Inspect".to_owned(), page, sheets);
        let asks = self.browser.wants();
        self.screen();
        asks
    }
}

/// A page shown anew has the person on the row they were on, wherever it is now. What was
/// read of it stays until it is read again.
#[test]
fn a_page_shown_anew_keeps_the_persons_place() {
    let mut desk = Desk::of(rules(), 140, 24);
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.at, 4);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('d'));
    let scrolled = desk.browser.scroll.get();
    assert!(scrolled > 0);
    let shown = desk.screen();

    let mut fewer = rules();
    fewer.rows.remove(3);
    for row in &mut fewer.rows {
        row.within = row.within.map(|within| within - 1);
    }
    let asks = desk.shows_anew(fewer.clone());
    assert_eq!(desk.browser.at, 3);
    assert_eq!(asks, [Ask::Sheet(3, Sheet::Details)]);
    assert_eq!(desk.browser.scroll.get(), scrolled);
    let title = shown.iter().find(|row| row.contains("line 9"));
    let title = title
        .and_then(|row| row.split('│').nth(2))
        .expect("details");
    desk.shows(&[title.trim()]);
    desk.answers(asks);
    assert!(desk.browser.wants().is_empty(), "it is read once");

    // One that is gone leaves the person where it was.
    fewer.rows.remove(3);
    for row in &mut fewer.rows {
        row.within = row.within.map(|within| within - 1);
    }
    desk.shows_anew(fewer);
    assert_eq!(desk.browser.page.rows[desk.browser.at].text, "Reviews");
    assert_eq!(desk.browser.scroll.get(), 0);

    // The command can put them somewhere else.
    desk.shows_anew(rules().with_start(3));
    assert_eq!(desk.browser.at, 3);
}

#[test]
fn a_page_shown_anew_keeps_the_level_and_the_search() {
    let mut desk = Desk::of(rules(), 140, 24);
    desk.browser.select(5);
    desk.press(KeyCode::Enter);
    assert_eq!(desk.browser.within, Some(5));
    let mut more = rules();
    more.rows
        .insert(0, BrowserRow::new("New", BrowserCell::default(), vec![0]));
    for row in &mut more.rows {
        row.under = row.under.map(|under| under + 1);
        row.within = row.within.map(|within| within + 1);
    }
    desk.shows_anew(more.clone());
    assert_eq!(desk.browser.within, Some(6));
    assert_eq!(desk.path(), "Inspect › Reviews");
    desk.press(KeyCode::Esc);
    assert_eq!(desk.browser.at, 6, "back to where they went in");

    let mut without = rules();
    without.rows.truncate(5);
    desk.press(KeyCode::Enter);
    desk.shows_anew(without);
    assert_eq!(desk.browser.within, None, "the level is gone");

    let mut desk = Desk::of(rules(), 140, 24);
    desk.types("/said");
    desk.press(KeyCode::Enter);
    let found = desk.browser.visible();
    let asks = desk.shows_anew(rules());
    assert_eq!(desk.browser.visible(), found);
    assert!(asks.contains(&Ask::Find("said".to_owned())), "{asks:?}");
    desk.answers(asks);
    assert_eq!(desk.browser.visible(), found);
}

/// A page on top of others starts its path with their titles, and one without rows says
/// what the command has to say of that.
#[test]
fn a_page_says_what_it_is_under_and_why_it_is_empty() {
    let nothing = sdk::Browser::new(rules().views, Vec::new(), Vec::new())
        .with_empty(vec![PagePart::text("No rule yet")])
        .with_actions(vec![PageAction::new(
            "add",
            Some(PageKey::Letter('a')),
            "Add",
        )]);
    let mut desk = Desk::of(nothing, 120, 20);
    desk.browser.follow_on(vec!["Undo".to_owned()]);
    desk.shows(&["No rule yet"]);
    assert_eq!(desk.path(), "Undo › Inspect");
    assert_eq!(desk.browser.trail(), ["Undo", "Inspect"]);
    let (action, rows) = acted(desk.chord(KeyModifiers::NONE, KeyCode::Char('a')));
    assert_eq!((action.as_str(), rows.len()), ("add", 0));
    desk.closes();
}

/// What lets something in is done by its key, and a click on its word or its row does nothing.
#[test]
fn an_action_for_a_key_alone_takes_no_click() {
    let key_only = |key: PageKey| PageAction::new("yes", Some(key), "Install").with_key_only(true);
    let mut page = rules();
    page.actions.push(key_only(PageKey::Letter('i')));
    let desk = Desk::of(page.clone(), 140, 24);
    assert!(desk.browser.takes_key("i", "Install"));
    assert!(!desk.browser.takes_key("/", "Find"));

    for row in &mut page.rows {
        row.actions = vec![key_only(PageKey::Enter)];
    }
    let mut desk = Desk::of(page, 140, 24);
    let at = desk.browser.at;
    let spot = |browser: &Browser| {
        let mut cells = (0..24).flat_map(|y| (0..140).map(move |x| (x, y)));
        cells.find(|(x, y)| browser.under(*x, *y) == Some(Zone::Row(at)))
    };
    let (x, y) = spot(&desk.browser).expect("the row is on screen");
    desk.browser.click(x, y);
    assert!(desk.browser.take_act().is_none());
    assert_eq!(desk.browser.told(), Some("Press Enter to install"));
    let (action, _) = acted(desk.chord(KeyModifiers::NONE, KeyCode::Enter));
    assert_eq!(action, "yes");
}

/// A yes that has to be read first does nothing until the end was on screen. Its key goes
/// on reading instead, and it is not in the list of what can be done.
#[test]
fn an_action_that_is_read_first_waits_for_the_end() {
    let mut page = rules();
    for row in &mut page.rows {
        let yes = PageAction::new("yes", Some(PageKey::Letter('y')), "Approve");
        row.actions = vec![yes.with_read_first(true)];
    }
    let mut desk = Desk::of(page.clone(), 140, 24);
    let approve = |desk: &Desk| {
        let actions = desk.browser.actions();
        let yes = actions.iter().find(|action| action.id == "yes");
        desk.browser.is_unread(yes.expect("the row has it"))
    };
    assert!(approve(&desk));
    desk.press(KeyCode::Char('y'));
    assert_eq!(desk.browser.told(), Some("Read it to the end first"));
    let mut pages = 0;
    while approve(&desk) {
        desk.press(KeyCode::Char('y'));
        pages += 1;
        assert!(pages < 9, "it comes to the end");
    }
    let (action, _) = acted(desk.chord(KeyModifiers::NONE, KeyCode::Char('y')));
    assert_eq!(action, "yes");

    // Beside nothing, a list alone says no more than the first line.
    let mut desk = Desk::of(page, 60, 200);
    assert!(approve(&desk));
    desk.press(KeyCode::Char('y'));
    assert_eq!(desk.browser.told(), Some("Read it to the end first"));
}

/// Two automations in a table that has the whole page. The first one has three runs, of
/// which each can be taken.
#[derive(Clone)]
struct Runs(usize);

impl BrowserSource for Runs {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let run = |mark: (&str, Role), name: &str, text: &str, id: &str| PagePart::Entry {
            mark: BrowserCell::new(mark.0, mark.1),
            name: name.to_owned(),
            text: text.to_owned(),
            value: "$0.22".to_owned(),
            action: "open".to_owned(),
            id: id.to_owned(),
            label: "Open its session".to_owned(),
        };
        let mut parts = vec![
            PagePart::heading("When"),
            PagePart::field("Runs", "Monday to Friday at 09:00"),
            PagePart::heading("Last runs"),
        ];
        if row == 0 {
            let long = "3 new issues.\nOne needs you, because it blocks the release that is \
                        planned for the end of this week, and nobody has looked at it";
            parts.extend([
                run(("?", Role::Warn), "Fri 09:00", "Waits for you", "sess_3"),
                run(("✓", Role::User), "Yesterday 09:00", long, "sess_2"),
                run(("×", Role::Shell), "Wed 09:00", "At its limit", "sess_1"),
            ]);
        }
        parts.push(PagePart::heading("Task"));
        parts.extend((0..self.0).map(|n| PagePart::text(format!("line {n}"))));
        parts
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let names = ["morning-issues", "nightly-tests"];
        let found = names.iter().enumerate();
        found
            .filter(|(_, name)| name.contains(text))
            .map(|(at, _)| at)
            .collect()
    }
}

fn table() -> sdk::Browser {
    let cell = |text: &str| BrowserCell::new(text, Role::Prose);
    let view = BrowserView::new("", vec![0, 1, 2]).with_table(Some("Name".to_owned()));
    let columns = vec![
        BrowserColumn::new("Next"),
        BrowserColumn::new("Last run").with_optional(true),
        BrowserColumn::new("Today"),
    ];
    let row = |name: &str, mark: (&str, Role), at: &str, cells: [&str; 3]| {
        BrowserRow::new(name, BrowserCell::new(mark.0, mark.1), vec![0])
            .with_id(name.to_owned())
            .with_title(Some(format!("What {name} is for")))
            .with_at(at.to_owned())
            .with_cells(cells.map(cell).to_vec())
            .with_actions(vec![PageAction::new("run", None, "Run it now")])
    };
    let waits = ["A run waits for you", "waits, Fri 09:00", "$0.22"];
    let next = ["Tonight, 02:00", "completed, today 02:41", "$0.84"];
    let rows = vec![
        row("morning-issues", ("?", Role::Warn), "On", waits),
        row("nightly-tests", ("●", Role::User), "On", next),
    ];
    sdk::Browser::new(vec![view], columns, rows).with_facts(vec![cell("Today $1.06 of $25.00")])
}

fn runs(width: u16, height: u16, lines: usize) -> Desk {
    let source = Source::default();
    let mut desk = Desk {
        browser: Browser::new(
            "Automations".to_owned(),
            table(),
            BrowserSheets::new(Runs(lines)),
        ),
        source,
        width,
        height,
    };
    let asks = desk.browser.wants();
    desk.answers(asks);
    desk.screen();
    desk
}

#[test]
fn a_table_has_the_whole_page_until_a_row_is_opened() {
    let mut desk = runs(110, 16, 3);
    insta::assert_snapshot!("a_table", desk.screen().join("\n"));
    desk.press(KeyCode::Enter);
    insta::assert_snapshot!("a_row_of_a_table", desk.screen().join("\n"));
}

#[test]
fn a_narrow_table_goes_without_an_optional_column() {
    let desk = runs(70, 12, 3);
    desk.hides("Last run");
    desk.shows(&["Name", "Next", "Today", "A run waits for you", "$0.84"]);
    let desk = runs(44, 12, 3);
    desk.shows(&["morning-issues", "$0.84"]);
}

#[test]
fn an_entry_is_chosen_and_taken() {
    let mut desk = runs(110, 16, 40);
    desk.press(KeyCode::Enter);
    assert!(desk.teaches("↑↓", "Choose"));
    assert!(desk.teaches("Enter", "Open its session"));
    let takes = |desk: &mut Desk| {
        let control = desk.browser.key(
            Keymap::standard(),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        match control {
            Control::Act(act) => (act.action.clone(), act.row().map(str::to_owned)),
            _ => panic!("nothing was taken"),
        }
    };
    let opens = |id: &str| ("open".to_owned(), Some(id.to_owned()));
    assert_eq!(takes(&mut desk), opens("sess_3"));
    desk.press(KeyCode::Down);
    assert_eq!(takes(&mut desk), opens("sess_2"));
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Up);
    desk.press(KeyCode::Up);
    assert_eq!(takes(&mut desk), opens("sess_3"));
    // After the last one the rest is read, and going up again comes back to them.
    for _ in 0..12 {
        desk.press(KeyCode::Down);
    }
    desk.shows(&["line 9"]);
    for _ in 0..12 {
        desk.press(KeyCode::Up);
    }
    desk.shows(&["Fri 09:00"]);
    assert_eq!(takes(&mut desk), opens("sess_3"));
    desk.click("Wed 09:00");
    let acted = desk.browser.act.take().expect("a click takes it");
    assert_eq!(acted.row(), Some("sess_1"));
}

#[test]
fn a_row_without_entries_is_only_read() {
    let mut desk = runs(110, 12, 40);
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Enter);
    assert!(desk.teaches("↑↓", "Scroll"));
    desk.press(KeyCode::Down);
    assert_eq!(desk.browser.focus.get(), None);
    assert_eq!(desk.browser.scroll.get(), 1);
}

/// Answers with files, one for each row.
struct Files;

impl BrowserSource for Files {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let lines = (1..=100).map(|n| format!("line {n}\n"));
        vec![PagePart::Source {
            text: match row {
                0 => lines.collect(),
                _ => "plan b\n\tand more".to_owned(),
            },
            language: None,
            line: (row == 0).then_some(60),
        }]
    }

    fn find(&self, _: &str) -> Vec<usize> {
        Vec::new()
    }
}

fn files(names: &[&str]) -> Desk {
    let rows = names.iter().map(|name| {
        let row = BrowserRow::new(*name, BrowserCell::default(), vec![0]);
        row.with_id((*name).to_owned())
    });
    let page = sdk::Browser::new(
        vec![BrowserView::new("", vec![])],
        Vec::new(),
        rows.collect(),
    )
    .with_open(names.len() == 1)
    .with_workflow(Some("Fix Tests".to_owned()));
    let mut desk = Desk::of(page.clone(), 60, 16);
    let sheets = BrowserSheets::new(Files);
    desk.browser = Browser::new("Fix Tests workflow".to_owned(), page, sheets);
    let asks = desk.browser.wants();
    desk.answers(asks);
    desk.screen();
    desk
}

#[test]
fn a_file_opens_at_its_line_with_numbers_and_is_copied_as_it_is() {
    let mut desk = files(&["WORKFLOW.md"]);
    let screen = desk.screen().join("\n");
    assert!(screen.contains(" 60  line 60"), "{screen}");
    assert!(desk.teaches("c", "Copy"));
    let Control::Copy(text) = desk.chord(KeyModifiers::NONE, KeyCode::Char('c')) else {
        panic!("nothing is copied");
    };
    assert!(text.starts_with("line 1\nline 2\n"));
    // It is the only one, so there is no list to go back to.
    let closed = desk.chord(KeyModifiers::NONE, KeyCode::Esc);
    assert!(matches!(closed, Control::Close));

    let mut desk = files(&["WORKFLOW.md", "scripts/list.py"]);
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Enter);
    let screen = desk.screen().join("\n");
    assert!(screen.contains("1  plan b"), "{screen}");
    assert!(screen.contains("2      and more"), "{screen}");
    desk.press(KeyCode::Esc);
    assert!(desk.screen().join("\n").contains("WORKFLOW.md"));
}

#[test]
fn the_name_of_a_workflow_in_the_title_has_its_color() {
    let desk = files(&["WORKFLOW.md"]);
    let mut terminal = Terminal::new(TestBackend::new(60, 16)).expect("a buffer");
    terminal
        .draw(|frame| draw(frame, frame.area(), &desk.browser, palette()))
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    let color = |x, y| buffer[(x, y)].fg;
    let workflow = palette().style(Role::Workflow).fg.expect("a color");
    assert_eq!(color(2, 0), workflow);
    assert_ne!(color(13, 0), workflow);
}
