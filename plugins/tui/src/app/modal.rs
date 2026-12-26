//! What a command puts in front of the surface and waits for the person at: a list, an
//! ask, a page, the keybindings screen, or the help.
//!
//! The command runs beside the loop and reads no key. The loop gives a key to what is up,
//! here, and the command hears what that came to through the channel it left. A channel
//! that is dropped says that nobody answered, which is what a command hears as well when it
//! asks after the surface was left.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use servo_agent_sdk::PageDetail;
use tokio::sync::{mpsc, oneshot};

use super::vim::Field;
use super::{App, Standing, WHEEL, notch};
use crate::browser::{Ask, Browser, Got};
use crate::form::{Answer, Form};
use crate::help;
use crate::history::Walk;
use crate::input::{Draft, Input};
use crate::keybinds::{Editor, Outcome};
use crate::keymap::{Context, KeyAction, Keymap, Scroll};
use crate::models::{self, Models};
use crate::pager::{Control, Pager};
use crate::picker::Picker;

pub(crate) struct Modal {
    pub(crate) shown: Shown,
    pub(super) standing: Standing,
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
    Page {
        pager: Pager,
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
}

/// What the keys came to in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    /// It is marked now, which takes nothing.
    Marked(usize),
    Taken(usize),
}

/// What the keys came to in a page.
#[derive(Debug)]
pub(crate) enum Reading {
    /// A row was opened, whose detail the page has yet to be given.
    Opened(usize, PageDetail),
    /// The page is to be told these.
    Asked(Vec<Ask>),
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
    /// Whether nothing waits for it any more, the command that put it up being gone.
    fn abandoned(&self) -> bool {
        match self {
            Self::List { heard, .. } => heard.is_closed(),
            Self::Ask { heard, .. } => heard.is_closed(),
            Self::Page { heard, .. } => heard.is_closed(),
            Self::Keybinds { heard, .. } | Self::Help { heard, .. } => heard.is_closed(),
            Self::Models { heard, .. } => heard.is_closed(),
            Self::Form { heard, .. } => heard.is_closed(),
        }
    }
}

impl App {
    /// Put `shown` up, in place of what was. With nobody there to answer it is dropped.
    pub(crate) fn show_modal(&mut self, mut shown: Shown) {
        if self.unattended {
            return;
        }
        self.close_modal();
        if let Shown::Ask { aside, .. } = &mut shown {
            self.trade_field(aside);
            self.edit_with(self.hands.clone());
        }
        self.modal = Some(Modal {
            shown,
            standing: Standing::default(),
        });
    }

    /// Take down what is up, giving the field back to the line it was taken from.
    fn close_modal(&mut self) -> Option<Shown> {
        let mut shown = self.modal.take()?.shown;
        if let Shown::Ask { aside, .. } = &mut shown {
            self.trade_field(aside);
            self.input.start_over();
        }
        self.stand_leaving();
        self.stand_permission();
        Some(shown)
    }

    /// Take down what a command that is gone had up. Says whether there was anything.
    pub(crate) fn close_abandoned(&mut self) -> bool {
        let abandoned = self.modal.as_ref().is_some_and(|up| up.shown.abandoned());
        if abandoned {
            self.close_modal();
        }
        abandoned
    }

    /// Nobody is at the surface from now on, so nothing that is asked here is answered.
    pub(crate) fn hang_up(&mut self) {
        self.unattended = true;
        self.drop_question();
        self.close_modal();
    }

    /// The list, page or screen a command has up, for the view.
    pub(crate) fn shown(&self) -> Option<&Shown> {
        self.modal.as_ref().map(|up| &up.shown)
    }

