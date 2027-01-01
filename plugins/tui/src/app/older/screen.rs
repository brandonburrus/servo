//! What a person sees while older pages arrive, held to a surface that has all of the log.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use servo_agent_plugin_sdk::{StreamItem, TurnReason};

use super::log::{BOTH, Dice, Log, frame, opened};
use super::*;

/// One session on two surfaces: one that has all of it, and one that reads it in pages.
struct Both {
    log: Log,
    whole: App,
    paged: App,
    width: u16,
    height: u16,
    /// How many events a page holds.
    page: usize,
    /// What was done, to say in a failure.
    done: Vec<String>,
}

/// How the row that ends a turn begins.
const TURNS: [&str; 3] = [" ✓ Completed", " ■ Stopped", " ✗ Failed"];

impl Both {
    fn new(log: Log, page: usize, transcript: TranscriptVerbosity) -> Self {
        let start = log.next().saturating_sub(page).max(1);
        let mut both = Self {
            whole: opened(log.from(1), transcript),
            paged: opened(log.from(start), transcript),
            log,
            width: 80,
            height: 24,
            page,
            done: Vec::new(),
        };
        // What a person ran is open until it is closed with the rest. Closing it above a view
        // that follows moves the view, which has nothing to do with pages.
        both.press(KeyCode::Esc, KeyModifiers::NONE);
        // A session opens with a few screens of itself.
        both.draw();
        while both.page_comes() {}
        both
    }

    fn draw(&mut self) -> [Vec<String>; 2] {
        [&mut self.whole, &mut self.paged].map(|app| frame(app, self.width, self.height))
    }

    /// Bring the page that is wanted, and say whether one was.
    fn page_comes(&mut self) -> bool {
        let Some((before, _)) = self.paged.older_wanted() else {
            return false;
        };
        let end = usize::try_from(before).expect("a number of an event");
        let start = end.saturating_sub(self.page).max(1);
        self.paged.older_asked(before);
        self.paged
            .older_came(before, Some(self.log.between(start, end)));
        self.done
            .push(format!("a page came, from {start} to {end}"));
        true
    }

    /// Draw both, and see that they show the same.
    fn same(&mut self) {
        let [whole, paged] = self.draw();
        // The first row names the message that what is shown answers, which may not be
        // loaded, and how far up that is. How long a turn took is known once its start is.
        let same = |rows: &[String]| {
            let rows = [&rows[..1], &rows[2..]].concat();
            let untimed = rows.iter().map(|row| {
                let mut turns = TURNS.iter().copied();
                turns
                    .find(|turn| row.starts_with(turn))
                    .unwrap_or(row.trim_end())
            });
            untimed.collect::<Vec<_>>().join("\n")
        };
        assert_eq!(same(&paged), same(&whole), "after {:#?}", self.done);
        assert_eq!(
            self.paged.unseen, self.whole.unseen,
            "after {:#?}",
            self.done
        );
        assert_eq!(
            self.paged.follow, self.whole.follow,
            "after {:#?}",
            self.done
        );
    }

    fn act(&mut self, what: &str, act: impl Fn(&mut App)) {
        self.done.push(what.to_owned());
        act(&mut self.whole);
        act(&mut self.paged);
    }

    fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.act(&format!("pressed {modifiers:?} {code:?}"), |app| {
            app.key(KeyEvent::new(code, modifiers));
        });
    }

    fn wheel(&mut self, kind: MouseEventKind) {
        let event = MouseEvent {
            kind,
            column: 1,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        self.act(&format!("wheel {kind:?}"), |app| {
            app.wheel(&event);
        });
    }

    fn click(&mut self, row: u16) {
        let event = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row,
            modifiers: KeyModifiers::NONE,
        };
        self.act(&format!("clicked row {row}"), |app| {
            app.click(&event);
        });
    }

    /// The session goes on, with an event that comes to both.
    fn goes_on(&mut self, event: Event) {
        self.act(&format!("{} arrived", event.payload.event_type()), |app| {
            app.apply(StreamItem::Event {
                event: Box::new(event.clone()),
                queued_at_unix_us: None,
            });
        });
    }

    fn random_act(&mut self, dice: &mut Dice) {
        match dice.roll(24) {
            0..=4 => self.press(KeyCode::PageUp, KeyModifiers::NONE),
            5 | 6 => self.press(KeyCode::PageDown, KeyModifiers::NONE),
            7 => self.wheel(MouseEventKind::ScrollUp),
            8 => self.wheel(MouseEventKind::ScrollDown),
            9 => self.press(KeyCode::Char('o'), KeyModifiers::CONTROL),
            10 => {
                self.width = if self.width == 80 { 54 } else { 80 };
                self.done.push(format!("{} cells wide", self.width));
            }
            12..=14 => self.press(KeyCode::Up, KeyModifiers::NONE),
            15 | 16 => self.press(KeyCode::Down, KeyModifiers::NONE),
            17 | 18 => self.press(KeyCode::Enter, KeyModifiers::NONE),
            19 => self.press(KeyCode::Esc, KeyModifiers::NONE),
            20 => self.click(3 + dice.roll(12) as u16),
            _ => {
                self.height = if self.height == 24 { 31 } else { 24 };
                self.done.push(format!("{} rows tall", self.height));
            }
        }
    }
}

