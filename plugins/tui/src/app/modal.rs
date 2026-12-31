//! What a command puts in front of the surface and waits for the person at: a list, an
//! ask, a page, the keybindings screen, or the help.
//!
//! The command runs beside the loop and reads no key. The loop gives a key to what is up,
//! here, and the command hears what that came to through the channel it left. A channel
//! that is dropped says that nobody answered, which is what a command hears as well when it
//! asks after the surface was left.

use std::sync::atomic::{AtomicU64, Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use servo_agent_sdk::{BrowserSheets, PageAct, PageDetail};
use tokio::sync::{mpsc, oneshot};

use super::vim::Field;
use super::{App, Standing, WHEEL, notch};
use crate::browser::{Ask, Browser, Got};
use crate::clicks::Clicked;
use crate::fill::{self, Fill};
use crate::form::{Answer, Form};
use crate::handoff;
use crate::help;
use crate::history::Walk;
use crate::input::{Draft, Input};
use crate::keybinds::{Editor, Outcome};
use crate::keymap::{Context, KeyAction, Keymap, Scroll};
use crate::models::{self, Models};
use crate::pager::{Control, Pager};
use crate::picker::Picker;
use crate::view::WEDGE;

pub(crate) struct Modal {
    pub(crate) shown: Shown,
    pub(super) standing: Standing,
    /// The page that a command still has up, under this. It is there again after this.
    under: Option<Box<Modal>>,
}

impl Modal {
    /// The [`Standing`] of what the keys go to: a question on a page has its own.
    pub(super) fn standing_mut(&mut self) -> &mut Standing {
        match &mut self.shown {
            Shown::Page { pager, .. } if pager.question().is_some() => pager
                .question_mut()
                .map_or(&mut self.standing, |question| &mut question.standing),
            _ => &mut self.standing,
        }
    }
}

pub(crate) enum Shown {
    List {
        picker: Picker,
        heard: mpsc::UnboundedSender<Row>,
    },
    /// The field takes the answer, and what was being written there waits in `aside`.
    Ask {
        aside: Box<Aside>,
        heard: oneshot::Sender<String>,
    },
    /// The message that `/handoff` wrote is in the field, as an answer would be.
    Handoff {
        screen: Box<handoff::Screen>,
        /// The screen as the person left it, with what they send.
        heard: oneshot::Sender<(Box<handoff::Screen>, Draft)>,
    },
    Page {
        /// What the command that has it up calls it.
        id: PageId,
        pager: Box<Pager>,
        heard: mpsc::UnboundedSender<Reading>,
    },
    Keybinds {
        editor: Box<Editor>,
        /// A queued line opened it, under whatever the person is writing by now. It takes
        /// their keys from the first arrow on.
        typing: bool,
        heard: oneshot::Sender<()>,
    },
    Help {
        screen: Box<help::Screen>,
        /// As for the keybindings screen.
        typing: bool,
        heard: oneshot::Sender<()>,
    },
    Models {
        screen: Box<Models>,
        /// As the keybindings screen has it.
        typing: bool,
        heard: mpsc::UnboundedSender<models::Outcome>,
    },
    /// One step of something the person is led through.
    Form {
        form: Box<Form>,
        /// As the keybindings screen has it.
        typing: bool,
        heard: oneshot::Sender<Answer>,
    },
    /// The inputs of something a command starts.
    Inputs {
        fill: Box<Fill>,
        /// As the keybindings screen has it.
        typing: bool,
        heard: mpsc::UnboundedSender<fill::Outcome>,
    },
}

/// What the keys came to in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    /// It is marked now, which takes nothing.
    Marked(usize),
    Taken(usize),
}

/// One page of all that were ever up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PageId(u64);

impl PageId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What the keys came to in a page.
#[derive(Debug)]
pub(crate) enum Reading {
    /// A row was opened, whose detail the page has yet to be given.
    Opened(usize, PageDetail),
    /// The page is to be told these, by what answers for its rows now.
    Asked(Option<BrowserSheets>, Vec<Ask>),
    /// The command is to do this.
    Acted(PageAct),
    /// This is to go on the clipboard.
    Copied(String),
    Closed,
}

