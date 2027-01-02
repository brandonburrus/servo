//! The page a slash command shows until the person closes it.
//!
//! A page is for what the conversation has no room for: a long prompt to read, or a
//! table of more rows than a choice can hold. It fills everything between the title
//! and the status row, in the picker's own language (the rounded dim frame, the
//! keys on the top edge, the rows on the bottom one, the chosen row marked the way
//! the completion list marks one), because a page is the same kind of object as a
//! picker, only bigger. The transcript, the dock and the field are underneath it,
//! and come back as they were.
//!
//! The text on a page is drawn exactly as given. It is wrapped to the width and
//! never cut, and a character a terminal would act on rather than draw (an escape), or
//! one that draws as nothing (a bidirectional override, a tag character), is spelled out
//! where it stands, so a record a person reads here cannot move the cursor, reorder what
//! they are reading, or hide text from them. What a table
//! cell says is cut to its column with the mark that says it was cut; the detail of
//! a row is where the whole of it is.
//!
//! Held by the app, not by the command: the loop draws on a tick whether or not a
//! command is waiting, and the page has to be in the frame either way.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Instant;

use crate::cells::clusters;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{
    Page, PageAct, PageAnswer, PageContent, PageDetail, PageKey, PagePart, PageQuestion,
    is_invisible,
};
use tokio::sync::oneshot;
use unicode_width::UnicodeWidthStr;

use crate::browser::{Ask, Browser, Got, Question, Said, draw_question};
use crate::clicks::Clicks;
use crate::flow::Flow;
use crate::frontend::NOTICE;
use crate::keymap::{By, Context, Keymap};
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::reviewing::{Came, Keys, Review};

/// The rows the surface keeps for itself: the title above the page and the status
/// row below it.
const CHROME: u16 = 2;

/// The narrowest and shortest a page is drawn. Below this there is no room for its
/// edges and a line between them, and a frame that cannot say so draws nothing at
/// all rather than a box with no inside.
const MIN_WIDTH: u16 = 12;
const MIN_HEIGHT: u16 = 5;

/// What stands for content a later SDK adds and this build cannot draw: saying so
/// is better than drawing nothing.
pub(crate) const UNKNOWN: &str = "This page holds something this surface cannot show.";

pub(crate) use crate::cells::TAB;

/// The fewest cells a column that is not the last is cut down to before the last
/// column is cut further: a column of two letters and an ellipsis says nothing.
const FLOOR: usize = 4;

/// The cells the last column keeps for as long as the others can still give any up.
/// It is the column the rest of the row is read from, so it is the first to be cut
/// and the last to be cut hard.
const LAST: usize = 12;

const LIST_KEYS: &str = "↑↓ move   Enter open   Esc close";
const READ_KEYS: &str = "↑↓ scroll   PgUp/PgDn page   Esc close";
const DETAIL_KEYS: &str = "↑↓ scroll   PgUp/PgDn page   Esc back";

/// What the page is showing, which is what the keys mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The rows of a table, one of which `Enter` opens.
    List,
    /// A page of text.
    Read,
    /// The detail of a row, with the table under it to go back to.
    Detail,
    /// Rows to look through, which say themselves what the keys do.
    Browse,
}

impl Mode {
    /// The keys the page answers to in this mode, as the top edge teaches them.
    fn keys(self) -> &'static str {
        match self {
            Self::List => LIST_KEYS,
            Self::Read => READ_KEYS,
            Self::Detail => DETAIL_KEYS,
            Self::Browse => "",
        }
    }
}

/// What a key asks of the command that is waiting on the page.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Stay,
    /// Read the detail of this row, which is open and empty until [`Pager::read`]. To get
    /// it can mean to ask another process, so the loop, which has the page, cannot wait
    /// for it.
    Open(usize, PageDetail),
    /// Find these out, for [`Pager::got`].
    Ask(Vec<Ask>),
    /// Put this on the clipboard.
    Copy(String),
    /// Have the command do this.
    Act(PageAct),
    /// The same, and then close the page.
    Leave(PageAct),
    Close,
}

