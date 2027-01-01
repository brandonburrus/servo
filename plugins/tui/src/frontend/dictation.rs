//! The recording behind the prompt field: starting it, and ending it when the app says so.

use servo_agent_plugin_sdk::{DictationEvent, Error, RecordMode, Recording};

use super::Attended;
use crate::app::Front;

/// The recording that is on, or whose last words are awaited.
#[derive(Default)]
pub(super) struct Listening {
    recording: Option<Recording>,
    /// Whether the person was told that this terminal cannot say when a key is let go.
    told: bool,
}

impl Listening {
    pub(super) fn is_on(&self) -> bool {
        self.recording.is_some()
    }

    /// What the recording says next, or `None` once it is over.
    pub(super) async fn next(&mut self) -> Option<DictationEvent> {
        self.recording.as_mut()?.next().await
    }
}

impl Attended<'_> {
    /// Start a recording, or stop the one that is on. `by_key` is whether a key asked,
    /// rather than a command.
    pub(super) fn dictate(&mut self, by_key: bool) {
        self.dirty = true;
        if self.shared.app().dictation.is_some() {
            self.shared.app().stop_dictation();
            return;
        }
        let Some(source) = self.shared.dictation() else {
            return;
        };
        if by_key && let Some(line) = source.setup() {
            match self.running.is_some() {
                true => self.shared.app().warning(
                    "Voice input is not set up yet",
                    format!("run {line} once the command that is running has ended"),
                ),
                false => self.run_slash(line),
            }
            return;
        }
        let holds = by_key && source.record_mode() == RecordMode::Hold;
        let held = holds
            .then(|| self.shared.app().dictation_pressed)
            .flatten()
            .filter(|_| crate::terminal::enhanced_keys());
        match source.start() {
            Ok(recording) => {
                self.listening.recording = Some(recording);
                let mut app = self.shared.app();
                app.begin_dictation(held);
                if holds && held.is_none() && !std::mem::replace(&mut self.listening.told, true) {
                    app.feedback(
                        "This terminal does not report when a key is let go, so press the key again to stop recording.",
                    );
                }
            }
            Err(error) => {
                let (problem, hint) = said(&error);
                self.shared.app().report(problem, hint);
            }
        }
    }

    /// Do to the recording what the app decided about it.
    pub(super) fn follow_dictation(&mut self) {
        if self.listening.recording.is_none() {
            return;
        }
        let mut app = self.shared.app();
        // The line it wrote in was sent, thrown away, or changed under it.
        if !app.input.dictating() {
            app.dictation = None;
        }
        // Something else has the keyboard, and the person's attention.
        if app.front() != Front::Prompt {
            app.stop_dictation();
        }
        match &app.dictation {
            None => {
                self.listening.recording = None;
                self.dirty = true;
            }
            Some(dictating) if !dictating.listening => {
                if let Some(recording) = &mut self.listening.recording {
                    recording.stop();
                }
            }
            Some(_) => {}
        }
    }
}

fn said(error: &Error) -> (String, String) {
    let hint = crate::error_hint::hint(
        error,
        "check that a microphone is connected, then try again",
    );
    (format!("could not start recording: {error}"), hint)
}

#[cfg(test)]
mod tests;
