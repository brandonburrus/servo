//! The `/agents` screen: every agent below the session, and the conversation of the
//! one a person opens.
//!
//! The first level is a page like the one a command has up: the agents beside what is
//! known of the one under the cursor, kept current, with the agents a person set up
//! below them to start. Enter opens an agent, drawn by the code that draws the session's
//! own transcript, with a field that sends to that agent. Esc goes back a level and then
//! closes.
//!
//! Unlike `/keybinds` the screen has no loop of its own. An agent works for as long
//! as it likes and so does the session behind the screen, so the surface's loop goes
//! on reading both: [`Screen`] is what is drawn and what a key does to it, and
//! [`Watch`] is what the loop waits on for it.

mod rows;
pub(crate) mod start;
mod watch;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::protocol::workflow_title;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentSent, AgentState, BrowserSource as _, CommandLevel, Error, Event, EventPayload,
    HelpEntry, Machine, ModelNames, PageAct, PageAnswer, PageChoice, PageField, PagePart,
    PageQuestion, Result, SessionId, StreamItem, TranscriptVerbosity, WorkflowRun, read_only_mark,
};
use tokio::sync::oneshot;

use crate::app::vim::Field;
use crate::app::{Action, App, Modal, Standing, WHEEL, notch, plain};
use crate::browser;
use crate::clicks::Clicked;
use crate::history::History;
use crate::input::Input;
use crate::input::vim::Hands;
use crate::keymap::{Context, KeyAction, Keymap};
use crate::list;
use crate::look::Look;
use crate::pager::{self, Control, Pager};
use crate::palette_style::PaletteStyle;
use crate::picker;
use crate::view::{self, Settled};
use crate::words::Words;

pub(crate) use watch::{Told, Watch, due};

/// The narrowest and shortest the screen is drawn: its edges, the field with a row
/// of its own, the line above it, and two rows of conversation.
const MIN_WIDTH: u16 = 12;
const MIN_HEIGHT: u16 = 7;

/// What a list says that is empty.
const NONE: &str = "No agents yet.";
const NONE_HOW: &str = "The model starts one for work that can go on beside yours. You can too, with \
     /agents start and a task.";

/// What a key asks of an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Send {
        id: String,
        text: String,
    },
    Stop(String),
    /// Stop the run of a workflow that the session has going, which is called this.
    StopRun(String),
    /// Run `line`, which starts an agent of the ones called `name`.
    Start {
        name: String,
        line: String,
    },
}

/// What a keypress did to the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Ask(Ask),
    /// Close, and show the run of a workflow on its own page.
    ShowRun,
    /// Copy this from the conversation that is open.
    Copy(crate::app::Copying),
}

/// What the list asks before it does something.
enum Asking {
    /// Whether to stop this agent.
    Stop(String),
    /// Whether to stop the run of a workflow, which is called this.
    StopRun(String),
    /// What one of the agents a person set up is to do.
    Start(Box<HelpEntry>),
}

/// A line the screen said about what just happened.
#[derive(Clone, Debug)]
struct Notice {
    text: String,
    /// Whether it says something was refused rather than done.
    refused: bool,
}

/// The agent whose conversation is open.
struct Opened {
    id: String,
    /// A surface's state for its session, which is what draws a conversation, scrolls
    /// it, and holds a line being typed.
    app: Box<App>,
    /// The newest record of its log shown here.
    seen: u64,
    /// Whether its log has something this may not have read.
    behind: bool,
    /// Where the last draw left the conversation, until the app takes it.
    settled: RefCell<Option<Settled>>,
}

/// What the screen covers for a command, until the agent that it shows is left.
struct Over {
    modal: Option<Modal>,
    /// Dropped with the screen, which is how the command hears of it.
    _up: oneshot::Sender<()>,
}