/// Whatever a person does while pages come, they see what they would if all of the session
/// had been there from the start.
#[test]
fn nothing_moves_when_a_page_comes() {
    for seed in 0..4 {
        let mut dice = Dice::new(1_000 + seed);
        let log = Log::random_alone(&mut dice, 25);
        let mut next = Log::random_alone(&mut dice, 2).events;
        next.reverse();
        for transcript in BOTH {
            let page = 25 + dice.roll(60);
            let mut both = Both::new(log.clone(), page, transcript);
            both.done
                .push(format!("seed {seed}, {transcript:?}, {page} events a page"));
            both.same();
            for _ in 0..60 {
                both.random_act(&mut dice);
                if dice.one_in(3)
                    && let Some(event) = next.pop()
                {
                    both.goes_on(event);
                }
                both.same();
                // One frame may go by before the page is there.
                if dice.one_in(2) {
                    both.random_act(&mut dice);
                    both.same();
                }
                while both.page_comes() {
                    both.same();
                }
            }
        }
    }
}

/// Sixty turns, each with a question, a command, and an answer.
fn long() -> Log {
    let mut log = Log::default();
    for turn in 0..60 {
        let words = format!("question {turn}");
        let call = format!("call {turn}");
        log.turn(&words)
            .reply(Some(2_000), "", &[&call])
            .call(&call, 0)
            .reply(None, &format!("Answer {turn}."), &[])
            .turn_ends(&words, TurnReason::Completed);
    }
    log
}

/// A surface that has the newest 100 events of `log`, and has drawn them.
fn in_part(log: &Log) -> App {
    let mut app = opened(log.from(log.next() - 100), TranscriptVerbosity::Full);
    shown(&mut app);
    app
}

fn shown(app: &mut App) -> String {
    frame(app, 80, 24).join("\n")
}

fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> String {
    app.key(KeyEvent::new(code, modifiers));
    shown(app)
}

/// Scroll up until the first row of what is loaded is on screen.
fn to_the_edge(app: &mut App) -> String {
    for _ in 0..40 {
        press(app, KeyCode::PageUp, KeyModifiers::NONE);
    }
    shown(app)
}

/// Answer what `app` asks for from `log`, and say whether it asked.
fn answered(app: &mut App, log: &Log) -> bool {
    let Some((before, limit)) = app.older_wanted() else {
        return false;
    };
    let end = usize::try_from(before).expect("a number of an event");
    app.older_asked(before);
    let page = log.between(end.saturating_sub(limit).max(1), end);
    app.older_came(before, Some(page));
    true
}

const LOADING: &str = "⋯ Loading older messages";
const FAILED: &str = "⋯ Older messages could not be loaded. Scroll up to try again.";

#[test]
fn a_page_is_wanted_before_the_person_reaches_the_first_row() {
    let log = long();
    let mut app = in_part(&log);
    assert_eq!(app.older_wanted(), None, "they read the newest");
    let mut wanted = None;
    for _ in 0..40 {
        let rows = press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        wanted = app.older_wanted();
        if wanted.is_some() {
            assert!(!rows.contains(LOADING), "it is asked for ahead: {rows}");
            break;
        }
    }
    let first = u64::try_from(log.next() - 100).expect("a number");
    assert_eq!(wanted, Some((first, PAGE)));
}