    /// Whether a key read now was typed with the modal on screen, when one is up.
    pub(super) fn modal_seen(&self) -> Option<bool> {
        self.modal.as_ref().map(|up| up.standing.seen())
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
    pub(super) fn beneath_modal<T>(&mut self, act: impl FnOnce(&mut Self) -> T) -> T {
        let mut up = self.modal.take();
        let mut aside = up.as_mut().and_then(|up| match &mut up.shown {
            Shown::Ask { aside, .. } => Some(aside),
            _ => None,
        });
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
            Some(
                Shown::Ask { .. } | Shown::Page { .. } | Shown::Help { .. } | Shown::Form { .. },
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
            Shown::Page { pager, heard } => match pager.key(keymap, *key) {
                Control::Stay => {}
                Control::Open(row, detail) => {
                    let _ = heard.send(Reading::Opened(row, detail));
                }
                Control::Ask(asks) => {
                    let _ = heard.send(Reading::Asked(asks));
                }
                Control::Copy(text) => {
                    let _ = heard.send(Reading::Copied(text));
                }
                Control::Close => self.close_read(),
            },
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

    /// Give the page that is up the `text` behind its `row`.
    pub(crate) fn page_read(&mut self, row: usize, text: &str) {
        if let Some(Shown::Page { pager, .. }) = self.modal.as_mut().map(|up| &mut up.shown) {
            pager.read(row, text);
        }
    }

    /// The rows to look through that are up, with where to say what they ask for.
    fn browser(&mut self) -> Option<(&mut Browser, &mpsc::UnboundedSender<Reading>)> {
        match self.modal.as_mut().map(|up| &mut up.shown)? {
            Shown::Page { pager, heard } => Some((pager.browser_mut()?, heard)),
            _ => None,
        }
    }

    /// Give the page that is up what it asked for.
    pub(crate) fn page_got(&mut self, got: Got) {
        if let Some((browser, heard)) = self.browser() {
            let asks = browser.got(got);
            ask(heard, asks);
        }
    }

    /// Say `text` on the page that is up.
    pub(crate) fn page_told(&mut self, text: String) {
        if let Some((browser, _)) = self.browser() {
            browser.tell(text);
        }
    }

    /// Give a click to the page that is up. Says whether there was one to take it.
    pub(super) fn modal_click(&mut self, event: &MouseEvent) -> bool {
        let Some((browser, heard)) = self.browser() else {
            return false;
        };
        let asks = browser.click(event.column, event.row);
        ask(heard, asks);
        true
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

    pub(super) fn modal_paste(&mut self, text: &str) {
        match self.modal.as_mut().map(|up| &mut up.shown) {
            Some(Shown::Ask { .. }) => self.input.paste(text),
            Some(Shown::List { picker, .. }) if picker.typing => self.input.paste(text),
            Some(Shown::Keybinds { typing: true, .. } | Shown::Help { typing: true, .. }) => {
                self.input.paste(text);
            }
            Some(Shown::Help { screen, .. }) => screen.paste(text),
            Some(Shown::Keybinds { editor, .. }) => editor.type_filter(text),
            Some(Shown::Page { pager, heard }) => {
                if let Some(browser) = pager.browser_mut() {
                    ask(heard, browser.paste(text));
                }
            }
            Some(Shown::Models { typing: true, .. }) => self.input.paste(text),
            Some(Shown::Models { screen, .. }) => screen.search(text),
            Some(Shown::Form { typing: true, .. }) => self.input.paste(text),
            Some(Shown::Form { form, .. }) => form.write(text),
            Some(Shown::List { .. }) | None => {}
        }
    }

    /// Give a notch to what is up, or `None` when it is the transcript's.
    pub(super) fn modal_wheel(&mut self, event: &MouseEvent) -> Option<bool> {
        let down = notch(event)?;
        match self.modal.as_mut().map(|up| &mut up.shown)? {
            Shown::Ask { .. } => None,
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
            Shown::Page { pager, heard } => {
                match pager.browser_mut() {
                    Some(browser) => {
                        ask(heard, browser.wheel(down, WHEEL, event.column, event.row));
                    }
                    None => pager.wheel(down, WHEEL),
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
        }
    }
}

/// Pass on what a page asks for, when it asks for anything.
fn ask(heard: &mpsc::UnboundedSender<Reading>, asks: Vec<Ask>) {
    if !asks.is_empty() {
        let _ = heard.send(Reading::Asked(asks));
    }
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