/// The `/agents` screen.
pub(crate) struct Screen {
    /// Every agent below the session, each one's own right after it. `None` until the
    /// session has said.
    agents: Option<Vec<AgentInfo>>,
    /// The newest run of a workflow in the session.
    run: Option<Box<WorkflowRun>>,
    /// The agents a person set up, which they can start here.
    starts: Vec<HelpEntry>,
    /// What each agent that has ended said last, for those the cursor was on.
    answers: HashMap<String, Option<String>>,
    /// The list, and what it was made of.
    list: Pager,
    listed: rows::Listed,
    /// What the list asks now, and where the answer comes.
    asking: Option<(Asking, oneshot::Receiver<PageAnswer>)>,
    /// The agents there were when one was started here. The next one that is not among
    /// them is where the cursor goes.
    before_start: Option<Vec<String>>,
    /// How many of the next lists still open on their first row. A session in a process of
    /// its own can answer the first two times with a list from before the newest agent: it
    /// lists them as often as this asks, and says so a moment later. Zero from the first
    /// key on.
    opening: u8,
    opened: Option<Opened>,
    /// What to show as soon as the agents are known: one of them, and a place in what it
    /// said if that is what was looked for.
    wants: Option<(SessionId, Option<(u64, Words)>)>,
    /// What it stands over while a command has it up for one agent. It goes when that one is
    /// left.
    over: Option<Over>,
    notice: Option<Notice>,
    now_ms: u64,
    palette: Palette,
    keymap: Arc<Keymap>,
    /// The hands of the session's own prompt, with vim editing on.
    hands: Option<Hands>,
    commands: CommandLevel,
    transcript: TranscriptVerbosity,
    look: Look,
    names: ModelNames,
    /// The machine they work on, when it is not this one.
    machine: Option<Arc<Machine>>,
}

/// Now, in milliseconds since the Unix epoch, which is the clock agents are timed on.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

impl Screen {
    /// The screen over `app`, drawn and answered the way it is. `starts` are the agents a
    /// person set up.
    pub(crate) fn new(app: &App, starts: Vec<HelpEntry>) -> Self {
        let listed = rows::Listed::default();
        Self {
            agents: None,
            run: None,
            starts,
            answers: HashMap::new(),
            list: Pager::new(listed.page(0), 0),
            listed,
            asking: None,
            before_start: None,
            opening: 3,
            opened: None,
            wants: None,
            over: None,
            notice: None,
            now_ms: now_ms(),
            palette: app.palette.clone(),
            keymap: Arc::clone(&app.keymap),
            hands: app.hands.clone(),
            commands: app.commands,
            transcript: app.transcript,
            look: app.look.clone(),
            names: app.names.clone(),
            machine: app.machine.clone(),
        }
    }

    /// The screen with the agent open whose session is `session`, at the event `place` names
    /// with its words marked, or at the end.
    pub(crate) fn at(
        app: &App,
        starts: Vec<HelpEntry>,
        session: SessionId,
        place: Option<(u64, Words)>,
    ) -> Self {
        Self {
            wants: Some((session, place)),
            ..Self::new(app, starts)
        }
    }

    /// The screen with the agent open whose session is `session`, in the place of `modal`.
    /// It comes with what ends when the person goes back.
    pub(crate) fn over(
        app: &App,
        modal: Option<Modal>,
        session: SessionId,
    ) -> (Self, oneshot::Receiver<()>) {
        let (up, down) = oneshot::channel();
        let screen = Self {
            over: Some(Over { modal, _up: up }),
            ..Self::at(app, Vec::new(), session, None)
        };
        (screen, down)
    }

    /// Whether a command has it up.
    pub(crate) fn is_over(&self) -> bool {
        self.over.is_some()
    }

    /// What was up before it, once it goes.
    pub(crate) fn beneath(self) -> Option<Modal> {
        self.over?.modal
    }

    /// Open the agent that is wanted, now that all are known.
    fn goes(&mut self) {
        let Some((session, place)) = self.wants.take() else {
            return;
        };
        let is_it = |agent: &&AgentInfo| agent.session_id.as_ref() == Some(&session);
        let found = self.agents().iter().find(is_it);
        let Some(row) = found.and_then(|agent| self.listed.row_of(&agent.id)) else {
            let which = match place {
                Some(_) => "The agent that said it",
                None => "That agent",
            };
            return self.refuse(format!("{which} is not listed any more"));
        };
        // The cursor is on it when the person comes back to the list, and stays there.
        self.list.show(self.listed.page(row), 0);
        self.opening = 0;
        self.open();
        if let Some(opened) = &mut self.opened
            && let Some((seq, words)) = place
        {
            opened.app.aim_at(seq, words);
        }
    }

    /// The list, unless a conversation is open over it.
    pub(crate) fn list(&self) -> Option<&Pager> {
        self.opened.is_none().then_some(&self.list)
    }

    /// The [`Standing`] of the question the list asks.
    pub(crate) fn standing_mut(&mut self) -> Option<&mut Standing> {
        let list = self.opened.is_none().then_some(&mut self.list)?;
        list.question_mut().map(|question| &mut question.standing)
    }

    /// The conversation that is open.
    pub(crate) fn open_app(&self) -> Option<&App> {
        self.opened.as_ref().map(|opened| &*opened.app)
    }

    /// The field of the conversation that is open.
    pub(crate) fn field(&self) -> Option<&Input> {
        self.opened.as_ref().map(|opened| &opened.app.input)
    }