/// A way to move through a page.
#[derive(Clone, Copy)]
enum Motion {
    Up,
    Down,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// What the last frame measured, which is what scrolling is measured in.
///
/// Wrapping depends on the width and the width is the frame's, so the page cannot
/// know how far it scrolls until it has been drawn once. The loop draws before it
/// reads a key, so a key always moves through a page that has been measured.
#[derive(Clone, Copy, Default)]
struct Shape {
    /// The rows between the edges that the body has: the rows of a table, or the
    /// lines of text.
    rows: usize,
    /// The furthest the text scrolls.
    furthest: usize,
}

struct Row {
    cells: Vec<String>,
    detail: Option<PageDetail>,
}

enum Content {
    Text(String),
    Parts(Vec<PagePart>),
    Table {
        columns: Vec<String>,
        rows: Vec<Row>,
        /// Each column's width when nothing is cut: the widest of its heading and
        /// its cells. Measured once, because the rows do not change.
        natural: Vec<usize>,
    },
    Browser(Box<Browser>),
    Diagram(Box<Flow>),
    Review(Box<Review>),
}

/// What is being read: one text, or the parts of one.
#[derive(Clone, Copy)]
enum Body<'a> {
    Text(&'a str),
    Parts(&'a [PagePart]),
}

/// How a wrapped row is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ink {
    /// What is being read.
    Prose,
    /// Words about it.
    Note,
    /// A line across the page.
    Rule,
}

/// One row of what is being read, as wrapped.
struct Laid {
    text: String,
    ink: Ink,
    /// The marker of the part the row is in, when the part has one.
    marker: Option<Arc<str>>,
    /// Whether the marker is drawn on this row, as it is on the part's first.
    named: bool,
}

/// The text as it was wrapped, and what it was wrapped for.
struct Wrapped {
    width: usize,
    /// The row whose detail this is, or `None` for the page's own text.
    source: Option<usize>,
    lines: Vec<Laid>,
}

/// What a page says of work that has no better word.
const WORKING: &str = "Working";

/// How the labels of actions begin, and what the page says while one is done.
const DOING: [(&str, &str); 33] = [
    ("Add", "Adding"),
    ("Approve", "Approving"),
    ("Bring", "Bringing"),
    ("Change", "Changing"),
    ("Check", "Checking"),
    ("Decline", "Declining"),
    ("Delete", "Deleting"),
    ("End", "Ending"),
    ("Forget", "Forgetting"),
    ("Fork", "Forking"),
    ("Go", "Going"),
    ("Install", "Installing"),
    ("Log", "Logging"),
    ("Look", "Looking"),
    ("Make", "Making"),
    ("Move", "Moving"),
    ("Open", "Opening"),
    ("Pause", "Pausing"),
    ("Put", "Putting"),
    ("Remove", "Removing"),
    ("Restart", "Restarting"),
    ("Restore", "Restoring"),
    ("Resume", "Resuming"),
    ("Run", "Running"),
    ("Save", "Saving"),
    ("See", "Reading"),
    ("Start", "Starting"),
    ("Stop", "Stopping"),
    ("Take", "Taking"),
    ("Try", "Trying"),
    ("Turn", "Turning"),
    ("Update", "Updating"),
    ("Use", "Using"),
];

/// What the page says while the action `label` names is done: `Turning off` for `Turn off`.
fn doing(label: &str) -> String {
    let label = one_line(label);
    // What comes after the first thing it does is yet to be asked.
    let label = label.split(" and ").next().unwrap_or(&label);
    let (verb, rest) = label.split_at(label.find(' ').unwrap_or(label.len()));
    let known = DOING.iter().find(|(says, _)| *says == verb);
    known.map_or_else(|| label.to_owned(), |(_, does)| format!("{does}{rest}"))
}

/// The steps to a page, which its title has with a `›` between them.
fn review_path(title: &str) -> Vec<String> {
    title.split(" › ").map(str::to_owned).collect()
}

/// A page that is open.
pub(crate) struct Pager {
    title: String,
    content: Content,
    /// The row the cursor is on, and the first row the table draws.
    cursor: list::Window,
    /// The row whose detail is open, while one is.
    opened: Option<usize>,
    /// The open row's detail, built and spelled once when it is opened rather than
    /// on every frame. There is none until it was read.
    opened_detail: Option<String>,
    /// The first line of text drawn.
    scroll: usize,
    shape: Cell<Shape>,
    wrapped: RefCell<Option<Wrapped>>,
    /// What the command asks on the page.
    question: Option<Question>,
    /// Whether the command is at something the person did here, which is one at a time.
    acting: bool,
    /// What it is doing for the person, and since when they wait for it.
    doing: String,
    since: Instant,
    /// How many things the command was given to do.
    begun: usize,
    /// The rows of a table.
    clicks: Clicks<usize>,
}

impl Pager {
    /// A page for a terminal `height` rows tall.
    ///
    /// The height only seeds what is measured before the first frame; the frame's own
    /// area is what every later key is measured against.
    pub(crate) fn new(page: Page, height: u16) -> Self {
        let title = one_line(&page.title);
        let content = match page.content {
            PageContent::Text(text) => Content::Text(spell(&text)),
            PageContent::Parts(parts) => Content::Parts(parts.into_iter().map(spelled).collect()),
            PageContent::Table { columns, rows } => {
                let columns: Vec<String> = columns.iter().map(|text| one_line(text)).collect();
                let rows: Vec<Row> = rows
                    .into_iter()
                    .map(|row| Row {
                        cells: row.cells.iter().map(|text| one_line(text)).collect(),
                        detail: row.detail,
                    })
                    .collect();
                let natural = columns
                    .iter()
                    .enumerate()
                    .map(|(index, heading)| {
                        rows.iter()
                            .filter_map(|row| row.cells.get(index))
                            .map(|cell| list::cells(cell))
                            .fold(list::cells(heading), usize::max)
                    })
                    .collect();
                Content::Table {
                    columns,
                    rows,
                    natural,
                }
            }
            PageContent::Browser { browser, sheets } => {
                Content::Browser(Box::new(Browser::new(title.clone(), browser, sheets)))
            }
            PageContent::Diagram(diagram) => {
                Content::Diagram(Box::new(Flow::new(title.clone(), diagram)))
            }
            PageContent::Review(review) => {
                Content::Review(Box::new(Review::new(review_path(&title), *review)))
            }
            // A kind of page a later SDK adds.
            _ => Content::Text(UNKNOWN.to_owned()),
        };
        let inner = height.saturating_sub(CHROME + 2) as usize;
        let rows = match content {
            Content::Table { .. } => inner.saturating_sub(1),
            _ => inner,
        };
        Self {
            title,
            content,
            cursor: list::Window::default(),
            opened: None,
            opened_detail: None,
            scroll: 0,
            shape: Cell::new(Shape {
                rows: rows.max(1),
                furthest: 0,
            }),
            wrapped: RefCell::new(None),
            question: None,
            acting: false,
            doing: String::new(),
            since: Instant::now(),
            begun: 0,
            clicks: Clicks::default(),
        }
    }

