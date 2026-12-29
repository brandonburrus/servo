//! How the surface looks, as config sets it.

use std::sync::atomic::{AtomicU64, Ordering};

use servo_agent_sdk::{Logo, Presentation, PromptLights, Rows, ThinkingVerbosity};

use crate::app::App;

/// The settings of a [`Presentation`] that only drawing reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Look {
    /// Which reading of `rows` this is, so that the programs they name start afresh with
    /// each.
    pub(crate) read: u64,
    /// The title line and the status line.
    pub(crate) rows: Rows,
    /// The most columns of the conversation, or none for all there are.
    pub(crate) max_width: Option<u16>,
    pub(crate) thinking: ThinkingVerbosity,
    pub(crate) tips: bool,
    /// Whether new text fades in, and what is only news fades out.
    pub(crate) motion: bool,
    /// Whether the terminal's tab says how the session stands.
    pub(crate) tab: bool,
    /// Whether misspelled words of a message are marked.
    pub(crate) spelling: bool,
    /// The lights around the prompt.
    pub(crate) lights: PromptLights,
    pub(crate) logo: Logo,
    /// The most options a completion list shows at once. With none there is no list.
    pub(crate) max_completions: usize,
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
            rows: presentation.rows.clone(),
            max_width: presentation.max_width,
            thinking: presentation.thinking,
            tips: presentation.tips,
            motion: presentation.motion,
            tab: presentation.tab_status,
            spelling: presentation.spelling,
            lights: presentation.prompt_lights,
            logo: presentation.logo,
            max_completions: presentation.max_completions.into(),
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