    fn agents(&self) -> &[AgentInfo] {
        self.agents.as_deref().unwrap_or_default()
    }

    /// The agent the cursor is on.
    fn selected(&self) -> Option<&AgentInfo> {
        let row = self.list.browser()?.on()?;
        self.agent(rows::agent_of(&row.id)?)
    }

    fn agent(&self, id: &str) -> Option<&AgentInfo> {
        self.agents().iter().find(|agent| agent.id == id)
    }

    /// What `id` is called here.
    fn name(&self, id: &str) -> String {
        match self.agent(id).map(|agent| agent.label.trim()) {
            None | Some("") => format!("agent {id}"),
            Some(label) => label.to_owned(),
        }
    }

    /// The agent that started `id`, when one did and it has ended. Its own agents
    /// cannot go on without it.
    fn ended_above(&self, id: &str) -> Option<&AgentInfo> {
        let (above, _) = id.rsplit_once('.')?;
        self.agent(above).filter(|agent| !agent.state.is_live())
    }

    /// The agents below `id` that are still at work.
    fn live_below(&self, id: &str) -> usize {
        let prefix = format!("{id}.");
        self.agents()
            .iter()
            .filter(|agent| agent.state.is_live() && agent.id.starts_with(&prefix))
            .count()
    }

    fn say(&mut self, text: String) {
        self.note(text, false);
    }

    fn refuse(&mut self, text: String) {
        self.note(text, true);
    }

    fn note(&mut self, text: String, refused: bool) {
        match (&self.opened, self.list.browser_mut()) {
            (None, Some(list)) => list.tell(text),
            _ => self.notice = Some(Notice { text, refused }),
        }
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        self.opening = 0;
        if self.opened.is_some() {
            return self.key_open(keymap, key);
        }
        let mut key = *key;
        let typing = self.list.browser().is_some_and(|list| list.is_typing());
        let scrolls = keymap.scroll(&key, Context::Transcript).is_some();
        if self.list.question().is_none() && !typing && !scrolls {
            let moved = |code| KeyEvent::new(code, KeyModifiers::NONE);
            match keymap.agents(&key) {
                Some(KeyAction::AgentsPrevious) => key = moved(KeyCode::Up),
                Some(KeyAction::AgentsNext) => key = moved(KeyCode::Down),
                // It can be a key that no action of a page has.
                Some(KeyAction::AgentsStop) => {
                    let control = self.list.begin(PageAct::new(rows::STOP, Vec::new()));
                    return self.took(control);
                }
                _ => {}
            }
        }
        let control = self.list.key(keymap, key);
        self.took(control)
    }

    /// The run of a workflow that the cursor is on.
    fn selected_run(&self) -> Option<&WorkflowRun> {
        let row = self.list.browser()?.on()?;
        let run = self.run.as_deref()?;
        (row.id == rows::run_id(run.number)).then_some(run)
    }

    /// Do what a key or a click on the list came to.
    fn took(&mut self, control: Control) -> Outcome {
        let asks = match control {
            Control::Close | Control::Leave(_) => return Outcome::Close,
            Control::Act(act) if act.action == rows::OPEN && self.selected_run().is_some() => {
                return Outcome::ShowRun;
            }
            Control::Act(act) => {
                self.act(&act);
                Vec::new()
            }
            Control::Ask(asks) => asks,
            // Nothing of the list is opened by another process, or copied.
            Control::Stay | Control::Open(..) | Control::Copy(_) => Vec::new(),
        };
        self.find_out(asks);
        self.answered()
    }

    /// Give the list what it asks for. All of it is at hand.
    fn find_out(&mut self, mut asks: Vec<browser::Ask>) {
        asks.extend(self.list.wants());
        while let Some(ask) = asks.pop() {
            let got = match ask {
                browser::Ask::Sheet(row, sheet) => {
                    browser::Got::Sheet(row, sheet, browser::Read::of(self.listed.read(row, sheet)))
                }
                browser::Ask::Find(text) => {
                    let rows = self.listed.find(&text);
                    browser::Got::Found(text, rows)
                }
                // No field of this list has one.
                browser::Ask::Preview(..)
                | browser::Ask::Copy(_)
                | browser::Ask::Open(_)
                | browser::Ask::Picture(_) => {
                    continue;
                }
            };
            asks.extend(self.list.got(got));
        }
    }

