//! The `/agents` screen: every agent below the session, and the conversation of the
//! one a person opens.
//!
//! The first level is a list that keeps itself current. Enter opens the agent under
//! the cursor, drawn by the code that draws the session's own transcript, with a
//! field that sends to that agent. Esc goes back a level and then closes.
//!
//! Unlike `/keybinds` the screen has no loop of its own. An agent works for as long
//! as it likes and so does the session behind the screen, so the surface's loop goes
//! on reading both: [`Screen`] is what is drawn and what a key does to it, and
//! [`Watch`] is what the loop waits on for it.

mod watch;

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{
    AgentInfo, AgentSent, AgentState, CommandLevel, Error, Event, EventPayload, Result, SessionId,
    StreamItem, TranscriptVerbosity, read_only_mark,
};

use crate::app::vim::Field;
use crate::app::{App, notch, plain};
use crate::history::History;
use crate::input::Input;
use crate::input::vim::Hands;
use crate::keymap::{Context, KeyAction, Keymap};
use crate::list;
use crate::pager::{columns_for, joined};
use crate::palette_style::PaletteStyle;
use crate::picker;
use crate::view::{self, Settled};
use crate::words::Words;

pub(crate) use watch::{Told, Watch, due};

/// The narrowest and shortest the screen is drawn: its edges, the field with a row
/// of its own, the line above it, and two rows of conversation.
const MIN_WIDTH: u16 = 12;
const MIN_HEIGHT: u16 = 7;

/// The rows of the list's box that are not agents: its edges, the headings, and the
/// line that says more about the agent under the cursor.
const FRAME: usize = 4;

/// The cells the last column keeps before a column that says less is left out.
const DOING: usize = 24;

/// What a key asks of an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Send { id: String, text: String },
    Stop(String),
}

/// What a keypress did to the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Ask(Ask),
}

/// What has the keyboard, for the keys the status row teaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The list, and whether there is an agent in it to act on.
    List { any: bool },
    /// The question whether to stop the agent under the cursor.
    Confirm,
    /// One agent's conversation.
    Open,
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

/// The `/agents` screen.
pub(crate) struct Screen {
    /// Every agent below the session, each one's own right after it. `None` until the
    /// session has said.
    agents: Option<Vec<AgentInfo>>,
    window: Cell<list::Window>,
    opened: Option<Opened>,
    /// What to show as soon as the agents are known: a place in what one of them said.
    wants: Option<(SessionId, u64, Words)>,
    /// The agent the screen asks whether to stop.
    stopping: Option<String>,
    notice: Option<Notice>,
    now_ms: u64,
    palette: Palette,
    keymap: Arc<Keymap>,
    /// The hands of the session's own prompt, with vim editing on.
    hands: Option<Hands>,
    /// The rows of the list the last draw had room for, which a page is measured in.
    room: Cell<usize>,
    commands: CommandLevel,
    transcript: TranscriptVerbosity,
}

/// Now, in milliseconds since the Unix epoch, which is the clock agents are timed on.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

impl Screen {
    /// The screen over `app`, drawn and answered the way it is.
    pub(crate) fn new(app: &App) -> Self {
        Self {
            agents: None,
            window: Cell::default(),
            opened: None,
            wants: None,
            stopping: None,
            notice: None,
            now_ms: now_ms(),
            palette: app.palette.clone(),
            keymap: Arc::clone(&app.keymap),
            hands: app.hands.clone(),
            room: Cell::new(1),
            commands: app.commands,
            transcript: app.transcript,
        }
    }

    /// The screen with the agent open whose session is `session`, at its event `seq` with
    /// `words` marked.
    pub(crate) fn at(app: &App, session: SessionId, seq: u64, words: Words) -> Self {
        Self {
            wants: Some((session, seq, words)),
            ..Self::new(app)
        }
    }

