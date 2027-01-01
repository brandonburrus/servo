//! One session in place of the list: its conversation, and a field that sends to it or the
//! question that it asks.
//!
//! The conversation is held and drawn as an open session's is, by an [`App`] of its own, so
//! it reads, scrolls, and asks as the session does. What a key does is decided here, because
//! most of what the keys of a session do needs it to be open.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{
    ApprovalDecision, ApprovalId, CommandLevel, Machine, ModelNames, PermissionAnswer,
    PermissionId, QuestionId, QuestionReply, SessionId, StreamItem, SubmitWhileRunning,
    TranscriptVerbosity,
};

use super::Place;
use super::drafts::Drafts;
use crate::app::vim::Field;
use crate::app::{Action, App, Front};
use crate::clicks::Clicked;
use crate::history::History;
use crate::input::Draft;
use crate::input::vim::Hands;
use crate::keymap::{Key, KeyAction, Keymap};
use crate::list;
use crate::menu::Source;
use crate::palette_style::PaletteStyle;
use crate::view::{self, Settled};

/// How the terminal draws and edits, which a preview takes over.
#[derive(Clone)]
pub(super) struct Look {
    palette: Palette,
    keymap: Arc<Keymap>,
    hands: Option<Hands>,
    commands: CommandLevel,
    transcript: TranscriptVerbosity,
    submit_while_running: SubmitWhileRunning,
    drawn: crate::look::Look,
    names: ModelNames,
    /// The machine that the sessions are on, when it is not this one.
    machine: Option<Arc<Machine>>,
}

impl Look {
    pub(super) fn of(app: &App) -> Self {
        Self {
            palette: app.palette.clone(),
            keymap: Arc::clone(&app.keymap),
            hands: app.hands.clone(),
            commands: app.commands,
            transcript: app.transcript,
            submit_while_running: app.submit_while_running,
            drawn: app.look.clone(),
            names: app.names.clone(),
            machine: app.machine.clone(),
        }
    }

    pub(super) fn machine(&self) -> Option<&Arc<Machine>> {
        self.machine.as_ref()
    }

    /// Have a surface of its own draw and edit as the terminal does.
    pub(super) fn dress(&self, app: &mut App) {
        self.give(app);
        app.edit_with(self.hands.clone());
    }

    fn give(&self, app: &mut App) {
        app.set_palette(self.palette.clone());
        app.keymap = Arc::clone(&self.keymap);
        app.commands = self.commands;
        app.transcript = self.transcript;
        app.submit_while_running = self.submit_while_running;
        app.look = self.drawn.clone();
        app.names = self.names.clone();
        app.machine = self.machine.clone();
    }
}

/// A message for a session that is not open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sending {
    pub(crate) id: SessionId,
    pub(crate) title: String,
    /// The folder of a session that does not run. Its project may have to be trusted first.
    pub(crate) dir: Option<PathBuf>,
    pub(crate) input: servo_agent_plugin_sdk::Input,
    /// Whether it goes to the turn that runs rather than after it.
    pub(crate) steer: bool,
    /// What was written, for when it is not taken.
    pub(crate) draft: Draft,
}

/// An answer to what a session asks. It names what it answers, so it reaches nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Approval(ApprovalId, ApprovalDecision),
    Grant(
        servo_agent_plugin_sdk::GrantId,
        servo_agent_plugin_sdk::GrantDecision,
    ),
    Permission(PermissionId, PermissionAnswer),
    Question(QuestionId, QuestionReply),
}

/// What the foot of a preview is, for the keys that the status row teaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Foot {
    /// The message field, whether nothing is in it, and whether a question waits behind it.
    Message {
        empty: bool,
        held: bool,
    },
    /// The message field with a list of files.
    Files,
    Question,
    /// A question with a part out of view.
    TooLong,
}