    /// Be `page`, where the person was on this one.
    pub(crate) fn show(&mut self, page: Page, height: u16) {
        let title = one_line(&page.title);
        if let (Content::Browser(old), PageContent::Browser { browser, sheets }) =
            (&mut self.content, &page.content)
        {
            old.show(title.clone(), browser.clone(), sheets.clone());
            self.title = title;
            return;
        }
        if let (Content::Diagram(old), PageContent::Diagram(diagram)) =
            (&mut self.content, &page.content)
        {
            old.show(title.clone(), diagram.clone());
            self.title = title;
            return;
        }
        if let (Content::Review(old), PageContent::Review(review)) =
            (&mut self.content, &page.content)
        {
            old.show(review_path(&title), (**review).clone());
            self.title = title;
            return;
        }
        *self = Self {
            question: self.question.take(),
            acting: self.acting,
            doing: std::mem::take(&mut self.doing),
            since: self.since,
            begun: self.begun,
            scroll: self.scroll,
            ..Self::new(page, height)
        };
    }

    /// Ask `question` on the page, in place of one that is up.
    pub(crate) fn ask(&mut self, question: PageQuestion, to: oneshot::Sender<PageAnswer>) {
        self.question = Some(Question::asked(question, to, self.acting));
    }

    pub(crate) fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    pub(crate) fn question_mut(&mut self) -> Option<&mut Question> {
        self.question.as_mut()
    }

    /// The command is done with the `taken` things the person did, and takes the next. It
    /// may not have heard of the last one yet, which is then what it does first.
    pub(crate) fn ready(&mut self, taken: usize) {
        self.acting = self.begun != taken;
        if !self.acting
            && let Some(browser) = self.browser_mut()
        {
            browser.turn(None);
        }
        if self.question.as_ref().is_some_and(Question::is_answered) {
            self.question = None;
        }
    }

    /// All the person did is done. For a page that the surface answers for itself, which
    /// hears of each thing at once.
    pub(crate) fn done(&mut self) {
        self.ready(self.begun);
    }

    /// Take down a question that nobody waits at. Says whether there was one.
    pub(crate) fn drop_question(&mut self) -> bool {
        let abandoned = self.question.as_ref().is_some_and(Question::is_abandoned);
        if abandoned {
            self.question = None;
        }
        abandoned
    }

    /// What there is to ask for what is on the page now.
    pub(crate) fn wants(&mut self) -> Vec<Ask> {
        let mut asks = self.browser_mut().map(Browser::wants).unwrap_or_default();
        asks.extend(
            self.question
                .as_mut()
                .map(Question::wants)
                .unwrap_or_default(),
        );
        asks
    }

    /// Take an answer, and say what is to be asked because of it.
    pub(crate) fn got(&mut self, got: Got) -> Vec<Ask> {
        match got {
            Got::Previewed(text, says) => {
                let question = self.question.as_mut();
                question
                    .map(|question| question.previewed(text, says))
                    .unwrap_or_default()
            }
            Got::Copied(said) => {
                if let Some(question) = &mut self.question {
                    question.copied(said);
                }
                Vec::new()
            }
            Got::Unopened(why) => {
                if let Some(question) = &mut self.question {
                    question.unopened(&why);
                } else if let Content::Review(review) = &mut self.content {
                    review.tell(&why);
                }
                Vec::new()
            }
            got => self
                .browser_mut()
                .map(|browser| browser.got(got))
                .unwrap_or_default(),
        }
    }

    /// What `said` of a question comes to.
    fn heard(&mut self, said: Said) -> Control {
        match said {
            Said::Stay => Control::Stay,
            Said::Ask(asks) if asks.is_empty() => Control::Stay,
            Said::Ask(asks) => Control::Ask(asks),
            Said::Done => {
                // It stays on screen until the command goes on, which is often at once and
                // with another one.
                if !self.acting {
                    self.question = None;
                }
                self.since = Instant::now();
                Control::Stay
            }
            Said::Act(act) => {
                self.question = None;
                self.begin(act)
            }
        }
    }

    /// Have the command do `act`, unless it is still at another.
    pub(crate) fn begin(&mut self, act: PageAct) -> Control {
        if std::mem::replace(&mut self.acting, true) {
            return Control::Stay;
        }
        self.begun += 1;
        self.since = Instant::now();
        let actions = self.browser().map(Browser::actions).unwrap_or_default();
        let action = actions.iter().find(|action| action.id == act.action);
        self.doing = action.map_or_else(|| WORKING.to_owned(), |action| doing(&action.label));
        if let Some(browser) = self.browser_mut() {
            browser.begin(&act);
        }
        Control::Act(act)
    }

    /// What the command does for the person, once they have waited for it long enough to
    /// wonder. A question that is up is theirs to answer, and nothing they wait for.
    pub(crate) fn working(&self) -> Option<&str> {
        let waits = self.acting && self.question.as_ref().is_none_or(Question::is_answered);
        (waits && self.since.elapsed() >= NOTICE).then_some(&*self.doing)
    }

    /// Have the person wait for `by` longer than they did.
    #[cfg(test)]
    pub(crate) fn waited(&mut self, by: std::time::Duration) {
        self.since = self.since.checked_sub(by).expect("a clock that ran");
    }