#[test]
fn the_first_row_says_that_more_is_on_its_way() {
    let log = long();
    let mut app = in_part(&log);
    let rows = to_the_edge(&mut app);
    assert!(rows.contains(LOADING), "{rows}");
    assert!(answered(&mut app, &log));
    let rows = shown(&mut app);
    assert!(!rows.contains(LOADING), "{rows}");
    let rows = to_the_edge(&mut app);
    assert!(rows.contains("question 0"), "{rows}");
    assert!(!rows.contains('⋯'), "there is nothing above: {rows}");
    assert_eq!(app.older_wanted(), None);
}

/// One page at a time, and one that is on its way is not asked for twice.
#[test]
fn what_is_on_its_way_is_not_asked_for_again() {
    let log = long();
    let mut app = in_part(&log);
    to_the_edge(&mut app);
    let (before, _) = app.older_wanted().expect("it is wanted");
    app.older_asked(before);
    to_the_edge(&mut app);
    assert_eq!(app.older_wanted(), None);

    // An answer to something else says nothing about it.
    let start = app.blocks.start();
    app.older_came(before - 1, Some(log.between(1, 2)));
    app.older_came(before - 1, None);
    assert_eq!(app.blocks.start(), start);
    assert_eq!(app.above(), Above::Older);
    assert_eq!(app.older_wanted(), None);

    app.older_came(before, Some(log.from(1)).filter(|_| false));
    assert_eq!(app.above(), Above::Failed);
}

#[test]
fn a_page_that_did_not_come_is_asked_for_again_when_the_person_scrolls_up() {
    let log = long();
    let nothing = || HistoryPage::new(Vec::new(), true);
    for page in [None, Some(nothing())] {
        let mut app = in_part(&log);
        to_the_edge(&mut app);
        let (before, _) = app.older_wanted().expect("it is wanted");
        app.older_asked(before);
        app.older_came(before, page);
        let rows = shown(&mut app);
        assert!(rows.contains(FAILED), "{rows}");
        assert_eq!(app.older_wanted(), None, "not by itself");
        press(&mut app, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.older_wanted(), None, "nor by going the other way");

        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(app.above(), Above::Older);
        assert!(app.older_wanted().is_some());

        // At the first row too, where there is nothing to scroll to.
        to_the_edge(&mut app);
        app.older_asked(before);
        app.older_came(before, None);
        let up = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 1,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        assert!(app.wheel(&up), "the marker changes, so it is drawn again");
        assert!(answered(&mut app, &log));
        assert_eq!(app.above(), Above::Nothing);
    }
}

#[test]
fn the_key_for_the_first_message_shows_it_once_it_is_loaded() {
    let log = long();
    let mut app = in_part(&log);
    let rows = press(&mut app, KeyCode::Home, KeyModifiers::CONTROL);
    assert!(rows.contains(LOADING), "{rows}");
    let first = u64::try_from(log.next() - 100).expect("a number");
    assert_eq!(app.older_wanted(), Some((first, LONG_PAGE)));
    assert!(answered(&mut app, &log));
    let rows = shown(&mut app);
    assert!(rows.contains("question 0"), "{rows}");
    assert_eq!(app.older_wanted(), None);
}

/// Whoever moves on their own while it loads has changed their mind.
#[test]
fn moving_the_view_gives_up_going_to_the_first_message() {
    let log = long();
    let mut app = in_part(&log);
    press(&mut app, KeyCode::Home, KeyModifiers::CONTROL);
    let (before, _) = app.older_wanted().expect("it is wanted");
    app.older_asked(before);
    let seen = press(&mut app, KeyCode::PageDown, KeyModifiers::NONE);
    assert_eq!(app.above(), Above::Older);
    app.older_came(before, Some(log.between(1, log.next() - 100)));
    let rows = shown(&mut app);
    assert_eq!(rows, seen, "the page moved the view");

    press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
    assert!(app.follow);
}

/// Nothing older could be loaded when the session was opened, and little of it is there.
#[test]
fn a_page_goes_above_less_than_a_screen() {
    let log = long();
    let mut app = opened(log.from(log.next() - 4), TranscriptVerbosity::Full);
    let rows = shown(&mut app);
    assert!(rows.contains("Answer 59."), "{rows}");
    assert!(!rows.contains("Answer 58."), "{rows}");
    assert!(answered(&mut app, &log), "it is close to the first row");
    let mut whole = opened(log.from(1), TranscriptVerbosity::Full);
    shown(&mut whole);
    assert_eq!(shown(&mut app), shown(&mut whole));
    assert!(app.follow);
}