    fn act(&mut self, act: &PageAct) {
        let row = act.row().unwrap_or_default();
        match act.action.as_str() {
            rows::OPEN => self.open(),
            rows::STOP => self.ask_to_stop(),
            rows::START => {
                let entry = self
                    .starts
                    .iter()
                    .find(|entry| rows::start_id(entry) == row);
                if let Some(entry) = entry.cloned() {
                    self.ask_for_task(entry, None);
                }
            }
            _ => {}
        }
        if self.asking.is_none() {
            self.list.done();
        }
    }

    fn ask_to_stop(&mut self) {
        if let Some(run) = self.selected_run() {
            let name = workflow_title(&run.workflow);
            if run.state.is_over() {
                return self.refuse(format!("{name} has already ended"));
            }
            let question = PageQuestion::new(format!("Stop {name}?"))
                .with_text(vec![PagePart::note(
                    "Everything that works for it stops too. What they have done so far is kept.",
                )])
                .with_choices(vec![
                    PageChoice::new("Keep it running"),
                    PageChoice::new("Stop"),
                ]);
            return self.ask(Asking::StopRun(name), question);
        }
        let Some(agent) = self.selected() else {
            return;
        };
        let (id, name) = (agent.id.clone(), self.name(&agent.id));
        if !agent.state.is_live() {
            return self.refuse(format!("{name} has already ended"));
        }
        let stopping = rows::stopping(self.live_below(&id));
        let question = PageQuestion::new(format!("Stop {name}?"))
            .with_text(vec![PagePart::note(stopping)])
            .with_choices(vec![
                PageChoice::new("Keep it running"),
                PageChoice::new("Stop"),
            ]);
        self.ask(Asking::Stop(id), question);
    }

    /// Ask what the agent `entry` is to do. `error` is what was wrong with the last answer.
    fn ask_for_task(&mut self, entry: HelpEntry, error: Option<&str>) {
        let question = PageQuestion::new(format!("What should the {} do?", plain(&entry.name)))
            .with_field(Some(
                PageField::new("").with_hint("Its task, in your words".to_owned()),
            ))
            .with_error(error.map(str::to_owned))
            .with_verb(Some("Start".to_owned()));
        self.ask(Asking::Start(Box::new(entry)), question);
    }

    fn ask(&mut self, asking: Asking, question: PageQuestion) {
        let (to, answer) = oneshot::channel();
        self.list.ask(question, to);
        self.asking = Some((asking, answer));
    }

    /// Do what the person answered, once they have.
    fn answered(&mut self) -> Outcome {
        let Some((asking, mut answer)) = self.asking.take() else {
            return Outcome::Stay;
        };
        let answer = match answer.try_recv() {
            Ok(answer) => answer,
            Err(oneshot::error::TryRecvError::Empty) => {
                self.asking = Some((asking, answer));
                return Outcome::Stay;
            }
            // They went back.
            Err(oneshot::error::TryRecvError::Closed) => {
                self.list.done();
                return Outcome::Stay;
            }
        };
        let ask = match (asking, answer) {
            (Asking::Stop(id), PageAnswer::Chosen(1)) => {
                self.say(format!("Stopping {}", self.name(&id)));
                Some(Ask::Stop(id))
            }
            (Asking::StopRun(name), PageAnswer::Chosen(1)) => {
                self.say(format!("Stopping {name}"));
                Some(Ask::StopRun(name))
            }
            (Asking::Start(entry), PageAnswer::Typed(task)) => {
                let task = task.trim();
                if task.is_empty() {
                    self.ask_for_task(*entry, Some("Give it a task"));
                    return Outcome::Stay;
                }
                let name = plain(&entry.name);
                self.say(format!("Starting a {name}"));
                self.before_start = Some(self.agents().iter().map(|it| it.id.clone()).collect());
                Some(Ask::Start {
                    line: format!("{}{task}", entry.insert),
                    name,
                })
            }
            _ => None,
        };
        self.list.done();
        ask.map_or(Outcome::Stay, Outcome::Ask)
    }

    /// Take a click at a cell of the screen while the list is there.
    pub(crate) fn click(&mut self, event: &MouseEvent) -> Outcome {
        self.opening = 0;
        let control = self.list.click(event.column, event.row);
        self.took(control)
    }

    /// Take a click while a conversation is open. `None` when the list is there.
    pub(crate) fn click_open(&mut self, event: &MouseEvent) -> Option<Clicked> {
        let opened = self.opened.as_mut()?;
        Some(opened.app.clicked(event))
    }