/// The line the person is writing, and where they are in the history with it.
#[derive(Default)]
pub(crate) struct Aside {
    input: Input,
    walk: Walk,
    unsent: Option<Draft>,
}

impl Aside {
    pub(super) fn draft(&self) -> Draft {
        self.input.draft()
    }

    pub(super) fn field(&mut self) -> &mut Input {
        &mut self.input
    }
}

impl Shown {
    fn is_page(&self) -> bool {
        matches!(self, Self::Page { .. })
    }

    /// The line of the person's that waits while this has their field.
    pub(super) fn aside(&mut self) -> Option<&mut Aside> {
        match self {
            Self::Ask { aside, .. } => Some(aside),
            Self::Handoff { screen, .. } => Some(&mut screen.aside),
            _ => None,
        }
    }

    /// Whether the field is lent to it.
    pub(crate) fn has_the_field(&self) -> bool {
        matches!(self, Self::Ask { .. } | Self::Handoff { .. })
    }

    /// Whether nothing waits for it any more, the command that put it up being gone.
    fn abandoned(&self) -> bool {
        match self {
            Self::List { heard, .. } => heard.is_closed(),
            Self::Ask { heard, .. } => heard.is_closed(),
            Self::Handoff { heard, .. } => heard.is_closed(),
            Self::Page { heard, .. } => heard.is_closed(),
            Self::Keybinds { heard, .. } | Self::Help { heard, .. } => heard.is_closed(),
            Self::Models { heard, .. } => heard.is_closed(),
            Self::Form { heard, .. } => heard.is_closed(),
            Self::Inputs { heard, .. } => heard.is_closed(),
        }
    }
}

impl App {
    /// Put `shown` up, in place of what was. With nobody there to answer it is dropped.
    pub(crate) fn show_modal(&mut self, mut shown: Shown) {
        if self.unattended {
            return;
        }
        // A page whose command goes on waits under what that shows meanwhile.
        let under = match &self.modal {
            Some(up) if up.shown.is_page() && !up.shown.abandoned() => {
                self.modal.take().map(Box::new)
            }
            _ => {
                self.close_modal();
                None
            }
        };
        let written = match &mut shown {
            Shown::Handoff { screen, .. } => Some(screen.take_draft()),
            _ => None,
        };
        if let Some(aside) = shown.aside() {
            self.trade_field(aside);
            self.edit_with(self.hands.clone());
        }
        if let Some(written) = written {
            self.input.restore(written);
            self.input.start_over();
            // It is there to be read, from its first word.
            self.input.goes_to(0);
        }
        if let (Shown::Page { pager, .. }, Some(under)) = (&mut shown, &under)
            && let Shown::Page { pager: below, .. } = &under.shown
            && let (Some(browser), Some(below)) = (pager.browser_mut(), below.browser())
        {
            browser.follow_on(below.trail());
        }
        self.modal = Some(Modal {
            shown,
            standing: Standing::default(),
            under,
        });
    }

    /// Take down what is up, giving the field back to the line it was taken from.
    fn close_modal(&mut self) -> Option<Shown> {
        let up = self.modal.take()?;
        let mut shown = up.shown;
        if let Some(aside) = shown.aside() {
            self.trade_field(aside);
            self.input.start_over();
        }
        self.modal = up.under.map(|under| *under);
        self.stand_leaving();
        self.stand_grant();
        self.stand_permission();
        Some(shown)
    }

    /// Take down what a command that is gone had up. Says whether there was anything.
    pub(crate) fn close_abandoned(&mut self) -> bool {
        let mut closed = false;
        while self.modal.as_ref().is_some_and(|up| up.shown.abandoned()) {
            self.close_modal();
            closed = true;
        }
        let mut up = self.modal.as_mut();
        while let Some(over) = up {
            while over
                .under
                .as_ref()
                .is_some_and(|under| under.shown.abandoned())
            {
                over.under = over.under.take().and_then(|under| under.under);
            }
            if let Shown::Page { pager, .. } = &mut over.shown {
                closed |= pager.drop_question();
            }
            up = over.under.as_deref_mut();
        }
        closed
    }