    /// Turn the marks of a page whose command takes a while to `phase`, and let go of a
    /// question that is answered, for the page behind it. Says whether anything turns.
    pub(crate) fn spin(&mut self, phase: u8) -> bool {
        let works = self.working().is_some();
        if works {
            self.question = None;
        }
        if let Some(browser) = self.browser_mut() {
            browser.turn(works.then_some(phase));
        }
        works | self.question.as_mut().is_some_and(|up| up.turn(phase))
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Control {
        if let Some(question) = &mut self.question {
            let said = question.click(x, y);
            return self.heard(said);
        }
        if let Content::Diagram(flow) = &mut self.content {
            return match flow.click(x, y) {
                Control::Act(act) => self.begin(act),
                control => control,
            };
        }
        if let Content::Review(review) = &mut self.content {
            review.click(x, y);
            return Control::Stay;
        }
        if self.browser().is_none() {
            return match self.clicks.at(x, y) {
                Some((row, _)) if row == self.cursor.picked => self.open(),
                Some((row, _)) => {
                    self.cursor.picked = row;
                    Control::Stay
                }
                None => Control::Stay,
            };
        }
        let Some(browser) = self.browser_mut() else {
            return Control::Stay;
        };
        let asks = browser.click(x, y);
        match browser.take_act() {
            Some(act) => self.begin(act),
            None => Control::Ask(asks),
        }
    }

    pub(crate) fn paste(&mut self, text: &str) -> Vec<Ask> {
        if let Some(question) = &mut self.question {
            return question.paste(text);
        }
        if let Content::Review(review) = &mut self.content {
            review.paste(text);
            return Vec::new();
        }
        let browser = self.browser_mut();
        browser
            .map(|browser| browser.paste(text))
            .unwrap_or_default()
    }

    /// The keys worth teaching now where the page has its own, with what each does.
    pub(crate) fn hints(&self) -> Option<Vec<(String, String)>> {
        match &self.question {
            Some(question) => Some(question.hints()),
            None => match &self.content {
                Content::Browser(browser) => Some(browser.hints()),
                Content::Diagram(flow) => Some(flow.hints()),
                Content::Review(review) => {
                    let named = |keys| match keys {
                        Keys::Fixed(keys) | Keys::Of(_, keys) => keys.to_owned(),
                    };
                    let hints = review.hints().into_iter();
                    Some(hints.map(|(keys, verb)| (named(keys), verb)).collect())
                }
                _ => None,
            },
        }
    }

    /// Whether a letter typed now is a key, and not text.
    pub(crate) fn takes_letters(&self) -> bool {
        self.question.is_none()
            && self.review().is_none()
            && !self.browser().is_some_and(Browser::is_typing)
    }

    /// Whether something that can be done on the page has `key`.
    pub(crate) fn has(&self, key: PageKey) -> bool {
        let actions = match &self.content {
            Content::Browser(browser) => browser.actions(),
            Content::Diagram(flow) => flow.actions(),
            _ => Vec::new(),
        };
        actions.iter().any(|action| action.key == Some(key))
    }

    /// Take a key for the question that is up, if one is.
    fn question_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Option<Control> {
        let question = self.question.as_mut()?;
        if question.is_answered() {
            // The command is at it. The person can still look at the page behind it.
            if key.code == KeyCode::Esc {
                self.question = None;
            }
            return Some(Control::Stay);
        }
        let said = question.key(keymap, key);
        Some(self.heard(said))
    }

    /// The list of everything that can be done to the row, each with its key.
    fn open_menu(&mut self) {
        let Some(browser) = self.browser() else {
            return;
        };
        let actions = browser.actions().into_iter();
        let actions = actions.filter(|action| !browser.is_unread(action));
        let actions = actions.map(|action| (action, browser.act_on(action)));
        let actions: Vec<_> = actions.collect();
        if !actions.is_empty() {
            self.question = Some(Question::menu(actions));
        }
    }

    /// What the keys mean right now.
    pub(crate) fn mode(&self) -> Mode {
        match (&self.content, self.opened) {
            (Content::Text(_) | Content::Parts(_), _) => Mode::Read,
            (Content::Table { .. }, Some(_)) => Mode::Detail,
            (Content::Table { .. }, None) => Mode::List,
            (Content::Browser(_) | Content::Diagram(_) | Content::Review(_), _) => Mode::Browse,
        }
    }

    /// The rows to look through, on a page of them.
    pub(crate) fn browser(&self) -> Option<&Browser> {
        match &self.content {
            Content::Browser(browser) => Some(browser),
            _ => None,
        }
    }

    pub(crate) fn browser_mut(&mut self) -> Option<&mut Browser> {
        match &mut self.content {
            Content::Browser(browser) => Some(browser),
            _ => None,
        }
    }

    /// Say `text` on a page that has a place for it.
    pub(crate) fn tell(&mut self, text: String) {
        match &mut self.content {
            Content::Browser(browser) => browser.tell(text),
            Content::Diagram(flow) => flow.tell(&text),
            Content::Review(review) => review.tell(&text),
            _ => {}
        }
    }

    /// The diagram, on a page that draws one.
    pub(crate) fn flow(&self) -> Option<&Flow> {
        match &self.content {
            Content::Diagram(flow) => Some(flow),
            _ => None,
        }
    }

    /// The notes and what they are on, on a page that has a box for them.
    pub(crate) fn review(&self) -> Option<&Review> {
        match &self.content {
            Content::Review(review) => Some(review),
            _ => None,
        }
    }

    /// Take a key for a page that takes notes, which hears of each thing at once.
    fn review_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Option<Control> {
        let Content::Review(review) = &mut self.content else {
            return None;
        };
        let act = |action: &str, text| PageAct::new(action, Vec::new()).with_text(Some(text));
        Some(match review.key(keymap, key, true) {
            Came::Stay | Came::Answered(_) => Control::Stay,
            Came::Later(reply) => Control::Leave(act("keep", reply.notes)),
            Came::Sent(notes) => Control::Act(act("send", notes)),
            Came::Open(path) => Control::Ask(vec![Ask::Picture(path)]),
        })
    }

    /// Take one key, and say whether the page is still open.
    ///
    /// The page's own keys are fixed. What scrolls the transcript scrolls it too, as the
    /// person has those keys.
    pub(crate) fn key(&mut self, keymap: &Keymap, key: KeyEvent) -> Control {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Char('c') && ctrl {
            let notes = self.review().map(Review::notes);
            return notes.map_or(Control::Close, |notes| {
                Control::Leave(PageAct::new("keep", Vec::new()).with_text(Some(notes)))
            });
        }
        if let Some(control) = self.question_key(keymap, &key) {
            return control;
        }
        if let Some(control) = self.review_key(keymap, &key) {
            return control;
        }
        // Typed ahead for what the command is about to ask, and not for the page.
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if self.acting && plain && matches!(key.code, KeyCode::Char(_) | KeyCode::Enter) {
            return Control::Stay;
        }
        if let Some(browser) = self.browser_mut() {
            let typing = browser.is_typing();
            if key.code == KeyCode::Char('k') && ctrl && !typing {
                if !self.acting {
                    self.open_menu();
                }
                return Control::Stay;
            }
            return match browser.key(keymap, key) {
                Control::Act(act) => self.begin(act),
                control => control,
            };
        }
        if let Content::Diagram(flow) = &mut self.content {
            return match flow.key(keymap, &key) {
                Control::Act(act) => self.begin(act),
                control => control,
            };
        }
        if let Some(scroll) = keymap.scroll(&key, Context::Transcript) {
            self.go(match (scroll.by, scroll.up) {
                // One key wraps at the ends of a table, and this one does not.
                (By::Line, down) if self.at_end(!down) => return Control::Stay,
                (By::Line, true) => Motion::Up,
                (By::Line, false) => Motion::Down,
                (By::HalfPage, true) => Motion::HalfPageUp,
                (By::HalfPage, false) => Motion::HalfPageDown,
                (By::Page, true) => Motion::PageUp,
                (By::Page, false) => Motion::PageDown,
                (By::End, true) => Motion::Top,
                (By::End, false) => Motion::Bottom,
            });
            return Control::Stay;
        }
        let motion = match key.code {
            KeyCode::Esc => {
                return match self.back() {
                    true => Control::Stay,
                    false => Control::Close,
                };
            }
            KeyCode::Enter | KeyCode::Char(' ') if plain => return self.open(),
            KeyCode::Down => Motion::Down,
            KeyCode::Char('j') if plain => Motion::Down,
            KeyCode::Up => Motion::Up,
            KeyCode::Char('k') if plain => Motion::Up,
            KeyCode::PageDown => Motion::PageDown,
            KeyCode::Char('f') if ctrl => Motion::PageDown,
            KeyCode::PageUp => Motion::PageUp,
            KeyCode::Char('b') if ctrl => Motion::PageUp,
            KeyCode::Home => Motion::Top,
            KeyCode::End => Motion::Bottom,
            _ => return Control::Stay,
        };
        self.go(motion);
        Control::Stay
    }

    /// Move for a notch of the wheel: a row of a table, stopping at its ends where
    /// a key would wrap, or `lines` of text.
    pub(crate) fn wheel(&mut self, down: bool, lines: usize) {
        let motion = if down { Motion::Down } else { Motion::Up };
        match self.mode() {
            Mode::List => {
                if !self.at_end(down) {
                    self.go(motion);
                }
            }
            Mode::Read | Mode::Detail | Mode::Browse => (0..lines).for_each(|_| self.go(motion)),
        }
    }

    /// Whether the cursor is on the last row of a table that way.
    fn at_end(&self, down: bool) -> bool {
        let end = match down {
            true => self.rows().len().saturating_sub(1),
            false => 0,
        };
        self.mode() == Mode::List && self.cursor.picked == end
    }

    /// Leave an open detail for the table under it. `false` when there was none to
    /// leave, which is when `Esc` closes the page instead.
    fn back(&mut self) -> bool {
        self.scroll = 0;
        if self.opened.take().is_some() {
            self.opened_detail = None;
            self.wrapped.borrow_mut().take();
            true
        } else {
            false
        }
    }

    /// Open the row the cursor is on, if it has something to open.
    fn open(&mut self) -> Control {
        let picked = self.cursor.picked;
        let row = self.rows().get(picked);
        let detail = row.and_then(|row| row.detail.clone());
        match detail.filter(|_| self.mode() == Mode::List) {
            Some(detail) => {
                self.opened = Some(picked);
                self.scroll = 0;
                Control::Open(picked, detail)
            }
            None => Control::Stay,
        }
    }

    /// Show `text` as the detail of `row`, unless the person has left that row since.
    pub(crate) fn read(&mut self, row: usize, text: &str) {
        if self.opened == Some(row) {
            self.opened_detail = Some(spell(text));
            self.wrapped.borrow_mut().take();
        }
    }

    fn go(&mut self, motion: Motion) {
        let shape = self.shape.get();
        let page = shape.rows.saturating_sub(1).max(1);
        let half = (shape.rows / 2).max(1);
        match self.mode() {
            Mode::List => {
                let len = self.rows().len();
                if len == 0 {
                    return;
                }
                let picked = self.cursor.picked.min(len - 1);
                // One row at a time wraps, so holding the key does not dead-end at
                // either end of a long table; a page and the ends stop where they are.
                self.cursor.picked = match motion {
                    Motion::Down => (picked + 1) % len,
                    Motion::Up => (picked + len - 1) % len,
                    Motion::HalfPageDown => (picked + half).min(len - 1),
                    Motion::HalfPageUp => picked.saturating_sub(half),
                    Motion::PageDown => (picked + page).min(len - 1),
                    Motion::PageUp => picked.saturating_sub(page),
                    Motion::Top => 0,
                    Motion::Bottom => len - 1,
                };
                self.cursor.first = self.first(shape.rows);
            }
            Mode::Browse => {}
            Mode::Read | Mode::Detail => {
                let max = shape.furthest;
                let scroll = self.scroll.min(max);
                // A row a held marker takes is not a row of text, so a page is that
                // much shorter there.
                let held = self
                    .wrapped
                    .borrow()
                    .as_ref()
                    .is_some_and(|wrapped| held(&wrapped.lines, scroll, shape.rows).is_some());
                let page = page.saturating_sub(usize::from(held)).max(1);
                self.scroll = match motion {
                    Motion::Down => scroll + 1,
                    Motion::Up => scroll.saturating_sub(1),
                    Motion::HalfPageDown => scroll + half,
                    Motion::HalfPageUp => scroll.saturating_sub(half),
                    Motion::PageDown => scroll + page,
                    Motion::PageUp => scroll.saturating_sub(page),
                    Motion::Top => 0,
                    Motion::Bottom => max,
                }
                .min(max);
                // The position under a row that holds a name alone draws the same
                // screen as the row's own, so a line step goes past it.
                let twin = self.wrapped.borrow().as_ref().is_some_and(|wrapped| {
                    self.scroll
                        .checked_sub(1)
                        .and_then(|above| wrapped.lines.get(above))
                        .is_some_and(bare)
                });
                if twin {
                    self.scroll = match motion {
                        Motion::Down => (self.scroll + 1).min(max),
                        Motion::Up => self.scroll - 1,
                        _ => self.scroll,
                    };
                }
            }
        }
    }

    /// The rows of the table, or none for a page of text.
    fn rows(&self) -> &[Row] {
        match &self.content {
            Content::Table { rows, .. } => rows,
            _ => &[],
        }
    }

    /// The text being read: the page's own, or the open row's detail. A table that
    /// is showing its rows has none.
    fn body(&self) -> Option<Body<'_>> {
        match (&self.content, self.opened) {
            (Content::Text(text), _) => Some(Body::Text(text)),
            (Content::Parts(parts), _) => Some(Body::Parts(parts)),
            (Content::Table { .. }, Some(_)) => self.opened_detail.as_deref().map(Body::Text),
            (Content::Table { .. }, None)
            | (Content::Browser(_) | Content::Diagram(_) | Content::Review(_), _) => None,
        }
    }