/// What a keypress did in a preview.
pub(super) enum Did {
    Stay,
    Copy(crate::app::Copying),
    Back,
    Open,
    Refuse(&'static str),
    Send {
        input: Box<servo_agent_plugin_sdk::Input>,
        steer: bool,
        draft: Draft,
    },
    Answer(Answer),
}

/// How far the session is known.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Known {
    /// It has not answered yet.
    Reading,
    Runs,
    /// Nothing runs it, and its last messages are shown.
    Stored,
    /// The messages around what was found in it are shown, as they are stored.
    Around,
    /// Why there is nothing to show.
    Not(String),
}

/// The words for a line that only an open session runs.
const COMMAND: &str = "A command needs the session open. Press Enter again to open it";

/// The words for an image, which only an open session attaches.
const ATTACH: &str = "Open the session to attach an image";

/// The session that is shown in place of the list.
pub(crate) struct Preview {
    pub(super) id: SessionId,
    pub(super) title: String,
    /// Its folder, and that as it is drawn.
    pub(super) cwd: PathBuf,
    pub(super) place: String,
    /// Whether the list says that it has a process.
    pub(super) listed: bool,
    /// What a search found in it, which is shown instead of its end.
    pub(super) found: Option<Place>,
    known: Known,
    look: Look,
    /// Where what is written goes when the preview does.
    drafts: Drafts,
    app: Box<App>,
    /// Whether the person took up the question that waited behind the message.
    taking: bool,
    /// The edit at which `Enter` was told that the line needs the session open.
    warned: Option<u64>,
    /// Whether the last draw showed all of what is asked.
    fits: Cell<bool>,
    /// Where the last draw left the conversation, until the app takes it.
    settled: RefCell<Option<Settled>>,
}

impl Preview {
    pub(super) fn new(
        id: SessionId,
        title: String,
        (cwd, place): (PathBuf, String),
        listed: bool,
        look: Look,
        drafts: Drafts,
    ) -> Self {
        let mut app = App::new(String::new(), History::at(None));
        look.give(&mut app);
        app.input = drafts.take(&id).unwrap_or_default();
        app.edit_with(look.hands.clone());
        Self {
            id,
            title,
            cwd,
            place,
            listed,
            found: None,
            known: Known::Reading,
            look,
            drafts,
            app: Box::new(app),
            taking: false,
            warned: None,
            fits: Cell::new(true),
            settled: RefCell::default(),
        }
    }

    pub(super) fn machine(&self) -> Option<&Arc<Machine>> {
        self.look.machine()
    }

    pub(super) fn app(&self) -> &App {
        &self.app
    }

    pub(super) fn app_mut(&mut self) -> &mut App {
        &mut self.app
    }

    /// Whether it has a process, as far as is known.
    pub(super) fn runs(&self) -> bool {
        match self.known {
            Known::Runs => true,
            Known::Stored => false,
            Known::Reading | Known::Around | Known::Not(_) => self.listed,
        }
    }

    pub(super) fn is_unread(&self) -> bool {
        self.known == Known::Reading
    }

    /// Whether nothing runs it, as it was when it was read.
    pub(super) fn is_stored(&self) -> bool {
        self.known == Known::Stored
    }

    pub(super) fn foot(&self) -> Foot {
        match self.app.front() {
            Front::Prompt if self.names_a_file() => Foot::Files,
            Front::Prompt => Foot::Message {
                empty: self.app.input.is_empty(),
                held: self.app.held_back,
            },
            _ if !self.fits.get() => Foot::TooLong,
            _ => Foot::Question,
        }
    }

    /// Whether the list of files is open.
    fn names_a_file(&self) -> bool {
        let list = self.app.list();
        list.is_some_and(|list| list.source == Source::Files)
    }

    /// Settle whether the question or the message has the keyboard. A question that comes
    /// while the person writes waits behind the message until they take it up.
    fn arrange(&mut self) {
        self.taking &= self.app.asks();
        self.app.held_back = self.app.asks() && !self.taking && !self.app.input.is_empty();
        if self.app.held_back {
            return;
        }
        match self.taking {
            true => self.app.take_agents(),
            false => self.app.bring_agents_forward(),
        }
    }