    /// Take down the page `id`, whatever is over it.
    pub(crate) fn close_page(&mut self, id: PageId) {
        let is = |up: &Modal| matches!(&up.shown, Shown::Page { id: other, .. } if *other == id);
        if self.modal.as_ref().is_some_and(is) {
            self.close_modal();
            return;
        }
        let mut up = self.modal.as_mut();
        while let Some(over) = up {
            if over.under.as_deref().is_some_and(is) {
                over.under = over.under.take().and_then(|under| under.under);
            }
            up = over.under.as_deref_mut();
        }
    }

    /// Nobody is at the surface from now on, so nothing that is asked here is answered.
    pub(crate) fn hang_up(&mut self) {
        self.unattended = true;
        self.drop_question();
        while self.close_modal().is_some() {}
    }

    /// The list, page or screen a command has up, for the view.
    pub(crate) fn shown(&self) -> Option<&Shown> {
        self.modal.as_ref().map(|up| &up.shown)
    }

    /// The message that is handed off, while it is up.
    pub(crate) fn handing_off(&self) -> Option<&handoff::Screen> {
        match self.shown()? {
            Shown::Handoff { screen, .. } => Some(screen),
            _ => None,
        }
    }

    /// Whether a key read now was typed with the modal on screen, when one is up.
    pub(super) fn modal_seen(&self) -> Option<bool> {
        self.modal.as_ref().map(|up| {
            // A page that opened with a question was only ever on screen with it.
            let question = match &up.shown {
                Shown::Page { pager, .. } => pager.question(),
                _ => None,
            };
            up.standing.seen() || question.is_some_and(|question| question.standing.seen())
        })
    }

    /// Whether what was typed before the modal was on screen was typed at the step before
    /// it, and is nothing for the line beneath.
    pub(super) fn modal_follows(&self) -> bool {
        match self.shown() {
            Some(Shown::Form { form, .. }) => form.follows(),
            Some(Shown::Models { screen, .. }) => screen.follows(),
            _ => false,
        }
    }

    /// Do `act` as if no modal were up: for what was typed before it was there, and for
    /// what comes back to a line that an ask took the field from.
    pub(crate) fn beneath_modal<T>(&mut self, act: impl FnOnce(&mut Self) -> T) -> T {
        let mut up = self.modal.take();
        let mut aside = up.as_mut().and_then(|up| up.shown.aside());
        if let Some(aside) = &mut aside {
            self.trade_field(aside);
        }
        let out = act(self);
        if let Some(aside) = aside {
            self.trade_field(aside);
        }
        self.modal = up;
        out
    }

    pub(super) fn trade_field(&mut self, aside: &mut Aside) {
        std::mem::swap(&mut self.input, &mut aside.input);
        std::mem::swap(&mut self.unsent, &mut aside.unsent);
        let walk = std::mem::take(&mut aside.walk);
        aside.walk = self.history.walk_on(walk);
    }

    /// The terminal has another height, which is what a list and the keybindings screen
    /// scroll by.
    pub(crate) fn resize_modal(&mut self, height: u16) {
        match self.modal.as_mut().map(|up| &mut up.shown) {
            Some(Shown::List { picker, .. }) => picker.resize(height),
            Some(Shown::Keybinds { editor, .. }) => editor.resize(height),
            Some(Shown::Models { screen, .. }) => screen.resize(height),
            Some(Shown::Handoff { screen, .. }) => screen.resize(height),
            Some(
                Shown::Ask { .. }
                | Shown::Page { .. }
                | Shown::Help { .. }
                | Shown::Form { .. }
                | Shown::Inputs { .. },
            )
            | None => {}
        }
    }