    /// What the top edge says the page is: its title, and the row that is open.
    fn heading(&self) -> String {
        let Some(row) = self.opened.and_then(|row| self.rows().get(row)) else {
            return self.title.clone();
        };
        match row.cells.first().filter(|cell| !cell.is_empty()) {
            Some(cell) => format!("{} · {cell}", self.title),
            None => self.title.clone(),
        }
    }

    /// The first row the table draws when it has room for `room` of them.
    ///
    /// The window the cursor scrolled to is what is drawn, unless the room changed
    /// since: a resize that has not reached the page yet. Then the window is pulled
    /// to the cursor rather than the cursor cut, so the row it is on is the one thing
    /// that is never the row that falls off.
    fn first(&self, room: usize) -> usize {
        let len = self.rows().len();
        let room = room.max(1);
        let picked = self.cursor.picked.min(len.saturating_sub(1));
        let mut first = self.cursor.first.min(len).min(picked);
        if first + room <= picked {
            first = picked + 1 - room;
        }
        first.min(len.saturating_sub(room))
    }

    /// Measure the page for the frame it is about to be drawn in, and keep what was
    /// measured for the keys that follow.
    fn measure(&self, area: Rect) -> Shape {
        let inner = (area.height as usize).saturating_sub(2);
        let rows = match self.body() {
            Some(_) => inner,
            // The table's headings are a row of the box that does not scroll.
            None => inner.saturating_sub(1),
        }
        .max(1);
        let width = (area.width as usize).saturating_sub(4);
        let furthest = self.with_lines(width, |lines| furthest(lines, rows));
        let shape = Shape { rows, furthest };
        self.shape.set(shape);
        shape
    }

