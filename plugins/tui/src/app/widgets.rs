//! What the owner's widgets show, and their buttons.

use servo_agent_plugin_sdk::protocol::{ShownWidget, WidgetAnswer, WidgetPiece, WidgetPress};

use super::{Action, App};
use crate::view::PULSE;

impl App {
    /// Take in what the widgets show now. Says whether that is something new.
    pub(crate) fn widgets_show(&mut self, shown: Vec<ShownWidget>) -> bool {
        let changed = self.widgets != shown;
        self.widgets = shown;
        changed
    }

    /// Whether a mark in what they show turns now.
    pub(super) fn spins_widgets(&self) -> bool {
        let rows = self
            .widgets
            .iter()
            .flat_map(|widget| widget.line.iter().chain([&widget.entry]));
        self.adornment_ticks.is_multiple_of(PULSE)
            && rows
                .flatten()
                .any(|piece| matches!(piece, WidgetPiece::Spinner { .. }))
    }

    /// Do what a button of `widget` does.
    pub(super) fn presses_widget(&mut self, widget: String, does: WidgetPress) -> Action {
        match does {
            WidgetPress::Fill { text } => {
                self.pastes_words(&text);
                Action::None
            }
            WidgetPress::Press { id } => Action::PressWidget { widget, id },
            _ => Action::None,
        }
    }

    /// Take what a widget said to its button.
    pub(crate) fn widget_answered(&mut self, widget: &str, answer: WidgetAnswer) {
        if let Some(text) = answer.text {
            self.feedback(format!("{widget}: {text}"));
        }
        if let Some(text) = answer.fill {
            self.beneath_modal(|app| app.pastes_words(&text));
        }
    }

    /// Put `text` at the cursor of the prompt, a space after what is before it.
    ///
    /// The person has not written it. So nothing in it runs or names anything until they
    /// touch it, and a path in it attaches no file.
    pub(crate) fn pastes_words(&mut self, text: &str) {
        self.ends_browsing();
        let before = &self.input.text()[..self.input.cursor()];
        let apart = before
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
        let space = if apart { " " } else { "" };
        self.input.paste_as(&format!("{space}{text}"), None);
    }
}

#[cfg(test)]
mod tests;