    pub(super) fn modal_key(&mut self, keymap: &Keymap, key: &KeyEvent) {
        let Some(up) = &mut self.modal else {
            return;
        };
        if let Shown::List { picker, .. } = &up.shown {
            let own = match picker.typing {
                true => Context::Approval,
                false => Context::Picker,
            };
            if let Some(scroll) = keymap.scroll(key, own) {
                if !picker.typing || up.standing.settled() {
                    self.scroll_list(scroll);
                }
                return;
            }
        }
        match &mut up.shown {
            Shown::List { picker, .. } if picker.typing => {
                let settled = up.standing.settled();
                match keymap.startup(key) {
                    None => self.write_beneath(key),
                    Some(KeyAction::PickerCancel) => self.list_key(KeyAction::PickerCancel),
                    // It came up in the middle of a line, whose Enter must take nothing.
                    Some(_) if !settled => {}
                    Some(KeyAction::ApprovalNext) => self.list_key(KeyAction::PickerNext),
                    Some(KeyAction::ApprovalPrevious) => self.list_key(KeyAction::PickerPrevious),
                    Some(KeyAction::ApprovalChoose) => self.list_key(KeyAction::PickerChoose),
                    Some(_) => {}
                }
            }
            // Both keys take the row: a list is chosen from with either the hand on the
            // arrows or the hand on the letters, and space is what a list reader already
            // expects to take one.
            Shown::List { .. } => match keymap.picker(key) {
                // The rest of a line that was being written, or an Enter too many.
                Some(KeyAction::PickerChoose) if !up.standing.settled() => {}
                Some(action) => self.list_key(action),
                None => {}
            },
            Shown::Ask { .. } => self.ask_key(keymap, key),
            Shown::Handoff { .. } => self.handoff_key(keymap, key),
            Shown::Page { pager, heard, .. } => {
                let control = pager.key(keymap, *key);
                if pass(heard, pager, control) {
                    self.close_read();
                }
            }
            Shown::Keybinds { editor, typing, .. } => {
                let settled = up.standing.settled();
                match keymap.startup(key) {
                    None if *typing => return self.write_beneath(key),
                    Some(KeyAction::ApprovalNext | KeyAction::ApprovalPrevious) if settled => {
                        *typing = false;
                    }
                    Some(KeyAction::PickerCancel) => {}
                    Some(_) if *typing => return,
                    _ => {}
                }
                if !settled && Editor::changes_a_row(key) {
                    return;
                }
                match editor.key(key) {
                    Outcome::Close => self.close_read(),
                    // The screen that moved a key has already written the file, and what is
                    // in force from the next keypress on is what it now says.
                    Outcome::Changed(keymap) => self.keymap = keymap,
                    Outcome::Stay => {}
                }
            }
            Shown::Help { screen, typing, .. } => {
                let settled = up.standing.settled();
                match keymap.startup(key) {
                    None if *typing => return self.write_beneath(key),
                    Some(KeyAction::ApprovalNext | KeyAction::ApprovalPrevious) if settled => {
                        *typing = false;
                    }
                    Some(KeyAction::PickerCancel) => {}
                    Some(_) if *typing => return,
                    _ => {}
                }
                // The `Enter` of a line that was being written is no answer to the screen.
                if !settled && key.code == KeyCode::Enter {
                    return;
                }
                match screen.key(keymap, key) {
                    help::Outcome::Stay => {}
                    help::Outcome::Close => self.close_read(),
                    help::Outcome::Write(text) => {
                        self.close_read();
                        self.write_in_prompt(&text);
                    }
                }
            }
            Shown::Models {
                screen,
                typing,
                heard,
            } => {
                let settled = up.standing.settled();
                match keymap.startup(key) {
                    None if *typing => return self.write_beneath(key),
                    Some(KeyAction::ApprovalNext | KeyAction::ApprovalPrevious) if settled => {
                        *typing = false;
                    }
                    Some(KeyAction::PickerCancel) => {}
                    Some(_) if *typing => return,
                    _ => {}
                }
                if !settled && Models::takes_a_row(key) {
                    return;
                }
                match screen.key(key) {
                    models::Outcome::Stay => {}
                    models::Outcome::Close => {
                        self.close_modal();
                    }
                    models::Outcome::Refresh => {
                        let _ = heard.send(models::Outcome::Refresh);
                    }
                    taken => {
                        let _ = heard.send(taken);
                        self.close_modal();
                    }
                }
            }
            Shown::Form { form, typing, .. } => {
                let settled = up.standing.settled();
                match keymap.startup(key) {
                    None if *typing => return self.write_beneath(key),
                    Some(KeyAction::ApprovalNext | KeyAction::ApprovalPrevious) if settled => {
                        *typing = false;
                    }
                    Some(KeyAction::PickerCancel) => {}
                    Some(_) if *typing => return,
                    _ => {}
                }
                if !settled && Form::answers(key) {
                    return;
                }
                if let Some(answer) = form.key(key)
                    && let Some(Shown::Form { heard, .. }) = self.close_modal()
                {
                    let _ = heard.send(answer);
                }
            }
            Shown::Inputs {
                fill,
                typing,
                heard,
            } => {
                let settled = up.standing.settled();
                match keymap.startup(key) {
                    None if *typing => return self.write_beneath(key),
                    Some(KeyAction::ApprovalNext | KeyAction::ApprovalPrevious) if settled => {
                        *typing = false;
                    }
                    Some(KeyAction::PickerCancel) => {}
                    Some(_) if *typing => return,
                    _ => {}
                }
                if !settled && Fill::answers(key) {
                    return;
                }
                match fill.key(key) {
                    fill::Outcome::Stay => {}
                    wanted @ fill::Outcome::Files(_) => {
                        let _ = heard.send(wanted);
                    }
                    done => {
                        let _ = heard.send(done);
                        self.close_modal();
                    }
                }
            }
        }
    }

