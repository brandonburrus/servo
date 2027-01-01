//! How the surface looks, as config sets it.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use servo_agent_plugin_sdk::{Presentation, PromptLights};

use crate::app::App;

/// The settings that drawing reads, as they were read last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Look {
    /// Which reading of `rows` this is, so that the programs they name start afresh with
    /// each.
    pub(crate) read: u64,
    shown: Presentation,
}

impl Deref for Look {
    type Target = Presentation;

    fn deref(&self) -> &Presentation {
        &self.shown
    }
}

impl DerefMut for Look {
    fn deref_mut(&mut self) -> &mut Presentation {
        &mut self.shown
    }
}

impl Default for Look {
    fn default() -> Self {
        // Off until the settings are read, so nothing that only draws once waits for a frame
        // that never comes.
        let plain = Presentation::default()
            .with_motion(false)
            .with_tab_status(false)
            .with_spelling(false);
        Self::of(&plain.with_prompt_lights(PromptLights::None))
    }
}

impl Look {
    fn of(presentation: &Presentation) -> Self {
        static READ: AtomicU64 = AtomicU64::new(0);
        Self {
            read: READ.fetch_add(1, Ordering::Relaxed),
            shown: presentation.clone(),
        }
    }
}

impl App {
    /// Show things as `presentation` says.
    pub(crate) fn present(&mut self, presentation: &Presentation) {
        self.commands = presentation.commands;
        self.transcript = presentation.transcript;
        self.submit_while_running = presentation.submit_while_running;
        self.edit_as(presentation.editing_mode);
        self.diff_tint = presentation.diff_tint;
        self.notifications = presentation.notifications;
        crate::keymap::name_keys(presentation.key_names);
        self.look = Look::of(presentation);
    }

    /// Go on with what the programs of the two lines printed for `from`, when this one has
    /// the same lines.
    pub(crate) fn keep_lines(&mut self, from: &mut Self) {
        self.call_by(std::mem::take(&mut from.names));
        self.line_width = from.line_width;
        if self.look.rows == from.look.rows {
            self.look.read = from.look.read;
            self.printed = std::mem::take(&mut from.printed);
        }
    }
}