    /// Open the agent that is wanted, now that all are known.
    fn goes(&mut self) {
        let Some((session, seq, words)) = self.wants.take() else {
            return;
        };
        let is_it = |agent: &AgentInfo| agent.session_id.as_ref() == Some(&session);
        let Some(at) = self.agents().iter().position(is_it) else {
            return self.refuse("The agent that said it is not listed any more".to_owned());
        };
        self.window.set(list::Window {
            picked: at,
            ..self.window.get()
        });
        self.open();
        if let Some(opened) = &mut self.opened {
            opened.app.aim_at(seq, words);
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        if self.opened.is_some() {
            return Mode::Open;
        }
        match self.stopping {
            Some(_) => Mode::Confirm,
            None => Mode::List {
                any: self.selected().is_some(),
            },
        }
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
        self.agents().get(self.window.get().picked)
    }

    fn agent(&self, id: &str) -> Option<&AgentInfo> {
        self.agents().iter().find(|agent| agent.id == id)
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
        self.notice = Some(Notice {
            text,
            refused: false,
        });
    }

    fn refuse(&mut self, text: String) {
        self.notice = Some(Notice {
            text,
            refused: true,
        });
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        if self.opened.is_some() {
            return self.key_open(keymap, key);
        }
        let action = keymap.agents(key);
        if let Some(id) = &self.stopping {
            // A held key repeats, and a repeat is not an answer to a question it
            // was pressed before.
            if key.kind != KeyEventKind::Press {
                return Outcome::Stay;
            }
            let id = id.clone();
            return match action {
                Some(KeyAction::AgentsOpen) => {
                    self.stopping = None;
                    self.say(format!("Stopping agent {id}"));
                    Outcome::Ask(Ask::Stop(id))
                }
                Some(KeyAction::AgentsClose) => {
                    self.stopping = None;
                    self.say(format!("Agent {id} was not stopped"));
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            };
        }
        self.notice = None;
        if let Some(scroll) = keymap.scroll(key, Context::Agents) {
            let mut window = self.window.get();
            window.scroll(self.agents().len(), self.room.get(), scroll);
            self.window.set(window);
            return Outcome::Stay;
        }
        match action {
            Some(KeyAction::AgentsClose) => return Outcome::Close,
            Some(KeyAction::AgentsPrevious) => self.step(false),
            Some(KeyAction::AgentsNext) => self.step(true),
            Some(KeyAction::AgentsOpen) => self.open(),
            Some(KeyAction::AgentsStop) => {
                let Some(agent) = self.selected() else {
                    return Outcome::Stay;
                };
                let id = agent.id.clone();
                match agent.state.is_live() {
                    true => self.stopping = Some(id),
                    false => self.refuse(format!("Agent {id} has already ended")),
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn step(&mut self, down: bool) {
        let mut window = self.window.get();
        // Where the list scrolls to is settled by the draw, which knows how many rows
        // there are for it.
        window.step(self.agents().len(), usize::MAX / 2, down);
        self.window.set(window);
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
                self.say(format!("Sending to agent {id}"));
                return Outcome::Ask(Ask::Send { id, text });
            }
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
            opened.app.input.paste(text);
        }
    }

    /// Move the open conversation, or the cursor of the list, which stops at the ends
    /// and holds still while the screen asks about its row. Says whether that moved.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        if let Some(opened) = &mut self.opened {
            return opened.app.wheel(event);
        }
        let Some(down) = notch(event) else {
            return false;
        };
        let picked = self.window.get().picked;
        let at_the_end = match down {
            true => picked + 1 >= self.agents().len(),
            false => picked == 0,
        };
        if at_the_end || self.stopping.is_some() {
            return false;
        }
        self.notice = None;
        self.step(down);
        true
    }

    /// Move the clocks to `now_ms`, and say whether one that is drawn moved.
    pub(crate) fn spin(&mut self, now_ms: u64) -> bool {
        let turned = self.now_ms / 1_000 != now_ms / 1_000
            && self.agents().iter().any(|agent| agent.state.is_live());
        self.now_ms = now_ms;
        let spun = self.opened.as_mut().is_some_and(|opened| opened.app.spin());
        turned || spun
    }

    /// Take where the last draw left the open conversation.
    pub(crate) fn settle(&mut self) {
        if let Some(opened) = &mut self.opened
            && let Some(settled) = opened.settled.take()
        {
            opened.app.settle(settled);
        }
    }

    /// The line under the list: what the screen asks or just did, and otherwise all of
    /// what the row under the cursor had no room for.
    fn message(&self) -> (String, Role) {
        if let Some(id) = &self.stopping {
            let label = self.agent(id).map_or("", |agent| agent.label.as_str());
            let below = match self.live_below(id) {
                0 => String::new(),
                1 => " and the agent below it".to_owned(),
                many => format!(" and the {many} agents below it"),
            };
            return (format!("Stop agent {id} ({label}){below}?"), Role::Prose);
        }
        if let Some(notice) = &self.notice {
            return (notice.text.clone(), notice.role());
        }
        let said = self.selected().map(|agent| {
            let mut parts = about(agent);
            parts.push(format!("Task: {}", agent.task));
            parts.join(DOT)
        });
        (said.unwrap_or_default(), Role::Dim)
    }

    /// The agent whose log is wanted and the newest record had of it, with whether
    /// there may be more to read than what is arriving.
    fn wanted(&self) -> Option<(&str, u64, bool)> {
        self.opened
            .as_ref()
            .map(|opened| (opened.id.as_str(), opened.seen, opened.behind))
    }

    /// Take the agents as they are now. Says whether that changed anything.
    fn listed(&mut self, listed: Result<Vec<AgentInfo>>) -> bool {
        let mut agents = match listed {
            Ok(agents) => agents,
            Err(error) => {
                self.refuse(format!("The agents could not be read: {}", why(&error)));
                return true;
            }
        };
        // Labels, activities, and reasons are a model's words, and a row is one line.
        for agent in &mut agents {
            agent.label = plain(&agent.label);
            agent.task = plain(&agent.task);
            for text in [&mut agent.activity, &mut agent.reason, &mut agent.branch] {
                *text = text.as_deref().map(plain);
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
            return false;
        }
        // The cursor stays on its agent, wherever a new one has moved it to.
        let picked = self
            .selected()
            .and_then(|held| agents.iter().position(|agent| agent.id == held.id))
            .unwrap_or(self.window.get().picked)
            .min(agents.len().saturating_sub(1));
        self.window.set(list::Window {
            picked,
            ..self.window.get()
        });
        let ended = self
            .stopping
            .take_if(|id| !state(&agents, id).is_some_and(AgentState::is_live));
        if let Some(id) = ended {
            self.say(format!("Agent {id} ended by itself"));
        }
        self.agents = Some(agents);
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
            } => self.say(match sent {
                AgentSent::Queued => format!("Added to the task agent {id} waits to start"),
                AgentSent::Delivered => {
                    format!("Delivered: agent {id} reads it before its next request")
                }
                AgentSent::Continued => format!("Agent {id} works again, on your message"),
                _ => format!("Sent to agent {id}"),
            }),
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
                        "Not sent to agent {id}: {why}{DOT}{}",
                        plain(&text)
                    )),
                }
            }
            Told::Stopped {
                id,
                stopped: Ok(state),
            } => {
                // The row says so with the line under it, not at the next listing.
                let mut agents = self.agents.iter_mut().flatten();
                if let Some(agent) = agents.find(|agent| agent.id == id) {
                    agent.state = state;
                }
                self.say(match state {
                    AgentState::Stopped => format!("Agent {id} was stopped"),
                    _ => format!("Agent {id} ended by itself"),
                });
            }
            Told::Stopped {
                id,
                stopped: Err(error),
            } => self.refuse(format!("Agent {id} could not be stopped: {}", why(&error))),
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