    /// Give the form for inputs, when it is up, the files that finish `typed`.
    pub(crate) fn inputs_offered(&mut self, typed: &str, offered: servo_agent_sdk::Completions) {
        if let Some(Shown::Inputs { fill, .. }) = self.modal.as_mut().map(|up| &mut up.shown) {
            fill.offer(typed, offered);
        }
    }

    /// Give the models screen, when it is up, what the providers said since.
    pub(crate) fn models_offered(
        &mut self,
        offers: std::result::Result<servo_agent_sdk::ModelOffers, String>,
    ) {
        if let Some(Shown::Models { screen, .. }) = self.modal.as_mut().map(|up| &mut up.shown) {
            screen.offered(offers);
        }
    }

    fn list_key(&mut self, action: KeyAction) {
        let Some(Shown::List { picker, heard }) = self.modal.as_mut().map(|up| &mut up.shown)
        else {
            return;
        };
        match action {
            KeyAction::PickerCancel => {
                self.close_modal();
            }
            KeyAction::PickerChoose => {
                if let Some(row) = picker.picked() {
                    let _ = heard.send(Row::Taken(row));
                    self.close_modal();
                }
            }
            KeyAction::PickerNext | KeyAction::PickerPrevious => {
                picker.step(action == KeyAction::PickerNext);
                if let Some(row) = picker.picked() {
                    let _ = heard.send(Row::Marked(row));
                }
            }
            _ => {}
        }
    }

    /// Move a list as far as a key that scrolls says.
    fn scroll_list(&mut self, scroll: Scroll) {
        if let Some(Shown::List { picker, heard }) = self.modal.as_mut().map(|up| &mut up.shown) {
            picker.scroll(scroll);
            if let Some(row) = picker.picked() {
                let _ = heard.send(Row::Marked(row));
            }
        }
    }

    /// Close what is read rather than answered, and say that the person did.
    fn close_read(&mut self) {
        match self.close_modal() {
            Some(Shown::Page { heard, .. }) => {
                let _ = heard.send(Reading::Closed);
            }
            Some(Shown::Keybinds { heard, .. } | Shown::Help { heard, .. }) => {
                let _ = heard.send(());
            }
            _ => {}
        }
    }

    /// Write what the person chose to use in the field, for them to finish and send.
    ///
    /// Ahead of a line that is there already: a command starts its line, and what they
    /// wrote is not lost.
    fn write_in_prompt(&mut self, text: &str) {
        self.input.prepend(text);
        self.input.start_over();
    }