    pub(super) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Did {
        if key.kind == KeyEventKind::Release {
            return Did::Stay;
        }
        let did = match self.app.front() {
            Front::Prompt => self.write(keymap, key),
            _ => self.answer(keymap, key),
        };
        self.arrange();
        did
    }

    /// A key while the message field has the keyboard: the field's and the conversation's
    /// own, except for the ones that would act on the session.
    fn write(&mut self, keymap: &Keymap, key: &KeyEvent) -> Did {
        if self.app.browses() {
            return match self.app.route(keymap, key) {
                Action::Copy(copying) => Did::Copy(copying),
                _ => Did::Stay,
            };
        }
        let Some(key) = &self.app.vim_key(keymap, key, Field::Prompt) else {
            return Did::Stay;
        };
        if self.names_a_file() && keymap.completion(key).is_some() {
            self.app.route(keymap, key);
            return Did::Stay;
        }
        match keymap.focus(key) {
            Some(KeyAction::Submit | KeyAction::SubmitAlternate) => self.submit(keymap, key),
            Some(KeyAction::Cancel | KeyAction::Interrupt) => Did::Back,
            _ if goes_back(keymap, key) => Did::Back,
            Some(KeyAction::AnswerAgent) => {
                if !self.app.asks() {
                    // Nothing has to be answered now, so it opens one that waits.
                    self.app.take_agents();
                }
                self.taking = self.app.asks();
                Did::Stay
            }
            Some(KeyAction::AttachClipboard) => Did::Refuse(ATTACH),
            // The editor takes the terminal, and the rest is about the session itself.
            Some(
                KeyAction::Edit
                | KeyAction::Dictate
                | KeyAction::Sessions
                | KeyAction::CyclePermissions
                | KeyAction::EditFirstQueued
                | KeyAction::EditLastQueued
                | KeyAction::ClearQueue,
            ) => Did::Stay,
            _ => {
                self.app.route(keymap, key);
                Did::Stay
            }
        }
    }

    fn submit(&mut self, keymap: &Keymap, key: &KeyEvent) -> Did {
        // A held key repeats, and what it was pressed for is done.
        if key.kind != KeyEventKind::Press {
            return Did::Stay;
        }
        if self.app.input.is_empty() {
            return Did::Open;
        }
        let draft = self.app.input.draft();
        let edits = self.app.input.edits();
        if draft.typed_at(0) && draft.text.starts_with(['/', '!']) {
            return match self.warned.replace(edits) {
                Some(at) if at == edits => Did::Open,
                _ => Did::Refuse(COMMAND),
            };
        }
        // The files that have no label are the field's, and leave it with the message.
        let files = self.app.input.files.clone();
        let (line, steer) = match self.app.route(keymap, key) {
            Action::Send(line) => (line, false),
            Action::Steer(line) => (line, true),
            _ => return Did::Stay,
        };
        Did::Send {
            // A file is attached only where the session is open, which can say what may be
            // read. What the line names is left to the session, which reads text.
            input: Box::new(self.app.wire(&line).0),
            steer,
            draft: Draft { files, ..draft },
        }
    }