    /// Hand `read` the wrapped lines of the text being read, wrapping them again
    /// only when the width or the text changed. A prompt is a few thousand cells and
    /// a record can be a great many more, and the page is redrawn on a tick.
    fn with_lines<R>(&self, width: usize, read: impl FnOnce(&[Laid]) -> R) -> R {
        let Some(body) = self.body() else {
            return read(&[]);
        };
        let mut cache = self.wrapped.borrow_mut();
        let current = cache
            .as_ref()
            .is_some_and(|held| held.width == width && held.source == self.opened);
        if !current {
            *cache = Some(Wrapped {
                width,
                source: self.opened,
                lines: lay(body, width),
            });
        }
        read(cache.as_ref().map_or(&[][..], |held| &held.lines))
    }
}

/// Draw the page over `area`, which is everything between the title and the status
/// row.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, pager: &Pager, palette: &Palette) {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return;
    }
    match pager.browser() {
        Some(browser) if browser.is_bare() => {}
        Some(browser) => crate::browser::draw(frame, area, browser, palette),
        None => match (pager.flow(), pager.review()) {
            (Some(flow), _) => crate::flow::draw(frame, area, flow, palette),
            (None, Some(review)) => {
                if let Some(caret) = crate::reviewing::draw(frame, area, review, palette) {
                    frame.set_cursor_position(caret);
                }
            }
            (None, None) => draw_text(frame, area, pager, palette),
        },
    }
    if let Some(question) = pager.question() {
        let near = pager.browser().and_then(Browser::beside);
        draw_question(frame, area, question, &pager.title, near, palette);
    }
}