    /// The page `id` while it is up, whatever is over it, with where to say what it asks for.
    fn page(&mut self, id: PageId) -> Option<(&mut Pager, &mpsc::UnboundedSender<Reading>)> {
        let mut up = self.modal.as_mut();
        while let Some(over) = up {
            match &mut over.shown {
                Shown::Page {
                    id: other,
                    pager,
                    heard,
                } if *other == id => return Some((pager, heard)),
                _ => up = over.under.as_deref_mut(),
            }
        }
        None
    }

    /// Do `act` to the page `id`, and have it told what it needs to know then.
    pub(crate) fn with_page(&mut self, id: PageId, act: impl FnOnce(&mut Pager)) {
        if let Some((pager, heard)) = self.page(id) {
            act(pager);
            let asks = pager.wants();
            ask(heard, pager, asks);
        }
    }

    /// Turn the marks of the page on top, and say whether it has any that do.
    pub(crate) fn spin_page(&mut self) -> bool {
        let phase = (self.adornment_ticks / WEDGE) as u8;
        match self.modal.as_mut().map(|up| &mut up.shown) {
            Some(Shown::Page { pager, .. }) => pager.spin(phase),
            _ => false,
        }
    }

    /// Give the page `id` what it asked for, unless that was of a page it no longer is.
    pub(crate) fn page_got(&mut self, id: PageId, by: Option<&BrowserSheets>, got: Got) {
        if let Some((pager, heard)) = self.page(id) {
            let now = pager.browser().map(Browser::sheets);
            let of_question = matches!(got, Got::Previewed(..) | Got::Copied(_) | Got::Unopened(_));
            if of_question || now.as_ref() == by {
                let asks = pager.got(got);
                ask(heard, pager, asks);
            }
        }
    }

    /// Take a click on what is up, which was on screen. An ask is a field, whose click the
    /// view knows.
    pub(super) fn click_modal(&mut self, event: &MouseEvent) -> Clicked {
        let (x, y) = (event.column, event.row);
        let Some(up) = self.modal.as_mut() else {
            return Clicked::Missed;
        };
        let settled = up.standing.settled();
        match &mut up.shown {
            Shown::Page { pager, heard, .. } => {
                let control = pager.click(x, y);
                pass(heard, pager, control);
                Clicked::Moved
            }
            // One that came up under a line being typed takes a click as it takes an arrow.
            Shown::Keybinds { editor, typing, .. } if settled || !*typing => {
                *typing = false;
                editor.click(x, y)
            }
            Shown::Help { screen, typing, .. } if settled || !*typing => {
                *typing = false;
                screen.click(x, y)
            }
            Shown::Models { screen, typing, .. } if settled || !*typing => {
                *typing = false;
                screen.click(x, y)
            }
            Shown::Handoff { screen, .. } => screen.click(x, y),
            Shown::Form { form, typing, .. } if settled || !*typing => {
                *typing = false;
                form.click(x, y)
            }
            Shown::Inputs {
                fill,
                typing,
                heard,
            } if settled || !*typing => {
                *typing = false;
                let (clicked, outcome) = fill.click(x, y);
                if let wanted @ fill::Outcome::Files(_) = outcome {
                    let _ = heard.send(wanted);
                }
                clicked
            }
            _ => Clicked::Missed,
        }
    }

    /// Take a click on a row of the list that is up.
    pub(super) fn click_list(&mut self, row: usize) -> Clicked {
        let Some(Modal {
            shown: Shown::List { picker, heard },
            standing,
            ..
        }) = &mut self.modal
        else {
            return Clicked::Missed;
        };
        if picker.typing && !standing.settled() {
            return Clicked::Missed;
        }
        let [.., choose] = crate::picker::keys_of(picker.typing);
        if picker.marks(row) {
            return Clicked::key(self.keymap.first(choose));
        }
        let _ = heard.send(Row::Marked(row));
        Clicked::Moved
    }

