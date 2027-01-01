//! A run on a terminal, drawn by the terminal frontend as its transcript is.
//!
//! A build without that frontend has no [`Screen`], and says a run the way it is said to
//! a file.

use servo_agent_core::TuiConfig;
use servo_agent_plugin_sdk::CommandLevel;

#[cfg(feature = "tui")]
pub(super) use servo_agent_tui::RunOutput as Screen;

/// What draws a run, when one of its streams is a terminal. `answers` says whether the
/// answer is drawn as it comes.
#[cfg(feature = "tui")]
pub(super) fn open(
    tui: &TuiConfig,
    quiet: bool,
    commands: CommandLevel,
    answers: bool,
) -> Option<Screen> {
    use std::io::Write;

    use servo_agent_plugin_sdk::palette::Palette;
    use servo_agent_tui::{RunLook, RunStreams};

    use crate::style::stream_color_on;

    let work = stream_color_on(std::io::stderr())
        .then(|| Box::new(std::io::stderr()) as Box<dyn Write + Send>);
    let answer = (answers && stream_color_on(std::io::stdout()))
        .then(|| Box::new(std::io::stdout()) as Box<dyn Write + Send>);
    if work.is_none() && answer.is_none() {
        return None;
    }
    let look = RunLook {
        palette: Palette::for_terminal(tui.theme.clone()),
        commands,
        thinking: tui.shown.thinking,
        quiet,
        max_width: tui.shown.max_width,
    };
    Some(Screen::new(look, RunStreams::new(work, answer)))
}

#[cfg(not(feature = "tui"))]
pub(super) use without::{Screen, open};

#[cfg(not(feature = "tui"))]
mod without {
    use std::collections::BTreeMap;

    use servo_agent_plugin_sdk::{Event, MsgId};

    use super::{CommandLevel, TuiConfig};

    /// There is none.
    #[derive(Debug)]
    pub(in crate::sink) enum Screen {}

    pub(in crate::sink) fn open(
        _: &TuiConfig,
        _: bool,
        _: CommandLevel,
        _: bool,
    ) -> Option<Screen> {
        None
    }

    impl Screen {
        pub(in crate::sink) fn draws_work(&self) -> bool {
            match *self {}
        }

        pub(in crate::sink) fn draws_answer(&self) -> bool {
            match *self {}
        }

        pub(in crate::sink) fn moves(&self) -> bool {
            match *self {}
        }

        pub(in crate::sink) fn event(&mut self, _: &Event) -> bool {
            match *self {}
        }

        pub(in crate::sink) fn cost(&mut self, _: BTreeMap<MsgId, u64>) {
            match *self {}
        }

        pub(in crate::sink) fn say(&mut self, _: &str) {
            match *self {}
        }

        pub(in crate::sink) fn tick(&mut self) {
            match *self {}
        }

        pub(in crate::sink) fn draw(&mut self) {
            match *self {}
        }

        pub(in crate::sink) fn settle(&mut self) {
            match *self {}
        }

        pub(in crate::sink) fn end(&mut self) {
            match *self {}
        }
    }
}