/// What the person reads is kept as it was, so a change in it waits. That holds for the
/// first unit too, which a page would go on from.
#[test]
fn what_changed_while_the_person_reads_stays_as_they_read_it() {
    let mut log = Log::default();
    log.turn("asked")
        .reply(None, "", &["one", "two"])
        .call("one", 0);
    let cut = log.next();
    log.call("two", 0).reply(None, "Done.", &[]);
    for line in 0..40 {
        log.reply(None, &format!("Line {line}."), &[]);
    }
    let mut app = opened(log.from(cut), TranscriptVerbosity::Condensed);
    shown(&mut app);
    let read = to_the_edge(&mut app);
    let tool = app
        .blocks
        .rposition(|block| matches!(block, Block::Tool(_)))
        .expect("a command");
    app.preserve(tool);
    if let Some(Block::Tool(changed)) = app.blocks.get_mut(tool) {
        changed.state = ToolState::Stopped;
    }
    app.touch(tool);
    // All but the last row of it, which says how much is new.
    let under = |rows: &str| {
        let rows = rows.lines().skip(2).take(14).map(str::to_owned);
        rows.collect::<Vec<_>>()
    };
    assert_eq!(under(&shown(&mut app)), under(&read), "it is frozen");
    assert!(answered(&mut app, &log));
    assert_eq!(under(&shown(&mut app)), under(&read), "the page changed it");
    press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
    let rows = press(&mut app, KeyCode::Home, KeyModifiers::CONTROL);
    assert!(rows.contains('■'), "it is shown once they return: {rows}");
}

/// The only unit there is was still growing when the person scrolled away from it.
#[test]
fn a_page_goes_above_the_only_unit_there_is() {
    let words: Vec<String> = (0..80).map(|line| format!("- line {line}")).collect();
    let mut log = long();
    let cut = log.next();
    log.reply(None, &words.join("\n"), &[]);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    shown(&mut app);
    let read = to_the_edge(&mut app);
    assert!(read.contains("line 0"), "{read}");
    assert!(answered(&mut app, &log));
    let rows = shown(&mut app);
    let under = |rows: &str| rows.lines().skip(2).map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(under(&rows), under(&read), "it moved");
    let rows = press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
    assert!(rows.contains("Answer 59."), "{rows}");
}

/// An open group is all that is loaded, and it began in the page.
#[test]
fn a_page_goes_on_in_the_only_group_there_is() {
    let calls: Vec<String> = (0..60).map(|call| format!("call {call}")).collect();
    let names: Vec<&str> = calls.iter().map(String::as_str).collect();
    let mut log = Log::default();
    log.turn("asked").reply(None, "", &names);
    for call in &names[..20] {
        log.call(call, 0);
    }
    let cut = log.next();
    for call in &names[20..] {
        log.call(call, 0);
    }
    log.turn_ends("asked", TurnReason::Completed);
    // The first row names a message that only the page has.
    let transcript = |app: &mut App| frame(app, 80, 24)[2..].join("\n");
    let [mut whole, mut part] = [1, cut].map(|from| {
        let mut app = opened(log.from(from), TranscriptVerbosity::Condensed);
        shown(&mut app);
        press(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        app
    });
    assert_eq!(transcript(&mut part), transcript(&mut whole));
    let end = u64::try_from(cut).expect("a number");
    part.older_asked(end);
    part.older_came(end, Some(log.between(1, cut)));
    for _ in 0..12 {
        assert_eq!(transcript(&mut part), transcript(&mut whole));
        press(&mut whole, KeyCode::PageUp, KeyModifiers::NONE);
        press(&mut part, KeyCode::PageUp, KeyModifiers::NONE);
    }
}

/// The page says what an agent is called, whose answer the person has scrolled past.
#[test]
fn an_answer_gets_its_name_while_the_person_reads() {
    let mut log = Log::default();
    log.turn("asked").agent("1", "reviewer");
    let cut = log.next();
    log.agent_ends("1", AgentState::Finished)
        .agent_answers("1", "It is fine.");
    for line in 0..40 {
        log.reply(None, &format!("Line {line}."), &[]);
    }
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    shown(&mut app);
    let rows = to_the_edge(&mut app);
    assert!(rows.contains("Agent 1 completed"), "{rows}");
    assert!(answered(&mut app, &log));
    press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
    let rows = to_the_edge(&mut app);
    assert!(rows.contains("reviewer agent completed"), "{rows}");
}