/// What there is to know about an agent besides its numbers: its marks, its branch,
/// and what it is doing or why it ended.
fn about(agent: &AgentInfo) -> Vec<String> {
    let doing = match agent.state.is_live() {
        true => agent.activity.clone(),
        false => agent.reason.clone(),
    };
    [mark(agent).map(str::to_owned), agent.branch.clone(), doing]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect()
}

const DOT: &str = " \u{b7} ";

/// The headings and the rows of the list, each cut to `room` cells.
fn table(agents: &[AgentInfo], now_ms: u64, room: usize) -> (String, Vec<String>) {
    type Column<'a> = (&'a str, Box<dyn Fn(&AgentInfo) -> String + 'a>);
    let top = agents.iter().map(|agent| agent.depth).min().unwrap_or(0);
    let mut columns: Vec<Column<'_>> = vec![
        (
            "Agent",
            Box::new(move |agent| {
                let indent = "  ".repeat(usize::from(agent.depth - top));
                format!("{indent}{} {}", agent.id, agent.label)
            }),
        ),
        ("State", Box::new(|agent| agent.state.to_string())),
        ("Time", Box::new(|agent| lasted(agent, now_ms))),
        ("Requests", Box::new(|agent| agent.requests.to_string())),
    ];
    if agents.iter().any(|agent| agent.cost_micros.is_some()) {
        columns.push((
            "Cost",
            Box::new(|agent| agent.cost_micros.map(cost).unwrap_or_default()),
        ));
    }
    let widest = |(heading, cell): &Column<'_>| {
        agents
            .iter()
            .map(|agent| list::cells(&cell(agent)))
            .chain([list::cells(heading)])
            .max()
            .unwrap_or(0)
    };
    let mut natural: Vec<usize> = columns.iter().map(widest).collect();
    // The numbers give way before what an agent is doing does, the ones that say the
    // least first: cost, then requests, then time.
    while columns.len() > 2
        && natural.iter().map(|width| width + list::GAP).sum::<usize>() + DOING > room
    {
        columns.pop();
        natural.pop();
    }
    columns.push(("Now", Box::new(|agent| about(agent).join(DOT))));
    natural.push(widest(&columns[columns.len() - 1]));
    let widths = columns_for(&natural, room);
    let row = |cells: Vec<String>| joined(&cells, &widths, room);
    (
        row(columns
            .iter()
            .map(|(heading, _)| (*heading).to_owned())
            .collect()),
        agents
            .iter()
            .map(|agent| row(columns.iter().map(|(_, cell)| cell(agent)).collect()))
            .collect(),
    )
}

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
        None => draw_list(frame, area, screen, palette),
    }
}

