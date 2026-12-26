//! How the surface looks, as config sets it.

use std::sync::atomic::{AtomicU64, Ordering};

use servo_agent_sdk::{ModelNames, Presentation, Rows, ThinkingVerbosity};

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
    /// The most options a completion list shows at once. With none there is no list.
    pub(crate) max_completions: usize,
    /// What the models and providers are called.
    pub(crate) names: ModelNames,
}

impl Default for Look {
    fn default() -> Self {
        Self::of(&Presentation::default())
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
            max_completions: presentation.max_completions.into(),
            names: ModelNames::default(),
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
        let names = std::mem::take(&mut self.look.names);
        self.look = Look {
            names,
            ..Look::of(presentation)
        };
    }

    /// Go on with what the programs of the two lines printed for `from`, when this one has
    /// the same lines.
    pub(crate) fn keep_lines(&mut self, from: &mut Self) {
        self.look.names = std::mem::take(&mut from.look.names);
        self.line_width = from.line_width;
        if self.look.rows == from.look.rows {
            self.look.read = from.look.read;
            self.printed = std::mem::take(&mut from.printed);
        }
    }
}