    /// Put what is known of the agents now on the list. Says whether it says anything new.
    fn refresh(&mut self) -> bool {
        let agents = self.agents.as_deref();
        let stop = self.keymap.first(KeyAction::AgentsStop);
        let stop = stop.and_then(crate::keymap::Key::page_key);
        let listed = rows::Listed::of(
            agents,
            self.run.as_deref(),
            &self.starts,
            &self.answers,
            self.now_ms,
            stop,
        );
        // One that was started here is where the person wants to be.
        let mut start = match self.opening {
            0 => 0,
            _ => listed.first(),
        };
        if let Some(before) = &self.before_start
            && let Some(new) = self
                .agents()
                .iter()
                .find(|agent| !agent.id.contains('.') && !before.contains(&agent.id))
        {
            start = listed.row_of(&new.id).unwrap_or(start);
            self.before_start = None;
        }
        if listed == self.listed && start == 0 {
            return false;
        }
        self.list.show(listed.page(start), 0);
        self.listed = listed;
        self.find_out(Vec::new());
        true
    }

    /// The agent whose answer the list has yet to say.
    fn unanswered(&self) -> Option<&str> {
        let agent = self.selected().filter(|_| self.opened.is_none())?;
        let known = agent.state.is_live() || self.answers.contains_key(&agent.id);
        (!known).then_some(agent.id.as_str())
    }

    /// Take what agent `id` said last. One whose log cannot be read said nothing here, and
    /// its conversation says why.
    fn heard_answer(&mut self, id: String, events: Result<Vec<Event>>) -> bool {
        let answer = events.ok().and_then(|events| rows::answer(&events));
        self.answers.insert(id, answer);
        self.refresh()
    }

    /// Open the agent under the cursor.
    fn open(&mut self) {
        let Some(agent) = self.selected() else {
            return;
        };
        let mut app = App::new(
            agent.model.clone().unwrap_or_default(),
            // Its lines are not the prompts a person recalls in their own session.
            History::at(None),
        );
        app.palette = self.palette.clone();
        app.keymap = Arc::clone(&self.keymap);
        app.edit_with(self.hands.clone());
        app.commands = self.commands;
        app.transcript = self.transcript;
        app.look = self.look.clone();
        app.names = self.names.clone();
        app.machine = self.machine.clone();
        self.opened = Some(Opened {
            id: agent.id.clone(),
            app: Box::new(app),
            seen: 0,
            behind: true,
            settled: RefCell::new(None),
        });
    }

    /// A key while a conversation is open: the field's and the transcript's own,
    /// except for the ones that would act on the session behind the screen.
    fn key_open(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        self.notice = None;
        let Some(opened) = &mut self.opened else {
            return Outcome::Stay;
        };
        if opened.app.browses() {
            return match opened.app.route(keymap, key) {
                Action::Copy(copying) => Outcome::Copy(copying),
                _ => Outcome::Stay,
            };
        }
        let Some(key) = &opened.app.vim_key(keymap, key, Field::Prompt) else {
            return Outcome::Stay;
        };
        let input = &mut opened.app.input;
        match keymap.focus(key) {
            Some(KeyAction::Submit | KeyAction::SubmitAlternate) => {
                let text = input.take_draft().text;
                if text.trim().is_empty() {
                    return Outcome::Stay;
                }
                let id = opened.id.clone();
                self.say(format!("Sending to {}", self.name(&id)));
                return Outcome::Ask(Ask::Send { id, text });
            }
            Some(KeyAction::Cancel) if self.over.is_some() => return Outcome::Close,
            Some(KeyAction::Cancel) => self.opened = None,
            Some(KeyAction::Interrupt) if input.is_empty() => return Outcome::Close,
            Some(KeyAction::Interrupt) => input.clear(),
            // The editor takes the terminal, which is the session's own line to give.
            Some(KeyAction::Edit) => {}
            Some(KeyAction::AttachClipboard) => self.refuse(
                "A message to an agent cannot carry a file: name the file's path in the message"
                    .to_owned(),
            ),
            _ => {
                opened.app.route(keymap, key);
            }
        }
        Outcome::Stay
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(opened) = &mut self.opened {
            if opened.app.browses() {
                opened.app.paste(text);
            } else {
                opened.app.input.paste(text);
            }
            return;
        }
        let asks = self.list.paste(text);
        self.find_out(asks);
    }