/// The top edge of either level: what it shows, and `facts` about it when there are
/// any.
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

fn draw_list(frame: &mut Frame<'_>, area: Rect, screen: &Screen, palette: &Palette) {
    let width = area.width as usize;
    let inner = width.saturating_sub(4);
    let faint = palette.style(Role::Faint);
    let line = |text: &str, style| {
        list::row(
            width,
            vec![Span::styled(list::fit(text, inner), style)],
            Vec::new(),
            false,
            palette,
        )
    };
    let agents = screen.agents();
    let mut lines = vec![top(width, "Agents", "", palette)];
    let mut range = None;
    if agents.is_empty() {
        if screen.agents.is_some() {
            lines.push(line("No agent has been started in this session", faint));
        }
    } else {
        let room = area.height as usize - FRAME;
        screen.room.set(room);
        let mut window = screen.window.get();
        window.follow(|_| 1, room);
        window.first = window.first.min(agents.len().saturating_sub(room));
        screen.window.set(window);
        let (headings, rows) = table(agents, screen.now_ms, inner);
        lines.push(line(&headings, faint));
        let last = (window.first + room).min(agents.len());
        for (index, row) in rows.into_iter().enumerate().take(last).skip(window.first) {
            lines.push(list::row(
                width,
                vec![Span::styled(row, palette.style(Role::Prose))],
                Vec::new(),
                index == window.picked,
                palette,
            ));
        }
        range = picker::range(window.first, last - 1, agents.len());
    }
    // The box is exactly the band it was given, so the line and the edge under the
    // list stay where they are however short the list is.
    while lines.len() < area.height as usize - 2 {
        lines.push(line("", faint));
    }
    let (said, role) = screen.message();
    lines.push(line(&said, palette.style(role)));
    lines.push(list::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(lines), area);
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
                "A message is added to its task, which waits for a slot{DOT}{}",
                agent.task
            ));
        }
        state => match screen.ended_above(&agent.id) {
            Some(above) => format!("A message is refused until agent {} goes on", above.id),
            None if state == AgentState::Limited => {
                "A message is refused while its limit holds".to_owned()
            }
            None => "A message puts it back to work".to_owned(),
        },
    };
    Some(match &agent.reason {
        Some(reason) => format!("{meets}{DOT}{reason}"),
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
    let label = agent.map_or("", |agent| agent.label.as_str());
    let title = format!("Agent {} ({label})", opened.id);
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