fn draw_text(frame: &mut Frame<'_>, area: Rect, pager: &Pager, palette: &Palette) {
    frame.render_widget(Clear, area);
    let width = area.width as usize;
    let shape = pager.measure(area);
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    drawn.push(list::top(
        width,
        &pager.heading(),
        pager.mode().keys(),
        palette,
    ));
    pager.clicks.clear();
    let range = match pager.mode() {
        Mode::List => table(&mut drawn, pager, area, shape, palette),
        _ => text(&mut drawn, pager, width, shape, palette),
    };
    // The page is the whole band, so the rows a short body leaves are rows of the
    // box, not rows of what is behind it.
    let edges = area.height as usize - 1;
    while drawn.len() < edges {
        drawn.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    drawn.push(list::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// The headings and the rows in view, and which rows those are when they are not all
/// of them.
fn table(
    drawn: &mut Vec<Line<'static>>,
    pager: &Pager,
    area: Rect,
    shape: Shape,
    palette: &Palette,
) -> Option<String> {
    let width = area.width as usize;
    let Content::Table {
        columns,
        rows,
        natural,
    } = &pager.content
    else {
        return None;
    };
    let inner = width.saturating_sub(4);
    let widths = columns_for(natural, inner);
    let first = pager.first(shape.rows);
    let picked = pager.cursor.picked.min(rows.len().saturating_sub(1));
    drawn.push(list::row(
        width,
        vec![Span::styled(
            joined(columns, &widths, inner),
            palette.style(Role::Faint),
        )],
        Vec::new(),
        false,
        palette,
    ));
    let shown = rows.iter().enumerate().skip(first).take(shape.rows);
    let mut last = first;
    for (index, row) in shown {
        last = index;
        pager.clicks.add_row(area, drawn.len(), index);
        drawn.push(list::row(
            width,
            vec![Span::styled(
                joined(&row.cells, &widths, inner),
                palette.style(Role::Prose),
            )],
            Vec::new(),
            index == picked,
            palette,
        ));
    }
    (rows.len() > shape.rows).then(|| format!("{}–{} of {}", first + 1, last + 1, rows.len()))
}

/// The lines of text in view, and which lines those are when they are not all of
/// them.
fn text(
    drawn: &mut Vec<Line<'static>>,
    pager: &Pager,
    width: usize,
    shape: Shape,
    palette: &Palette,
) -> Option<String> {
    let dim = palette.style(Role::Dim);
    pager.with_lines(width.saturating_sub(4), |lines| {
        // A resize that made the text shorter leaves the scroll past its end until
        // the next key; the frame pulls it back rather than drawing nothing.
        let first = pager.scroll.min(furthest(lines, shape.rows));
        let held = held(lines, first, shape.rows);
        let end = (first + shape.rows - usize::from(held.is_some())).min(lines.len());
        let named = |marker: &Arc<str>| vec![Span::styled(marker.to_string(), dim)];
        if let Some(marker) = held {
            drawn.push(list::row(width, Vec::new(), named(marker), false, palette));
        }
        for line in &lines[first..end] {
            let style = match line.ink {
                Ink::Prose => palette.style(Role::Prose),
                Ink::Note => dim,
                Ink::Rule => palette.style(Role::Faint),
            };
            let marker = line.marker.as_ref().filter(|_| line.named);
            drawn.push(list::row(
                width,
                vec![Span::styled(line.text.clone(), style)],
                marker.map(named).unwrap_or_default(),
                false,
                palette,
            ));
        }
        (lines.len() > shape.rows).then(|| format!("{}–{} of {}", first + 1, end, lines.len()))
    })
}

/// One row of a table as one string: each cell cut to its column and padded to it,
/// the last one left as long as it is, and the whole of it cut to `room`.
pub(crate) fn joined(cells: &[String], widths: &[usize], room: usize) -> String {
    let mut text = String::new();
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push_str(&" ".repeat(list::GAP));
        }
        let cut = list::fit(cells.get(index).map_or("", String::as_str), *width);
        text.push_str(&cut);
        if index + 1 < widths.len() {
            text.push_str(&" ".repeat(width.saturating_sub(list::cells(&cut))));
        }
    }
    list::fit(&text, room)
}

/// The width each column is drawn at when the row has `room` cells.
///
/// Nothing is cut that fits. When the row does not, the last column gives up cells
/// first, down to what it needs to still say something; then the widest of the
/// others, one cell at a time so they give up evenly; and only then the last column
/// again, because a column cut to nothing is a column the table has lost.
pub(crate) fn columns_for(natural: &[usize], room: usize) -> Vec<usize> {
    let mut widths = natural.to_vec();
    let Some(last) = widths.len().checked_sub(1) else {
        return widths;
    };
    let gaps = list::GAP * last;
    let mut over = (widths.iter().sum::<usize>() + gaps).saturating_sub(room);
    let spare = widths[last].saturating_sub(LAST.min(widths[last]));
    let taken = spare.min(over);
    widths[last] -= taken;
    over -= taken;
    while over > 0 {
        let widest = (0..last)
            .filter(|index| widths[*index] > FLOOR)
            .max_by_key(|index| widths[*index]);
        let Some(widest) = widest else {
            break;
        };
        widths[widest] -= 1;
        over -= 1;
    }
    let rest = over.min(widths[last].saturating_sub(1));
    widths[last] -= rest;
    widths
}

/// Every row of `body` at `width` cells.
fn lay(body: Body<'_>, width: usize) -> Vec<Laid> {
    match body {
        Body::Text(text) => inked(text, width, Ink::Prose),
        Body::Parts(parts) => parts
            .iter()
            .flat_map(|part| match part {
                PagePart::Text { text, marker, .. } => {
                    named(inked(text, width, Ink::Prose), marker.as_deref(), width)
                }
                PagePart::Source { text, .. } => inked(text, width, Ink::Prose),
                PagePart::Note { text } | PagePart::KeyHint { text } => {
                    inked(text, width, Ink::Note)
                }
                PagePart::Rule => inked(&"─".repeat(width.max(1)), width, Ink::Rule),
                // A kind of part a later SDK adds.
                _ => inked(UNKNOWN, width, Ink::Note),
            })
            .collect(),
    }
}

/// `text` wrapped, every row of it in `ink`.
fn inked(text: &str, width: usize, ink: Ink) -> Vec<Laid> {
    wrap(text, width)
        .into_iter()
        .map(|text| Laid {
            text,
            ink,
            marker: None,
            named: false,
        })
        .collect()
}

/// `rows` as the rows of the part `marker` names. It is drawn on the first of them
/// where that leaves it room, and else on a row of its own above, so no text is
/// ever covered or cut.
fn named(mut rows: Vec<Laid>, marker: Option<&str>, width: usize) -> Vec<Laid> {
    let Some(marker) = marker else {
        return rows;
    };
    let marker: Arc<str> = list::fit(marker, width).into();
    let room = width.saturating_sub(list::GAP + list::cells(&marker));
    if rows.first().is_none_or(|row| list::cells(&row.text) > room) {
        rows.splice(0..0, inked("", width, Ink::Prose));
    }
    for (index, row) in rows.iter_mut().enumerate() {
        row.marker = Some(marker.clone());
        row.named = index == 0;
    }
    rows
}

/// Whether a row draws its part's name and no text, which looks the same as the
/// name held over the rows below it.
fn bare(line: &Laid) -> bool {
    line.named && line.text.is_empty()
}

/// The marker that takes a row of its own over a view of `rows` rows starting at
/// `first`: the one of a part whose own marker has scrolled off above. A view one
/// row tall keeps that row for the text.
fn held(lines: &[Laid], first: usize, rows: usize) -> Option<&Arc<str>> {
    lines
        .get(first)
        .filter(|line| rows > 1 && !line.named)
        .and_then(|line| line.marker.as_ref())
}

/// The furthest a view of `rows` rows scrolls: the first line from which the last
/// one is in view.
fn furthest(lines: &[Laid], rows: usize) -> usize {
    let last = lines.len().saturating_sub(rows);
    match last > 0 && held(lines, last, rows).is_some() {
        true => last + 1,
        false => last,
    }
}

/// Wrap `text` to `width` cells, a line at a time.
///
/// A line breaks after the last space that fits and, where there is none, at the
/// width itself: a record is one long token as often as it is prose, and a page that
/// only broke at spaces would let it run off the edge. Nothing is dropped, so what
/// is on the page is what was given, blank lines included.
///
/// A line is measured the way the renderer measures it, as a string, and not as a
/// sum of its characters: a variation selector widens the symbol before it (`⚠` is
/// one cell and `⚠️` is two), so it is carried to the next line with that symbol or
/// not at all. A character that no longer fits after a break is broken before, not
/// squeezed in.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.replace('\t', TAB);
        let mut line = String::new();
        let mut used = 0;
        // Where the last space left the line, in bytes and in cells.
        let mut space: Option<(usize, usize)> = None;
        for cluster in clusters(&raw) {
            let taken = UnicodeWidthStr::width(cluster);
            // A break can leave the cluster still too wide for what is left of the
            // line it breaks to, so it is asked again until it fits or the line is
            // empty.
            while used + taken > width && !line.is_empty() {
                match space.take() {
                    Some((at, cells)) => {
                        let rest = line.split_off(at);
                        lines.push(std::mem::replace(&mut line, rest));
                        used -= cells;
                    }
                    None => {
                        lines.push(std::mem::take(&mut line));
                        used = 0;
                    }
                }
            }
            line.push_str(cluster);
            used += taken;
            if cluster == " " {
                space = Some((line.len(), used));
            }
        }
        lines.push(line);
    }
    lines
}