    /// A key while a question has the keyboard. The key that refuses it in its session goes
    /// back here, and `No` is the choice that is marked.
    fn answer(&mut self, keymap: &Keymap, key: &KeyEvent) -> Did {
        let leaves = matches!(
            keymap.focus(key),
            Some(KeyAction::Cancel | KeyAction::Interrupt)
        );
        if leaves || goes_back(keymap, key) {
            return Did::Back;
        }
        if !self.fits.get() {
            let opens = keymap.approval(key) == Some(KeyAction::ApprovalChoose);
            return match opens && self.app.takes_an_answer() {
                true => Did::Open,
                false => Did::Stay,
            };
        }
        match self.app.key(*key) {
            Action::Resolve(id, decision) => Did::Answer(Answer::Approval(id, decision)),
            Action::ResolveGrant(id, decision) => Did::Answer(Answer::Grant(id, decision)),
            Action::ResolvePermission(id, answer) => Did::Answer(Answer::Permission(id, answer)),
            Action::ResolveQuestion(id, reply) => Did::Answer(Answer::Question(id, reply)),
            _ => Did::Stay,
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        match self.app.front() {
            Front::Prompt => self.app.input.paste(text),
            _ => self.app.paste(text),
        }
        self.arrange();
    }

    pub(super) fn click(&mut self, event: &MouseEvent) -> Clicked {
        let clicked = self.app.clicked(event);
        self.arrange();
        clicked
    }

    pub(super) fn wheel(&mut self, event: &MouseEvent) -> bool {
        self.app.wheel(event)
    }

    pub(super) fn spin(&mut self) -> bool {
        self.app.spin()
    }

    pub(super) fn caught_up(&mut self) {
        self.app.caught_up();
    }

    /// Take where the last draw left the conversation.
    pub(super) fn settle(&mut self) {
        if let Some(settled) = self.settled.take() {
            self.app.settle(settled);
        }
    }

    /// Show the session as `app` has it, which `runs` or is stored. What is written stays.
    pub(super) fn known(&mut self, app: Box<App>, runs: bool) {
        let before = std::mem::replace(&mut self.app, app);
        self.look.give(&mut self.app);
        self.app.input = before.input;
        self.app.hands = before.hands;
        self.known = match (runs, &self.found) {
            (true, _) => Known::Runs,
            (
                false,
                Some(Place {
                    at: Some((seq, words)),
                    ..
                }),
            ) => {
                self.app.aim_at(*seq, words.clone());
                Known::Around
            }
            (false, _) => Known::Stored,
        };
        self.taking = false;
        self.arrange();
    }

    pub(super) fn unknown(&mut self, why: String) {
        self.known = Known::Not(why);
    }

    pub(super) fn arrived(&mut self, item: StreamItem) -> bool {
        let changed = self.app.apply(item);
        self.arrange();
        changed
    }

    /// Give back a message that the session did not take, ahead of what was written since.
    pub(super) fn give_back(&mut self, draft: Draft) {
        self.app.input.restore_ahead(draft);
        self.arrange();
    }

    /// What there is to say of the session while nothing just happened.
    fn standing(&self) -> Option<(Cow<'_, str>, Role)> {
        if self.app.held_back {
            return Some(("It asks something".into(), Role::Warn));
        }
        let waits = self.app.waiting_line().filter(|_| !self.app.asks());
        if let Some(waits) = waits.filter(|_| matches!(self.known, Known::Runs | Known::Around)) {
            return Some((waits.into(), Role::Warn));
        }
        let (said, role) = match &self.known {
            Known::Reading => Some(("Reading the session", Role::Dim)),
            Known::Not(why) => Some((why.as_str(), Role::Warn)),
            Known::Runs => None,
            Known::Around if self.listed => None,
            Known::Stored | Known::Around => {
                Some(("Not running. A message starts it again", Role::Dim))
            }
        }?;
        Some((said.into(), role))
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        notice: Option<(&str, Role)>,
        palette: &Palette,
    ) {
        let width = area.width as usize;
        let notice = notice.map(|(text, role)| (text.into(), role));
        let said = notice.or_else(|| self.standing()).map(|(text, role)| {
            let text = list::fit(&text, width.saturating_sub(4));
            Line::from(Span::styled(text, palette.style(role)))
        });
        let top = list::top(width, &self.title, "", palette);
        let drawn = view::draw_preview(frame, area, &self.app, top, said);
        self.fits.set(drawn.fits);
        self.settled.replace(Some(drawn.settled));
    }
}

impl Drop for Preview {
    /// What is written is there again whenever the session is shown, here or open.
    fn drop(&mut self) {
        self.drafts
            .keep(&self.id, std::mem::take(&mut self.app.input));
    }
}

/// Whether `key` goes back from any part of the screen, which a letter that is typed never
/// does.
pub(super) fn goes_back(keymap: &Keymap, key: &KeyEvent) -> bool {
    !Key::of(key).is_typing() && keymap.sessions(key) == Some(KeyAction::SessionsClose)
}