    /// Move the open conversation, or the list. Says whether there is something to draw.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        if let Some(opened) = &mut self.opened {
            return opened.app.wheel(event);
        }
        let Some(down) = notch(event) else {
            return false;
        };
        if let Some(question) = self.list.question() {
            question.scroll_by(down, WHEEL);
        } else if let Some(list) = self.list.browser_mut() {
            let asks = list.wheel(down, WHEEL, event.column, event.row);
            self.find_out(asks);
        }
        true
    }

    /// Move the clocks to `now_ms`, and say whether one that is drawn moved.
    pub(crate) fn spin(&mut self, now_ms: u64) -> bool {
        let turned = self.now_ms / 1_000 != now_ms / 1_000;
        self.now_ms = now_ms;
        match &mut self.opened {
            Some(opened) => {
                let live = self.agents.iter().flatten().any(|it| it.state.is_live());
                opened.app.spin() || (turned && live)
            }
            None => turned && self.agents.is_some() && self.refresh(),
        }
    }

    /// Take where the last draw left the open conversation.
    pub(crate) fn settle(&mut self) {
        if let Some(opened) = &mut self.opened
            && let Some(settled) = opened.settled.take()
        {
            opened.app.settle(settled);
        }
    }

    /// The agent whose log is wanted and the newest record had of it, with whether
    /// there may be more to read than what is arriving.
    fn wanted(&self) -> Option<(&str, u64, bool)> {
        self.opened
            .as_ref()
            .map(|opened| (opened.id.as_str(), opened.seen, opened.behind))
    }

    /// Take the newest run of a workflow as it is now. Says whether that changed anything.
    fn ran(&mut self, mut run: Option<Box<WorkflowRun>>) -> bool {
        // They are the words of a file, or of a model.
        for text in run.iter_mut().flat_map(|run| run.texts_mut()) {
            *text = plain(text);
        }
        if self.run == run {
            return false;
        }
        self.run = run;
        let over = |run: &WorkflowRun| run.state.is_over();
        if matches!(self.asking, Some((Asking::StopRun(_), _)))
            && self.run.as_deref().is_none_or(over)
            && let Some((Asking::StopRun(name), answer)) = self.asking.take()
        {
            drop(answer);
            self.list.drop_question();
            self.list.done();
            self.say(format!("{name} ended by itself"));
        }
        self.refresh()
    }

    /// Whether a run of a workflow has agents on the list.
    fn has_runs(&self) -> bool {
        self.agents().iter().any(|agent| agent.workflow.is_some())
    }

    /// Take the agents as they are now. Says whether that changed anything.
    fn listed(&mut self, listed: Result<Vec<AgentInfo>>) -> bool {
        let mut agents = match listed {
            Ok(agents) => agents,
            Err(error) => {
                let why = format!("The agents could not be read: {}", why(&error));
                self.refuse(why);
                return true;
            }
        };
        // Labels, activities, and reasons are a model's words, and a row is one line.
        for agent in &mut agents {
            agent.label = plain(&agent.label);
            agent.task = plain(&agent.task);
            let texts = [&mut agent.activity, &mut agent.reason, &mut agent.branch];
            for text in texts.into_iter().chain([&mut agent.step]) {
                *text = text.as_deref().map(plain);
            }
            if let Some(run) = &mut agent.workflow {
                run.name = plain(&run.name);
            }
        }
        let state = |agents: &[AgentInfo], id: &str| {
            agents
                .iter()
                .find(|agent| agent.id == id)
                .map(|agent| agent.state)
        };
        if let Some(opened) = &mut self.opened {
            let before = state(self.agents.as_deref().unwrap_or_default(), &opened.id);
            let now = state(&agents, &opened.id);
            // One that started has a session to watch now, and one that ended has
            // closed its own with the last words in the log.
            opened.behind |= before != now || now.is_some_and(AgentState::is_live);
        }
        if self.agents.as_ref() == Some(&agents) {
            self.opening = self.opening.saturating_sub(1);
            return false;
        }
        // One that went on has something else to say in the end.
        self.answers
            .retain(|id, _| !state(&agents, id).is_some_and(AgentState::is_live));
        let ended = matches!(
            &self.asking,
            Some((Asking::Stop(id), _)) if !state(&agents, id).is_some_and(AgentState::is_live)
        );
        self.agents = Some(agents);
        if ended && let Some((Asking::Stop(id), answer)) = self.asking.take() {
            drop(answer);
            self.list.drop_question();
            self.list.done();
            self.say(format!("{} ended by itself", self.name(&id)));
        }
        self.refresh();
        self.opening = self.opening.saturating_sub(1);
        self.goes();
        true
    }

    /// Fold in what the open agent's log holds, and whether its session is `watched`
    /// for what comes next.
    fn read(&mut self, events: Vec<Event>, watched: bool) {
        let Some(opened) = &mut self.opened else {
            return;
        };
        opened.behind = false;
        let live = self
            .agents
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|agent| agent.id == opened.id && agent.state.is_live());
        // The first read is what the agent was told before anyone was here to tell it
        // more.
        let more = opened.seen > 0;
        opened.app.replaying = true;
        for event in events {
            let item = StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            };
            let told = more && told(&item);
            if opened.fold(item) && told {
                self.notice.take_if(|notice| !notice.refused);
            }
        }
        opened.app.replaying = false;
        opened.app.nears_aim();
        // A log cut off in the middle of a turn has no more to say about it.
        if !watched && !live && opened.app.status.busy() {
            opened.app.unreported();
        }
    }

    /// The open agent's log could not be read. It is tried again when the agent
    /// changes, not at once: a log that is gone stays gone.
    fn unread(&mut self, error: &Error) {
        if let Some(opened) = &mut self.opened {
            opened.behind = false;
        }
        self.refuse(format!(
            "The conversation could not be read: {}",
            why(error)
        ));
    }

    /// Fold in one event of the open agent's session, or that it closed.
    fn arrived(&mut self, item: Option<StreamItem>) -> bool {
        let Some(opened) = &mut self.opened else {
            return false;
        };
        match item {
            Some(item) => {
                if told(&item) {
                    self.notice.take_if(|notice| !notice.refused);
                }
                opened.fold(item)
            }
            None => {
                opened.behind = true;
                false
            }
        }
    }

    /// Say what came of what was asked.
    fn told(&mut self, told: Told) {
        match told {
            Told::Sent {
                id, sent: Ok(sent), ..
            } => {
                let name = self.name(&id);
                self.say(match sent {
                    AgentSent::Queued => format!("Added to the task {name} waits to start"),
                    AgentSent::Delivered => {
                        format!("Delivered: {name} reads it before its next request")
                    }
                    AgentSent::Continued => format!("{name} works again, on your message"),
                    _ => format!("Sent to {name}"),
                });
            }
            Told::Sent {
                id,
                text,
                sent: Err(error),
            } => {
                let why = why(&error);
                // What was refused is still what the person wrote, and so is what they
                // have typed since.
                match self.opened.as_mut().filter(|opened| opened.id == id) {
                    Some(opened) => {
                        let input = &mut opened.app.input;
                        if input.is_empty() {
                            input.replace(text);
                        } else {
                            input.prepend(&format!("{text}\n"));
                        }
                        input.start_over();
                        self.refuse(format!("Not sent: {why}"));
                    }
                    None => self.refuse(format!(
                        "Not sent to {}: {why}. You wrote: {}",
                        self.name(&id),
                        plain(&text)
                    )),
                }
            }
            Told::StoppedRun { name, stopped } => match stopped {
                Ok(()) => self.say(format!("{name} stopped")),
                Err(error) => self.refuse(format!("{name} was not stopped: {}", why(&error))),
            },
            Told::Stopped {
                id,
                stopped: Ok(state),
            } => {
                // The row says so with the line under it, not at the next listing.
                let mut agents = self.agents.iter_mut().flatten();
                if let Some(agent) = agents.find(|agent| agent.id == id) {
                    agent.state = state;
                }
                self.refresh();
                let name = self.name(&id);
                self.say(match state {
                    AgentState::Stopped => format!("Stopped {name}"),
                    _ => format!("{name} ended by itself"),
                });
            }
            Told::Stopped {
                id,
                stopped: Err(error),
            } => {
                let name = self.name(&id);
                self.refuse(format!("{name} could not be stopped: {}", why(&error)));
            }
            Told::Started { name, started } => match started {
                Ok(said) => self.say(plain(&said)),
                Err(error) => {
                    self.before_start = None;
                    self.refuse(format!("The {name} was not started: {}", why(&error)));
                }
            },
        }
    }
}