    fn ask_key(&mut self, keymap: &Keymap, key: &KeyEvent) {
        let Some(key) = &self.vim_key(keymap, key, Field::Ask) else {
            return;
        };
        match keymap.focus(key) {
            Some(KeyAction::Cancel | KeyAction::Interrupt) => {
                self.drop_answer();
                self.close_modal();
            }
            action if submits(action, key) => {
                if !self.modal.as_ref().is_some_and(|up| up.standing.settled()) {
                    return;
                }
                let answer = self.take_answer();
                if let Some(Shown::Ask { heard, .. }) = self.close_modal() {
                    let _ = heard.send(answer);
                }
            }
            // Alt+Enter is not an answer, and the field would send it as a prompt.
            Some(KeyAction::SubmitAlternate) => {}
            // Every other key edits the answer the way it would edit a turn being typed:
            // the field is one field.
            _ => {
                self.route(keymap, key);
            }
        }
    }

    /// The message is edited as a prompt is, but for what leads out of it: earlier prompts
    /// and the conversation have no place on this screen.
    fn handoff_key(&mut self, keymap: &Keymap, key: &KeyEvent) {
        // A list that finishes a name in the message takes its keys first.
        let listing = self.list().is_some();
        let Some(Modal {
            shown: Shown::Handoff { screen, .. },
            standing,
            ..
        }) = &mut self.modal
        else {
            return;
        };
        let settled = standing.settled();
        if screen.lists() {
            screen.key(key);
            return;
        }
        if key.code == KeyCode::Tab && key.modifiers.is_empty() && !listing {
            if settled {
                screen.open_list();
            }
            return;
        }
        let Some(key) = &self.vim_key(keymap, key, Field::Ask) else {
            return;
        };
        match keymap.focus(key) {
            Some(KeyAction::Interrupt) => {
                self.close_modal();
            }
            Some(KeyAction::Cancel) if !listing => {
                self.close_modal();
            }
            action if submits(action, key) => {
                if listing && keymap.completion(key) == Some(KeyAction::Complete) {
                    self.complete();
                } else if settled && !self.input.text().trim().is_empty() {
                    let draft = self.input.draft();
                    if let Some(Shown::Handoff { screen, heard }) = self.close_modal() {
                        let _ = heard.send((screen, draft));
                    }
                }
            }
            Some(KeyAction::SubmitAlternate | KeyAction::Browse | KeyAction::SearchPrompts) => {}
            Some(KeyAction::CursorUp) if !listing && self.input.on_first_line() => {
                self.input.line_start();
            }
            Some(KeyAction::CursorDown) if !listing && self.input.on_last_line() => {
                self.input.line_end();
            }
            _ => {
                self.route(keymap, key);
            }
        }
    }

    pub(super) fn modal_paste(&mut self, text: &str) {
        match self.modal.as_mut().map(|up| &mut up.shown) {
            Some(Shown::Ask { .. }) => self.input.paste(text),
            Some(Shown::Handoff { screen, .. }) if screen.lists() => screen.paste(text),
            Some(Shown::Handoff { .. }) => self.input.paste(text),
            Some(Shown::List { picker, .. }) if picker.typing => self.input.paste(text),
            Some(Shown::Keybinds { typing: true, .. } | Shown::Help { typing: true, .. }) => {
                self.input.paste(text);
            }
            Some(Shown::Help { screen, .. }) => screen.paste(text),
            Some(Shown::Keybinds { editor, .. }) => editor.type_filter(text),
            Some(Shown::Page { pager, heard, .. }) => {
                let asks = pager.paste(text);
                ask(heard, pager, asks);
            }
            Some(Shown::Models { typing: true, .. }) => self.input.paste(text),
            Some(Shown::Models { screen, .. }) => screen.search(text),
            Some(Shown::Form { typing: true, .. }) => self.input.paste(text),
            Some(Shown::Form { form, .. }) => form.write(text),
            Some(Shown::Inputs { typing: true, .. }) => self.input.paste(text),
            Some(Shown::Inputs { fill, heard, .. }) => {
                fill.write(text);
                if let Some(typed) = fill.wanted() {
                    let _ = heard.send(fill::Outcome::Files(typed));
                }
            }
            Some(Shown::List { .. }) | None => {}
        }
    }

