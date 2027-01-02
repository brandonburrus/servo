//! Which keys vim editing takes before the keymap has them, in every field that has it.
//!
//! What a key does to the text is [`crate::input::vim`]'s. Here is what surrounds it: what
//! `Esc` comes to, the forms a terminal sends it in, and the walk through the history that
//! `j` and `k` go over to.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::EditingMode;

use super::modal::Shown;
use super::{App, Front};
use crate::handoff;
use crate::input::Input;
use crate::input::vim::{Hands, Pressed};
use crate::keymap::{KeyAction, Keymap};
use crate::terminal::Caret;

/// The field a key is typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    /// The prompt, or the field of a conversation with an agent.
    Prompt,
    /// One a command put up to be answered.
    Ask,
    /// The prompt, under a box that came up while it was typed in.
    Beneath,
}

impl App {
    /// Edit as the settings of the session say.
    pub(crate) fn edit_as(&mut self, mode: EditingMode) {
        let hands = (mode == EditingMode::Vim).then(|| self.hands.take().unwrap_or_default());
        self.edit_with(hands);
    }

    /// Edit with what `hands` hold, or without vim editing.
    pub(crate) fn edit_with(&mut self, hands: Option<Hands>) {
        self.input.edit_with(hands.as_ref());
        self.hands = hands;
    }

    /// Give `key` to vim editing. Answers with the key that is left for the keymap, which is
    /// not always the one pressed, or `None` when it was taken.
    pub(crate) fn vim_key(
        &mut self,
        keymap: &Keymap,
        key: &KeyEvent,
        field: Field,
    ) -> Option<KeyEvent> {
        let mut key = *key;
        if self.input.normal().is_none() || matches!(key.code, KeyCode::Modifier(_)) {
            return Some(key);
        }
        // With vim the letter of `Alt+B` is a command that came right behind an `Esc`.
        let free = matches!(
            keymap.focus(&key),
            None | Some(KeyAction::WordLeft | KeyAction::WordRight)
        );
        if free
            && let KeyCode::Char(ch) = key.code
        {
            if ch == '[' && key.modifiers == KeyModifiers::CONTROL {
                key = KeyEvent {
                    code: KeyCode::Esc,
                    modifiers: KeyModifiers::NONE,
                    ..key
                };
            } else if key.modifiers.contains(KeyModifiers::ALT)
                && !key.modifiers.contains(KeyModifiers::CONTROL)
            {
                // `Esc` and then the character reach some terminals' programs as this one
                // key. That `Esc` leaves INSERT and nothing else.
                self.input.drop_command();
                self.input.leave_insert();
                key.modifiers.remove(KeyModifiers::ALT);
            }
        }
        let normal = self.input.normal() == Some(true);
        match keymap.focus(&key) {
            Some(KeyAction::Cancel) => {
                if let Some(menu) = self.list() {
                    self.closed = Some((self.input.edits(), menu.range.start));
                    return None;
                }
                // A command at work is what `Esc` stops, unless it is what asks here, or a
                // message is open, which is what `Esc` leaves.
                if self.running && field == Field::Prompt && self.editing.is_none() {
                    return Some(key);
                }
                if !normal {
                    self.input.leave_insert();
                    return None;
                }
                (!self.input.drop_command()).then_some(key)
            }
            // In NORMAL it is vim's redo, unless the person gave the key to something else.
            Some(KeyAction::SearchPrompts) if normal && is_redo(&key) => {
                self.input.redo();
                None
            }
            Some(_) => {
                self.input.drop_command();
                Some(key)
            }
            None if !normal => Some(key),
            None => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                match key.code {
                    _ if is_redo(&key) => self.input.redo(),
                    KeyCode::Char(ch) if !ctrl => {
                        if let Pressed::Walk { up, count } = self.input.press(ch)
                            && field != Field::Beneath
                        {
                            self.walk_history(up, count);
                        }
                    }
                    _ => {
                        self.input.drop_command();
                    }
                }
                None
            }
        }
    }

    /// Press `Up` or `Down` `count` times, as far as that does anything.
    fn walk_history(&mut self, up: bool, count: usize) {
        let action = match up {
            true => KeyAction::CursorUp,
            false => KeyAction::CursorDown,
        };
        for _ in 0..count {
            let before = (self.input.edits(), self.input.cursor());
            self.perform(action);
            if before == (self.input.edits(), self.input.cursor()) {
                break;
            }
        }
    }

    /// The field that has the keyboard, or would with nothing in front of it.
    fn field(&self) -> &Input {
        let agent = self
            .agents
            .as_ref()
            .filter(|_| self.front() == Front::Agents)
            .and_then(crate::agents::Screen::field);
        agent.unwrap_or(&self.input)
    }

    /// The mode the status row names, with vim editing on.
    pub(crate) fn editing_label(&self) -> Option<&'static str> {
        if self.front() == Front::Sessions {
            let field = self.sessions.as_ref().and_then(|screen| screen.field());
            return field.and_then(Self::editing_label);
        }
        self.field().normal().map(|normal| match normal {
            true => "NORMAL",
            false => "INSERT",
        })
    }

    /// How the caret is drawn, with vim editing on. One that is not in the field is the
    /// terminal's own.
    pub(crate) fn caret(&self) -> Option<Caret> {
        if self.front() == Front::Sessions
            && let Some(field) = self.sessions.as_ref().and_then(|screen| screen.field())
        {
            return field.caret();
        }
        let normal = self.field().normal()?;
        let elsewhere = match self.front() {
            Front::Permission | Front::Question | Front::Sessions => true,
            Front::Modal if self.handing_off().is_some_and(handoff::Screen::lists) => true,
            Front::Modal => matches!(
                self.shown(),
                Some(
                    Shown::Keybinds { .. }
                        | Shown::Help { .. }
                        | Shown::Models { .. }
                        | Shown::Form { .. }
                        | Shown::Inputs { .. }
                )
            ),
            _ => false,
        };
        Some(match (elsewhere, normal) {
            (true, _) => Caret::Own,
            (false, true) => Caret::Block,
            (false, false) => Caret::Bar,
        })
    }
}

fn is_redo(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('r' | 'R'))
}

#[cfg(test)]
mod tests;