/// `text` with every character a terminal would act on spelled out in place of
/// drawn, and the lines and tabs left alone.
///
/// An escape would move the cursor, a bidirectional override would reorder the text
/// a person is reading into something it is not, and a page is where a record that
/// came from a model or a command is read as it is. Spelled as `\u{1b}`, the way a
/// listing spells a title that holds one.
pub(crate) fn spell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch != '\n' && ch != '\t' && (ch.is_control() || is_invisible(ch)) {
            let _ = write!(out, "\\u{{{:x}}}", ch as u32);
        } else {
            out.push(ch);
        }
    }
    out
}

/// A part with everything a terminal would act on spelled out, its marker too.
fn spelled(part: PagePart) -> PagePart {
    match part {
        PagePart::Text {
            text,
            marker,
            language,
        } => PagePart::Text {
            text: spell(&text),
            marker: marker.map(|marker| one_line(&marker)),
            language,
        },
        PagePart::Source {
            text,
            language,
            line,
        } => PagePart::Source {
            text: spell(&text),
            language,
            line,
        },
        PagePart::Note { text } => PagePart::Note { text: spell(&text) },
        PagePart::KeyHint { text } => PagePart::KeyHint { text: spell(&text) },
        other => other,
    }
}

/// One line of text for a cell or a title: spelled, and with its line breaks and tabs
/// turned into the space a line has room for.
pub(crate) fn one_line(text: &str) -> String {
    spell(text).replace(['\n', '\t'], " ")
}

#[cfg(test)]
mod tests;
