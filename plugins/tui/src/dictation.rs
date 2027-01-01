//! A recording that fills the prompt field, and the keys that end it.
//!
//! The words come from a source a plugin installed; the loop holds the recording itself
//! ([`crate::frontend`]) and does what is decided here. Nothing here sends: a key that
//! would send the line stops the recording, so its last words can be read first.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use servo_agent_plugin_sdk::{DictationEvent, Role};

use crate::app::{Action, App};
use crate::keymap::{Context, KeyAction, Keymap};

/// A held key let go sooner than this was not held.
const HELD: Duration = Duration::from_millis(300);

/// How long the status row says why a press recorded nothing.
const NOTE: Duration = Duration::from_secs(2);

/// A recording, from the key that started it until its last word is settled.
#[derive(Debug)]
pub(crate) struct Dictating {
    since: Instant,
    /// The key that lasts as long as the recording does, when it is held.
    held: Option<KeyCode>,
    /// Whether the microphone is on. It is off while the last words settle.
    pub(crate) listening: bool,
}

impl App {
    /// Show a recording that has started, which ends when `held` is let go if a key is.
    pub(crate) fn begin_dictation(&mut self, held: Option<KeyCode>) {
        self.input.begin_dictation();
        self.dictation_note = None;
        self.dictation = Some(Dictating {
            since: Instant::now(),
            held,
            listening: true,
        });
    }

    /// Stop listening, and wait for the words already said.
    pub(crate) fn stop_dictation(&mut self) {
        if let Some(dictating) = &mut self.dictation {
            dictating.listening = false;
        }
    }

    /// End the recording, and take out what it wrote.
    fn cancel_dictation(&mut self) {
        self.dictation = None;
        self.input.drop_dictation();
    }

    /// Take in what the recording said, or that it is over.
    pub(crate) fn dictated(&mut self, event: Option<DictationEvent>) {
        match event {
            Some(DictationEvent::Partial(text)) => self.input.dictate_partial(&text),
            Some(DictationEvent::Settled(text)) => self.input.dictate_settled(&text),
            Some(DictationEvent::Warning(warning)) => self.warning(warning.message, warning.hint),
            Some(DictationEvent::Failed(why)) => {
                self.dictated(None);
                self.report(why.message, why.hint);
            }
            None => {
                self.dictation = None;
                self.input.finish_dictation();
            }
            Some(_) => {}
        }
    }

    /// What `key` does to the recording, or `None` when it does what it always does.
    pub(crate) fn dictation_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Option<Action> {
        let action = keymap.focus(key);
        // Held down, the key repeats, which is not a press of its own.
        if action == Some(KeyAction::Dictate) && key.kind == KeyEventKind::Repeat {
            return Some(Action::None);
        }
        if self.dictation.is_none() {
            if action == Some(KeyAction::Dictate) {
                self.dictation_pressed = Some(key.code);
            }
            return None;
        }
        match action {
            Some(KeyAction::Dictate | KeyAction::Submit | KeyAction::SubmitAlternate) => {
                self.stop_dictation();
                return Some(Action::None);
            }
            Some(KeyAction::Cancel) => {
                self.cancel_dictation();
                return Some(Action::None);
            }
            // With nothing to interrupt it would throw the line away, or leave.
            Some(KeyAction::Interrupt) if !self.status.busy() && !self.running => {
                self.cancel_dictation();
                return Some(Action::None);
            }
            // Reading, and what is the session's, go on beside it.
            Some(KeyAction::Interrupt | KeyAction::CyclePermissions) => {}
            Some(action) if action.context() == Context::Transcript => {}
            // A modifier alone, or a key that does nothing, is not typing.
            None if !matches!(key.code, KeyCode::Char(_)) => {}
            _ => self.stop_dictation(),
        }
        None
    }

    /// A key was let go, which ends a recording it was held for.
    pub(crate) fn dictation_key_up(&mut self, key: &KeyEvent) {
        let Some(dictating) = &self.dictation else {
            return;
        };
        // By the key alone: a modifier let go first is no longer in the report.
        if !dictating.listening || !dictating.held.is_some_and(|held| same_key(held, key.code)) {
            return;
        }
        if dictating.since.elapsed() < HELD {
            self.cancel_dictation();
            self.dictation_note = Some(("Hold to record", Instant::now()));
        } else {
            self.stop_dictation();
        }
    }

    /// The terminal is no longer in front, so a key that is let go may not be reported.
    pub(crate) fn dictation_focus_lost(&mut self) {
        if self
            .dictation
            .as_ref()
            .is_some_and(|dictating| dictating.held.is_some())
        {
            self.stop_dictation();
        }
    }

    /// What the status row leads with.
    pub(crate) fn dictation_sign(&self) -> Option<(&'static str, Role)> {
        match (&self.dictation, self.dictation_note) {
            (Some(dictating), _) if dictating.listening => Some(("● Recording", Role::Alert)),
            (Some(_), _) => Some(("Finishing the last words", Role::Dim)),
            (None, Some((note, _))) => Some((note, Role::Warn)),
            (None, None) => None,
        }
    }

    /// Take a note down once it has been read. Says whether that changed anything.
    pub(crate) fn expire_dictation_note(&mut self) -> bool {
        self.dictation_note
            .take_if(|(_, since)| since.elapsed() >= NOTE)
            .is_some()
    }
}

fn same_key(one: KeyCode, other: KeyCode) -> bool {
    match (one, other) {
        (KeyCode::Char(one), KeyCode::Char(other)) => one.eq_ignore_ascii_case(&other),
        _ => one == other,
    }
}

#[cfg(test)]
mod tests;