impl Opened {
    /// Fold one event into the conversation, unless it is there already.
    fn fold(&mut self, item: StreamItem) -> bool {
        if let StreamItem::Event { event, .. } = &item
            && let Some(seq) = event.seq()
        {
            if seq <= self.seen {
                return false;
            }
            self.seen = seq;
        }
        self.app.apply(item)
    }
}

/// Whether `item` is a message the agent has read. It is in the conversation then, so
/// a line that says it is on its way has nothing left to say.
fn told(item: &StreamItem) -> bool {
    matches!(
        item,
        StreamItem::Event { event, .. }
            if matches!(event.payload, EventPayload::UserMessage { .. })
    )
}

/// How long an agent has worked, or worked before it ended, in whole seconds: a row
/// that is drawn once a second has no finer clock.
fn lasted(agent: &AgentInfo, now_ms: u64) -> String {
    let seconds = agent
        .ended_at_ms
        .unwrap_or(now_ms)
        .saturating_sub(agent.started_at_ms)
        / 1_000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds % 3_600 / 60),
    }
}

/// Millionths of a dollar as money, to the cent. A price under one says so rather
/// than reading as nothing.
fn cost(micros: u64) -> String {
    match micros {
        1..10_000 => "<$0.01".to_owned(),
        _ => format!("${:.2}", micros as f64 / 1_000_000.0),
    }
}