    /// Give a notch to what is up, or `None` when it is the transcript's.
    pub(super) fn modal_wheel(&mut self, event: &MouseEvent) -> Option<bool> {
        let sideways = match event.kind {
            MouseEventKind::ScrollLeft => Some(false),
            MouseEventKind::ScrollRight => Some(true),
            _ => None,
        };
        if let Some(right) = sideways {
            let Some(Shown::Page { pager, .. }) = self.modal.as_ref().map(|up| &up.shown) else {
                return None;
            };
            pager.flow()?.across(right, 2 * WHEEL);
            return Some(true);
        }
        let down = notch(event)?;
        match self.modal.as_mut().map(|up| &mut up.shown)? {
            Shown::Ask { .. } => None,
            Shown::Handoff { screen, .. } if screen.lists() => {
                screen.wheel(down);
                Some(true)
            }
            Shown::Handoff { .. } => None,
            Shown::List { picker, .. } => {
                // Under a line being written it takes the arrows and nothing else.
                let moves = !picker.typing && picker.has_row(down);
                if moves {
                    self.list_key(match down {
                        true => KeyAction::PickerNext,
                        false => KeyAction::PickerPrevious,
                    });
                }
                Some(moves)
            }
            Shown::Page { pager, heard, .. } => {
                if let Some(question) = pager.question() {
                    question.scroll_by(down, WHEEL);
                } else if let Some(browser) = pager.browser_mut() {
                    let asks = browser.wheel(down, WHEEL, event.column, event.row);
                    ask(heard, pager, asks);
                } else if let Some(flow) = pager.flow() {
                    match event.modifiers.contains(KeyModifiers::SHIFT) {
                        true => flow.across(down, 2 * WHEEL),
                        false => flow.scroll_by(down, WHEEL),
                    }
                } else {
                    pager.wheel(down, WHEEL);
                }
                Some(true)
            }
            Shown::Keybinds { editor, .. } => {
                editor.wheel(down);
                Some(true)
            }
            Shown::Help { screen, .. } => {
                screen.wheel(down, WHEEL, event.column);
                Some(true)
            }
            Shown::Models { screen, .. } => {
                screen.wheel(down);
                Some(true)
            }
            Shown::Form { form, .. } => {
                form.wheel(down);
                Some(true)
            }
            Shown::Inputs { fill, .. } => {
                fill.wheel(down);
                Some(true)
            }
        }
    }
}

/// Pass on what a page asks for, when it asks for anything.
fn ask(heard: &mpsc::UnboundedSender<Reading>, pager: &Pager, asks: Vec<Ask>) {
    if !asks.is_empty() {
        let sheets = pager.browser().map(Browser::sheets);
        let _ = heard.send(Reading::Asked(sheets, asks));
    }
}

/// Pass on what a key or a click came to. Says whether the page is to be closed.
fn pass(heard: &mpsc::UnboundedSender<Reading>, pager: &Pager, control: Control) -> bool {
    let reading = match control {
        Control::Stay => return false,
        Control::Close => return true,
        Control::Ask(asks) => {
            ask(heard, pager, asks);
            return false;
        }
        Control::Open(row, detail) => Reading::Opened(row, detail),
        Control::Copy(text) => Reading::Copied(text),
        Control::Act(act) => Reading::Acted(act),
    };
    let _ = heard.send(reading);
    false
}

/// Whether a key, which the keymap resolved to `action`, submits an answer.
///
/// The key that sends a prompt sends an answer, and so does the alternate submit:
/// a modified Enter is how a prompt that takes more than a line says one, and the
/// prompt a turn is typed in inserts a newline on shift-enter, so the answer gets
/// the same key and only a plain (or ctrl-) Enter ends it. An alt-enter is neither:
/// it is not a newline in the prompt, and an ask lets it do nothing. The
/// exception is that one chord, not every key with Alt in it: an alternate submit
/// moved to `Alt+S` sends the answer.
pub(crate) fn submits(action: Option<KeyAction>, key: &KeyEvent) -> bool {
    match action {
        Some(KeyAction::Submit) => true,
        Some(KeyAction::SubmitAlternate) => {
            !(key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::ALT))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