/// What an agent may not do, when it is held to less than its parent.
fn mark(agent: &AgentInfo) -> Option<&'static str> {
    read_only_mark(agent.read_only, agent.enforced)
}

const DOT: &str = " \u{b7} ";

/// Draw the screen over `area`: the band between the title and the status row.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, screen: &Screen, palette: &Palette) {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return;
    }
    frame.render_widget(Clear, area);
    // Clearing puts back the terminal's own background, which would leave a hole
    // in a page the theme paints.
    frame.buffer_mut().set_style(area, palette.page_style());
    match &screen.opened {
        Some(opened) => draw_opened(frame, area, screen, opened, palette),
        None => pager::draw(frame, area, &screen.list, palette),
    }
}

/// The top edge of a conversation: whose it is, and `facts` about it when there are any.
fn top(width: usize, title: &str, facts: &str, palette: &Palette) -> Line<'static> {
    if !facts.is_empty() {
        return list::top(width, title, facts, palette);
    }
    let title = list::fit(title, width.saturating_sub(5));
    let title = vec![
        Span::raw(" "),
        Span::styled(title, palette.style(Role::Prose)),
        Span::raw(" "),
    ];
    picker::seam('╭', '╮', title, Vec::new(), width, palette)
}

impl Notice {
    fn role(&self) -> Role {
        match self.refused {
            true => Role::Warn,
            false => Role::Dim,
        }
    }
}

/// What a message to an agent will meet, while it has no turn to show. What the
/// person can do comes first, because the reason after it can be any length.
fn standing(screen: &Screen, agent: &AgentInfo) -> Option<String> {
    let meets = match agent.state {
        AgentState::Running => return None,
        // Its conversation is empty, so this is the only place that says what it is for.
        AgentState::Queued => {
            return Some(format!(
                "A message is added to its task, which waits for a slot: {}",
                agent.task
            ));
        }
        state => match screen.ended_above(&agent.id) {
            Some(above) => {
                format!(
                    "A message is refused until {} goes on",
                    screen.name(&above.id)
                )
            }
            None if state == AgentState::Limited => {
                "A message is refused while its limit holds".to_owned()
            }
            None => "A message puts it back to work".to_owned(),
        },
    };
    Some(match &agent.reason {
        Some(reason) => format!("{meets}: {reason}"),
        None => meets,
    })
}

/// Why something was refused, in the words of whoever refused it: the kind of error
/// says nothing to the person reading one line.
fn why(error: &Error) -> String {
    match error {
        Error::Invalid(why) | Error::Locked(why) | Error::Other(why) => plain(why),
        other => plain(&other.to_string()),
    }
}

fn draw_opened(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    opened: &Opened,
    palette: &Palette,
) {
    let width = area.width as usize;
    let agent = screen.agent(&opened.id);
    let title = format!("Agents \u{203a} {}", screen.name(&opened.id));
    // The state and what holds it come first: they are what is left when the edge has
    // no room for the rest.
    let mut facts: Vec<String> = Vec::new();
    if let Some(agent) = agent {
        facts.push(agent.state.to_string());
        facts.extend(mark(agent).map(str::to_owned));
        facts.push(lasted(agent, screen.now_ms));
        facts.push(match agent.requests {
            1 => "1 request".to_owned(),
            many => format!("{many} requests"),
        });
        facts.extend(agent.cost_micros.map(cost));
        facts.extend(agent.branch.clone());
    }
    let room = width.saturating_sub(9 + list::cells(&title));
    while !facts.is_empty() && list::cells(&facts.join(DOT)) > room {
        facts.pop();
    }
    let said = match &screen.notice {
        Some(notice) => Some((notice.text.clone(), notice.role())),
        None => agent
            .filter(|_| !opened.app.status.busy())
            .and_then(|agent| standing(screen, agent))
            .map(|said| (said, Role::Dim)),
    };
    let said = said.map(|(text, role)| {
        Line::from(Span::styled(
            list::fit(&text, width.saturating_sub(4)),
            palette.style(role),
        ))
    });
    let settled = view::draw_agent(
        frame,
        area,
        &opened.app,
        top(width, &title, &facts.join(DOT), palette),
        said,
    );
    opened.settled.replace(Some(settled));
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
